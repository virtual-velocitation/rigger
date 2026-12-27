//! A PIECE WAITS FOR ITS ANSWER (spec 202): once a question holds a piece, what is under way on it
//! finishes and nothing more is started. The single lane asks [`RunCtx::held`] before each start
//! the log does not already record, and hands the piece back ([`RunCtx::hand_back`]) instead of
//! making it.

use rigger_domain::questions;

use super::*;

impl RunCtx<'_> {
    /// Whether a question holds the piece `unit` now: a claim on it that holds
    /// ([`questions::holding`]), read from the run as it stands. A step reads the stream only as
    /// the run and its carried-over knowledge (spec 101), which holds every question and claim.
    pub(super) fn held(&self, unit: &str) -> Result<bool, Error> {
        let log = crate::run::read::read_run(self.deps.store, STREAM).map_err(infra_fault)?;
        Ok(!questions::holding(&questions::asked(&log), unit).is_empty())
    }

    /// Whether this run requested the spawn `id`: its turn is then under way, or over, and never
    /// started again.
    pub(super) fn requested(&self, id: &str) -> Result<bool, Error> {
        let events = crate::run::read::read_current_run_typed(
            self.deps.store,
            STREAM,
            &[crate::run::TYPE_RUN_STARTED, spawn::TYPE_SPAWN_REQUESTED],
        )
        .map_err(infra_fault)?;
        Ok(spawn::recorded_request_lenient(&events, id).is_some())
    }

    /// HAND A HELD PIECE BACK: stage `st`'s unit, at `attempts` attempts already failed, stops for
    /// the questions that hold it. Its tree `wt` is committed onto its branch as the attempt's
    /// checkpoint, so the work the unit's teardown removes with the tree stays on the branch, and
    /// the unit is recorded escalated, which ends it and every unit that needs it while the rest go
    /// on. No attempt is charged and no lesson is recorded: the questions that hold it are read
    /// from the log wherever it shows ([`questions::waiting`]). Returns `false`: nothing landed.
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
        checkpoint_attempt(wt, &st.name, attempts)?;
        self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": st.name}))?;
        Ok(false)
    }
}
