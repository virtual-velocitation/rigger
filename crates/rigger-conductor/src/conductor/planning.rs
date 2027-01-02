use super::{
    adjudicator_roster, build_dag_critique_prompt, contextgraph, criterion_remainder,
    criterion_stable_id, critique_gate_name, debug_escaped, escaped_list, failed_key, fill,
    first_stage_named, infra_fault, is_built, is_fan_out_template, is_parked, is_producer, json,
    ledger, logged_under, planning_stages, re_plan_lead, rerun_once_on_refusal, review_evidence,
    review_protocol, review_retry_window, reviewed_key, safety, seat_requested, served_criterion,
    spawn, spawn_retry_id, spec_defect_escalated_key, spec_defect_halt, spec_defect_stop,
    spec_defect_stop_completed, strip_failure_marker, union_gates, unit_branch, units_needed,
    verdict_approves, with_gate_hold, BTreeMap, DagOverlap, Error, GateEnd, HashMap, HashSet,
    PriorFailure, ReviewerOutput, RunAt, RunCtx, SpawnOpts, Stage, UnitProposed, Value,
    CAUSE_REJECT, DAG_LEAVINGS_CHARS, DAG_LEAVINGS_CUT, META_MODEL_ALIAS, META_MODEL_RESOLVED,
    META_SPAWN, REPLAN_FILES_DO_NOT_LAND, REPLAN_LEAVINGS, REVIEW_ONLY_NO_ARTIFACT,
    ROLE_ADJUDICATOR, ROLE_ADVERSARY, ROLE_REPLAN, TYPE_SCOPE_CREEP, TYPE_SPEC_DEFECT,
    TYPE_UNIT_PROPOSED,
};

/// The replay key of the lesson a plan-critique `gate`'s spec-defect stop records for its reject
/// at `attempt` (spec 112, criterion 5): the first of the stop's three records.
pub(super) fn spec_defect_lesson_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect-lesson#{attempt}")
}

/// The replay key of the `SpecDefect` a plan-critique `gate`'s spec-defect stop records for its
/// reject at `attempt` (spec 112, criterion 5): the second of the stop's three records.
pub(super) fn spec_defect_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect#{attempt}")
}

/// The replay key of the lesson a plan-critique `gate` records on the files the re-planner's
/// session `spawn` changed in its review tree ([`RunCtx::name_leavings`]), which the next round
/// reads it back by ([`RunCtx::re_plan_leavings`]).
fn leavings_key(gate: &str, spawn: &str) -> String {
    format!("{gate}/leavings-of:{spawn}")
}

/// Who a choice is by ([`RunAt::by`]) when the proposal stating it carries no spawn stamp.
pub(super) const PROPOSAL_CHOOSER: &str = "proposal";

