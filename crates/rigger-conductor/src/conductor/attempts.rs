use super::{
    git_step, json, ledger, marked, refusal_text, safety, Error, OpenAttempt, PriorFailure,
    RunAtMap, RunCtx, Stage, UnitTree, CAUSE_GIT_REFUSED, META_WORKTREE_SHA, UNIT_RETRY_MARKER,
};

impl RunCtx<'_> {
    /// `unit` as the run's log folds it when it enters its lifecycle in this process
    /// ([`units`](RunCtx::units)); one the log says nothing of is a fresh unit, at attempt 0.
    pub(super) fn logged_unit(&self, unit: &str) -> ledger::Unit {
        let units = self.units.lock().unwrap();
        units.get(unit).cloned().unwrap_or_default()
    }

    /// Fold each of `units` again from the run's log, for it to enter its lifecycle again in this
    /// process as a relaunch would find it.
    pub(super) fn refold(&self, units: &[String]) -> Result<(), Error> {
        let mut run = ledger::project(&self.read_current_run()?)?;
        let folded = units.iter().filter_map(|unit| run.units.remove_entry(unit));
        self.units.lock().unwrap().extend(folded);
        Ok(())
    }

    /// The HIGH-WATER attempt `unit` RE-ENTERS its lifecycle at (spec 12, unit 4): the highest
    /// attempt at which the unit has ANY recorded evidence, so it equals what a resume would fold
    /// from the log even for a unit whose WHOLE lifecycle ran in THIS process. The later of two:
    ///
    /// - [`ledger::Unit::at_attempt`] of the [`logged_unit`](RunCtx::logged_unit): the attempt the
    ///   log leaves the unit at as it enters. It is `0` for a unit that first failed or integrated
    ///   IN this process.
    /// - [`gate_verdict_high_water`](RunCtx::gate_verdict_high_water): the highest attempt at
    ///   which the unit has a LIVE recorded gate verdict in [`gate_verdicts`](RunCtx::gate_verdicts)
    ///   (seeded from the log at run start AND extended as this process runs gates). THIS is the
    ///   source the entry misses in-run: a unit that took >=1 remediation before it
    ///   integrated recorded a green gate verdict at its approving attempt, and the reverse gear
    ///   must clear THAT attempt.
    ///
    /// Taking the later makes an in-run reverse-gear re-entry advance the attempt
    /// EXACTLY as a resume's fold would, so [`drain_compensations`](RunCtx::drain_compensations)
    /// records that attempt as the one condemned and the re-implemented tree gates under a FRESH
    /// `(unit, attempt, gate)` key instead of replaying the condemned pass's verdict via the
    /// content-blind exact-key replay - and repeated compensation accumulates toward the
    /// escalation bound.
    pub(super) fn effective_attempts(&self, unit: &str) -> u32 {
        let gate_high_water = self.gate_verdict_high_water(unit).unwrap_or(0);
        self.logged_unit(unit).at_attempt.max(gate_high_water)
    }

    /// The prior failure `unit` re-enters its lifecycle at its attempt numbered `attempt` with when
    /// this process never saw that failure (gap 61): the log's latest `UnitFailed`
    /// specifics when that failure is the one this attempt retries - it left the unit at exactly
    /// `attempt` - else none. A unit re-entered PAST it is never handed an earlier
    /// attempt's failure, and a compensation's failure names none: its contradiction carries it
    /// instead.
    pub(super) fn logged_prior_failure(&self, unit: &str, attempt: u32) -> PriorFailure {
        let logged = self.logged_unit(unit);
        match logged.at_attempt == attempt {
            true => PriorFailure::logged(&logged),
            false => PriorFailure::default(),
        }
    }

    /// The trees kept for `unit` that the run's log recorded before it entered its lifecycle here
    /// ([`ledger::Unit::keeps`]), which its landing removes ([`Trees::reap_keeps`](rigger_domain::worktree::Trees::reap_keeps)). A keep
    /// at the retry bound, or of a unit a question holds, is made only where its unit escalates,
    /// so the log holds every such keep of a unit this process lands.
    pub(super) fn recorded_keeps(&self, unit: &str) -> Vec<ledger::Kept> {
        self.logged_unit(unit).keeps
    }

    /// What `unit` is told on entering its lifecycle at its attempt numbered `attempt`, the one reader the
    /// single-lane path and every speculation lane share. At the attempt an answer gave it, that is
    /// what it, or the lane of a group that attempt is, had still to repair as it began to wait
    /// ([`RunCtx::stood`]), but for git's
    /// refusal of its work, which that work says as it comes back
    /// ([`bring_back_kept`](RunCtx::bring_back_kept)). At any other it is the
    /// [`logged_prior_failure`](RunCtx::logged_prior_failure), then, on a compensation re-entry
    /// (spec 12, unit 4), the recorded contradiction, so a unit a later unit's review proved
    /// wrong, reverted and re-entered fixes that specific defect rather than blindly
    /// restarting. The contradiction is read once at the unit's entry; a later re-review reject
    /// carries its own reason instead.
    pub(super) fn re_entry_failure(&self, unit: &str, attempt: u32) -> Result<PriorFailure, Error> {
        if let Some(stood) = self.stood(unit, attempt)? {
            return Ok(PriorFailure {
                refusal: String::new(),
                ..stood.left
            });
        }
        let mut prior = self.logged_prior_failure(unit, attempt);
        if let Some(reason) = self
            .compensation_feedback
            .lock()
            .unwrap()
            .get(unit)
            .cloned()
        {
            prior.contradiction = reason;
        }
        Ok(prior)
    }

    /// The remediation bound `safety::remediate` uses for exactly THIS unit (spec 88,
    /// criterion 3: ESCALATION RESUMES; spec 91, criterion 1, rule 2: STAGE OVERRIDE) -
    /// `st`'s effective `max_retries` through
    /// [`stage_max_retries`](crate::blocker::stage_max_retries) (its own key, else
    /// `defaults.max_retries`, else `safety::MAX_RETRIES` (3) - the same unset-means-inherit
    /// convention `st.speculation_width` already uses; a higher value gives a subtle unit room
    /// to converge under the full strict review, loosening the depth limit, never the review
    /// bar), widened to a unit's [`ledger::Unit::resume_bound`] ceiling
    /// when an operator's `rigger resume-unit` grant raised it higher. The max of the two
    /// (never the resume ceiling alone) so a pathologically small `--attempts` grant on a unit
    /// that escalated early can never LOWER the bound every other unit already gets; a unit
    /// never resumed reads the plain (stage-or-default) bound,
    /// byte-for-byte the historical behavior for a stage that sets no override.
    pub(super) fn max_retries_for(&self, unit: &str, st: &Stage) -> u32 {
        let plain = crate::blocker::stage_max_retries(st, &self.cfg.workflow.defaults);
        self.logged_unit(unit).resume_bound.max(plain)
    }

    /// The remediation unit `st` takes when its attempt numbered `attempt` fails: the next
    /// attempt, or escalation once its retry bound ([`Self::max_retries_for`]) is spent. Its
    /// `attempts` is the count that failure leaves against the unit
    /// ([`ledger::Unit::counted_before`]), which the attempt an answer gave it adds nothing to.
    pub(super) fn remediation(&self, st: &Stage, attempt: u32) -> safety::Remediation {
        let attempts = self.logged_unit(&st.name).counted_before(attempt + 1);
        safety::remediate(attempts, self.max_retries_for(&st.name, st))
    }

    /// CHARGE THE FAILURE OF A RESUMED APPROVE: stage `st`'s unit, approved in a prior window at
    /// its attempt numbered `attempt`, failed past its approve on `gate_evidence` of `cause`
    /// (its door's checks, or the re-gate of its merge). It is the unit's failed attempt, charged
    /// through its remediation, so the unit re-enters its lifecycle next step - or escalates on the
    /// attempt that spends its bound - rather than wedging on a resumed merge it can never safely
    /// land; a unit a question holds is handed back for it instead ([`Self::hand_back`]). Its
    /// evidence rides along (gap 61), so the later process that re-enters the unit prompts it from
    /// the log, and the unit is recorded as ended for this drive ([`Self::end_unmerged`]). Returns
    /// `false`: nothing landed.
    pub(super) fn charge_resumed_approve(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
        gate_evidence: Vec<String>,
        cause: &str,
    ) -> Result<bool, Error> {
        let failure = PriorFailure {
            gate_evidence,
            ..Default::default()
        };
        let run_at = RunAtMap::default();
        let decision = self.charge_failed_attempt(st, wt, attempt, &failure, cause, run_at)?;
        if decision == safety::Decision::Escalate {
            return Ok(false);
        }
        if self.held(&st.name)? {
            return self.hand_back(st, wt, attempt + 1);
        }
        self.end_unmerged(&st.name, attempt)
    }

    /// THE UNIT'S REMEDIATION CHARGE: unit `st`'s attempt numbered `attempt` failed on `failure` of
    /// `cause`. Records its `UnitFailed` with the count that leaves ([`Self::remediation`]),
    /// the failure's specifics riding along (gap 61) so a later process re-entering the unit
    /// prompts it from the log, and, once the unit's retry bound is spent, its escalation
    /// lesson, none while a question holds it ([`Self::held`]), and `UnitEscalated`. Returns the
    /// decision taken. `run_at` is the choice the failure's reject stated, empty on every other
    /// failure: unless it is empty it rides on that `UnitFailed`, and once that is recorded it is
    /// laid over what the unit's earlier rejects chose ([`Self::choice_in_force`]).
    pub(super) fn charge_failed_attempt(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
        failure: &PriorFailure,
        cause: &str,
        run_at: RunAtMap,
    ) -> Result<safety::Decision, Error> {
        let max_retries = self.max_retries_for(&st.name, st);
        let safety::Remediation { decision, attempts } = self.remediation(st, attempt);
        // Ensure-on-park, defense in depth (spec 64 criterion 3, rounds 4 and 6): whatever
        // ran last could have deleted the tree as its side effect after the last re-assert
        // and BEFORE this read - a review tier's own spawn (most reachably the adjudicator's,
        // on the reject arm), a resumed approve's exhaustive gate run, or its post-merge
        // re-gate, which never re-touches the tree. Re-assert immediately before it, mirroring the
        // `verified` stamp's fix.
        if let Some(w) = wt {
            git_step(w.ensure_present())?;
        }
        // Stamp the reviewed worktree sha (spec 11, unit 1): on a review reject this is the
        // sha the tiers judged, so the flip-flop fold can pair it with a later approve on the
        // SAME sha. Harmless on any other failure (the fold only reads it for a detected review
        // reject); empty (omitted) on a repo-less unit.
        let failed_sha = wt
            .map(|w| self.deps.trees.head(w.dir()))
            .unwrap_or_default();
        let mut body = failure.failed_body(&st.name, attempt, attempts, max_retries, cause);
        if !run_at.0.is_empty() {
            body["run_at"] = json!(run_at.0);
        }
        self.emit_meta(
            ledger::TYPE_UNIT_FAILED,
            body,
            &[(META_WORKTREE_SHA, &failed_sha)],
        )?;
        self.rechosen
            .lock()
            .unwrap()
            .entry(st.name.clone())
            .or_default()
            .lay_over(run_at);
        if decision == safety::Decision::Escalate {
            // The escalation lesson carries the CONCRETE final failure. A spawn crash never
            // reaches here - it is infra (F3). A piece a question holds is handed back for it and
            // never reads as out of attempts (spec 202), so it records none.
            if !self.held(&st.name)? {
                let why = failure.escalation_reason();
                let _ = self.emit_lesson(
                    wt,
                    &st.name,
                    &format!(
                        "unit {:?} escalated after {attempts} attempts; {why}",
                        st.name
                    ),
                    None,
                    None,
                );
            }
            self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": st.name}))?;
        }
        Ok(decision)
    }

    /// RUNG ONE AFTER THE SESSION ENDED: git refused a step on unit `st`'s own work (`e`, a
    /// [`refused_unit_work`](super::faults::refused_unit_work) error) after its agent's session ended, so no agent saw it. The
    /// refusal is the failure of the attempt it ended (`open`), charged like a failed gate's
    /// ([`Self::charge_failed_attempt`], cause [`CAUSE_GIT_REFUSED`]): git's message is the
    /// failure's refusal, so the next attempt's prompt carries it on its own line, and the
    /// REQUIRED list the attempt owed stays owed, as a red gate leaves it. Unless the bound is
    /// spent or a question holds the unit, the drive ends on the refusal marked with
    /// [`UNIT_RETRY_MARKER`], its first line naming the attempt, so the run is held for the
    /// orchestrator and its release launches the next attempt, in the tree the caller keeps for it
    /// with the work it held at the refusal. The attempt that spends the bound, and one of a unit a
    /// question holds, has no next attempt to continue that tree: its work is kept first on the
    /// unit's kept ref, off its branch ([`Self::kept_at_the_bound`]), and the unit escalates
    /// (`Ok(false)`, no hold), the caller removing the tree as it removes any escalated unit's. At
    /// the bound the escalation hands the unit to a person, its lesson naming the commit; a unit a
    /// question holds is handed back for it (spec 202) and records no lesson, its attempt's record
    /// naming the commit alone.
    pub(super) fn charge_refused_work(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        open: &OpenAttempt,
        e: &Error,
    ) -> Result<bool, Error> {
        let refusal = refusal_text(e);
        // Read once: a claim made between two reads would let the escalation remove a tree nothing
        // kept.
        let held = self.held(&st.name)?;
        let failure = PriorFailure {
            refusal: refusal.clone(),
            required: open.required.clone(),
            kept: self.kept_at_the_bound(st, wt, open.attempt, held, "which git refused")?,
            ..Default::default()
        };
        let decision = self.charge_failed_attempt(
            st,
            wt,
            open.attempt,
            &failure,
            CAUSE_GIT_REFUSED,
            RunAtMap::default(),
        )?;
        if decision == safety::Decision::Escalate {
            return Ok(false);
        }
        if held {
            self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": st.name}))?;
            return Ok(false);
        }
        Err(marked(
            UNIT_RETRY_MARKER,
            format!(
                "unit {:?} attempt {} was refused: {refusal}",
                st.name,
                open.attempt + 1
            ),
        ))
    }

    /// THE ESCALATING ATTEMPT'S TREE: unit `st`'s attempt numbered `attempt` ends with work its tree holds outside a commit, `what` saying whose (work git refused a step on,
    /// a plan its planner left uncommitted). When that attempt spends the unit's retry bound, or a
    /// question holds the unit (`held`), no next attempt continues the tree and the escalation
    /// removes it, so its work is kept first on the unit's kept ref
    /// ([`UnitTree::keep_tree_aside`]), exactly as the attempt left it, the unit's branch left at
    /// its last guarded tip so nothing git refused enters the history a later attempt builds on or
    /// lands. Returns where, for the escalation lesson and the attempt's record
    /// ([`PriorFailure::kept`]), or the hand-back's ([`Self::hand_back`]); empty when neither
    /// holds, the unit has no tree, or the tree holds nothing its branch lacks. A keep git cannot
    /// make ends the drive on that fault, uncharged, the tree kept.
    pub(super) fn kept_at_the_bound(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
        attempt: u32,
        held: bool,
        what: &str,
    ) -> Result<Vec<ledger::Kept>, Error> {
        let decision = self.remediation(st, attempt).decision;
        let escalates = held || decision == safety::Decision::Escalate;
        let (true, Some(w)) = (escalates, wt) else {
            return Ok(Vec::new());
        };
        let kept = git_step(w.keep_tree_aside(&format!(
            "wip({}): tree of attempt {}, {what}",
            st.name,
            attempt + 1
        )))?;
        Ok(kept.into_iter().collect())
    }
}
