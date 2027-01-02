//! A PIECE WAITS FOR ITS ANSWER (spec 202): once a question holds a piece, what is under way on it
//! finishes and nothing more is started. A lane, the single one or each of a group's at its own
//! attempt, asks [`RunCtx::go`] before each [`Step`] it takes on a piece. The log says whether that
//! step is over, under way or not started, and the piece is handed back ([`RunCtx::hand_back`],
//! [`RunCtx::hand_back_group`]) instead of one being started. Its landing ([`RunCtx::land`]) goes
//! on once started, as far as it can with no agent. Once each question that holds it has an answer,
//! the run that is going gives it one more attempt ([`RunCtx::set_going`]), whose agents are told
//! what it waited for and how it stood ([`RunCtx::waited`]). A run with nothing left but waiting
//! holds itself ([`RunCtx::hold_for_answers`]), and ends that hold once a piece goes on or nothing
//! is left to have answered.
//! A review stage, which builds and lands nothing, asks before its review
//! ([`RunCtx::starts_no_review`]) and before the checks its approve leads to.

use std::time::Duration;

use rigger_domain::contextgraph::TYPE_DECISION_MADE;
use rigger_domain::eventstore::Watch;
use rigger_domain::questions::{self, STATUS_LANDING_OVER, STATUS_LANDING_START};

use super::{
    carries_marker, checkpoint_attempt, conflict_regenerate_key, contextgraph, fill,
    gate_key_attempt, gate_line, git_step, green_key, infra_fault, is_of_a_first_gate, json,
    lane_branch, last_answered, last_stood, ledger, mark_key, marked, past_requested, re_enters,
    re_entry_boundary, refusal_text, refused_unit_work, required_lines, review_round_start_key,
    reviewed_key, settles_group, spawn, spawn_id, spawn_retry_id, speculation_lane_base,
    turns_of_the_meeting, verdict_approves, verified_key, worktree, BTreeMap, Error, Event,
    EventStore, GateVerdictData, HashSet, InfraRetries, Integration, IntegrationApproval,
    LaneError, PriorFailure, RefusedRecord, RunCtx, Stage, UnitTree, Value,
    CAUSE_INTEGRATE_CONFLICT, CONTENT_REFUSAL_MARKER, EMIT_REFUSED_MARKER, GROUP_REFUSED,
    META_CONTRADICTION, META_GATE_UNIT, META_REPLAY_KEY, META_SPEC_GROUP, ROLE_IMPLEMENTER,
    ROLE_SDET_AUTHOR, STATUS_DOOR_CHECKS_START, STATUS_INTEGRATE_MERGE_OUTCOME,
    STATUS_MEETING_SETTLED, STREAM, WAITED, WAITED_APPROVED, WAITED_CONFLICT, WAITED_LEFT,
    WAITED_LEFT_NOTHING, WAITED_NOT_APPROVED,
};

/// What a [`STATUS_LANDING_OVER`] mark says blocked the landing: the evidence its attempt is
/// charged with. A mark with neither this nor [`LANDING_REFUSED`] is of a landing that stopped for
/// a claim.
const LANDING_BLOCKED: &str = "blocked";

/// What a [`STATUS_LANDING_OVER`] mark says git answered when it refused the landing.
const LANDING_REFUSED: &str = "refused";

/// How long a run whose pieces are at work waits before it looks again for the answer another piece
/// may be waiting for.
pub(super) const ANSWER_LOOK: Duration = Duration::from_secs(1);

/// Whether `store` holds a decision recorded since `answers` last looked, which a question, a claim
/// and an answer each are: a run that looks for an answer while its pieces are at work folds the log
/// again only once there is another.
pub(super) fn answer_moved(answers: &mut Watch, store: &dyn EventStore) -> Result<bool, Error> {
    (answers.moved(store, STREAM, TYPE_DECISION_MADE)).map_err(infra_fault)
}

/// Whether a stage of `stages` has stopped without landing, as one handed back for a question has.
pub(super) fn stopped_short(
    stages: &BTreeMap<String, Stage>,
    integrated: &HashSet<String>,
    terminal: &HashSet<String>,
) -> bool {
    (terminal.iter()).any(|unit| stages.contains_key(unit) && !integrated.contains(unit))
}

/// What a lane starts on a piece in one attempt, in order, before its landing.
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

