//! A PIECE WAITS FOR ITS ANSWER (spec 202): once a question holds a piece, what is under way on it
//! finishes and nothing more is started. The single lane asks [`RunCtx::go`] before each [`Step`]
//! it takes on a piece. The log says whether that step is over, under way or not started, and the
//! lane hands the piece back ([`RunCtx::hand_back`]) instead of starting one.

use rigger_domain::questions;

use super::*;

/// What the single lane starts on a piece in one attempt, in order.
#[derive(Clone, Copy)]
pub(super) enum Step {
    /// The turn of the agent that writes the piece's code.
    Builder,
    /// The turn of the agent that writes its tests.
    Author,
    /// The run of checks before its review.
    Checks,
    /// Its review, through to the final verdict.
    Review,
    /// The run of checks its approve leads to, before its landing.
    Door,
}

/// What the single lane does about a [`Step`] of a piece ([`RunCtx::go`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Go {
    /// Take it: no question holds the piece, or the log records the step as under way.
    On,
    /// Pass it by: a question holds the piece, and the log records the step as over.
    Past,
    /// Hand the piece back: a question holds it, and the log does not record the step's start.
    Back,
}

impl RunCtx<'_> {
    /// Whether a question holds the piece `unit` now: a claim on it that holds
    /// ([`questions::holding`]), read from the run as it stands. A step reads the stream only as
    /// the run and its carried-over knowledge (spec 101), which holds every question and claim.
    pub(super) fn held(&self, unit: &str) -> Result<bool, Error> {
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        Ok(!questions::holding(&questions::asked(&log), unit).is_empty())
    }

    /// What the lane does about `step` of the piece `unit` at `attempt`. On a piece a question
    /// holds, the log decides, by the record of that very step's start and of its end:
    ///
    /// - the builder: its turn was requested ([`Self::turn_requested`]); `green`;
    /// - the test author: its turn was requested; its end is the checks' start, which the lane
    ///   reads for every piece;
    /// - the checks: [`Self::attempt_gates_started`]; `verified`;
    /// - the review: its round-start mark; `reviewed`, or the start of the checks it led to;
    /// - the door's checks: their start mark; their end is the landing's start, which the lane
    ///   reads for every piece.
    pub(super) fn go(&self, unit: &str, attempt: u32, step: Step) -> Result<Go, Error> {
        if !self.held(unit)? {
            return Ok(Go::On);
        }
        let logged = |key: String| self.replayed_keys.contains(&key);
        let at_the_door = logged(checks_start_key(unit, STATUS_DOOR_CHECKS_START, attempt));
        let (started, over) = match step {
            Step::Builder => (
                self.turn_requested(unit, ROLE_IMPLEMENTER, attempt)?,
                logged(green_key(unit, attempt)),
            ),
            Step::Author => (self.turn_requested(unit, ROLE_SDET_AUTHOR, attempt)?, false),
            Step::Checks => (
                self.attempt_gates_started(unit, attempt),
                logged(verified_key(unit, attempt)),
            ),
            Step::Review => (
                logged(review_round_start_key(unit, attempt)),
                at_the_door || logged(reviewed_key(unit, attempt)),
            ),
            Step::Door => (at_the_door, false),
        };
        Ok(match (over, started) {
            (true, _) => Go::Past,
            (false, true) => Go::On,
            (false, false) => Go::Back,
        })
    }

    /// Whether this run requested the turn of `unit`'s builder `role` at `attempt`, under any id an
    /// outage's rerun spawns it by ([`spawn::is_builder`]).
    fn turn_requested(&self, unit: &str, role: &str, attempt: u32) -> Result<bool, Error> {
        let events = crate::run::read::read_current_run_typed(
            self.deps.store,
            STREAM,
            &[crate::run::TYPE_RUN_STARTED, spawn::TYPE_SPAWN_REQUESTED],
        )
        .map_err(infra_fault)?;
        let first = spawn_id(unit, role, attempt);
        let of_the_turn = |id: &String| {
            spawn::is_builder(id)
                && spawn::unit_role_of(id) == spawn::unit_role_of(&first)
                && spawn::attempt_of(id) == attempt
        };
        Ok(spawn::recorded_lenient(&events).keys().any(of_the_turn))
    }

    /// Record that the run of checks `status` names ([`STATUS_CHECKS_START`] or
    /// [`STATUS_DOOR_CHECKS_START`]) starts on `unit` at `attempt`, once, before its first gate.
    pub(super) fn mark_checks_started(
        &self,
        unit: &str,
        status: &str,
        attempt: u32,
    ) -> Result<(), Error> {
        self.emit_keyed(
            &checks_start_key(unit, status, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({"id": unit, "status": status}),
        )
    }

    /// HAND A HELD PIECE BACK: stage `st`'s unit, at `attempts` attempts already failed, stops for
    /// the questions that hold it. Its tree `wt` is committed onto its branch as the attempt's
    /// checkpoint, so the work the unit's teardown removes with the tree stays on the branch, and
    /// the unit is recorded escalated, which ends it and every unit that needs it while the rest go
    /// on. No attempt is charged and no lesson is recorded: the questions that hold it are read
    /// from the log wherever it shows ([`questions::waiting`]). Returns `false`: nothing landed.
    ///
    /// A tree git refuses to commit is kept aside, off the branch, and the piece waits all the
    /// same. When it is work this attempt's builder handed over and no check has begun on, the
    /// refusal is that attempt's failure and returns, for [`Self::charge_refused_work`] to charge
    /// it and hand the piece back. Any other tree was charged with the attempt that made it, or
    /// holds what the checks left, so it charges nothing and the escalation records the keep.
    pub(super) fn hand_back(
        &self,
        st: &Stage,
        wt: Option<&Worktree>,
        attempts: u32,
    ) -> Result<bool, Error> {
        // A spawn that ran last may have removed the tree as its side effect, as the charge of a
        // failed attempt also guards against.
        if let Some(w) = wt {
            git_step(w.ensure_present())?;
        }
        let mut handed_back = json!({"id": st.name});
        if let Err(e) = checkpoint_attempt(wt, &st.name, attempts) {
            let unjudged_work = self.replayed_keys.contains(&green_key(&st.name, attempts))
                && !self.attempt_gates_started(&st.name, attempts);
            if unjudged_work || !refused_unit_work(&e) {
                return Err(e);
            }
            handed_back["kept"] =
                json!(self.kept_at_the_bound(st, wt, attempts, true, "which git refused")?);
        }
        self.emit(ledger::TYPE_UNIT_ESCALATED, handed_back)?;
        Ok(false)
    }
}
