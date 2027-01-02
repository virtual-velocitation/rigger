use super::{
    adoption_provenance_key, branch_is_foreign, branch_owner, conflict_regenerate_key,
    criterion_landings, current_run_spec, git_step, infra_fault, is_of_this_clone, json, ledger,
    on_run_branch, prior_criterion_unit, quarantine_branch_name, quarantined_branch,
    recorded_adoption, unit_branch, unit_started_payload, worktree, Error, Event, LandedCriterion,
    ResumePhase, RunCtx, Stage, REVIEW_ONLY_NO_ARTIFACT, STATUS_ADOPTION_RECORDED,
    STATUS_BRANCH_QUARANTINED, STREAM,
};

/// The replay key for a durable [`STATUS_BRANCH_QUARANTINED`] mark (spec 88 round 7),
/// keyed on the QUARANTINED content's own `(unit, criterion_id, spec)` identity - the
/// `(criterion_id, spec)` [`branch_owner`] proved the foreign occupant actually belongs
/// to, never the colliding unit's own `st.criterion_id`/spec (those are unrelated by
/// construction - that is exactly what "foreign" means). For a stage that serves no
/// criterion the owner's criterion id is empty too, and the spec alone sets the two apart
/// ([`branch_is_foreign`]). Mirrors
/// [`adoption_provenance_key`]'s identical scoping rationale: a planner slug carries no
/// cross-run uniqueness guarantee, so the quarantine record must resolve by the content's
/// real identity, never the bare id alone. The `/quarantined` suffix carries no `/gate:`
/// substring, so [`unit_of_gate_key`](rigger_domain::ledger::unit_of_gate_key) never mis-parses it as a gate key.
pub(super) fn quarantine_record_key(unit: &str, criterion_id: &str, spec: &str) -> String {
    format!("{unit}/{criterion_id}/{spec}/quarantined")
}