/// What a lane does about a [`Step`] of a piece ([`RunCtx::go`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Go {
    /// Take it: no question holds the piece, or the log records the step as under way.
    On,
    /// Pass it by: a question holds the piece, and the log records the step as over.
    Past,
    /// Hand the piece back: a question holds it, and the log does not record the step's start.
    Back,
}

/// The turn `turn` of an agent resolving a conflict, once it is over: `Some` is the refusal of a
/// record it made ([`EMIT_REFUSED_MARKER`]). Any other error means the turn is not over, or never
/// began, and returns.
pub(super) fn turn_over(turn: Result<(), Error>) -> Result<Option<Error>, Error> {
    match turn {
        Err(e) if carries_marker(&e, EMIT_REFUSED_MARKER) => Ok(Some(e)),
        turn => turn.map(|()| None),
    }
}

/// The record that hands `unit` back for the questions that hold it, naming where the work git
/// refused to commit is `kept` when there is any.
pub(super) fn handed_back(unit: &str, kept: &[ledger::Kept]) -> Value {
    match kept {
        [] => json!({"id": unit}),
        kept => json!({"id": unit, "kept": kept}),
    }
}

/// How a piece, or one lane of the group that builds it, stood as it began to wait (spec 202).
#[derive(Default)]
pub(super) struct Stood {
    /// Whether review had approved its work, as its latest verdict says, and nothing proved it
    /// wrong since.
    pub(super) approved: bool,
    /// What it had still to repair.
    pub(super) left: PriorFailure,
    /// The tree it had, where git refused to commit it: the last kept aside since its builder last
    /// handed over.
    pub(super) kept: Option<ledger::Kept>,
}

