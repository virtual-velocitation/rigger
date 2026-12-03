use super::*;

impl RunCtx<'_> {
    /// Record an infrastructure failure of `unit`'s stage run at `attempt` under `infra`'s
    /// ordinal (F3): never charged - no `remediate`, no `UnitFailed` - but marked
    /// [`STATUS_INFRA_RETRY`] with its `cause` and `evidence`, and the `missed` spawn when an
    /// author's missed handover caused it ([`META_SPAWN`], which the rerun reads back to continue
    /// that session, [`missed_handover`]). Returns the state the stage reruns under (the next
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
        missed: Option<&str>,
    ) -> Result<InfraRetries, Error> {
        let detail = format!("{cause}: {evidence}");
        let spawn = missed.unwrap_or_default();
        self.emit_infra_mark(
            unit,
            STATUS_INFRA_RETRY,
            attempt,
            infra.ordinal,
            &detail,
            spawn,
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
            spawn,
        )?;
        Err(if missed.is_some() {
            handover_halt(unit, attempt, infra.misses + 1, evidence)
        } else {
            infra_halt(unit, attempt, cause, evidence)
        })
    }

    /// Integrate `st` at `attempts` under `approval`, rerunning the merge uncharged on a
    /// [`spawn_crash`] its conflict resolver returned (a store fault before a round's launch):
    /// each crash records an infra-retry mark under `infra`'s ordinal ([`CAUSE_INFRA_SPAWN`]),
    /// spends no resolver round and blocks nothing, and past the taxonomy's infra limit the
    /// [`infra_halt`] error halts the step. Every other result returns as it was.
    pub(super) fn integrate_under_infra_retry(
        &self,
        wt: Option<&Worktree>,
        st: &Stage,
        attempts: u32,
        approval: IntegrationApproval,
        infra: &mut InfraRetries,
    ) -> Result<Integration, Error> {
        loop {
            match infra_crash(self.integrate_and_emit(wt, st, attempts, approval))? {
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
    /// at `(attempt, ordinal)`, its `detail` riding as the unit's evidence under the status and
    /// the author `spawn` whose missed handover caused it, when not empty, as its [`META_SPAWN`].
    pub(super) fn emit_infra_mark(
        &self,
        unit: &str,
        status: &str,
        attempt: u32,
        ordinal: u32,
        detail: &str,
        spawn: &str,
    ) -> Result<(), Error> {
        self.emit_keyed_meta(
            &infra_mark_key(unit, status, attempt, ordinal),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": unit,
                "status": status,
                "attempt": attempt,
                "evidence": { status: detail },
            }),
            &[(META_SPAWN, spawn)],
        )
    }
}
