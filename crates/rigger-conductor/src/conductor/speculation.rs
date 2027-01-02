use super::{
    cached, conflict_regenerate_key, free_lanes, git_step, green_key, is_built, json, lane_branch,
    lane_trees, ledger, logged_under, mark_key, refused_unit_work, reviewed_key, spawn_id,
    speculation_key, step_adjudicator, unit_review_evidence, unit_worktree_dir, verified_evidence,
    verified_key, without_halt_markers, worktree, BTreeMap, Error, Event, HandoverMiss, LaneError,
    LostLanes, Missing, Position, PriorFailure, ResumePhase, ReviewOutcome, RunCtx, SpecCandidate,
    Stage, UnitTree, CAUSE_INTEGRATE_CONFLICT, GROUP_RUNNING, META_MODEL_ALIAS,
    META_MODEL_RESOLVED, META_SPEC_GROUP, META_SPEC_WINNER, META_WORKTREE_SHA, MISSING,
    ROLE_IMPLEMENTER, SPECULATION_BREAK, STATUS_LANE_HAND_BACK, STATUS_SPECULATION_CANCELLED,
    STATUS_SPECULATION_REJECTED,
};

impl RunCtx<'_> {
    /// A SPECULATION LANE GIT REFUSED: lane `lane` of unit `st`'s group, its tree `w`, lost on
    /// git refusing a content step on its work (`e`). The lane's tree and branch go at the group's
    /// outcome, and a group with no winner escalates, as the attempt that spends a single lane's bound
    /// does ([`Self::kept_at_the_bound`]), so the lane's work is kept first on the lane's own
    /// kept ref ([`UnitTree::keep_lane_aside`]): `rigger/kept/<unit>` for lane 0 and
    /// `rigger/kept/<unit>-spec<lane>` for lane `lane`, as its branch is named. The refusal and
    /// the keep join the group's loss ([`LostLanes::refused`]): a group with no winner records
    /// and names each keep, and a lane that wins drops them. A keep git cannot make does not stop
    /// the lanes that can still win: it is said through [`Deps::log`](super::Deps::log), naming the lane's tree, its
    /// branch and the fault, and held as the group's [`LostLanes::keep_fault`], the lane's tree and
    /// branch staying with the group's losses. A win removes them with its other losers; a group
    /// with no winner holds the run on that fault, uncharged, every tree in place for the release,
    /// whose re-entry meets the refusal in the same tree and tries the keep again.
    pub(super) fn lane_refused(
        &self,
        st: &Stage,
        lane: u32,
        w: &dyn UnitTree,
        e: &Error,
        lost: &mut LostLanes,
    ) {
        match git_step(w.keep_lane_aside(&format!(
            "wip({}): tree of speculation lane {lane}, which git refused",
            st.name
        ))) {
            Ok(kept) => lost.refused(w.branch(), e, kept.into_iter().collect()),
            Err(fault) => {
                (self.deps.log)(&format!(
                    "rigger: left speculation lane {lane} of {} in its worktree at {} (branch {}): \
                     its keep failed, and the run holds on it if no other lane wins: {}",
                    st.name,
                    w.dir(),
                    w.branch(),
                    without_halt_markers(Error(fault.0.clone())).0
                ));
                lost.refused(w.branch(), e, Vec::new());
                lost.keep_fault.get_or_insert(fault);
            }
        }
    }

    /// HAND A HELD GROUP BACK (spec 202): stage `st`'s unit, which `group` builds, stops for the
    /// questions that hold it with a lane still in the running, as [`Self::hand_back`] stops a
    /// single lane. Still in the running, and named so, are the lanes that built nothing to judge
    /// ([`LostLanes::unjudged`]) and `candidates` from the one at `judged` on, which it stops at.
    /// Each lane's work is kept first ([`Self::keep_lanes`]), and the trees go once the hand-back is
    /// recorded, so a run cut off before it meets each lane as it stood. No attempt is charged, a
    /// group being charged only when no lane is left. Returns `false`: nothing landed.
    pub(super) fn hand_back_group(
        &self,
        st: &Stage,
        group: &str,
        candidates: &[SpecCandidate],
        judged: usize,
        mut lost: LostLanes,
    ) -> Result<bool, Error> {
        self.keep_lanes(st, candidates, &mut lost)?;
        self.emit_meta(
            ledger::TYPE_UNIT_ESCALATED,
            lost.handed_back(&st.name, lost.kept(), &candidates[judged..]),
            &[(META_SPEC_GROUP, group)],
        )?;
        for wt in lane_trees(candidates, &lost.left) {
            self.remove_or_say(wt);
        }
        Ok(false)
    }

    /// Keep the work of every lane of stage `st`'s group that still has a tree, those that lost
    /// (`lost`) included, for the group a question holds: committed on the lane's own branch, or,
    /// where git refuses that commit, aside on the lane's kept ref, which joins the group's keeps
    /// unless the lane was already kept there as it lost; a keep that failed then is tried again. A
    /// keep git cannot make is the error, the trees left in place.
    pub(super) fn keep_lanes(
        &self,
        st: &Stage,
        candidates: &[SpecCandidate],
        lost: &mut LostLanes,
    ) -> Result<(), Error> {
        let mut kept = Vec::new();
        for wt in lane_trees(candidates, &lost.left) {
            git_step(wt.ensure_present())?;
            let lane = wt.branch();
            let committed = git_step(
                wt.commit_checkpoint(&format!("rigger: {} speculation candidate", st.name)),
            );
            match committed {
                Err(e) if refused_unit_work(&e) => {}
                committed => {
                    committed?;
                    continue;
                }
            }
            let reference = worktree::kept_ref(lane);
            if lost.kept().iter().all(|keep| keep.reference != reference) {
                kept.extend(git_step(wt.keep_tree_aside(&format!(
                    "wip({}): tree of {lane}, which git refused",
                    st.name
                )))?);
            }
        }
        lost.failure.kept.extend(kept);
        Ok(())
    }

    /// Tear down a speculation lane's tree `w` ([`Self::remove_or_say`]) and its branch, once
    /// its group is done with the lane.
    pub(super) fn remove_lane(&self, w: &dyn UnitTree) {
        self.remove_or_say(w);
        let _ = self.deps.trees.delete_branch(&self.deps.repo, w.branch());
    }

    /// Delete the branch of each lane of stage `st`'s unit that did not come back with its group,
    /// which drove `lanes` (spec 202), once the group is over and no wait can bring that lane back.
    /// Its tree went as the unit was handed back.
    pub(super) fn drop_lanes_left_out(&self, st: &Stage, lanes: &[u32]) {
        for lane in 0..self.cfg.workflow.effective_speculation_width(st) {
            if !lanes.contains(&lane) {
                let branch = lane_branch(&st.name, lane);
                let _ = self.deps.trees.delete_branch(&self.deps.repo, &branch);
            }
        }
    }

    /// How many attempts are counted against `unit`, which a group builds, once its lanes up to the
    /// one at `attempt` are over: those the log counts, and each lane since but those an answer set
    /// going ([`free_lanes`]).
    pub(super) fn count_lanes(&self, unit: &str, attempt: u32) -> Result<u32, Error> {
        let free = free_lanes(&self.read_current_run()?, unit);
        let logged = self.logged_unit(unit);
        let lanes = (logged.at_attempt..=attempt).filter(|lane| !free.contains(lane));
        Ok(logged.attempts + lanes.count() as u32)
    }

    /// Whether a unit runs first-green-wins speculation (spec 13, unit 3): its effective width
    /// is `> 1`; it is a FRESH unit (a resumed unit continues its recorded candidate, it does
    /// not re-fan-out); it names a real implementer agent that runs ISOLATED in a worktree
    /// (speculation parks candidates in isolated worktrees, so a repo-less or `isolation: none`
    /// unit cannot speculate); and it is not a producer (a planner emits a DAG, not a diff to
    /// gate/review). Any false condition falls through to the single-lane `run_single_stage`,
    /// so the default (width 1) changes no current behavior.
    /// The resume read comes last, so only a unit that would speculate reads its branch, and a
    /// read git cannot answer is the error.
    pub(super) fn speculates(&self, st: &Stage) -> Result<bool, Error> {
        Ok(self.cfg.workflow.effective_speculation_width(st) > 1
            && is_built(st)
            && !self.deps.repo.is_empty()
            && self.agent_isolated(&st.agent)
            && self.resume_phase(st)? == ResumePhase::Fresh)
    }

    /// What the error `e` of `unit`'s speculation lane at `attempt` means ([`LaneError::of`]),
    /// with one guard: git refusing the lane's merge while the run branch holds a landing of it is
    /// no lost candidate, as a later lane winning would land a second lane's work over it, so
    /// the drive ends on it as on a fault. A landing a hold took back ([`Self::take_back`]) is no
    /// such landing.
    pub(super) fn lane_error(&self, unit: &str, attempt: u32, e: &Error) -> LaneError {
        match LaneError::of(e) {
            LaneError::Refused
                if cached(&self.landed, &conflict_regenerate_key(unit, attempt))
                    .is_some_and(|(_, sha, _)| !self.was_taken_back(&sha)) =>
            {
                LaneError::Fault
            }
            class => class,
        }
    }

    /// What the hand-back of `unit`'s lane at `attempt` lacked, nothing where it was taken: what the
    /// group's records `run` say where it was judged before ([`STATUS_LANE_HAND_BACK`]), else what `judge`
    /// says of it now, recorded. So a group entered again, a step of its run later or by a relaunch, loses
    /// the lane again for what it lacked then, though its tree is gone, and asks nothing of one that was
    /// taken, though its test author has changed its tree since.
    pub(super) fn lane_hand_back(
        &self,
        run: &[Event],
        unit: &str,
        attempt: u32,
        judge: impl FnOnce() -> Result<Option<HandoverMiss>, Error>,
    ) -> Result<Missing, Error> {
        let key = mark_key(unit, STATUS_LANE_HAND_BACK, attempt);
        if let Some(mark) = logged_under(run, &key) {
            return Ok(Missing::on(mark));
        }
        let missing = judge()?.map(|miss| miss.missing).unwrap_or_default();
        self.mark(
            unit,
            STATUS_LANE_HAND_BACK,
            attempt,
            json!({ MISSING: missing }),
        )?;
        Ok(missing)
    }

    /// The isolated worktree for speculation candidate `lane` (spec 13, unit 3). Candidate 0
    /// uses the unit's CANONICAL deterministic worktree/branch, so a lane-0 winner integrates
    /// exactly as the single-lane path; each candidate `lane > 0` gets a deterministic
    /// lane-suffixed sibling (`...-spec<lane>` dir AND branch) so the K candidates never share
    /// a worktree or a branch. Both derive purely from the unit id + lane (no per-process
    /// uuid), so a resumed step recomputes the same path and [`Trees::create`](rigger_domain::worktree::Trees::create) ADOPTS the
    /// candidate's prior committed work rather than re-implementing it.
    pub(super) fn speculation_lane_worktree(
        &self,
        st: &Stage,
        lane: u32,
    ) -> Result<Box<dyn UnitTree>, Error> {
        let scratch = self.scratch_root();
        let dir = worktree::lane_name(&unit_worktree_dir(&scratch, &st.name), lane);
        let branch = lane_branch(&st.name, lane);
        git_step(
            self.deps
                .trees
                .create(&self.deps.repo, &dir, &branch, &scratch),
        )
    }

    /// Record, once a later lane of `st`'s speculation group won, each earlier lane whose merge
    /// broke post-merge as its own `UnitFailed`: the merge-break evidence (gap 61) at the
    /// lane's attempt, cause `integrate-conflict` (spec 69, criterion 3), and the lane
    /// worktree's sha. Each is keyed by the group's `entry` and the lane's attempt
    /// ([`speculation_key`]), so a resumed winner path over a log that already holds it records
    /// it once. A group with no winner carries these in its one record instead.
    pub(super) fn record_lane_breaks(
        &self,
        st: &Stage,
        entry: Option<Position>,
        lost: &LostLanes,
    ) -> Result<(), Error> {
        for lane in &lost.breaks {
            let failure = PriorFailure {
                gate_evidence: lane.evidence.clone(),
                ..Default::default()
            };
            self.emit_keyed_meta(
                &speculation_key(&st.name, SPECULATION_BREAK, entry, lane.attempt),
                ledger::TYPE_UNIT_FAILED,
                failure.failed_body(
                    &st.name,
                    lane.attempt,
                    self.count_lanes(&st.name, lane.attempt)?,
                    self.max_retries_for(&st.name, st),
                    CAUSE_INTEGRATE_CONFLICT,
                ),
                &[(META_WORKTREE_SHA, &lane.sha)],
            )?;
        }
        Ok(())
    }

    /// Record a confirmed speculation WINNER's DEFERRED lifecycle statuses (spec 13, unit 3):
    /// `green` + `verified` + (when an adjudicator actually rendered the verdict) `reviewed`,
    /// each keyed by the winning candidate's attempt and tagged with the speculation `group`.
    /// `candidates` are those from the winner on. The `green`, recorded first, names the winner
    /// ([`META_SPEC_WINNER`]), whose account is the piece's from then on (spec 218), and the lanes still
    /// in the running ([`GROUP_RUNNING`]), those of `candidates` and those `lost` says built nothing
    /// to judge: an answer brings a unit whose stage never merges back by them (spec 202). These are
    /// DEFERRED from phase A/B - a candidate that never wins emits NONE of them - so a speculating
    /// unit stays folded out of `green`/`verified`/`reviewed` (`resume_phase` == `Fresh`) across
    /// every phase-B parking step until a winner is confirmed. For an integrating unit this is
    /// called ONLY AFTER `integration.blocked` is `None` (a rolled-back merge leaves no winner
    /// status); for an `on_pass: none` unit it records the verified-but-unmerged checkpoint. This
    /// is the SINGLE deferred-emission authority the winner-integrate and `on_pass: none` arms
    /// share; it must stay in sync with the single-lane inline emission (`run_single_stage`), the
    /// honest reuse decision `d13-u3-defer-all-three-statuses` sanctions.
    pub(super) fn emit_speculation_winner_status(
        &self,
        st: &Stage,
        group: &str,
        candidates: &[SpecCandidate],
        lost: &LostLanes,
        review: &ReviewOutcome,
    ) -> Result<(), Error> {
        let candidate = &candidates[0];
        let (attempt, dir) = (candidate.attempt, &candidate.dir);
        let winner_alias = self.agent_model(st, &st.agent, attempt);
        let winner_resolved = candidate.resolved_model.clone();
        let mut green = BTreeMap::new();
        green.insert(
            "green".to_string(),
            format!("speculation winner {attempt} implemented by {}", st.agent),
        );
        self.emit_keyed_meta(
            &green_key(&st.name, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": "green",
                "evidence": green,
                GROUP_RUNNING: lost.still_running(candidates),
            }),
            &[
                (META_MODEL_ALIAS, &winner_alias),
                (META_MODEL_RESOLVED, &winner_resolved),
                (META_SPEC_GROUP, group),
                (
                    META_SPEC_WINNER,
                    &spawn_id(&st.name, ROLE_IMPLEMENTER, attempt),
                ),
            ],
        )?;
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5,
        // arch-u3c3r4-speculation-winner-sha-unguarded, UPHELD): the caller's own
        // exhaustive gate run (real wall-clock time - a genuine cargo build/test) is the
        // LAST thing that touches `dir` before this read, and for an `on_pass: none` unit
        // there is no `integrate_and_emit` call in between to re-assert it - mirroring the
        // identical bug class already fixed for the single-lane `verified`/`reviewed`/
        // `failed` stamps. Re-assert right before the read, never relying on an earlier
        // spawn-time re-assert to still be valid by the time this line runs.
        git_step(candidate.wt.ensure_present())?;
        let winner_sha = self.deps.trees.head(dir);
        self.emit_keyed_meta(
            &verified_key(&st.name, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": "verified",
                "evidence": verified_evidence(&st.gates),
            }),
            &[
                (META_MODEL_ALIAS, &winner_alias),
                (META_MODEL_RESOLVED, &winner_resolved),
                (META_SPEC_GROUP, group),
                (META_WORKTREE_SHA, &winner_sha),
            ],
        )?;
        // The winner's `reviewed` status was DEFERRED out of `review_unit` (so a non-winning
        // approved candidate never folds the shared unit to `Reviewed`). Re-emit it here keyed
        // by the winning attempt, but ONLY when a verdict was rendered or a meeting settled
        // (spec 234), whose panel names an adjudicator too: an
        // empty / adjudicator-less panel approves trivially and emits no `reviewed`, exactly as
        // the single-lane path does. It carries the adjudicator's requested alias + the resolved
        // id `review_unit` stashed, and the winner's reviewed-tree sha (spec 11, unit 1).
        //
        // THE sha the round judged, never `winner_sha` (spec 103, criterion 6, round 4 fix
        // for adv-u103c6-r4-speculation-winner-sha-not-round-start): `winner_sha` above is
        // read AFTER the caller's exhaustive gate run and, on the merge path, AFTER
        // `integrate_and_emit` (whose `catch_up_owed_regeneration` can itself add a real
        // regenerate commit to `dir`) - either can move `dir`'s tip past the sha
        // `review_unit` actually reviewed. `review.round_start_sha` is `review_unit`'s own
        // log-derived round-start sha (`review_round_start_sha`), carried on the outcome
        // for exactly this deferred re-emission - the same ground truth the single-lane
        // `reviewed` stamp uses inline, never a fresh live read here. `verified#{attempt}`
        // above legitimately keeps `winner_sha`: it records what the gates verified, not
        // what the review judged.
        let steps = self.cfg.workflow.effective_review_panel(st).steps();
        if let Some(adjudicator) = step_adjudicator(&steps) {
            // A meeting that settled called no adjudicator, so it names no model of one.
            let was_called = review.settled.is_empty();
            let alias = was_called.then(|| self.agent_model(st, adjudicator, attempt));
            self.emit_keyed_meta(
                &reviewed_key(&st.name, attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": "reviewed",
                    "evidence": unit_review_evidence(&review.reason, &review.settled),
                }),
                &[
                    (META_MODEL_ALIAS, &alias.unwrap_or_default()),
                    (META_MODEL_RESOLVED, &review.adj_resolved),
                    (META_WORKTREE_SHA, &review.round_start_sha),
                    (META_SPEC_GROUP, group),
                ],
            )?;
        }
        Ok(())
    }

    /// Record a REVIEW-REJECTED speculation candidate on the review-quality fold (spec 13,
    /// unit 3; addresses adv-u13-speculation-losers-invisible-to-review-metrics). A losing
    /// candidate the adjudicator rejected used to just `continue`, emitting nothing, so the
    /// spec-11/spec-01 review-quality fold never saw the reject and `first_pass_clean` counted
    /// the unit clean - the exact review-reject-uncounted class the metrics fold was hardened
    /// against on the fan-out path, re-introduced on this third review path.
    ///
    /// The reject CANNOT ride a real `verified`+`UnitFailed` pair: that lifecycle status folds
    /// the SHARED unit id out of `Fresh` and mis-routes a resume of the still-racing group onto
    /// the canonical lane (the exact hazard the winner-status deferral,
    /// `d13-u3-defer-all-three-statuses`, exists to close). So it rides a FOLD-NEUTRAL
    /// `UnitStatus` marker - like [`STATUS_SPECULATION_CANCELLED`], its status is not a
    /// [`ledger::Status`] variant, so the ledger fold leaves the unit's real status untouched -
    /// that the METRICS fold counts directly as a review reject. The fold stays the single
    /// counting authority; the producer only records the fact. Keyed by the candidate's attempt so
    /// a resume RE-EVALUATING the recorded candidate dedups it, tagged with the `group`, and
    /// stamped with the reviewed sha so a later approve on the SAME sha reads as a flip-flop
    /// (spec 11).
    ///
    /// It also ends the lane's review for the claims made in it (spec 202), by the `attempt` it
    /// names, so it is recorded before the next lane starts and before the group reads whether a
    /// question holds the unit.
    pub(super) fn record_speculation_reject(
        &self,
        st: &Stage,
        attempt: u32,
        dir: &str,
        group: &str,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5): the candidate's
        // OWN worktree, so this can re-assert immediately before its own `head_sha_of`
        // read below - never inferred or reconstructed from `dir` alone.
        wt: &dyn UnitTree,
    ) -> Result<(), Error> {
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5,
        // arch-u3c3r4-speculation-reject-sha-unguarded, UPHELD): `review_unit` re-asserts
        // before the adjudicator's OWN spawn, but that spawn is itself real wall-clock time
        // in which its OWN side effect (or an out-of-band actor) could delete the tree
        // AFTER it returns reject and BEFORE this read - the identical bug class already
        // fixed for the single-lane `failed_sha` stamp, mirrored here for the speculation
        // candidate's reject sibling.
        git_step(wt.ensure_present())?;
        self.emit_keyed_meta(
            &format!("{}/spec-rejected#{attempt}", st.name),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_SPECULATION_REJECTED,
                "attempt": attempt,
                "evidence": {
                    "speculation-rejected": format!(
                        "candidate {attempt} rejected by the adjudicator"
                    ),
                },
            }),
            &[
                (META_SPEC_GROUP, group),
                (META_WORKTREE_SHA, &self.deps.trees.head(dir)),
            ],
        )?;
        Ok(())
    }

    /// Cancel every non-winning speculation candidate (spec 13, unit 3): record each loser's
    /// `speculation-cancelled` status (keyed by its attempt, tagged with the group so the log
    /// ties it back to the winner) and tear down its worktree + branch - the winner's code
    /// already landed, so the displaced candidates' isolated work is discarded. The candidate
    /// at the `winner` attempt is SKIPPED here (its worktree/branch is the caller's to clean up: removed once it merged, or
    /// kept as the verified-but-unmerged checkpoint on an `on_pass: none` unit).
    /// `STATUS_SPECULATION_CANCELLED` is not a real lifecycle status, so folding it leaves the
    /// unit's terminal state as the winner's `Integrated`. The trees and branches of the lanes
    /// Phase A lost to a refusal (`lost`'s [`LostLanes::left`]) go with the group too.
    pub(super) fn cancel_speculation_candidates(
        &self,
        st: &Stage,
        group: &str,
        winner: u32,
        candidates: &[SpecCandidate],
        lost: &LostLanes,
    ) -> Result<(), Error> {
        for wt in &lost.left {
            self.remove_lane(&**wt);
        }
        for c in candidates {
            // The winner is NOT cancelled and its worktree/branch is the caller's to clean up
            // (deleted once it MERGED, or kept as the verified-but-unmerged checkpoint on an
            // `on_pass: none` unit), so skip it entirely here.
            if c.attempt == winner {
                continue;
            }
            self.emit_keyed_meta(
                &format!("{}/speculation-cancelled#{}", st.name, c.attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": STATUS_SPECULATION_CANCELLED,
                    "evidence": {
                        "speculation-cancelled": format!(
                            "candidate {} displaced by winner {}",
                            c.attempt, winner
                        ),
                    },
                }),
                &[(META_SPEC_GROUP, group)],
            )?;
            self.remove_lane(&*c.wt);
        }
        Ok(())
    }
}