/// How the piece `unit` stood as it began to wait for the answer its attempt under way in `run`
/// followed; `None` for a piece whose attempt followed none. Of a piece handed back as a group, it
/// is how the lane now at `attempt` stood, by its own records alone: those of each attempt it ran
/// at, whichever group of the piece that was in, and never the group's one failure, which gathers
/// every lane's. Of a piece whose group settled on a winner that was never merged, the lane that won
/// stood as its own records and any the piece made since say, a run that stopped then having gone on
/// with that lane alone, and every other lane stood with nothing, its tree gone with the group.
///
/// What was left to repair is what its last failure recorded, less what a later step of it passed:
/// a check, by a later run of that check on its own tree, whose last result stands, so a check that
/// failed since with no attempt charged is left too; a review's reason, its REQUIRED list and a
/// contradiction, by a later approve; git's refusal, by a turn of its builder that git took. What
/// its merged tree failed, no check of its own tree passes. A merge conflict its landing stopped at
/// is left until an agent worked on it, and past that where the tree was kept aside with what that
/// agent left. No failure is recorded for one lane, so what a review, a landing or git found in it is
/// read where each says so.
pub(super) fn stood(run: &[Event], unit: &str, attempt: u32) -> Result<Option<Stood>, Error> {
    let said = |event: &Event| -> Option<Value> {
        let said: Value = event.decode()?;
        (said["id"] == unit).then_some(said)
    };
    let failed = |event: &Event| event.type_ == ledger::TYPE_UNIT_FAILED && said(event).is_some();
    let Some((mark, given)) = last_answered(run, unit) else {
        return Ok(None);
    };
    // A grant after its lanes all crashed starts another group, each lane on a fresh tree.
    let group = last_stood(&run[..mark], unit).is_some();
    let another = group && re_entry_boundary(run, unit) != Some(mark);
    if another || run[mark..].iter().any(failed) {
        return Ok(None);
    }
    let lane = group.then(|| attempt.saturating_sub(given));
    let branch = lane.map(|lane| lane_branch(unit, lane));
    let own_keep = |kept: &&ledger::Kept| {
        (branch.as_ref()).is_none_or(|branch| worktree::is_keep_of(kept, branch))
    };
    // The attempt the lane ran at in the group being read.
    let mut ran_at = lane;
    let own = |ran_at: Option<u32>, number: Option<u32>| ran_at.is_none() || ran_at == number;
    let keyed = |event: &Event| {
        let key = event.meta.get(META_REPLAY_KEY)?;
        Some(spawn::attempt_of(key))
    };
    let mut stood = Stood::default();
    let (mut on_merged, mut conflict, mut worked_on) = (false, String::new(), false);
    let mut checked: BTreeMap<String, (bool, String)> = BTreeMap::new();
    // Whether another lane won the group being read, which ended this one.
    let mut gone = false;
    for (at, event) in run[..mark].iter().enumerate() {
        if lane.is_some() && re_enters(event, unit) {
            let base = speculation_lane_base(&run[..=at], unit);
            ran_at = lane.map(|lane| base + lane);
            gone = false;
        }
        if gone {
            continue;
        }
        if lane.is_some() && settles_group(event, unit) {
            gone = !own(ran_at, keyed(event));
            if gone {
                stood = Stood::default();
                (on_merged, worked_on) = (false, false);
                conflict.clear();
                checked.clear();
            }
            // What the piece records from here on is of the lane that won.
            ran_at = None;
            continue;
        }
        match event.type_.as_str() {
            ledger::TYPE_UNIT_FAILED if failed(event) => {
                let state = ledger::project(std::slice::from_ref(event)).map_err(infra_fault)?;
                if lane.is_some() && event.meta.contains_key(META_SPEC_GROUP) {
                    let kept = state.units[unit].keeps.iter().rfind(own_keep);
                    stood.kept = kept.cloned().or(stood.kept.take());
                    continue;
                }
                stood.left = PriorFailure::logged(&state.units[unit]);
                stood.left.contradiction =
                    (event.meta.get(META_CONTRADICTION).cloned()).unwrap_or_default();
                stood.approved &= stood.left.contradiction.is_empty();
                stood.kept = state.units[unit].keeps.last().cloned();
                on_merged = state.units[unit].cause == CAUSE_INTEGRATE_CONFLICT;
                conflict.clear();
                checked.clear();
            }
            ledger::TYPE_UNIT_ESCALATED => {
                let said = said(event).unwrap_or_default();
                let kept: Vec<ledger::Kept> =
                    serde_json::from_value(said["kept"].clone()).unwrap_or_default();
                if let Some(kept) = kept.iter().rfind(own_keep) {
                    stood.kept = Some(kept.clone());
                    worked_on = false;
                }
                let refused = branch
                    .as_ref()
                    .and_then(|lane| said[GROUP_REFUSED][lane].as_str());
                if let Some(refused) = refused {
                    stood.left.refusal = refused.to_string();
                }
            }
            ledger::TYPE_UNIT_STATUS if own(ran_at, keyed(event)) => {
                let Some(mark) = said(event) else { continue };
                match mark["status"].as_str().unwrap_or_default() {
                    "green" => stood.built(),
                    // The checks an approve leads to start on one alone, and a review that renders
                    // no verdict records no other sign of it, but that a lane's meeting settled.
                    "reviewed" | STATUS_MEETING_SETTLED | STATUS_DOOR_CHECKS_START => {
                        stood.judge(true)
                    }
                    STATUS_INTEGRATE_MERGE_OUTCOME => {
                        let paths = mark["evidence"]["paths"].as_str();
                        conflict = paths.unwrap_or_default().to_string();
                        worked_on = false;
                    }
                    STATUS_LANDING_OVER => {
                        let blocked = mark[LANDING_BLOCKED].clone();
                        if let Ok(blocked) = serde_json::from_value(blocked) {
                            stood.left.gate_evidence = blocked;
                            on_merged = true;
                            conflict.clear();
                            checked.clear();
                        }
                    }
                    _ => {}
                }
            }
            contextgraph::TYPE_GATE_VERDICT => {
                let of_unit = event.meta.get(META_GATE_UNIT).is_some_and(|of| of == unit);
                let number =
                    (event.meta.get(META_REPLAY_KEY)).and_then(|key| gate_key_attempt(key));
                // The gates a check-in starts with ran before any of its work, and its writer's
                // prompt says what they found ([`red_gates_block`]).
                let of_lane = of_unit && !is_of_a_first_gate(event) && own(ran_at, number);
                if let Some(ran) = event.decode::<GateVerdictData>().filter(|_| of_lane) {
                    checked.insert(ran.gate, (ran.pass, ran.evidence));
                }
            }
            spawn::TYPE_SPAWN_RESULT => {
                let result = event.decode::<spawn::SpawnResult>();
                let Some(result) = result.filter(|of| {
                    spawn::unit_of(&of.id) == Some(unit)
                        && own(ran_at, Some(spawn::attempt_of(&of.id)))
                }) else {
                    continue;
                };
                worked_on |= spawn::resolves_conflict(&result.id);
                // A group records no `green` for a lane until it wins.
                let builder = ran_at.map(|at| spawn_id(unit, ROLE_IMPLEMENTER, at));
                if builder.as_ref() == Some(&result.id) {
                    stood.built();
                }
                if result.is_adjudicator() {
                    stood.judge(verdict_approves(&result.output));
                    if lane.is_some()
                        && !stood.approved
                        && !spawn::rejects_for_infra(&result.output)
                    {
                        let verdict = spawn::Adjudication::parse(&result.output);
                        stood.left.required = verdict.unwrap_or_default().required;
                        stood.left.review_reason = result.output;
                    }
                }
            }
            _ => {}
        }
    }
    let evidence = &mut stood.left.gate_evidence;
    for (gate, (pass, found)) in checked {
        let of_gate = gate_line(&gate, "");
        evidence.retain(|line| on_merged || !line.starts_with(&of_gate));
        if !pass {
            evidence.push(of_gate + &found);
        }
    }
    if !conflict.is_empty() && !worked_on {
        evidence.push(fill(WAITED_CONFLICT, &[("paths", &conflict)]));
    }
    Ok(Some(stood))
}

