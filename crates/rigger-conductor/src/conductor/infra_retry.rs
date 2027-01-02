use super::{
    handover_halt, infra_crash, infra_halt, infra_mark_key, json, ledger, Error, GateOutcome,
    HandoverMiss, InfraRetries, Integration, IntegrationApproval, RunCtx, Stage, UnitTree,
    CAUSE_INFRA_GATE, CAUSE_INFRA_SPAWN, META_SPAWN, MISSING, STATUS_INFRA_HALT,
    STATUS_INFRA_RETRY,
};

impl RunCtx<'_> {
    /// Record an infrastructure failure of `unit`'s stage run at `attempt` under `infra`'s
    /// ordinal (F3): never charged - no `remediate`, no `UnitFailed` - but marked
    /// [`STATUS_INFRA_RETRY`] with its `cause` and `evidence`, and, when an author's `missed`
    /// handover caused it, its spawn ([`META_SPAWN`]) and what it lacked, or the refusal its account met, which
    /// each later rerun of the attempt reads back to tell its writer so, and the next to continue that session,
    /// where it is known ([`missed_handover`](super::missed_handover)). Returns the state the stage reruns under (the next
    /// retry ordinal) while the taxonomy's infra limit allows another run; past it, marks
    /// [`STATUS_INFRA_HALT`] and returns the error that halts the step: [`handover_halt`] after
    /// a missed handover, [`infra_halt`] after any other outage.
    pub(super) fn retry_infra_failure(
        &self,
        unit: &str,
        attempt: u32,
        infra: InfraRetries,
        cause: &str,
        evidence: &str,
        missed: Option<&HandoverMiss>,
    ) -> Result<InfraRetries, Error> {
        let detail = format!("{cause}: {evidence}");
        self.emit_infra_mark(
            unit,
            STATUS_INFRA_RETRY,
            attempt,
            infra.ordinal,
            &detail,
            missed,
        )?;
        if !infra.exhausted(self.taxonomy.infra_limit()) {
            return Ok(infra.after(STATUS_INFRA_RETRY, missed.is_some()));
        }
        self.emit_infra_mark(
            unit,
            STATUS_INFRA_HALT,
            attempt,
            infra.ordinal,
            &detail,
            missed,
        )?;
        Err(if missed.is_some() {
            handover_halt(unit, attempt, infra.misses + 1, evidence)
        } else {
            infra_halt(unit, attempt, cause, evidence)
        })
    }

    /// Whether the gates of `unit` at `attempt` that ended as `outcome` run again: they do where the
    /// caller rules it an `outage` ([`GateOutcome::infra`], or [`GateOutcome::outage`] for a
    /// check-in's first gates), which says nothing of the tree they ran on (F3), so it is recorded
    /// uncharged under [`CAUSE_INFRA_GATE`] and `infra` moves to the next retry ordinal, for the
    /// caller to rerun those gates under. Any other outcome stands. Past the taxonomy's infra limit the outage is the error that halts the
    /// step ([`Self::retry_infra_failure`]).
    pub(super) fn gates_rerun(
        &self,
        unit: &str,
        attempt: u32,
        infra: &mut InfraRetries,
        outage: bool,
        outcome: &GateOutcome,
    ) -> Result<bool, Error> {
        if !outage {
            return Ok(false);
        }
        let evidence = outcome.evidence.join(" | ");
        *infra =
            self.retry_infra_failure(unit, attempt, *infra, CAUSE_INFRA_GATE, &evidence, None)?;
        Ok(true)
    }

    /// What `gates`, a run of gates of `unit` at `attempt` under the infra retry ordinal it is given,
    /// came to once no outage spoiled it ([`Self::gates_rerun`]).
    pub(super) fn gates_past_outages(
        &self,
        unit: &str,
        attempt: u32,
        infra: &mut InfraRetries,
        gates: impl Fn(u32) -> Result<GateOutcome, Error>,
    ) -> Result<GateOutcome, Error> {
        loop {
            let outcome = gates(infra.ordinal)?;
            if !self.gates_rerun(unit, attempt, infra, outcome.infra, &outcome)? {
                return Ok(outcome);
            }
        }
    }

    /// Land `st` at `attempts` under `approval` ([`Self::land`]), rerunning the merge uncharged on a
    /// [`spawn_crash`](super::faults::spawn_crash) its conflict resolver returned (a store fault before a round's launch):
    /// each crash records an infra-retry mark under `infra`'s ordinal ([`CAUSE_INFRA_SPAWN`]),
    /// spends no resolver round and blocks nothing, and past the taxonomy's infra limit the
    /// [`infra_halt`] error halts the step. An outage of the landed merge's gates counts on the same
    /// `infra`, and the landing reruns those itself. Every other result returns as it was.
    pub(super) fn integrate_under_infra_retry(
        &self,
        wt: Option<&dyn UnitTree>,
        st: &Stage,
        attempts: u32,
        approval: IntegrationApproval,
        infra: &mut InfraRetries,
    ) -> Result<Integration, Error> {
        loop {
            match infra_crash(self.land(wt, st, attempts, approval, infra))? {
                Ok(integration) => return Ok(integration),
                Err(crash) => {
                    *infra = self.retry_infra_failure(
                        &st.name,
                        attempts,
                        *infra,
                        CAUSE_INFRA_SPAWN,
                        &crash,
                        None,
                    )?
                }
            }
        }
    }

    /// Append one infra mark ([`STATUS_INFRA_RETRY`] / [`STATUS_INFRA_HALT`]) for `unit`'s run
    /// at `(attempt, ordinal)`, its `detail` riding as the unit's evidence under the status and, when
    /// an author's `missed` handover caused it, that spawn as its [`META_SPAWN`] and what it lacked, or the
    /// refusal its account met, under [`MISSING`].
    pub(super) fn emit_infra_mark(
        &self,
        unit: &str,
        status: &str,
        attempt: u32,
        ordinal: u32,
        detail: &str,
        missed: Option<&HandoverMiss>,
    ) -> Result<(), Error> {
        let mut mark = json!({
            "id": unit,
            "status": status,
            "attempt": attempt,
            "evidence": { status: detail },
        });
        if let Some(missed) = missed {
            mark[MISSING] = json!(missed.missing);
        }
        self.emit_keyed_meta(
            &infra_mark_key(unit, status, attempt, ordinal),
            ledger::TYPE_UNIT_STATUS,
            mark,
            &[(META_SPAWN, missed.map_or("", |missed| &missed.id))],
        )
    }
}