impl RunCtx<'_> {
    /// Whether the named agent runs in an isolated worktree (its `isolation` is
    /// not `none`). An unknown agent defaults to isolated, matching the prior
    /// repo-only behavior.
    pub(super) fn agent_isolated(&self, agent_id: &str) -> bool {
        self.cfg
            .agents
            .get(agent_id)
            .map(|a| a.isolated())
            .unwrap_or(true)
    }

    /// Every run's lifecycle events, read by type ([`crate::run::read::ADOPTION_TYPES`]): the
    /// history the cross-run criterion reads ([`prior_criterion_unit`], [`recorded_adoption`],
    /// [`criterion_landings`]) fold, and never a prior run's other events (spec 101).
    pub(super) fn read_lifecycle(&self) -> Result<Vec<Event>, Error> {
        self.deps
            .store
            .read_stream_typed(
                STREAM,
                0,
                crate::eventstore::TypeSelection::Only(&crate::run::read::ADOPTION_TYPES),
            )
            .map_err(infra_fault)
    }

    /// Land stage `st` with no spawn when an earlier run of this run's spec already integrated
    /// its criterion and every commit of that attempt is on the branch this run integrates into
    /// ([`Self::landing_on_run_branch`]): record its `UnitStarted` and a
    /// `UnitIntegrated` whose commit is [`REVIEW_ONLY_NO_ARTIFACT`] - no worktree, implementer,
    /// gates, review or merge, the way a producer stage integrates - and whose `landed_from`
    /// names the earlier unit, its run, this run's spec path and that unit's commit, which a
    /// later run checks in place of the marker. Both are replay-keyed and appended together, so
    /// a resumed step records nothing again and a crash never leaves one without the other.
    /// Returns whether it landed; a stage that did not keeps the full lifecycle, branch adoption
    /// included.
    ///
    /// `lifecycle` is the caller's one read of every run's lifecycle events, made at the first
    /// stage that serves a criterion and reused for the rest.
    pub(super) fn land_if_landed(
        &self,
        st: &Stage,
        lifecycle: &mut Option<Vec<Event>>,
    ) -> Result<bool, Error> {
        if st.criterion_id.is_empty() {
            return Ok(false);
        }
        if lifecycle.is_none() {
            *lifecycle = Some(self.read_lifecycle()?);
        }
        let events = lifecycle.as_deref().unwrap_or_default();
        let own = crate::run::live::records_of(events, &self.run_id);
        let Some(landed) = self.landing_on_run_branch(events, &own, st) else {
            return Ok(false);
        };
        let name = st.name.as_str();
        self.emit_keyed_together(vec![
            (
                format!("{name}/started"),
                ledger::TYPE_UNIT_STARTED,
                unit_started_payload(name, st, "", None),
            ),
            (
                format!("{name}/landed"),
                ledger::TYPE_UNIT_INTEGRATED,
                json!({
                    "id": name,
                    "commit": REVIEW_ONLY_NO_ARTIFACT,
                    "landed_from": {
                        "unit": landed.unit,
                        "run": landed.run,
                        "spec": crate::run::current_run_spec_path(&own),
                        "commit": landed.commits.last(),
                    },
                }),
            ),
        ])?;
        Ok(true)
    }

    /// The newest landing of `st`'s criterion by an earlier run of this run's spec
    /// ([`criterion_landings`]), this clone's or another's, whose every commit is on the branch this
    /// run integrates into ([`on_run_branch`]): what a unit lands on with no spawn, and what no older
    /// abandoned work is adopted over.
    fn landing_on_run_branch(
        &self,
        events: &[Event],
        own: &[Event],
        st: &Stage,
    ) -> Option<LandedCriterion> {
        criterion_landings(events, own, &st.criterion_id, &st.name)
            .into_iter()
            .find(|landing| on_run_branch(self.deps.trees, &self.deps.repo, &landing.commits))
    }

    /// ADOPTION KEYS ON THE CRITERION (spec 88, decided; round 4 corrects the crash
    /// durability per operator ruling
    /// `op-u88c2-round-4-adoption-keys-corrected-escalated-baselines-are-always-
    /// candidates`): look across every run on the log for a prior unit of this clone
    /// ([`prior_criterion_unit`]) that served the SAME (spec, criterion) as this unit
    /// (`st.criterion_id`) and has not integrated - regardless of the planner's slug, so
    /// a fresh run's differently-named unit still continues a prior run's abandoned
    /// attempt instead of discarding it. Found: seed THIS unit's branch as a NEW ref at
    /// that prior branch's CURRENT tip ([`Trees::create_branch`](rigger_domain::worktree::Trees::create_branch), pinned to the
    /// exact sha rather than the moving branch name) - a new ref, never a rename, so the
    /// prior branch name stays resolvable - and [`Self::stage_worktree`]'s ordinary
    /// `Worktree::create` call (which the caller runs right after this) then reuses it
    /// exactly as it reuses this unit's OWN prior work on any other resume, via its
    /// existing adopt-by-path-lookup machinery.
    ///
    /// PROVENANCE IS LOG STATE FIRST (round 4, closing
    /// `sdet-u88c2-adopted-from-lost-on-crash-between-branch-create-and-unitstarted`,
    /// upheld three rounds running): the decision `{unit, tip, spec}` is stamped via
    /// [`STATUS_ADOPTION_RECORDED`] the MOMENT it is made - BEFORE the git side effect
    /// below, which itself lands BEFORE the caller's `UnitStarted` (the only OTHER place
    /// this triple would otherwise be recorded). This closes the crash window from
    /// EITHER side: [`recorded_adoption`] is consulted FIRST, before anything else, so a
    /// resumed call whose prior incarnation died after writing the mark - whether or not
    /// it reached the git side effect - reads the SAME already-decided triple back and
    /// merely ensures the branch exists (a no-op if it already does), rather than
    /// re-deriving fresh (which could, in principle, compute a different answer if
    /// intervening log state changed) or silently returning `None` and losing the
    /// provenance. Once decided, the decision is authoritative and this call never
    /// mutates the git side effect a second time.
    ///
    /// SCOPED TO `(unit, criterion_id, spec)` (round 5, closing
    /// arch-u88c2-r4-recorded-adoption-bare-id-crosses-specs): the durable mark and its
    /// replay key are keyed on this unit's full identity, never its bare id alone -
    /// round 4's bare-id key let a later, wholly unrelated unit reusing the same literal
    /// planner slug replay an earlier unit's decision regardless of criterion or spec, a
    /// real content-contamination bug, not merely a missed exclusion.
    ///
    /// Returns `Some((prior_unit_id, tip_sha, spec))` when a decision exists (freshly
    /// made this call, or recovered from a crash-resumed prior call), for the caller to
    /// stamp on `UnitStarted` as `adopted_from`. Returns `None` for: a repo-less run; a
    /// stage that serves no criterion at all (`st.criterion_id` empty - plan,
    /// plan-critique, check-in), which is never adopted across runs and only ever passes
    /// the foreign-owner check below; no recorded decision AND no prior
    /// un-integrated attempt for this (spec, criterion); a prior candidate whose own
    /// branch is already gone (nothing to adopt - the unit simply starts fresh, exactly
    /// as before this feature existed); or - the common repeat case - a unit whose
    /// branch carries only its OWN prior work, with no adoption ever decided for it.
    ///
    /// PRIMARY BLOCKER FIX (round 6, closing
    /// sdet-u88c2-r5-stage-worktree-branch-reuse-crosses-specs /
    /// adv-u88c2-r5-independently-confirms-branch-reuse-crosses-specs /
    /// arch-u88c2-r5-branch-exists-fallback-still-bare-id-crosses-specs): `unit_branch`
    /// derives purely from the planner's bare slug, so a wholly unrelated unit under a
    /// wholly unrelated (criterion, spec) can coincidentally reuse the same literal
    /// name. The `branch_exists` check below used to trust that unconditionally as "this
    /// unit's own prior work" - but `stage_worktree`'s own later `Worktree::create` call
    /// (its own `branch_exists` fallback, crates/rigger-worktree/src/worktree.rs) then
    /// checks out and reuses whatever REAL content sits on that name, with no criterion/spec
    /// check of its own:
    /// real cross-spec content contamination that never shows up as a wrong
    /// `adopted_from` (which correctly reads `Null` the whole time - this is not an
    /// adoption at all, sanctioned or otherwise). [`branch_owner`] answers WHOSE
    /// (criterion_id, spec) the branch's most recent identity actually is, off the same
    /// durable `UnitStarted` provenance every unit already writes; a mismatch means the
    /// literal name is a coincidence, not this unit's own history, so the foreign
    /// occupant is quarantined aside (never destroyed - Operator rule, spec 88 Goal:
    /// "a unit's reviewed history is never discarded by the harness"), or deleted when HEAD
    /// already holds its tip (NOTHING TO MOVE below), so the caller's own
    /// `Worktree::create` recomputes `branch_exists` as false and starts this unit
    /// genuinely fresh, off HEAD.
    ///
    /// QUARANTINE IS A RECORD, NOT JUST A RENAME (round 7, operator ruling
    /// `op-u88c2-round-7-definition-of-done-after-resume` item 1, closing
    /// `adv-u88c2-r6-quarantine-orphans-the-criterions-own-future-adoption`): round 6's
    /// quarantine correctly stopped the cross-spec content contamination but left the
    /// move entirely unrecorded, so a LATER, genuine retry of the EXACT criterion/spec the
    /// quarantined content was itself started under - `prior_criterion_unit` still
    /// (correctly) names the same bare unit id for it - resolved `unit_branch(prior)` to
    /// the now-DELETED canonical name and silently gave up (`Ok(None)`), discarding real
    /// reviewed history the harness's own quarantine had just moved aside. Fixed two ways:
    /// the quarantine path now stamps [`STATUS_BRANCH_QUARANTINED`] (via
    /// [`quarantine_record_key`]) keyed on the FOREIGN content's own `(unit, criterion_id,
    /// spec)` identity - never the colliding unit's `st.criterion_id`/spec - naming the
    /// quarantine ref it moved to; and the prior-candidate fallback below, when the
    /// canonical branch is absent, consults [`quarantined_branch`] for that identity
    /// before giving up, so a `branch_tip` failure on a ref this call POSITIVELY KNOWS
    /// should exist (either the canonical name it just checked, or a recorded quarantine
    /// ref) surfaces as a real `Error` - with a lesson recorded by the ordinary per-stage
    /// error path - never another silent `Ok(None)`. Only the genuinely-never-existed case
    /// (no canonical branch AND no quarantine record for this identity) still returns
    /// `Ok(None)`, unchanged from before this fix.
    ///
    /// CRASH-WINDOW GUARD (round 7, operator ruling item 2, closing
    /// `sdet-u88c2-r6-quarantine-crash-window-permanent-wedge`): `create_branch_at` the
    /// orphaned ref is keyed on the SAME deterministic `(unit_id, tip)` pair every retry
    /// of this exact collision recomputes, so a process that crashes right after it lands
    /// must never have a resumed retry redo it and hard-error on git's own "branch already
    /// exists" refusal - a permanent wedge, since every subsequent retry would fail
    /// identically. A `branch_exists` guard before `create_branch_at`, mirroring the
    /// sibling adoption call site's own `!branch_exists` guard a few lines above it in this
    /// same function, makes a resumed retry skip the already-done rename and complete only
    /// whatever of the two steps below still hasn't landed.
    ///
    /// RECORD BEFORE DELETE, NOT AFTER (round 8, operator ruling
    /// `op-u88c2-round-8-definition-of-done-record-between-create-and-delete`, closing
    /// `arch-u88c2-r7-quarantine-record-write-ordered-after-git-not-before` /
    /// `sdet-u88c2-r6-record-emit-crash-window-orphans-quarantine`): round 7 wrote the
    /// durable [`STATUS_BRANCH_QUARANTINED`] mark LAST, after `delete_branch` had already
    /// cleared this whole block's own re-entry gate (`branch_exists(branch)` above). A
    /// crash - or any `emit_keyed_meta` failure, not only an OS-level crash - landing
    /// between that delete succeeding and the emit completing left the canonical branch
    /// gone, the orphaned ref real and resolvable, and NO record ever naming it; because
    /// the gate that re-enters this whole block was already cleared, a resumed retry of
    /// the SAME collision never even looks here again, so nothing ever retries the
    /// dropped emit - a permanent, silent loss of the quarantined content's own future
    /// adoptability, indistinguishable from the criterion having never been attempted.
    /// Fixed by moving the record BEFORE the delete that clears the gate, mirroring this
    /// same function's own record-before-mutate convention at
    /// [`STATUS_ADOPTION_RECORDED`](Self::adopt_prior_criterion_branch)'s emit a few lines
    /// below: a crash or failure before the record persists leaves the gate open, so a
    /// resumed retry re-enters this block and redoes only what's still pending (the
    /// already-guarded create is a no-op, the emit is idempotent under its replay key, and
    /// the delete is idempotent) - closing the create-then-delete window above AND the
    /// delete-then-emit window, with the one existing gate and no new durable state.
    ///
    /// NOTHING TO MOVE: a foreign occupant whose tip HEAD already holds carries no commit HEAD
    /// lacks, so the unit starting off HEAD discards nothing by its going. It is deleted from
    /// the canonical name with no quarantine ref and no record - the delete is idempotent and
    /// is the step that clears the `branch_exists(branch)` re-entry gate, so a crash before it
    /// leaves a retry to redo it. Only an occupant with commits HEAD lacks is quarantined. A
    /// quarantine ref already at the occupant's tip means an earlier call crashed partway
    /// through its quarantine, so the retry finishes that quarantine, and the ref never stands
    /// unrecorded. Branch collection reaps such a ref as the run starts once HEAD has gained
    /// its tip ([`Trees::reap_held`](rigger_domain::worktree::Trees::reap_held)), so the occupant then goes as one HEAD holds; a
    /// ref that reap could not remove is still finished and recorded.
    ///
    /// A STAGE THAT SERVES NO CRITERION SHARES ONE NAME ACROSS RUNS: plan, plan-critique and
    /// check-in carry no criterion id, so [`unit_branch`] maps each to the same bare ref under
    /// every run and every spec. Such a stage is never adopted across runs - adoption is keyed
    /// on (spec, criterion) - so it skips [`recorded_adoption`] and the prior-candidate
    /// fallback, but its existing branch passes the same foreign-owner check and quarantine
    /// below: a branch [`branch_owner`] shows last started under another spec is that run's
    /// work, and the stage starts off HEAD rather than have its gates judge a stale tree.
    ///
    /// ANOTHER CLONE'S RECORDS DECIDE NOTHING HERE (spec 215): on a record several clones share, whose
    /// this unit's branch is, what was adopted and what was set aside are read from the records of
    /// this run's clone ([`is_of_this_clone`]), and which spec this run is of from the run's own. The
    /// one exception is a landing: a criterion any clone's run landed on this run's branch is settled,
    /// so no older work is adopted over it ([`Self::landing_on_run_branch`]).
    ///
    /// A GROUP'S LANES GO THE SAME WAY: a group left waiting on a question, or cut off, leaves a
    /// branch for each lane past its first, which no start records. Where the earlier unit of this
    /// name is foreign its lanes are set aside ([`Trees::set_aside`](rigger_domain::worktree::Trees::set_aside)), its own branch
    /// still there or not, so no lane of this unit starts on one.
    pub(super) fn adopt_prior_criterion_branch(
        &self,
        st: &Stage,
    ) -> Result<Option<(String, String, String)>, Error> {
        if self.deps.repo.is_empty() {
            return Ok(None);
        }
        let branch = unit_branch(&st.name);
        let mut lanes = git_step(self.deps.trees.unit_branches(&self.deps.repo))?;
        lanes.retain(|name| worktree::lane_unit(name) == Some(&*branch));
        let serves_criterion = !st.criterion_id.is_empty();
        // A stage that serves no criterion has only the foreign-owner check below, which
        // reads an existing branch or lane's alone; with none there is nothing to read the log for
        // (and `prior_criterion_unit` names no candidate for an empty criterion id). A kept
        // ref of this name with no branch beside it is no lineage this unit continues: it is
        // set aside first ([`worktree::set_kept_aside`]), so this unit's keep and its
        // integration's reap never touch it.
        if !serves_criterion
            && lanes.is_empty()
            && git_step(self.deps.trees.branch_tip(&self.deps.repo, &branch))?.is_none()
        {
            git_step(
                self.deps
                    .trees
                    .set_aside(&self.deps.repo, &worktree::kept_ref(&branch)),
            )?;
            return Ok(None);
        }
        // Adoption is decided across runs by contract (spec 88: a criterion's abandoned attempt
        // from an earlier run is adopted), so it reads every run's LIFECYCLE events by type -
        // the only ones its rules consult - and never a prior run's other events (spec 101).
        let events = self.read_lifecycle()?;
        let own = crate::run::live::records_of(&events, &self.run_id);
        let spec = current_run_spec(&own);
        // What this clone's runs recorded: a branch, an adoption and a quarantine ref stand in one
        // clone's repository, so no other clone's record says whose this one's are.
        let mut here = events.clone();
        here.retain(|e| is_of_this_clone(e, &own));
        let owner = branch_owner(&here, &st.name);
        let foreign = branch_is_foreign(&owner, &st.criterion_id, &spec);
        if foreign {
            for lane in &lanes {
                git_step(self.deps.trees.set_aside(&self.deps.repo, lane))?;
            }
        }
        if serves_criterion {
            if let Some((prior, tip, prior_spec)) =
                recorded_adoption(&here, &st.name, &st.criterion_id, &spec)
            {
                if git_step(self.deps.trees.branch_tip(&self.deps.repo, &branch))?.is_none() {
                    git_step(
                        self.deps
                            .trees
                            .create_branch(&self.deps.repo, &branch, &tip),
                    )?;
                }
                return Ok(Some((prior, tip, prior_spec)));
            }
        }
        if git_step(self.deps.trees.branch_tip(&self.deps.repo, &branch))?.is_some() {
            // No decision was ever recorded for this EXACT (unit, criterion, spec)
            // triple (checked above; a stage that serves no criterion never has one).
            // Before trusting this as "this branch carries only its own prior work",
            // confirm it actually IS this unit's own history: a literal slug or stage
            // name collision with an unrelated (criterion, spec) must never let
            // that unrelated content ride into THIS unit's tree (the primary blocker
            // fix above).
            if foreign {
                // `branch_is_foreign` returns `false` for `None` (see its own doc
                // comment), so a foreign verdict proves `owner` is `Some` - this is the
                // (criterion_id, spec) the QUARANTINED content actually belongs to,
                // never this call's own st.criterion_id/spec.
                let (owner_criterion, owner_spec) = owner.unwrap_or_default();
                // The earlier unit's kept tree ([`Worktree::keep_tree_aside`]) is its own, never
                // this unit's: it moves to the quarantine namespace first, so this unit's keep
                // and its integration's reap never touch it.
                git_step(
                    self.deps
                        .trees
                        .set_aside(&self.deps.repo, &worktree::kept_ref(&branch)),
                )?;
                let tip = self.tip_of(&branch)?;
                let quarantine = quarantine_branch_name(&st.name, &tip);
                let quarantine_begun =
                    git_step(self.deps.trees.branch_tip(&self.deps.repo, &quarantine))?.is_some();
                // NOTHING TO MOVE: a foreign tip HEAD already holds carries no commit HEAD
                // lacks, so a quarantine ref would only be a second name for history HEAD
                // keeps. The canonical name is deleted (idempotent; it clears the
                // `branch_exists(branch)` re-entry gate) with no ref and no record, and the
                // unit starts off HEAD. A quarantine ref already at this tip means an earlier
                // call crashed partway through the quarantine below, which this call finishes
                // instead, so that ref never stands unrecorded.
                if !quarantine_begun
                    && git_step(self.deps.trees.in_history(&self.deps.repo, &tip, "HEAD"))?
                {
                    git_step(self.deps.trees.delete_branch(&self.deps.repo, &branch))?;
                    return Ok(None);
                }
                // CRASH-WINDOW GUARD (round 7): a resumed retry recomputes the identical
                // (unit_id, tip) pair, so a prior incarnation that crashed after this
                // create but before the record/delete below must never hard-error on
                // "branch already exists" - it completes whatever's still pending instead.
                if !quarantine_begun {
                    git_step(
                        self.deps
                            .trees
                            .create_branch(&self.deps.repo, &quarantine, &tip),
                    )?;
                }
                // QUARANTINE IS A RECORD, NOT JUST A RENAME (round 7), WRITTEN BEFORE THE
                // DELETE THAT CLEARS THIS BLOCK'S OWN RE-ENTRY GATE (round 8): keyed on the
                // quarantined content's OWN identity so a later genuine retry of that exact
                // criterion/spec can find it again via `quarantined_branch` below. Ordered
                // before `delete_branch` so a crash or emit failure here leaves the gate
                // (`branch_exists(branch)` above) open for a resumed retry to redo this
                // idempotent emit and complete the still-pending delete - never a git
                // mutation with no durable record surviving it.
                self.emit_keyed_meta(
                    &quarantine_record_key(&st.name, &owner_criterion, &owner_spec),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": st.name,
                        "status": STATUS_BRANCH_QUARANTINED,
                        "criterion_id": owner_criterion,
                        "spec": owner_spec,
                        "quarantined_to": {"branch": quarantine, "tip": tip},
                    }),
                    &[],
                )?;
                // Deferred to LAST: this is the ONLY step that clears the top-level
                // `branch_exists(branch)` re-entry gate a few lines above, and it is
                // already idempotent (a no-op once its target is gone) - so every step
                // before it can be safely redone by a resumed retry, but this one must
                // never run before the record it depends on has durably landed.
                git_step(self.deps.trees.delete_branch(&self.deps.repo, &branch))?;
            }
            return Ok(None);
        }
        // No branch of this name and no adoption of this exact triple: a kept ref of this
        // name is no lineage this unit continues, so it is set aside as above.
        git_step(
            self.deps
                .trees
                .set_aside(&self.deps.repo, &worktree::kept_ref(&branch)),
        )?;
        if self.landing_on_run_branch(&events, &own, st).is_some() {
            return Ok(None);
        }
        let Some(prior) = prior_criterion_unit(&events, &own, &st.criterion_id, &st.name) else {
            return Ok(None);
        };
        let prior_branch = unit_branch(&prior);
        let standing = git_step(self.deps.trees.branch_tip(&self.deps.repo, &prior_branch))?;
        let tip = if let Some(tip) = standing {
            tip
        } else if let Some((quarantine, recorded)) =
            quarantined_branch(&here, &prior, &st.criterion_id, &spec)
        {
            // The candidate's canonical branch was moved aside by a LATER, unrelated
            // slug collision (the quarantine path above) - the durable record proves
            // this criterion's real reviewed work still exists, so failing to find it
            // here is a genuine defect (a failed git step: the run halts and is held for
            // a person), never another silent "nothing to adopt" - spec 88's own
            // Operator rule: "a unit's reviewed history is never discarded by the
            // harness." A quarantine ref gone while HEAD's history holds the tip its record
            // names (branch collection reaps such a ref, [`worktree::reap_held_refs`]) held
            // nothing HEAD lacks: NOTHING TO MOVE, as above, so nothing is adopted and the unit
            // starts off HEAD, which holds every commit of that tip.
            let reaped = !recorded.is_empty()
                && git_step(self.deps.trees.branch_tip(&self.deps.repo, &quarantine))?.is_none()
                && git_step(
                    self.deps
                        .trees
                        .in_history(&self.deps.repo, &recorded, "HEAD"),
                )?;
            if reaped {
                return Ok(None);
            }
            self.tip_of(&quarantine)?
        } else {
            // The prior unit's durable branch is gone with no quarantine trail either
            // (manually pruned, or the prior process never actually committed one
            // despite starting) - nothing to adopt; the unit starts fresh exactly as
            // before this feature existed.
            return Ok(None);
        };
        self.emit_keyed_meta(
            &adoption_provenance_key(&st.name, &st.criterion_id, &spec),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_ADOPTION_RECORDED,
                "criterion_id": st.criterion_id,
                "spec": spec,
                "adopted_from": {"unit": prior, "tip": tip, "spec": spec},
            }),
            &[],
        )?;
        git_step(
            self.deps
                .trees
                .create_branch(&self.deps.repo, &branch, &tip),
        )?;
        Ok(Some((prior, tip, spec)))
    }

    /// Decide how a unit ENTERS its lifecycle on this run (resume-continuity).
    ///
    /// A unit whose deterministic branch carries committed work AND whose last
    /// recorded status proves how far it got CONTINUES from that phase instead of
    /// restarting from implement:
    /// - last status `reviewed` (the adjudicator approved, only the merge was
    ///   interrupted), or last status `green`/`verified` where the log records, at the unit's
    ///   current attempt, the start of the checks only an approve leads to
    ///   ([`STATUS_DOOR_CHECKS_START`](rigger_domain::ledger::STATUS_DOOR_CHECKS_START)), or on a stage carrying no review an integrate attempt
    ///   ([`RunCtx::integrate_attempted`]: its gates passed, its empty panel approved
    ///   trivially, and only the merge was interrupted) -> [`ResumePhase::Reviewed`]: skip
    ///   implement AND review, integrate.
    /// - last status `green`/`verified` otherwise (implemented + maybe gated, not yet
    ///   approved) -> [`ResumePhase::Implemented`]: skip the implementer spawn, re-run the sdet seam
    ///   only when this attempt's gates never started
    ///   ([`RunCtx::attempt_gates_started`]), then gates + the three-tier review on the
    ///   committed code.
    /// - anything below `green`, or no committed work on the branch, or a non-isolated
    ///   / repo-less run -> [`ResumePhase::Fresh`]: the full lifecycle, unchanged.
    ///
    /// Both the recorded status AND real committed work on the branch are required:
    /// the status alone could be stale (e.g. the prior worktree was lost), so we never
    /// skip implement unless the branch actually holds the code to build on - UNLESS the
    /// log itself already proves the integrate door was reached (round 4 fix,
    /// [`RunCtx::integrate_attempted`]'s own doc): `branch_has_work`'s `tip == base` check
    /// alone cannot tell "never had work" apart from "already fast-forward-landed", and a
    /// unit routed to `Reviewed` with a durably-recorded integrate attempt is never the former.
    /// A branch read git cannot answer is the error ([`git_step`]), never a fresh run over the
    /// work the branch may hold.
    pub(super) fn resume_phase(&self, st: &Stage) -> Result<ResumePhase, Error> {
        // A repo-less or non-isolated unit has no branch to checkpoint on, so there is
        // never reusable prior work - it always runs fresh.
        if self.deps.repo.is_empty() || st.agent.is_empty() || !self.agent_isolated(&st.agent) {
            return Ok(ResumePhase::Fresh);
        }
        let logged = self.logged_unit(&st.name);
        let (prior, attempts) = (logged.status, logged.at_attempt);
        // Whether the log durably records an integrate attempt at THIS attempt: the merge
        // door was reached, past the unit's approve.
        let integrating = self
            .integrate_attempted
            .contains(&conflict_regenerate_key(&st.name, attempts));
        let at_the_door = self.door_checks_started(&st.name, attempts);
        let phase = match prior {
            // Approved last window; only the merge was interrupted -> integrate.
            ledger::Status::Reviewed => ResumePhase::Reviewed,
            // A review that renders no verdict records no `reviewed` either: the checks its
            // approve led to having started is the log's proof of it, so no reviewer runs again.
            ledger::Status::Green | ledger::Status::Verified if at_the_door => {
                ResumePhase::Reviewed
            }
            // A stage carrying no review approves trivially and records no `reviewed`, so
            // its last status stays `verified` through the merge: an integrate attempt at
            // this attempt is its approval reaching the merge -> integrate, never back
            // through gates on a tree the merge left mid-conflict.
            ledger::Status::Green | ledger::Status::Verified
                if integrating && self.cfg.workflow.effective_review_panel(st).is_empty() =>
            {
                ResumePhase::Reviewed
            }
            // Implemented (and possibly gated) last window, not yet approved -> re-run
            // gates + review on the committed code, skip the implementer.
            ledger::Status::Green | ledger::Status::Verified => ResumePhase::Implemented,
            // Below green (pending/grounding/red), or a terminal status that should not
            // have reached the lifecycle: run fresh.
            _ => return Ok(ResumePhase::Fresh),
        };
        // Round 4 fix: a unit routed to `Reviewed` whose log already durably proves an
        // integrate attempt was made for THIS attempt is never the "prior worktree's commits were
        // lost" case `branch_has_work` exists to catch - it is the OTHER git state that
        // check cannot tell apart from that: the unit's own merge already fast-forward-
        // landed onto the run branch (GAP 9's row-4 after-record fixture: a crash between
        // `Worktree::land` and the durable landed/`UnitIntegrated` record leaves exactly
        // `tip == base` behind), so the integrate door must still run to finish recording
        // and reporting it - never restart the whole unit from implement.
        let already_integrating = phase == ResumePhase::Reviewed && integrating;
        // The unit's branch must actually carry committed work to build on; a recorded
        // status with an empty/missing branch (the prior worktree's commits were lost)
        // falls back to a fresh run rather than skipping a non-existent implementation.
        if !already_integrating
            && !git_step(
                self.deps
                    .trees
                    .branch_has_work(&self.deps.repo, &unit_branch(&st.name)),
            )?
        {
            return Ok(ResumePhase::Fresh);
        }
        Ok(phase)
    }

    /// The commit `branch` holds, a fault where there is no such branch.
    fn tip_of(&self, branch: &str) -> Result<String, Error> {
        let tip = git_step(self.deps.trees.branch_tip(&self.deps.repo, branch))?;
        git_step(tip.ok_or_else(|| {
            worktree::Error(format!("reading the branch {branch}:\nit is not there"))
        }))
    }
}