/// What opens the prompt of each agent of the attempt that follows an answer (spec 202), through
/// [`WAITED`]: `questions`, a row for each that held the piece, then how the piece `stood` as it
/// began to wait: whether its work was approved, and what was left to repair, which is left out
/// when the prompt says it anyway (`says_left`), unless git had refused its work: such a prompt says
/// only what git refuses still.
fn waited_block(questions: &str, stood: &Stood, says_left: bool) -> String {
    let approved = match stood.approved {
        true => WAITED_APPROVED,
        false => WAITED_NOT_APPROVED,
    };
    let says_left = says_left && stood.left.refusal.is_empty();
    let left = match (stood.left.is_empty(), says_left) {
        (true, _) => WAITED_LEFT_NOTHING.to_string(),
        (false, true) => String::new(),
        (false, false) => {
            let found = Some(stood.left.summary()).filter(|found| !found.is_empty());
            let found = found.map_or_else(String::new, |found| format!("- {found}\n"));
            let rows = found + &required_lines(&stood.left.required, "\n");
            fill(WAITED_LEFT, &[("left", &rows)])
        }
    };
    fill(WAITED, &[("questions", questions)]) + approved + &left + "\n"
}

impl Stood {
    /// Take in the end of its builder's turn, whose work is what stands since: judged by no review,
    /// and what git refused of the work before it over, as are the files that had no answer: no turn's work
    /// is taken without one for each (spec 221).
    fn built(&mut self) {
        self.approved = false;
        self.kept = None;
        self.left.refusal.clear();
        self.left.unanswered.clear();
    }

    /// Take in a review's verdict on the work: an approve leaves nothing a review found to repair.
    fn judge(&mut self, approves: bool) {
        self.approved = approves;
        if approves {
            self.left.review_reason.clear();
            self.left.required.clear();
            self.left.contradiction.clear();
        }
    }
}