impl RunCtx<'_> {
    /// The fan-out implement units in the live DAG, each paired with its blast-radius
    /// files (Unit 1, spec 10). These are the baseline + planner-proposed units the
    /// plan-critique gate reviews: a stage that carries an implementer `agent`, is not
    /// the producer, is not the fan-out TEMPLATE (which is removed once expanded but
    /// guarded here defensively), and is not the gate itself. Each unit's blast radius is the
    /// SAFE-superset view [`grounded_blast_radius`](Self::grounded_blast_radius) computes, NOT the
    /// precise seed (spec 17 unit 3, 3b): rule-6 conflict detection is a SAFETY consumer, so it
    /// grounds on the same safe superset `run_wave` schedules by - two units that share a reference
    /// visible only to grep (a macro body, a re-export, a reflection string) are detected as
    /// conflicting at decomposition time, not merely serialized at runtime. Computed in the stages'
    /// stable (BTreeMap) name order so the analysis is deterministic across steps.
    /// The units the plan-critique gate critiques: the implement-lifecycle units that will
    /// actually FAN OUT this run. An already-INTEGRATED or TERMINAL (escalated/superseded)
    /// unit is EXCLUDED (Gap 22): it is settled, not a decomposition candidate, so its blast
    /// radius overlapping a fresh planner proposal is a resume artifact - not a rule-6
    /// split the planner could fix (it cannot un-integrate). Including them made the gate
    /// flag baseline-vs-replan "duplicates" and escalate on every resumed run, wedging the
    /// fan-out. Critiquing only the not-yet-run units keeps the gate catching REAL
    /// duplicate-among-pending decompositions (which the planner CAN fix by superseding)
    /// while never re-litigating settled work.
    pub(super) fn dag_unit_blast_radii(
        &self,
        stages: &BTreeMap<String, Stage>,
        gate_name: &str,
        integrated: &HashSet<String>,
        terminal: &HashSet<String>,
    ) -> Vec<(String, Vec<String>)> {
        let mut units = Vec::new();
        for (name, st) in stages {
            if !is_built(st)
                || name == gate_name
                || st.strategy.eq_ignore_ascii_case("fan-out")
                || integrated.contains(name)
                || terminal.contains(name)
            {
                continue;
            }
            units.push((name.clone(), self.grounded_blast_radius(st).safe));
        }
        units
    }

    /// Re-spawn the planner with the plan-critique's rejection feedback so it revises the
    /// DAG (Unit 1, spec 10: "a reject feeds back to the planner"). The re-plan spawn id
    /// is deterministic (`plan/replan#<critique-attempt>`), distinct from the plan stage's
    /// own `plan/implementer#0`, so a driver parks it or answers it from the log exactly
    /// like any other spawn. A re-plan whose
    /// record the emit guard refused re-runs once as `plan/replan#<critique-attempt>~retry1`,
    /// told why ([`rerun_once_on_refusal`]); a second refusal is the gate's error, unmarked. It
    /// runs in `dir`, the review tree of the gate `gate_name`, or in the run's checkout when that is
    /// empty ([`Self::re_plan_dir`]). Its revised `UnitProposed` emits land in the
    /// log; the caller re-harvests them into the DAG. None of the files it changes in the review
    /// tree lands: after each of its sessions whose end this driver saw, those are named
    /// ([`Self::name_leavings`]).
    pub(super) fn re_plan(
        &self,
        plan_name: &str,
        plan_st: &Stage,
        gate_name: &str,
        critique_attempt: u32,
        feedback: &str,
        dir: &str,
    ) -> Result<(), Error> {
        let agent_def = self.cfg.agents.get(&plan_st.agent).ok_or_else(|| {
            Error(format!(
                "plan-critique re-plan references unknown planner {:?}",
                plan_st.agent
            ))
        })?;
        let prompt = self.build_prompt(plan_st, dir, &re_plan_lead(feedback, !dir.is_empty()))?;
        let build_env = self.build_env()?;
        let start = self.deps.trees.head(dir);
        let mut named = Vec::new();
        rerun_once_on_refusal(review_retry_window(0), |retry, refused| {
            let id = spawn_retry_id(plan_name, ROLE_REPLAN, critique_attempt, retry);
            // spec 72 round-2 REJECT fix (adv-u72c1-metaspawn-remedy-viable-but-undercosted):
            // stamp META_SPAWN with THIS re-plan spawn's own deterministic id, mirroring the
            // matching fix at the initial planner spawn site (`run_single_stage`) - see its
            // comment for why. A re-plan is a distinct PLAN-EPISODE from the initial wave
            // (and from any earlier re-plan), so it needs its own stamp here too.
            let emit = |t: &str, v: Value| self.emit_agent(t, v, &plan_st.agent, &id, dir);
            // The planner runs where `dir` points: the gate's review tree when it is isolated,
            // empty, so it works in the run's checkout, when it is not.
            //
            // The ONE build-environment authority, routed through `spawn_env` like every other
            // spawn: a review tree or an empty dir has no unit sibling, so a `{build_cache}`
            // variable is left out.
            let site = self.spawn_env(&build_env, crate::spawn::unit_cache_sibling(dir));
            let outcome = self
                .deps
                .driver
                .spawn(
                    agent_def,
                    &refused.task(&prompt),
                    &SpawnOpts {
                        system_prompt: self.build_system_prompt(agent_def),
                        dir: dir.to_string(),
                        isolation: false,
                        parallel: false,
                        blast_radius: self.grounded_seed(plan_st),
                        id: id.clone(),
                        unit: plan_name.to_string(),
                        stage: plan_name.to_string(),
                        // The live work-line: the plan stage's criterion, so a re-plan spawn
                        // narrates what it is decomposing, not just `{unit}:{stage}` (spec 19a,
                        // c4).
                        title: plan_st.coverage.trim().to_string(),
                        run_id: self.run_id.clone(),
                        // The re-plan is remediation of the DECOMPOSITION: the critique
                        // attempt drives the planner's ladder rung exactly as a unit's
                        // remediation attempt drives its implementer's (spec 10 unit 4).
                        attempt: critique_attempt,
                        env: site.vars,
                        build_cache: site.cache,
                        // The planner/re-planner is never a review tier: no roster to render
                        // (spec 67, criterion 4).
                        reviews: Vec::new(),
                        // The headless host and the cli driver read these; the other drivers
                        // ignore them.
                        settings_json: String::new(),
                        resumed_from: String::new(),
                        resume_task: String::new(),
                        ..self.spawn_opts()
                    },
                    &emit,
                )
                .map(|_| ());
            // Named before the outcome is acted on; the session's own error or park outranks a
            // failure to name them.
            let told = self.name_leavings(gate_name, &id, dir, &start, &mut named);
            outcome.and(told)
        })
        .map_err(|e| {
            // adj-u104c5 REQUIRED FIX 2: strip a FAILURE_MARKER-bracketed class (or an emit
            // refusal's marker) before it reaches this wrapped, operator-visible text - a no-op
            // for a park (it survives, see the review-tier site's own comment) and every
            // marker-free driver error.
            Error(format!(
                "plan-critique re-plan {:?}: {}",
                plan_st.agent,
                strip_failure_marker(&e)
            ))
        })
    }

    /// The tree a re-plan by the planner of `plan_st` works in: the gate's review tree
    /// `review_dir` when that planner is isolated, empty, for the run's checkout, when it is not.
    fn re_plan_dir<'d>(&self, plan_st: &Stage, review_dir: &'d str) -> &'d str {
        if self.agent_isolated(&plan_st.agent) {
            review_dir
        } else {
            ""
        }
    }

    /// NAME WHAT A RE-PLANNER'S SESSION LEAVES: record one lesson on the plan-critique `gate`, and
    /// say it through [`Deps::log`](super::Deps::log), naming each file the session `spawn` changed in the review
    /// tree `dir` since `start`, committed or not ([`History::files_changed_since`](rigger_domain::worktree::History::files_changed_since)), and that a
    /// re-planner's file changes do not land ([`REPLAN_LEAVINGS`]). `named` holds the files an
    /// earlier session of the same re-plan was named for, which stand in the tree still and are not
    /// named again. Nothing is recorded where the session changed no other file, nor where it had no
    /// review tree, nor where the driver died before it saw the session end, a hold waited out inside
    /// the spawn included. A list git cannot give is said in its place and stops nothing; only a lesson that
    /// could not be recorded is an error.
    fn name_leavings(
        &self,
        gate: &str,
        spawn: &str,
        dir: &str,
        start: &str,
        named: &mut Vec<String>,
    ) -> Result<(), Error> {
        if dir.is_empty() {
            return Ok(());
        }
        let (changed, files) = match self.deps.trees.files_changed_since(dir, start) {
            Ok(mut changed) => {
                changed.retain(|file| !named.contains(file));
                if changed.is_empty() {
                    return Ok(());
                }
                let files = escaped_list(&changed);
                (changed, files)
            }
            Err(e) => {
                let files = format!("files git could not list ({})", debug_escaped(&e.0));
                (Vec::new(), files)
            }
        };
        let lesson = fill(
            REPLAN_LEAVINGS,
            &[
                ("rule", REPLAN_FILES_DO_NOT_LAND),
                ("gate", gate),
                ("spawn", spawn),
                ("files", &files),
            ],
        );
        (self.deps.log)(&lesson);
        self.emit_lesson(None, gate, &lesson, Some(&leavings_key(gate, spawn)), None)?;
        named.extend(changed);
        Ok(())
    }

    /// The lessons the plan-critique `gate` recorded on the files the re-plan of `plan_name` at
    /// critique attempt `attempt` changed ([`Self::name_leavings`]), in its sessions' order, as the
    /// round at that attempt is handed them: each whole up to [`DAG_LEAVINGS_CHARS`], else cut
    /// there and closed with how to read the rest ([`DAG_LEAVINGS_CUT`]).
    fn re_plan_leavings(
        &self,
        gate: &str,
        plan_name: &str,
        attempt: u32,
    ) -> Result<Vec<String>, Error> {
        let run = self.read_current_run()?;
        let handed = |retry: u32| {
            let spawn = spawn_retry_id(plan_name, ROLE_REPLAN, attempt, retry);
            let lesson: Value = logged_under(&run, &leavings_key(gate, &spawn))?.decode()?;
            let summary = lesson["summary"].as_str()?;
            Some(match summary.char_indices().nth(DAG_LEAVINGS_CHARS) {
                None => summary.to_string(),
                Some((cut, _)) => {
                    let id = lesson["id"].as_str().unwrap_or_default();
                    summary[..cut].to_string() + &fill(DAG_LEAVINGS_CUT, &[("id", id)])
                }
            })
        };
        Ok(review_retry_window(0).filter_map(handed).collect())
    }

    /// Whether a re-plan of `plan_name` at critique attempt `attempt` recorded a `UnitProposed`
    /// in the current run: the re-plan's own emits carry its [`META_SPAWN`] stamp
    /// (`plan/replan#<attempt>`, a `~retry{n}` rerun included). A round that made no re-plan, as
    /// the one a resume of a gate stopped on a spec defect opens, finds none.
    pub(super) fn re_plan_proposed(&self, plan_name: &str, attempt: u32) -> Result<bool, Error> {
        let seat = format!("{plan_name}/{ROLE_REPLAN}");
        Ok(self.read_current_run()?.iter().any(|e| {
            e.type_ == TYPE_UNIT_PROPOSED
                && e.meta.get(META_SPAWN).is_some_and(|id| {
                    spawn::unit_role_of(id) == seat && spawn::attempt_of(id) == attempt
                })
        }))
    }

    /// The remediation decision a round of the plan-critique gate `gate_st` (producer `plan`)
    /// entered from the log at attempt `s` still owes the reject it answers (spec 316), or `None`
    /// where it owes none and so reviews the plan as it stands. The reject is the one at `s - 1`,
    /// which put the gate at `s`; a gate never rejected is at 0. The round owes it a decision
    /// where the log holds the request of the adjudicator that made it, which only a driver
    /// that records its spawns leaves, unless a session of the re-plan at `s` ended
    /// ([`spawn::ended_by`]: an error ends it, a liveness fault alone does not), a reviewer of
    /// round `s` was requested, so what it says is said of the plan the round began with, or the
    /// reject stopped the gate on a defect of the spec ([`spec_defect_stop_completed`]).
    pub(super) fn logged_reject_decision(
        &self,
        gate_st: &Stage,
        plan: &str,
        s: u32,
    ) -> Result<Option<safety::Decision>, Error> {
        let Some(rejected) = s.checked_sub(1) else {
            return Ok(None);
        };
        let gate = &gate_st.name;
        let run = self.read_current_run()?;
        let requested = |role: &str, attempt: u32| seat_requested(&run, gate, role, attempt);
        let mut re_plan_ended = false;
        for retry in review_retry_window(0) {
            let id = spawn_retry_id(plan, ROLE_REPLAN, s, retry);
            re_plan_ended |= spawn::ended_by(&run, &id).map_err(infra_fault)?.is_some();
        }
        let owed = requested(ROLE_ADJUDICATOR, rejected)
            && !re_plan_ended
            && !requested(ROLE_ADVERSARY, s)
            && !requested(ROLE_ADJUDICATOR, s)
            && !spec_defect_stop_completed(&run, gate, rejected);
        Ok(owed.then(|| self.remediation(gate_st, rejected).decision))
    }

    /// Run the adversarial plan-critique gate (Unit 1, spec 10): the existing adversary +
    /// adjudicator review the PROPOSED unit DAG BEFORE any implementer runs. It runs
    /// SYNCHRONOUSLY inside the producer prelude (after the planner wave and its harvest, or,
    /// under a parking driver, parked beside the planner in the same step), not as
    /// a main-loop stage, so its reject can loop the PLANNER - a coupling the per-stage DAG
    /// scheduler does not express - while the fan-out stays gated on its release. Returns how
    /// the gate ended ([`GateEnd`]): the caller runs the implement waves only when it released
    /// the fan-out (an adjudicator approve), and halts the step before the coverage check when
    /// it stopped on a spec defect. The reviewers run in a throwaway worktree (like a
    /// standalone review stage) so a stray Bash/Edit never touches the main checkout; it is
    /// recreated around each re-plan and torn down on each exit but a park.
    pub(super) fn run_plan_critique_gate(
        &self,
        gate_name: &str,
        plan_name: &str,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<GateEnd, Error> {
        let gate_st = stages[gate_name].clone();
        // Seed the review worktree at the folded attempt so a resumed step recomputes the
        // same deterministic path (mirrors `run_fan_out_stage`); the loop opens at it and keys
        // each recreate on it.
        let seeded = self.logged_unit(gate_name).at_attempt;
        let review_wt = self.review_only_worktree(&gate_st, seeded)?;
        let dir = review_wt
            .as_ref()
            .map(|w| w.dir().to_string())
            .unwrap_or_default();
        let result = self.plan_critique_loop(
            &gate_st, plan_name, &dir, seeded, stages, proposed, integrated, terminal,
        );
        // Spec 64 criterion 1: the adversary or adjudicator can PARK mid-review (a
        // driver's unrecorded frontier) and resumes in a LATER conductor process, in this
        // exact throwaway worktree - the identical defect class `run_fan_out_stage` and
        // `run_stage` both fix with the same `parked_unwind` guard, mirrored here.
        let parked_unwind = matches!(&result, Err(e) if is_parked(e));
        if let Some(w) = &review_wt {
            if !parked_unwind {
                self.remove_or_say(&**w);
                let _ = self.deps.trees.delete_branch(&self.deps.repo, w.branch());
            }
        }
        result
    }

    /// The plan-critique review + planner-remediation loop, factored out of
    /// [`run_plan_critique_gate`](Self::run_plan_critique_gate) so the throwaway review
    /// worktree is torn down on each exit but a park (the `?` early-returns here are caught by
    /// the wrapper). `dir` is the worktree the reviewers and an isolated re-planner run in
    /// (empty only on a repo-less run). The attempt counter opens at `seeded`, the wrapper's
    /// read of the prior log, so the escalation bound ACCUMULATES across steps and a replay
    /// parks at the next unrecorded frontier (mirrors `run_fan_out_review_loop`).
    ///
    /// Round `k` critiques at attempt `k`; its reject records `UnitFailed` under
    /// [`failed_key`] at `k` and returns to the round head at attempt `k + 1`. The round head
    /// decides, in order (spec 112, criterion 5): the spec-defect stop
    /// ([`stopped_on_spec_defect`](Self::stopped_on_spec_defect)); else, for a reject this call
    /// recorded, or one on the log that the round entered from it still owes a decision
    /// ([`logged_reject_decision`](Self::logged_reject_decision)), the remediation decision -
    /// escalate, or recreate the tree, re-plan at the new attempt, harvest and recreate the tree;
    /// then the critique. Each recreate keys the tree on `seeded`, as the wrapper did, so `dir`
    /// stays its path. On entry the attempt is `seeded`, so a step re-entering after a crash
    /// mid-stop completes the stop without spawning.
    pub(super) fn plan_critique_loop(
        &self,
        gate_st: &Stage,
        plan_name: &str,
        dir: &str,
        seeded: u32,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<GateEnd, Error> {
        let gate_name = gate_st.name.clone();
        let plan_st = stages[plan_name].clone();
        let re_plan_dir = self.re_plan_dir(&plan_st, dir);
        // The gate is a real DAG unit: record its start once (replay-keyed) so the ledger
        // projects it between plan and implement. It reviews the DAG, not a criterion, so
        // its spec_criterion is empty; the adjudicator is its representative agent.
        self.emit_keyed_meta(
            &format!("{gate_name}/started"),
            ledger::TYPE_UNIT_STARTED,
            json!({
                "id": gate_name,
                "unit": gate_name,
                "spec_criterion": "",
                "criterion": "",
                "agent": gate_st.adjudicator,
                "needs": gate_st.needs,
                "branch": unit_branch(&gate_name),
            }),
            // The gate's representative alias is informational on its start event; the
            // seeded attempt keeps the stamp consistent with the rung the adjudicator
            // actually resolves on this attempt (spec 10 unit 4's ladder).
            &[(
                META_MODEL_ALIAS,
                &self.agent_model(gate_st, &gate_st.adjudicator, seeded),
            )],
        )?;
        let mut attempts = seeded;
        // Gap 61: a round entered in a LATER process than the reject it retries opens with that
        // reject read back from the log, exactly as the in-process retry round below does.
        let mut prior_reason = self
            .logged_prior_failure(&gate_name, attempts)
            .review_reason;
        // The remediation decision the round head takes: on entry the one the log still owes the
        // reject this round answers, then that of each reject THIS call records.
        let mut rejected = self.logged_reject_decision(gate_st, plan_name, seeded)?;
        loop {
            // The round head: the spec-defect stop first (spec 112, criterion 5)...
            if self.stopped_on_spec_defect(&gate_name, plan_name, attempts)? {
                // Terminal but NOT integrated, like the escalation below: the fan-out stays
                // gated and the step halts with the amend route.
                terminal.insert(gate_name.clone());
                return Ok(GateEnd::Stopped);
            }
            // ...else the remediation of the reject this round answers...
            if let Some(decision) = rejected.take() {
                if decision == safety::Decision::Escalate {
                    let why = if prior_reason.trim().is_empty() {
                        "the adjudicator did not approve the decomposition".to_string()
                    } else {
                        format!("plan-critique rejected: {}", prior_reason.trim())
                    };
                    let _ = self.emit_lesson(
                        None,
                        &gate_name,
                        &format!(
                            "plan-critique {gate_name:?} escalated after {attempts} attempts; {why}"
                        ),
                        None,
                        None,
                    );
                    self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": gate_name}))?;
                    // Terminal but NOT integrated: the fan-out stays gated, so nothing
                    // implements over a decomposition three reviews could not fix.
                    terminal.insert(gate_name.clone());
                    return Ok(GateEnd::Held);
                }
                // Retry: feed the rejection back to the planner (bounded by remediation
                // depth) and re-harvest its revised DAG for this round's critique. The review
                // tree is recreated off the run branch HEAD at the seeded attempt's path before
                // the re-plan, so the re-planner reads nothing the reject's reviewers left, and
                // again after it, so the next round reads nothing the re-planner left.
                self.review_only_worktree(gate_st, seeded)?;
                self.re_plan(
                    plan_name,
                    &plan_st,
                    &gate_name,
                    attempts,
                    &prior_reason,
                    re_plan_dir,
                )?;
                self.harvest_proposed(stages, proposed, integrated, terminal)?;
                self.review_only_worktree(gate_st, seeded)?;
            }
            // ...then the critique.
            // Ground each not-yet-run unit and surface the pairs that share a blast radius
            // as INFORMATIONAL context for the reviewers - NOT a reject trigger. Overlapping
            // units run one after the other only when `partition: by-blast-radius` is in
            // force for both, and the overlap header says whether it is; otherwise they run
            // side by side unless one `needs` the other, directly or through other units. Only
            // the side-by-side pairs are listed, and the block and its file lists are bounded
            // ([`DagOverlap`]), so a wide plan's prompt stays within what the host accepts.
            // Either way each is reviewed under per-unit worktree isolation, so mechanical
            // overlap is not a defect; the gate judges cross-unit OWNERSHIP (rule 7) and open
            // DISPOSITIONS (rule 8), which per-unit review cannot see.
            let radii = self.dag_unit_blast_radii(stages, &gate_name, integrated, terminal);
            let overlap = DagOverlap::new(stages, &self.cfg.workflow.stages, &radii);
            let serialized = overlap
                .pairs
                .iter()
                .all(|(a, other, _)| self.partition_holds_apart(stages, a, other));
            // What an isolated re-planner did to files, by the log alone, so a round a later step
            // enters is told what the round of the re-plan's own step is.
            let revised = self.re_plan_proposed(plan_name, attempts)?;
            let lessons = self.re_plan_leavings(&gate_name, plan_name, attempts)?;
            let worked = !re_plan_dir.is_empty() && (revised || !lessons.is_empty());
            let critique = build_dag_critique_prompt(
                stages,
                &radii,
                &overlap,
                serialized,
                &prior_reason,
                revised,
                worked.then_some(&lessons[..]),
            );
            let prompt = format!("{}{critique}", self.spec_line(dir));
            let ask = self.question_ask();
            // TIER 2: the adversary reviews the DAG and emits its findings to the graph
            // (the review_protocol), so the adjudicator - grounding after it - reads them.
            // `None`: like `run_fan_out_review_loop`, this gate reviews in a throwaway
            // worktree of the DAG under critique, never a durable unit
            // worktree - outside ensure-on-park's (spec 64 criterion 3) blast radius.
            let judged = !gate_st.adjudicator.is_empty();
            if !gate_st.adversary.is_empty() {
                self.run_reviewer(
                    gate_st,
                    "adversary",
                    ROLE_ADVERSARY,
                    &gate_st.adversary,
                    dir,
                    attempts,
                    0,
                    false,
                    ReviewerOutput::Findings,
                    false,
                    &format!(
                        "{prompt}{}{ask}",
                        review_protocol(ROLE_ADVERSARY, self.reviewer_has_build_cache(dir)?)
                    ),
                    None,
                    None,
                    // The DAG-level critique names no lens tier of its own (spec 67, c4): an
                    // empty roster here is the honest one, never a fabricated lens.
                    &[],
                    judged,
                )?;
            }
            // TIER 3: the adjudicator renders the gating verdict over the DAG, fail-closed.
            let (approved, reason, adj_resolved) = if !judged {
                (true, String::new(), String::new())
            } else {
                let result = self.run_reviewer(
                    gate_st,
                    "adjudicator",
                    ROLE_ADJUDICATOR,
                    &gate_st.adjudicator,
                    dir,
                    attempts,
                    0,
                    false,
                    ReviewerOutput::Verdict,
                    false,
                    &format!("{prompt}{ask}"),
                    None,
                    None,
                    // No lens tier at the DAG level, so the shared helper's roster reduces to
                    // just the adversary token when one ran (spec 67, c4) - never fabricated.
                    &adjudicator_roster(&[], &gate_st.adversary),
                    false,
                )?;
                (
                    verdict_approves(&result.output),
                    result.output,
                    result.resolved_model,
                )
            };

            if approved {
                // Approve RELEASES the fan-out: mark the gate reviewed + integrated (a
                // review-only unit with no code artifact, like a standalone review stage),
                // and record it terminal + integrated so the main loop never re-runs it and
                // the fan-out units that need it become ready.
                self.emit_keyed_meta(
                    &reviewed_key(&gate_name, attempts),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": gate_name,
                        "status": "reviewed",
                        "evidence": review_evidence(&reason),
                    }),
                    &[
                        (
                            META_MODEL_ALIAS,
                            &self.agent_model(gate_st, &gate_st.adjudicator, attempts),
                        ),
                        (META_MODEL_RESOLVED, &adj_resolved),
                    ],
                )?;
                self.emit(
                    ledger::TYPE_UNIT_INTEGRATED,
                    json!({"id": gate_name, "commit": REVIEW_ONLY_NO_ARTIFACT}),
                )?;
                integrated.insert(gate_name.clone());
                terminal.insert(gate_name.clone());
                return Ok(GateEnd::Released);
            }

            // Reject: charge a remediation attempt (replay-keyed on the failing attempt so a
            // replay re-reaching it appends no duplicate); the round head decides what follows.
            let max_retries = self.max_retries_for(&gate_name, gate_st);
            let rem = self.remediation(gate_st, attempts);
            let failure = PriorFailure {
                review_reason: reason.clone(),
                ..Default::default()
            };
            self.emit_keyed(
                &failed_key(&gate_name, attempts),
                ledger::TYPE_UNIT_FAILED,
                // spec 69, criterion 3: the plan-critique gate runs no gates of its
                // own - every reject here is the adjudicator's, and its reasoning rides
                // along (gap 61).
                failure.failed_body(
                    &gate_name,
                    attempts,
                    rem.attempts,
                    max_retries,
                    CAUSE_REJECT,
                ),
            )?;
            attempts += 1;
            rejected = Some(rem.decision);
            prior_reason = reason;
        }
    }

    /// The round head's spec-defect stop (spec 112, criterion 5): when [`spec_defect_stop`]
    /// holds over the current run for the plan-critique gate `gate` (producer `plan`) at attempt
    /// `s`, record the stop and answer `true`; else record nothing and answer `false`. The stop
    /// records three events in order, each under its own replay key so a step re-reaching it
    /// appends only what is missing: a lesson about the run's spec naming the stopping reject's
    /// upheld ids, the `SpecDefect` carrying the halt text (its fold sets `RunState::spec_defect`),
    /// then the gate's `UnitEscalated` under the completion key, its payload `{id, reason}` with
    /// `reason` the halt text: the log-carried fact the step's halt and every needs-you surface read the stop from. It
    /// re-plans nothing.
    pub(super) fn stopped_on_spec_defect(
        &self,
        gate: &str,
        plan: &str,
        s: u32,
    ) -> Result<bool, Error> {
        let run = self.read_current_run()?;
        let Some(stopping) = spec_defect_stop(&run, gate, plan, s) else {
            return Ok(false);
        };
        let k = s - 1;
        let spec = crate::run::current_run_spec_path(&run);
        let halt = spec_defect_halt(&spec, self.deps.run_branch.as_deref(), &stopping.upheld);
        self.emit_lesson(
            None,
            gate,
            &format!(
                "plan-critique {gate:?} stopped the run: its {} reject at attempt {k} followed a \
                 re-plan that did not clear the previous one; {halt}",
                spawn::CAUSE_SPEC_AMBIGUITY
            ),
            Some(&spec_defect_lesson_key(gate, k)),
            Some(std::slice::from_ref(&spec)),
        )?;
        self.emit_keyed(
            &spec_defect_key(gate, k),
            TYPE_SPEC_DEFECT,
            json!({"reason": halt}),
        )?;
        self.emit_keyed(
            &spec_defect_escalated_key(gate, k),
            ledger::TYPE_UNIT_ESCALATED,
            json!({"id": gate, "reason": halt}),
        )?;
        Ok(true)
    }

    pub(super) fn harvest_proposed(
        &self,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<(), Error> {
        let events = self.read_current_run()?;
        // Every run's lifecycle events, read once, at the first added stage that serves a
        // criterion ([`RunCtx::land_if_landed`]).
        let mut lifecycle = None;
        // The fan-out template's inherited shape, the base every proposed unit's stage
        // carries below, as every baseline does. GATE INHERITANCE (spec 103, decided): a
        // proposal's own `gates` field is accepted for compatibility and UNIONED in
        // ([`union_gates`]), so a proposal can ADD a gate but never remove one the template
        // already runs. Computed once per call (like `hold` just below): a proposal's
        // coverage never changes which fan-out it belongs to within one harvest pass.
        let template = self.template_shape();
        // The stage every proposed unit waits for (spec 318): the plan-critique gate (Unit 1,
        // spec 10), which HOLDS the fan-out until it releases, or, where the workflow wires
        // none, the planner's own stage, as a baseline waits for it. Computed once over the
        // static stages (always present) so it is stable as the loop mutates `stages`, and from
        // them alone, never from a need the run recorded; None when the workflow has no planner.
        let hold = critique_gate_name(stages).or_else(|| first_stage_named(stages, is_producer));
        // PLAN-EPISODE ordering (spec 72, STATE PLACEMENT): the ONLY authority for
        // which episode is "later" is the log itself - the order each DISTINCT episode
        // identity is FIRST seen while folding THIS SAME forward pass. Built fresh on
        // every call (never a per-process/`RunCtx` field - round 5 proved any such
        // stand-in wrong on resume: a fresh process's pre-wave catch-up folds the WHOLE
        // run history through one call, so re-deriving the order from that one pass,
        // every time, is what makes a live incremental fold and a cold resume agree).
        let mut episode_order: HashMap<String, usize> = HashMap::new();
        // FINAL episode identity per unit id (spec 72 round-3 REJECT fix:
        // adv-u72c1r2-restamp-order-dependent-refine-still-dropped). A pre-pass over the
        // SAME events, mirroring the `episode_order` pre-registration above: for every id
        // that ever names a `UnitProposed`, resolve the episode of its LAST occurrence in
        // log order - i.e. exactly what `Stage.episode` reads once the whole forward pass
        // has finished folding every same-id refine. Without this, the ADD path's
        // `prior_owners` scan (below) read the STAGE's `episode` field, which the fold
        // branch mutates only at the moment ITS OWN same-id event is walked - so whether a
        // same-episode sibling's ADD correctly saw a refined unit's NEW episode depended on
        // which of the two same-episode events (the refine, or the sibling's ADD) the log
        // happened to order first. `render_plan_protocol` never constrains a planner's emit order
        // within one re_plan spawn, so both orders are production-reachable; THE SUPERSEDE
        // RULE is unconditional on event order ("never a stage from its OWN episode, in
        // any event order"). Resolving every id's FINAL episode BEFORE any prior_owners
        // scan runs removes the dependency entirely: the scan below now always compares
        // against the same value regardless of walk order, so the ADD-before-refine order
        // reads the refined unit's episode exactly as correctly as refine-before-ADD does.
        let mut final_episode: HashMap<String, String> = HashMap::new();
        for e in &events {
            if e.type_ != TYPE_UNIT_PROPOSED {
                continue;
            }
            let mut u: UnitProposed = match serde_json::from_slice(&e.data) {
                Ok(u) => u,
                Err(_) => continue,
            };
            if u.id.is_empty() {
                continue;
            }
            if let Some(spawn) = e.meta.get(META_SPAWN).filter(|s| !s.is_empty()) {
                u.episode = spawn.clone();
            }
            final_episode.insert(u.id, u.episode);
        }
        // Run-scoped (Gap 11, completing spec-06 unit-1): only THIS run's proposals
        // fold. A prior run's UnitProposed must never resurrect as live work - its
        // terminal states are (correctly) scoped OUT of `terminal`, so an unscoped
        // harvest here re-parks ancient units at attempt #0. Observed live: the first
        // run under the scoped binary rose u-metrics-mod from a weeks-dead aborted
        // run, a second time, BECAUSE of the scoping it evaded.
        for e in &events {
            if e.type_ != TYPE_UNIT_PROPOSED {
                continue;
            }
            let mut u: UnitProposed = match serde_json::from_slice(&e.data) {
                Ok(u) => u,
                Err(_) => continue,
            };
            // PLAN-EPISODE IDENTITY, the authoritative source (spec 72 round-2 REJECT
            // fix: f-c1-episode-writeside-unwired / sdet-c1-episode-writeside-unwired-
            // test-blindspot / adv-u72c1-writeside-unwired-independently-confirmed).
            // `render_plan_protocol` never asks the planner to echo an `episode` value in
            // its UnitProposed JSON, so trusting `u.episode` from the DATA payload alone
            // left every REAL planner proposal's episode permanently empty - every real
            // proposal shared rank 0 and THE SUPERSEDE RULE could never fire in
            // production. META_SPAWN is already the authoritative, server-stamped
            // per-spawn identity (the spawn-bound MCP server's bound id, and the id
            // `rigger emit --spawn` names) - and one planner PASS
            // is exactly one spawn (`plan/implementer#0` for the initial wave,
            // `plan/replan#N` per critique-reject re-plan; see `re_plan`), so it is
            // already the conforming value PLAN-EPISODE IDENTITY calls for ("the planner
            // spawn's id is the natural choice") without asking the planner to author
            // anything. Prefer it when present; `u.episode` (the data field) stays the
            // FALLBACK - never removed, since the constraint requires the additive field
            // to keep working - so a hand-authored/seam-tested event, or a future
            // producer with its own reason to author an identity, with no META_SPAWN
            // stamp still resolves exactly as before.
            let stamp = e.meta.get(META_SPAWN).filter(|s| !s.is_empty());
            if let Some(spawn) = stamp {
                u.episode = spawn.clone();
            }
            // Register this proposal's episode's rank the moment its FIRST event is
            // seen (spec 72: "a proposal whose episode is LATER, by log order of the
            // episodes' first events, supersedes"). Every `UnitProposed` this episode
            // ever emits marks its arrival, whether it goes on to the same-id fold path,
            // the ADD path, or is skipped outright - so the rank reflects the episode's
            // true first appearance, not just its surviving proposals'.
            let u_episode_rank = {
                let next = episode_order.len();
                *episode_order.entry(u.episode.clone()).or_insert(next)
            };
            if u.id.is_empty() {
                continue;
            }
            // By the stamp alone: `u.episode` falls back to the payload, which names no chooser.
            let run_at = RunAt::read_map(&u.run_at, stamp.map_or(PROPOSAL_CHOOSER, String::as_str));
            // Update-in-place on a same-id re-emit (spec 31 crit 1). A `UnitProposed`
            // whose id already names a stage is a REFINEMENT, never a second unit: FOLD
            // its re-emitted text, `needs` (with the hold [`with_gate_hold`] adds re-applied),
            // `run_at` and gates into that ONE stage instead of skipping. Before this, the
            // re-emit hit the `proposed.contains` short-circuit and was dropped, so a same-id
            // refine never "took" and the planner had to mint a NEW id, ADDING a second unit
            // per criterion - the rule-7 duplicate-ownership the loop could not clear.
            //
            // We fold ONLY when the id names an actual PROPOSED unit (already in
            // `proposed`) that this harvest holds neither integrated nor terminal. Two
            // guards, both load-bearing:
            //   - `proposed.contains(&u.id)`: a same-id proposal can only REFINE a unit
            //     that came from a prior `UnitProposed` this run. A collision with a
            //     RESERVED/infrastructure stage - the `plan`/`plan-critique` gate or a
            //     synthesized baseline, NONE of which are in `proposed` - must be skipped
            //     exactly as the pre-spec-31 `stages.contains_key -> continue` did: folding
            //     into the gate would clobber its fan-out hold (`with_gate_hold` adds
            //     nothing when the id IS the gate), and the add path below must never
            //     `stages.insert` over a reserved stage.
            //   - `!integrated && !terminal`: a late refinement never changes a unit whose
            //     work is over, nor one a wave of this process ran. A unit an earlier process
            //     started and did not end is in neither set, so this process's first harvest,
            //     run before any wave, takes its refine and the unit reads it when it is next
            //     entered. A unit a compensation clears re-enters at the choice harvested
            //     before the compensation: the next wave can admit it before any harvest runs,
            //     and a later refine reaches it only at a harvest that finds it in neither
            //     set. No harvest runs inside a wave, so none changes a unit while it runs.
            //
            // THE TEXT FOLD: the refine's text resolves exactly as a first proposal's does
            // ([`RunCtx::resolve_served_criterion`]; unmatched text stays raw, the add
            // path's genuinely-new sub-unit shape), and replaces the unit's coverage ONLY
            // when it resolves to the criterion the unit already serves. A RETARGET (text
            // resolving to a DIFFERENT criterion) keeps the unit's text and criterion: moving
            // `existing.coverage` WITHOUT also re-running the add path's baseline
            // re-supersession would orphan the vacated criterion (its baseline was already
            // removed) and double-own the new one - breaking the one-unit-per-criterion
            // invariant THIS criterion owns. The refused retarget records a `ScopeCreep`
            // signal, keyed on the refining event's log position so every later harvest and
            // a resume's cold fold record it once (the key carries no `/gate:`, so
            // [`unit_of_gate_key`] never reads it as a gate key). A refine with no text keeps
            // the unit's text.
            //
            // Re-folding on a later harvest is idempotent: it REPLACES `needs`, the text and
            // each agent's `run_at` entry with the same values (never appends), and the log's
            // later refine is folded last, so an identical event sequence rebuilds an identical
            // DAG.
            if stages.contains_key(&u.id) {
                if proposed.contains(&u.id)
                    && !integrated.contains(&u.id)
                    && !terminal.contains(&u.id)
                {
                    let refined_needs = with_gate_hold(u.needs, &u.id, hold.as_ref());
                    let refined_text = (!u.coverage.trim().is_empty()).then(|| {
                        self.resolve_served_criterion(&u.coverage, &u.criterion_id)
                            .unwrap_or_else(|| (String::new(), u.coverage.clone()))
                    });
                    if let Some(existing) = stages.get_mut(&u.id) {
                        existing.needs = refined_needs;
                        existing.run_at.lay_over(run_at);
                        match refined_text {
                            Some((served, text)) if served == existing.criterion_id => {
                                existing.coverage = text;
                            }
                            Some(_) => self.emit_keyed(
                                &format!("{}/refine-retarget#{}", u.id, e.position),
                                TYPE_SCOPE_CREEP,
                                json!({
                                    "unit": u.id,
                                    "reason": "same-id refine resolves to a criterion its unit does not serve; the unit keeps its text and criterion",
                                }),
                            )?,
                            None => {}
                        }
                        // GATE INHERITANCE (spec 103, decided): a same-id refine is one
                        // of the three ways a proposal reaches the DAG, so its own
                        // named gates (if any) are unioned onto the existing list too -
                        // never overwritten, never dropped. `existing.gates` already
                        // carries the template's list (stamped by the add path below on
                        // this unit's FIRST proposal), so unioning onto IT rather than
                        // a freshly-read template gate list preserves every earlier
                        // proposal's additions as well - monotonic growth only.
                        existing.gates = union_gates(&existing.gates, &u.gates);
                        // spec 72 round-2 REJECT fix (sdet-c1-refine-branch-never-
                        // restamps-episode / adv-u72c1-refine-staleness-order-
                        // independent-confirmed): without this, a stage refined in a
                        // LATER episode than the one that first added it kept its
                        // ORIGINAL, stale episode rank forever - so that SAME later
                        // episode's own genuinely-new sibling for the same criterion
                        // read it as "from an earlier episode" and wrongly reaped it,
                        // in either event order (episode_order is a pure function of
                        // first-seen log order, so no ordering within the call can
                        // rescue a stale stamp). THE SUPERSEDE RULE is unconditional on
                        // this point ("never a stage from its OWN episode, in any event
                        // order"), so the refining event's own episode must ride along
                        // with its needs. Guarded off a baseline (which carries no
                        // episode identity of its own - `st.baseline` is the always-
                        // earliest sentinel instead) for defense in depth; structurally
                        // unreachable today since a baseline's id is never in
                        // `proposed`, so this branch can never be entered for one.
                        if !existing.baseline {
                            existing.episode = u.episode.clone();
                        }
                    }
                }
                continue;
            }
            // Seen once already but not in the DAG (a prior scope-creep refusal, which
            // records its signal and adds no stage): keep skipping, never re-emit it.
            if proposed.contains(&u.id) {
                continue;
            }
            proposed.insert(u.id.clone());
            // Anti-fragmentation (§8): in a spec-driven run, a proposed unit with no
            // spec criterion is scope creep - refuse it and record the event, never
            // silently add it to the DAG.
            if !self.deps.criteria.is_empty() && u.coverage.trim().is_empty() {
                self.emit(
                    TYPE_SCOPE_CREEP,
                    json!({"unit": u.id, "reason": "proposed unit has no spec_criterion"}),
                )?;
                continue;
            }
            // Supersede the deterministic baseline (the duplication fix): the planner,
            // told to REFINE, re-proposes one unit per criterion - exactly the baselines
            // the conductor already synthesized. Without this, a criterion would get TWO
            // units doing the same work (the baseline AND the planner's unit), colliding
            // at integrate and doubling the work. So a planner unit that serves a
            // criterion SUPERSEDES that criterion's baseline: we remove the baseline so
            // the planner's unit replaces it (one unit per criterion).
            //
            // The match is on the STABLE ID the planner echoes (spec 18 §3.3), not on
            // re-normalized prose: a planner that PARAPHRASES or TRUNCATES a long
            // criterion it was told to copy verbatim used to produce a proposal that no
            // longer prose-matched its baseline, so both ran (the highest-risk failure).
            // With the id echoed, a paraphrase still resolves to its criterion. The
            // whitespace-normalized prose comparison is kept as a FALLBACK so a
            // hand-authored proposal (or an older planner) that copies the criterion
            // VERBATIM with no id still supersedes. We resolve the served criterion
            // against the run's CRITERIA (not the surviving baselines), so a real split
            // whose sibling already removed the shared baseline still resolves and is
            // never mis-flagged as genuinely-new.
            //
            // THE STAMP (spec 72): the resolved criterion's stable id, carried onto the
            // Stage this proposal becomes below. Stays empty (never participates in a
            // future supersede match, per the global constraint) unless `served`
            // resolves just below - an empty coverage or a genuinely-new unmatched
            // proposal never gets one, exactly like a non-baseline stage always has.
            let mut resolved_criterion_id = String::new();
            // Spec 103, criterion 2 (adv-u103c2-guard-blind-to-unmatched-subunit): set
            // ONLY in the unmatched-proposal branch just below, so
            // `assert_no_ungated_fanout_unit` can tell a genuinely-new sub-unit apart
            // from every other empty-`criterion_id` stage. See the field's own doc
            // comment on `Stage`.
            let mut unmatched_fanout_proposal = false;
            if !u.coverage.trim().is_empty() {
                // Resolve the served criterion through `resolve_served_criterion`: the
                // echoed stable id FIRST, then a whitespace-normalized prose fallback
                // (spec 18 §3.3). This is the ADD path: it both resolves coverage AND
                // supersedes the served criterion's baseline as one coupled step - the two
                // are inseparable, which is exactly why the same-id fold path above takes a
                // refine's text only on the criterion its unit already serves.
                let served = self.resolve_served_criterion(&u.coverage, &u.criterion_id);
                if let Some((criterion_id, coverage)) = served {
                    // Enforce ONE LIVE UNIT PER CRITERION (the dual-chain fix): remove
                    // every stage, neither integrated nor terminal, already serving this
                    // criterion FROM AN EARLIER EPISODE (spec 72, THE SUPERSEDE RULE) -
                    // the conductor-synthesized baseline AND any EARLIER planner unit for
                    // it - so this unit REPLACES whatever an earlier episode left owning
                    // the criterion. Removing only the baseline (the pre-spec-72 fix) let
                    // a SECOND planner unit, re-emitted with a new id after the baseline
                    // was already consumed by the first, be ADDED as a duplicate: an
                    // unwinnable dual-chain (two units per criterion) the plan-critique
                    // rejects on rule 7 and no later emission can undo.
                    //
                    // EARLIER, never merely "present": a baseline always counts as earlier
                    // than every episode (it predates the planner entirely, hence no
                    // episode rank of its own - `st.baseline` is the sentinel). A
                    // planner-added stage's owning episode is compared by RANK - the log
                    // order its first event was seen in THIS pass - against `u`'s own
                    // episode, so a SAME-episode stage (a real split, or this exact
                    // proposal seen again) is NEVER removed, in any event order (round 2's
                    // probe): `u_episode_rank`, not `<=`, keeps a stage's own rank from
                    // ever comparing less than itself. We GUARD on neither integrated nor
                    // terminal, so a unit a wave of this process ran, or whose work ended
                    // in a prior window, is never removed; matched by the stored criterion
                    // id. Removing ALL earlier owners (not just one) collapses even a
                    // pre-existing dual-chain to a single owner in one harvest.
                    let prior_owners: Vec<String> = stages
                        .iter()
                        .filter(|(name, st)| {
                            if integrated.contains(*name)
                                || terminal.contains(*name)
                                || st.criterion_id != criterion_id
                            {
                                return false;
                            }
                            if st.baseline {
                                return true;
                            }
                            // Consult the pre-pass FINAL episode for this id (never the
                            // mid-walk-mutated `st.episode`) so the answer is stable
                            // regardless of whether this id's own same-id refine has been
                            // walked yet in THIS pass (round-3 REJECT fix, see the
                            // `final_episode` pre-pass above). `st.episode` stays the
                            // fallback for defense in depth - unreachable for any real
                            // non-baseline stage, which is always seeded from a
                            // `UnitProposed` this same pre-pass also walked.
                            let owner_episode = final_episode.get(*name).unwrap_or(&st.episode);
                            // THE LEGACY TIER (spec 72 BACK-COMPAT, u72-resume-catchup-
                            // legacy): a stage whose owning proposal carried NO logged
                            // episode (the empty-string identity every pre-spec-72
                            // `UnitProposed` deserializes to) belongs to one implicit
                            // LEGACY episode, FIXED between the baseline and every
                            // identified episode - never ranked by first-occurrence like
                            // a real episode's `episode_order` rank. Two legacy owners
                            // are mutual siblings (neither supersedes the other); an
                            // identified (non-empty-episode) proposal supersedes ANY
                            // legacy owner unconditionally; and a legacy proposal never
                            // supersedes an identified owner. Comparing legacy by
                            // first-seen rank instead (the pre-spec-72-shape default,
                            // before this unit) reads correctly ONLY because production
                            // legacy events happen to predate every identified one in the
                            // log - a coincidence of chronology, not a guarantee - and
                            // gets a hand-authored or out-of-order history backwards (see
                            // `a_legacy_proposal_never_supersedes_an_identified_episodes_
                            // owner_even_when_logged_later`). Only once BOTH sides are
                            // identified does the rank comparison (unchanged from c1)
                            // decide who is earlier.
                            if owner_episode.is_empty() {
                                !u.episode.is_empty()
                            } else if u.episode.is_empty() {
                                false
                            } else {
                                let st_rank =
                                    *episode_order.get(owner_episode).unwrap_or(&usize::MAX);
                                st_rank < u_episode_rank
                            }
                        })
                        .map(|(name, _)| name.clone())
                        .collect();
                    for owner in prior_owners {
                        stages.remove(&owner);
                    }
                    // The superseding unit's coverage OPENS with the EXACT criterion text,
                    // so it grounds on and records the real criterion even when the planner
                    // paraphrased, and keeps whatever ownership sentence a split part
                    // carries past it, so two parts of one criterion never become twins
                    // and each part's contract names the half it owns ([`part_coverage`],
                    // applied by the resolution above).
                    u.coverage = coverage;
                    // THE STAMP (spec 72, outcome-level): carry the criterion's own
                    // stable id onto the stage this proposal becomes - not only a
                    // conductor-synthesized baseline gets one from here on. Without this
                    // a LATER episode's supersede scan above could only ever find a
                    // baseline (long superseded by the time a second episode replans),
                    // never a planner-added stage - exactly the defect spec 72's Problem
                    // describes and this unit's test pins.
                    resolved_criterion_id = criterion_id;
                } else if !self.deps.criteria.is_empty() {
                    // A proposal that maps to NO acceptance criterion is a genuinely-new
                    // sub-unit (a real split the planner intends). It STILL runs - the
                    // existing behavior for real splits - but is made LEGIBLE, not silent,
                    // by a visible `unmatched-proposal` signal recorded on the EXISTING
                    // decision surface (no new event type, per the global constraint), so
                    // the extra unit shows up in the current-blocker line (§4) instead of
                    // appearing unexplained.
                    //
                    // Stamp the positive marker (spec 103, criterion 2) so
                    // `assert_no_ungated_fanout_unit` can hold THIS stage to its fan-out
                    // template's gates without also catching the plan/plan-critique
                    // infrastructure or an unrelated authored stage, both of which share
                    // this same empty `criterion_id` but are never a fan-out proposal.
                    unmatched_fanout_proposal = true;
                    self.emit(
                        contextgraph::TYPE_DECISION_MADE,
                        json!({
                            "id": format!("unmatched-proposal:{}", u.id),
                            "summary": format!(
                                "unmatched-proposal: proposed unit {} maps to no baseline criterion id; running it as a genuinely-new sub-unit",
                                u.id
                            ),
                            "governs": [],
                        }),
                    )?;
                }
            }
            // Hold the fan-out behind the plan-critique gate (the resume-safety fix, spec
            // 10 done-when 1: ONLY an approve releases the wave). A conductor-synthesized
            // baseline inherits `[plan-critique, plan]` from the implement template, so it
            // is naturally held; a PLANNER-proposed unit's `needs` (`render_plan_protocol`) name
            // only sibling unit ids, NEVER the gate, so without this it would be scheduled
            // the moment `plan` integrates - and on a RESUME the pre-gate planning wave
            // fans it out BEFORE the gate renders (or replays) its verdict, implementing a
            // decomposition three reviews may reject. Give every proposed fan-out unit the
            // gate as a dependency so `ready_stages` holds it - in the pre-gate wave AND
            // the main loop - until the gate INTEGRATES (an adjudicator approve); a
            // terminal-but-unintegrated (escalated) or still-parked (mid-review) gate never
            // surfaces it. The single hold the baselines already carry, now uniform - and
            // the SAME `with_gate_hold` authority the same-id fold path re-applies, so a
            // refined re-emit stays held exactly as its first proposal was. With no gate wired
            // the hold is the planner's stage (spec 318): a relaunch folds the proposals of a
            // planner that has not finished, and none of them starts until it integrates.
            let needs = with_gate_hold(u.needs, &u.id, hold.as_ref());
            let id = u.id.clone();
            stages.insert(
                u.id.clone(),
                Stage {
                    name: u.id,
                    // A proposal naming no implementer (`agent` is optional on the wire) is
                    // implemented by the template's agent, as its baseline would be: an empty
                    // agent would run the unit's gates with no implementer spawn.
                    agent: if u.agent.is_empty() {
                        template.agent.clone()
                    } else {
                        u.agent
                    },
                    needs,
                    coverage: u.coverage,
                    // GATE INHERITANCE (spec 103, decided): the template's gates are
                    // the base for BOTH branches that reach this insert - a proposal
                    // that supersedes a baseline (`resolved_criterion_id` set above)
                    // and a genuinely-new unmatched sub-unit (left empty) - unioned
                    // with any the proposal itself names, never overwritten by them.
                    gates: union_gates(&template.gates, &u.gates),
                    criterion_id: resolved_criterion_id,
                    // Record the episode that proposed this stage (spec 72), so a LATER
                    // episode's own supersede scan can compare against it - the read half
                    // of the same rank this proposal was just ranked by above.
                    episode: u.episode,
                    unmatched_fanout_proposal,
                    run_at,
                    // The rest of the template's inherited shape (its `on_pass`,
                    // `partition`, `review`, `autonomy`, `speculation_width` and
                    // `max_retries`), on both branches, as a baseline carries it.
                    ..template.clone()
                },
            );
            // A LANDED CRITERION IS NOT BUILT AGAIN: a unit whose criterion an earlier run of
            // this spec already integrated reaches Integrated here, as it enters the DAG, with
            // no spawn, so its dependents are ready at once. Decided here, where a resumed step
            // and a fresh step both add the unit, so the two agree; a unit already terminal in
            // this run (landed by an earlier step, or built) is left as it stands.
            if !terminal.contains(&id) && self.land_if_landed(&stages[&id], &mut lifecycle)? {
                integrated.insert(id.clone());
                terminal.insert(id);
            }
        }
        // THE DAG IS RECORDED: this is the one place the DAG's membership
        // changes once the run built it (the template's removal and the baselines come before the
        // first call; the supersede removal and every added proposal happen above), so the units
        // it now holds, those of them that plan ([`planning_stages`]), what each needs landed
        // first ([`units_needed`]) and the gates that wait for the run's end
        // ([`deferred_gates`](RunCtx::deferred_gates)) are recorded here
        // whenever they differ from the latest record in the slice read at the start. Every key of `stages` is a stage the conductor starts as a unit, so
        // the record is what the run owes ([`ledger::RunState::owed`]). Comparing with the log
        // keeps a repeated harvest, a replay and a resume over an unchanged DAG from appending,
        // and lets a process that died before the emit leave its record to the next one's
        // catch-up harvest; an empty DAG equals the empty record no record means.
        let recorded = ledger::recorded_dag(&events).map_err(|e| Error(e.to_string()))?;
        // The template the run expanded is out of `stages`, and every criterion a stage serves is its.
        let template = first_stage_named(&self.cfg.workflow.stages, is_fan_out_template)
            .filter(|template| !stages.contains_key(template));
        let criteria = stages.values().map(|st| st.criterion_id.clone());
        let served: HashSet<String> = criteria.filter(|id| !id.is_empty()).collect();
        let fanout_criteria = template
            .map(|template| (template, served))
            .into_iter()
            .collect();
        let held = ledger::DagRecorded {
            needs: units_needed(stages, &fanout_criteria),
            deferred: self.deferred_gates(stages),
            ..ledger::DagRecorded::of(stages.keys(), planning_stages(stages))
        };
        if held != recorded {
            let body = serde_json::to_value(held).map_err(|e| Error(e.to_string()))?;
            self.emit(ledger::TYPE_DAG_RECORDED, body)?;
        }
        Ok(())
    }

    /// Resolve the acceptance criterion a proposal SERVES: match the planner-echoed
    /// stable id FIRST (spec 18 §3.3), then fall back to whitespace-normalized prose, so
    /// the id strictly takes precedence and a proposal that echoes a valid id never
    /// resolves to a different criterion whose text it happened to paste. Returns the
    /// served criterion's stable id and the coverage the proposal carries for it - the
    /// EXACT criterion text plus any ownership sentence past it ([`part_coverage`]) - or
    /// `None` when the proposal maps to no criterion (an empty coverage, or a
    /// genuinely-new split the planner intends).
    ///
    /// The criteria are DISPLAYED to the planner as `- [<id>] <text>` (`plan_protocol`),
    /// so a planner that echoes "the id shown next to that criterion" naturally copies
    /// the surrounding display brackets and emits `[c<pos>-<hex>]` while the baseline
    /// stores the UN-bracketed id; [`served_criterion`] strips the brackets so a
    /// compliant echo (either form) resolves. The prose fallback keeps a hand-authored
    /// proposal (or an older planner) that copies a criterion VERBATIM with no id working:
    /// it resolves to the longest criterion the text opens with ([`criterion_remainder`]),
    /// so a split part carrying its ownership sentence past the criterion still resolves.
    ///
    /// This is the ONE resolution authority for both of `harvest_proposed`'s paths. The
    /// ADD path resolves a proposal's coverage AND supersedes the served criterion's
    /// baseline as one coupled step. The same-id fold path (spec 31) resolves a refine's
    /// text the same way but takes it only when it resolves to the criterion the unit
    /// already serves: a retarget without that paired re-supersession would orphan the
    /// vacated criterion and double-own the retarget target.
    pub(super) fn resolve_served_criterion(
        &self,
        coverage: &str,
        criterion_id: &str,
    ) -> Option<(String, String)> {
        let at = served_criterion(&self.deps.criteria, coverage, criterion_id)?;
        let criterion = &self.deps.criteria[at];
        Some((
            criterion_stable_id(at + 1, criterion),
            part_coverage(criterion, coverage),
        ))
    }
}

/// The coverage a proposal that resolved to `criterion` carries: the exact criterion text,
/// followed after a blank line by whatever `proposed` carries past it when `proposed` opens
/// with the criterion ([`criterion_remainder`]) - a split part's ownership sentence. A
/// verbatim copy, a paraphrase or a truncation carries the exact criterion alone. The one
/// authority for a proposal's coverage text, so every part of a split stays distinct while
/// the criterion stays the prefix every reader grounds and matches on.
pub(super) fn part_coverage(criterion: &str, proposed: &str) -> String {
    match criterion_remainder(criterion, proposed) {
        Some(rest) if !rest.is_empty() => format!("{criterion}\n\n{rest}"),
        _ => criterion.to_string(),
    }
}