impl RunCtx<'_> {
    /// How `unit`, or the lane of its group that `attempt` is, stood as it began to wait
    /// ([`stood`]); `None` unless `attempt` is part of the one an answer gave the piece.
    pub(super) fn stood(&self, unit: &str, attempt: u32) -> Result<Option<Stood>, Error> {
        match self.logged_unit(unit).free_attempt {
            Some(_) => stood(&self.read_current_run()?, unit, attempt),
            None => Ok(None),
        }
    }

    /// The [`waited_block`] of an agent of `unit` at `attempt`, whose prompt says what was left to
    /// repair itself when `says_left`; empty unless that attempt is part of the one an answer gave
    /// the piece. An agent of a group's lane is told how its own lane stood ([`Self::stood`]).
    pub(super) fn waited(
        &self,
        unit: &str,
        attempt: u32,
        says_left: bool,
    ) -> Result<String, Error> {
        let Some(stood) = self.stood(unit, attempt)? else {
            return Ok(String::new());
        };
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        let questions = questions::went_on_with(&questions::asked(&log), unit);
        Ok(waited_block(&questions, &stood, says_left))
    }

    /// Whether a question holds the piece `unit` now: a claim on it that holds
    /// ([`questions::holding`]), read from the run as it stands with the carried-over knowledge
    /// (spec 101), which holds every question and claim an earlier run recorded.
    pub(super) fn held(&self, unit: &str) -> Result<bool, Error> {
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        Ok(!questions::holding(&questions::asked(&log), unit).is_empty())
    }

    /// What the run is left to have answered ([`questions::left_to_answer`]).
    pub(super) fn left_to_answer(&self) -> Result<Option<String>, Error> {
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        Ok(questions::left_to_answer(&log))
    }

    /// HOLD THE RUN FOR ITS QUESTIONS (spec 202), called once nothing in it can go on, a piece its
    /// workflow pauses for manual review included: where an open question still holds a piece, the
    /// run holds itself for the orchestrator, naming what is left to have answered
    /// ([`RunCtx::left_to_answer`], [`rigger_domain::run_store::hold_for_answers`]). Where none does, the hold
    /// it took for them, if one stands, is ended and a run ends as it ends. Returns whether it is left
    /// waiting.
    pub(super) fn hold_for_answers(&self) -> Result<bool, Error> {
        let Some(left) = self.left_to_answer()? else {
            self.end_answers_hold()?;
            return Ok(false);
        };
        rigger_domain::run_store::hold_for_answers(&self.deps.folding(), &left)
            .map_err(infra_fault)?;
        Ok(true)
    }

    /// End the hold the run took for its questions, where it stands
    /// ([`rigger_domain::run_store::release_answers_hold`]): once a piece goes on, and once nothing is left to
    /// have answered, whether or not a piece can go on, since one that needs a piece handed back may
    /// be answered and unable to start.
    pub(super) fn end_answers_hold(&self) -> Result<(), Error> {
        let now = std::time::SystemTime::now();
        let by = crate::run::HOLD_BY_CONDUCTOR;
        rigger_domain::run_store::release_answers_hold(&self.deps.folding(), by, now)
            .map_err(infra_fault)
    }

    /// END `unit`'s stage at its attempt numbered `attempt` with its work unmerged and the unit not
    /// handed back, since its `on_pass` does not merge or its next attempt waits for the next start,
    /// and record that this drive does nothing more on it
    /// ([`ledger::STATUS_ENDED_UNMERGED`]): a claim made since then holds a piece that is over, which
    /// waits as one handed back does ([`questions::waiting`]). Returns `false`: nothing landed.
    pub(super) fn end_unmerged(&self, unit: &str, attempt: u32) -> Result<bool, Error> {
        self.mark(unit, ledger::STATUS_ENDED_UNMERGED, attempt, json!({}))?;
        Ok(false)
    }

    /// SET THE ANSWERED PIECES GOING (spec 202): each stage of `stages` that is over in this process
    /// and waits for its questions, handed back or not ([`questions::waiting`]), every one of which
    /// now has an answer that stands, enters its lifecycle again for
    /// one more attempt. It leaves `terminal`, so the frontier offers it as it offers any stage
    /// that is ready, and the mark it goes on by ([`ledger::STATUS_ANSWERED`]) records the attempt
    /// it is given, which costs it nothing. The hold the run took for its questions, if one stands,
    /// is ended first, so that what is set going may start. Returns the stages set going.
    ///
    /// That attempt is numbered past every one the piece is at or used, a group's lanes included,
    /// so nothing recorded of an earlier attempt answers for it. A group's lanes are numbered from it
    /// ([`speculation_lane_base`]), and all of them together are that one attempt.
    pub(super) fn set_going(
        &self,
        stages: &BTreeMap<String, Stage>,
        integrated: &HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<Vec<String>, Error> {
        if !stopped_short(stages, integrated, terminal) {
            return Ok(Vec::new());
        }
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        let going: Vec<String> = (questions::waiting(&log).into_iter())
            .filter(|(piece, waits)| {
                !waits.going
                    && waits.left.is_empty()
                    && stages.contains_key(piece)
                    && terminal.contains(piece)
            })
            .map(|(piece, _)| piece)
            .collect();
        if going.is_empty() {
            return Ok(going);
        }
        self.end_answers_hold()?;
        self.refold(&going)?;
        for piece in &going {
            let past = past_requested(&log, piece).max(self.effective_attempts(piece) + 1);
            self.mark(
                piece,
                ledger::STATUS_ANSWERED,
                past,
                json!({"attempt": past}),
            )?;
            terminal.remove(piece);
        }
        self.refold(&going)?;
        Ok(going)
    }

    /// GO ON FROM THE WORK THE PIECE STILL HAD (spec 202): before the first turn of the builder of
    /// the attempt numbered `attempt`, which an answer gave stage `st`'s unit or a lane of its group,
    /// the tree git refused to commit as it began to wait ([`Stood::kept`]) comes back into its tree
    /// `wt` ([`UnitTree::bring_back`]) and is committed onto its branch. Returns git's refusal where git
    /// refuses it still, the work left in the tree for that builder; empty when git took it, or
    /// nothing was kept.
    pub(super) fn bring_back_kept(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
    ) -> Result<String, Error> {
        let stood = self.stood(&st.name, attempt)?;
        let (Some(wt), Some(kept)) = (wt, stood.and_then(|stood| stood.kept)) else {
            return Ok(String::new());
        };
        if self.turn_requested(&st.name, ROLE_IMPLEMENTER, attempt)? {
            return Ok(String::new());
        }
        if !git_step(wt.bring_back(&kept))? {
            return Ok(String::new());
        }
        match wt.commit_checkpoint(&format!("wip({}): tree it waited with", st.name)) {
            Err(worktree::StepError::Refused(why)) => Ok(why),
            taken => git_step(taken).map(|_| String::new()),
        }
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
        let at_the_door = self.door_checks_started(unit, attempt);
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
        let first = spawn_id(unit, role, attempt);
        self.requested(attempt, |id| {
            spawn::is_builder(id) && spawn::unit_role_of(id) == spawn::unit_role_of(&first)
        })
    }

    /// Whether this run requested an agent at `attempt` whose spawn id `picks` accepts.
    fn requested(&self, attempt: u32, picks: impl Fn(&str) -> bool) -> Result<bool, Error> {
        let events = self.recorded(&[spawn::TYPE_SPAWN_REQUESTED])?;
        let of_the_attempt = |id: &String| spawn::attempt_of(id) == attempt && picks(id);
        Ok(spawn::recorded_lenient(&events).keys().any(of_the_attempt))
    }

    /// Whether a question holds the review stage `stage` before its review at `attempt` started: an
    /// agent of that review requested means it is under way, and it goes through to its verdict.
    pub(super) fn starts_no_review(&self, stage: &str, attempt: u32) -> Result<bool, Error> {
        Ok(
            self.held(stage)?
                && !self.requested(attempt, |id| spawn::unit_of(id) == Some(stage))?,
        )
    }

    /// Whether `st`'s unit is reviewed in a meeting (spec 234), at whichever tier. Where it is not, no
    /// turn and no mark of one is looked for.
    pub(super) fn meets(&self, st: &Stage) -> bool {
        let panel = self.cfg.workflow.effective_review_panel(st);
        panel.holds_a_meeting()
    }

    /// Whether the meeting on `st`'s unit at `attempt` is under way or over (spec 234): this run requested
    /// a turn of it. The checks its review waited for were green then, and what its builder changes there
    /// is checked there, so a stage entered again runs none of them anew.
    pub(super) fn has_met(&self, st: &Stage, attempt: u32) -> Result<bool, Error> {
        if !self.meets(st) {
            return Ok(false);
        }
        let run = self.recorded(&[spawn::TYPE_SPAWN_REQUESTED])?;
        let has_turns = turns_of_the_meeting(&run, &st.name, attempt)
            .next()
            .is_some();
        Ok(has_turns)
    }

    /// The events of `types` this run's log holds.
    pub(super) fn recorded(&self, types: &[&str]) -> Result<Vec<Event>, Error> {
        let types = [&[crate::run::TYPE_RUN_STARTED], types].concat();
        crate::run::read::read_current_run_typed(self.deps.store, STREAM, &types)
            .map_err(infra_fault)
    }

    /// LAND A PIECE (spec 202): merge stage `st`'s approved unit at `attempt` through
    /// [`Self::integrate_and_emit`], which stops a landing under way for a claim, and record its
    /// start, and its end when it lands nothing, so that a claim made meanwhile is told the piece is
    /// landing ([`questions::ClaimState::AwaitsLanding`]).
    ///
    /// The landing of a piece a question holds is not started, and one the log records as over is
    /// not made again: its record answers. One that started before a question held the piece goes on
    /// where a stopped run cut it off, unless it was then waiting for an agent resolving a conflict,
    /// whose turn ends it ([`Self::end_with_the_resolver`]). A landing git refused for the unit's
    /// own work is over too. Any other error leaves it under way, for the run to go on with: an
    /// outage of the merge's gates past the infra limit, counted on `infra`, is one.
    pub(super) fn land(
        &self,
        wt: Option<&dyn UnitTree>,
        st: &Stage,
        attempt: u32,
        approval: IntegrationApproval,
        infra: &mut InfraRetries,
    ) -> Result<Integration, Error> {
        let unit = &st.name;
        if let Some(over) = self.landing_over(unit, attempt)? {
            return over;
        }
        if !(self.replayed_keys).contains(&mark_key(unit, STATUS_LANDING_START, attempt)) {
            // An earlier rigger recorded no start of the landing it left under way, which may
            // have moved the run branch, so it goes on.
            if (self.integrate_attempted).contains(&conflict_regenerate_key(unit, attempt)) {
                return self.integrate_and_emit(wt, st, attempt, approval, infra);
            }
            if self.held(unit)? {
                return Ok(Integration::stopped());
            }
        }
        self.mark(unit, STATUS_LANDING_START, attempt, json!({}))?;
        // Read again behind the mark, so a claim recorded just before it stops the landing.
        let landing = match self.held(unit)? {
            true => self.end_with_the_resolver(wt, st, attempt),
            false => self.integrate_and_emit(wt, st, attempt, approval, infra),
        };
        let over = match &landing {
            Ok(Integration { stopped: true, .. }) => json!({}),
            Ok(Integration {
                blocked: Some(evidence),
                ..
            }) => json!({ LANDING_BLOCKED: evidence }),
            Err(e) if self.lane_error(unit, attempt, e) == LaneError::Refused => {
                json!({ LANDING_REFUSED: refusal_text(e) })
            }
            _ => return landing,
        };
        self.mark(unit, STATUS_LANDING_OVER, attempt, over)?;
        landing
    }

    /// Record the mark `status` of `unit` at `attempt`, once ([`mark_key`]), with what `said` adds to
    /// it: the start of a run of checks, before its first gate ([`STATUS_CHECKS_START`](rigger_domain::ledger::STATUS_CHECKS_START),
    /// [`STATUS_DOOR_CHECKS_START`]), its landing's start and end ([`STATUS_LANDING_START`],
    /// [`STATUS_LANDING_OVER`]), that it ended unmerged ([`ledger::STATUS_ENDED_UNMERGED`]), that
    /// it goes on with an answer ([`ledger::STATUS_ANSWERED`]), or that a lane's meeting settled
    /// ([`STATUS_MEETING_SETTLED`]) or ended with nobody ruling ([`ledger::STATUS_SPECULATION_UNJUDGED`]).
    pub(super) fn mark(
        &self,
        unit: &str,
        status: &str,
        attempt: u32,
        mut said: Value,
    ) -> Result<(), Error> {
        said["id"] = json!(unit);
        said["status"] = json!(status);
        let key = mark_key(unit, status, attempt);
        self.emit_keyed(&key, ledger::TYPE_UNIT_STATUS, said)
    }

    /// How `unit`'s landing at `attempt` ended when the log records that it landed nothing
    /// ([`Self::land`]): blocked by its merged tree's checks or an unresolved conflict, refused by
    /// git, or stopped for a claim. `None` while the log records no such end.
    fn landing_over(
        &self,
        unit: &str,
        attempt: u32,
    ) -> Result<Option<Result<Integration, Error>>, Error> {
        let key = mark_key(unit, STATUS_LANDING_OVER, attempt);
        if !self.replayed_keys.contains(&key) {
            return Ok(None);
        }
        let marks = self.recorded(&[ledger::TYPE_UNIT_STATUS])?;
        let mark = |event: &&Event| event.meta.get(META_REPLAY_KEY) == Some(&key);
        let said: Value = (marks.iter().find(mark))
            .and_then(|event| event.decode())
            .unwrap_or_default();
        if let Some(refusal) = said[LANDING_REFUSED].as_str() {
            return Ok(Some(Err(marked(CONTENT_REFUSAL_MARKER, refusal))));
        }
        let blocked: Option<Vec<String>> = serde_json::from_value(said[LANDING_BLOCKED].clone())?;
        Ok(Some(Ok(Integration {
            stopped: blocked.is_none(),
            blocked,
            ..Default::default()
        })))
    }

    /// Whether a landing of `unit` at `attempt` that meets a conflict starts no agent for its round
    /// `retry`: the unit is claimed ([`questions::claimed`]), and the log records no request of that
    /// agent, whose turn would then be under way.
    pub(super) fn starts_no_resolver(
        &self,
        unit: &str,
        attempt: u32,
        retry: u32,
    ) -> Result<bool, Error> {
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        let id = spawn_retry_id(unit, ROLE_IMPLEMENTER, attempt, retry);
        Ok(questions::claimed(&questions::asked(&log), unit)
            && spawn::recorded_request_lenient(&log, &id).is_none())
    }

    /// End the landing at `attempt` of a piece a question holds, on its tree `wt`: the turn of an
    /// agent resolving a conflict in it that a stopped run cut off finishes first.
    fn end_with_the_resolver(
        &self,
        wt: Option<&dyn UnitTree>,
        st: &Stage,
        attempt: u32,
    ) -> Result<Integration, Error> {
        let Some(wt) = wt else {
            return Ok(Integration::stopped());
        };
        let log = self.recorded(&[spawn::TYPE_SPAWN_REQUESTED, spawn::TYPE_SPAWN_RESULT])?;
        let ended = |id: &str| spawn::ended_by(&log, id).map(|result| result.is_some());
        for (id, request) in spawn::recorded_lenient(&log) {
            let resolves = spawn::unit_of(&id) == Some(&st.name)
                && spawn::attempt_of(&id) == attempt
                && spawn::resolves_conflict(&id);
            if resolves && !ended(&id)? {
                git_step(wt.ensure_present())?;
                turn_over(self.spawn_conflict_resolution_implementer(
                    st,
                    wt,
                    attempt,
                    spawn::retry_of(&id),
                    &request.blast_radius,
                    &RefusedRecord::default(),
                ))?;
            }
        }
        self.stop_landing(wt, &st.name, attempt)
    }

    /// Stop `unit`'s landing at `attempt` for a claim on it, once an agent resolved a conflict in
    /// its tree `wt`: a regeneration that resolution still owes is made on top of the merge it
    /// concludes, so the unit's branch holds the whole of it. What an agent left unfinished, which
    /// git refuses to commit, stays in the tree, for the hand-back to keep aside.
    pub(super) fn stop_landing(
        &self,
        wt: &dyn UnitTree,
        unit: &str,
        attempt: u32,
    ) -> Result<Integration, Error> {
        git_step(wt.ensure_present())?;
        if !self.regenerate_pending_for(unit, attempt).is_empty() {
            match checkpoint_attempt(Some(wt), unit, attempt) {
                Err(e) if refused_unit_work(&e) => return Ok(Integration::stopped()),
                concluded => concluded?,
            }
            self.catch_up_owed_regeneration(wt, unit, attempt)?;
        }
        Ok(Integration::stopped())
    }

    /// HAND A HELD PIECE BACK: stage `st`'s unit, at its attempt numbered `attempt`, stops for
    /// the questions that hold it. Its tree `wt`, if any, is committed onto its branch as the
    /// attempt's checkpoint, so the work the unit's teardown removes with the tree stays on the
    /// branch, and the unit is recorded escalated, which ends it and every unit that needs it while
    /// the rest go on. No attempt is charged and no lesson is recorded: the questions that hold it are read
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
        wt: Option<&dyn UnitTree>,
        attempt: u32,
    ) -> Result<bool, Error> {
        // A spawn that ran last may have removed the tree as its side effect, as the charge of a
        // failed attempt also guards against.
        if let Some(w) = wt {
            git_step(w.ensure_present())?;
        }
        let mut kept = Vec::new();
        if let Err(e) = checkpoint_attempt(wt, &st.name, attempt) {
            let unjudged_work = self.replayed_keys.contains(&green_key(&st.name, attempt))
                && !self.attempt_gates_started(&st.name, attempt);
            if unjudged_work || !refused_unit_work(&e) {
                return Err(e);
            }
            kept = self.kept_at_the_bound(st, wt, attempt, true, "which git refused")?;
        }
        self.emit(ledger::TYPE_UNIT_ESCALATED, handed_back(&st.name, &kept))?;
        Ok(false)
    }
}
