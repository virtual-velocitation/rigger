use super::{
    fault_text, fill, gate, is_parked, ledger, spawn, store_fault, strip_failure_marker,
    unit_status_marks, worktree, Error, Event, History, AUTHOR_HANDOVER_LINE, DEGENERATE_MARKER,
    EMIT_REFUSED_MARKER, INTERRUPTED_MARKER, META_SPAWN, REFUSED_RECORD_NOTE, STORE_FAULT_MARKER,
    STREAM,
};

/// Whether `e` carries the host's [`INTERRUPTED_MARKER`]: a launch the host closed `interrupted`,
/// which the held-run decorator relaunches on the mark alone.
pub(crate) fn is_interrupted(e: &Error) -> bool {
    carries_marker(e, INTERRUPTED_MARKER)
}

/// Whether `e` carries [`STORE_FAULT_MARKER`]: a store read that failed before the spawn
/// launched, an infra fault the held-run decorator records no result for and the conflict
/// resolver retries as a [`spawn_crash`] on the mark alone.
pub(crate) fn is_store_fault(e: &Error) -> bool {
    carries_marker(e, STORE_FAULT_MARKER)
}

/// Whether `e` carries the sentinel `marker` ([`PARKED_MARKER`](rigger_domain::agent::PARKED_MARKER),
/// [`DEGENERATE_MARKER`], [`MISMATCH_MARKER`], [`PLAN_LANDING_MARKER`],
/// [`LAND_REFUSED_MARKER`], [`PROBE_FAULT_MARKER`] or [`GIT_STEP_MARKER`], each a halt's signal,
/// [`EMIT_REFUSED_MARKER`], the emit guard's
/// refusal of a record the spawn emitted, [`INTERRUPTED_MARKER`], the host's interrupted
/// close, or [`STORE_FAULT_MARKER`], a store read failing before the launch) rather than a plain
/// spawn or stage failure. Robust to
/// the conductor's own `format!("... {}", e.0)` wrapping at every call site, since each marker
/// survives as a substring.
pub(super) fn carries_marker(e: &Error, marker: &str) -> bool {
    e.0.contains(marker)
}

/// The error `message` travels as, marked with the sentinel `marker` that [`carries_marker`]
/// reads back: the one spelling [`spawn_crash`] and [`probe_fault_halt`] build their errors
/// with.
pub(super) fn marked(marker: &str, message: impl std::fmt::Display) -> Error {
    Error(format!("{marker}{message}"))
}

/// The refusal a spawn re-run after the emit guard refused a record it emitted is told: the
/// refusal its previous run's error named, kept by [`RefusedRecord::reruns`] and filled after the
/// role's prompt into [`REFUSED_RECORD_NOTE`] by [`RefusedRecord::task`], so the author reads why
/// its record did not land. Empty until a refusal, and set once: a second refusal reaches the
/// role's own failure handling instead of a further re-run.
#[derive(Default)]
pub(super) struct RefusedRecord(Option<String>);

impl RefusedRecord {
    /// Whether the spawn that failed with `e` re-runs once: `e` is the emit guard's refusal
    /// ([`EMIT_REFUSED_MARKER`]), none came before it in this spawn's runs, and `retry_left` says
    /// the caller's retry window holds an id for the re-run. A `true` keeps the refusal for the
    /// re-run's prompt.
    pub(super) fn reruns(&mut self, e: &Error, retry_left: bool) -> bool {
        let rerun = self.0.is_none() && retry_left && carries_marker(e, EMIT_REFUSED_MARKER);
        if rerun {
            self.0 = Some(strip_failure_marker(e).trim_end_matches('.').to_string());
        }
        rerun
    }

    /// `prompt`, followed by the refusal note ([`REFUSED_RECORD_NOTE`]) once a refusal is kept.
    pub(super) fn task<'p>(&self, prompt: &'p str) -> std::borrow::Cow<'p, str> {
        match &self.0 {
            Some(refusal) => fill(
                REFUSED_RECORD_NOTE,
                &[("prompt", prompt), ("refusal", refusal)],
            )
            .into(),
            None => prompt.into(),
        }
    }
}

/// Run `spawn` at the first id of `retries`, and once more at the next when the emit guard
/// refused a record it emitted ([`RefusedRecord::reruns`]), handing each run the note its
/// prompt carries. Every other outcome, and a refusal past that one re-run or past the window,
/// returns as the spawn gave it, still marked, to the caller's own failure handling.
pub(super) fn rerun_once_on_refusal<T>(
    retries: std::ops::RangeInclusive<u32>,
    mut spawn: impl FnMut(u32, &RefusedRecord) -> Result<T, Error>,
) -> Result<T, Error> {
    let (mut retry, last) = (*retries.start(), *retries.end());
    let mut refused = RefusedRecord::default();
    loop {
        match spawn(retry, &refused) {
            Err(e) if refused.reruns(&e, retry < last) => retry += 1,
            outcome => return outcome,
        }
    }
}

/// Which LOUD spawn-level signal [`spawn_halt`] constructs for a refused or faulted
/// spawn of `tier` (the refused review tier, or `"planner"`/`"implementer"`) and `agent`
/// in `stage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpawnHalt {
    /// The LOUD-HALT error a GATING spawn returns when its result carries NO verdict line
    /// yet it emitted an approve-shaped verdict via `rigger_emit` during the spawn (spec 18,
    /// unit 3). This BACKSTOPS a persona that passed the static lint (spec 18, unit 1) but
    /// still returned no result-channel verdict: the integration gate reads ONLY the result
    /// channel ([`verdict_approves`](rigger_domain::review::verdict_approves)), so folding this empty verdict as a reject would
    /// remediate a unit the reviewer actually APPROVED, until it escalated - the silent
    /// stall this unit exists to make loud. Instead the run HARD-ERRORS with the
    /// SPEC-pinned result-channel fix, naming the dead gate (`tier`/`agent`/`stage`).
    ///
    /// The diagnostic use of events (the emitted approve EXPLAINS the empty verdict) while
    /// the result channel still DECIDES: the message is raised only when both hold. It
    /// carries [`MISMATCH_MARKER`] so the wave/gate route it through the no-lesson arm, and
    /// like the degenerate halt it charges the unit NO remediation attempt (no `UnitFailed`,
    /// no `UnitEscalated`) - the fault is the persona, not the unit under review.
    VerdictChannelMismatch,
}

/// Construct the [`SpawnHalt`] signal `kind` for `agent`'s `tier` spawn in `stage`.
pub(super) fn spawn_halt(kind: SpawnHalt, stage: &str, tier: &str, agent: &str) -> Error {
    match kind {
        SpawnHalt::VerdictChannelMismatch => Error(format!(
            "{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?} returned NO verdict line on its result \
             output, yet emitted an approve-shaped verdict via rigger_emit during the spawn: the gate \
             reads the result channel, not emitted events; end your output with the verdict line (e.g. \
             {{\"verdict\":\"approve\"}}). The run halts and the unit is NOT charged a remediation \
             attempt - a gating persona that records its verdict only as an emitted event is a \
             configuration fault, not a reject. Fix the {agent:?} persona to end its output with the \
             verdict line, then re-run."
        )),
    }
}

/// Whether `e` is a park (a driver's unrecorded frontier, [`is_parked`]) OR the emit guard's
/// refusal of a record the spawn emitted ([`EMIT_REFUSED_MARKER`]), as opposed to any other spawn
/// failure: both are what the SDET author's spawn site surfaces and the held-run decorator hands
/// to the conductor unchanged with no result recorded, and two of the three errors the conflict
/// resolver propagates where any other spends its round (the third, a store fault, as a
/// [`spawn_crash`]). One predicate, so every such site reads the disjunct from ONE place.
pub(crate) fn is_parked_or_refused(e: &Error) -> bool {
    is_parked(e) || carries_marker(e, EMIT_REFUSED_MARKER)
}

/// The sentinel a runtime verdict-channel-mismatch HALT (spec 18, unit 3) - or a gating
/// reviewer's second verdict-less result ([`verdictless_reviewer`](super::verdictless_reviewer)) - embeds in its
/// error so [`run_wave`](super::RunCtx::run_wave) recognizes it through its own error wrapping and
/// routes it through its halt arm over [`HALT_MARKERS`] - like [`DEGENERATE_MARKER`] it uses
/// control characters no real error text carries. That arm propagates the loud halt but emits
/// NO per-unit lesson: the fault is the OPERATOR's gating persona (it records its verdict only
/// as an event), not the unit under review, so a lesson there would misattribute it. The marker
/// is STRIPPED before the message surfaces ([`without_halt_markers`]), so the operator's fix
/// stays clean.
pub(super) const MISMATCH_MARKER: &str = "\u{1}rigger:verdict-channel-mismatch\u{1}";

/// The sentinel a hard PLAN-STAGE-COMMIT-LANDING failure
/// ([`RunCtx::integrate_plan_commits`](super::RunCtx::integrate_plan_commits), spec 88 criterion 4) embeds in its error so
/// [`run_wave`](super::RunCtx::run_wave) recognizes it through its own error wrapping and
/// routes it through a DEDICATED arm - like [`DEGENERATE_MARKER`] and
/// [`MISMATCH_MARKER`] it uses control characters no real error text carries.
/// `integrate_plan_commits` performs GIT PLUMBING directly (it is not a spawn): every
/// hard Err it can produce - a `record_plan_intent`/`record_plan_landed` store-append
/// failure, a `find_landed_by_patch_id`/`patch_id_of` subprocess failure, an
/// unresolvable leftover cherry-pick state, or any other git-level surprise - is a
/// CONDUCTOR-SIDE infrastructure fault around landing the producer's own commits,
/// never a defect in the unit's own code or tests (adv-u88c4-r7-plan-commit-errors-
/// still-carry-no-infra-fault-marker - the SAME structural gap named at round 2
/// (adv-u88c4-crash-resume-halts-the-whole-run-not-just-the-stage) and round 4
/// (adv-u88c4-r4-cherry-pick-in-progress-marker-survives-a-crash-mid-skip-loop),
/// never closed by three successive git-level-only fixes to the TRIGGER while the
/// missing marker itself went unaddressed). Routed exactly like the degenerate-
/// reviewer and verdict-channel-mismatch halts: the dedicated arm propagates the
/// loud halt but emits NO per-unit lesson (a lesson there would misattribute a
/// conductor/git-plumbing fault to the producer unit under review) and charges the
/// unit no remediation attempt (no `UnitFailed`, no `UnitEscalated`).
pub(super) const PLAN_LANDING_MARKER: &str = "\u{1}rigger:plan-landing-failed\u{1}";

/// Wrap `e` - any hard Err out of [`RunCtx::integrate_plan_commits`](super::RunCtx::integrate_plan_commits)'s own body -
/// with the [`PLAN_LANDING_MARKER`] naming `unit`, so [`carries_marker`] (with [`PLAN_LANDING_MARKER`])
/// recognizes it through the conductor's own error wrapping (the `?` at its one
/// call site, conductor.rs `run_single_stage`). Wrapping ONCE at this single
/// boundary - rather than annotating each of the function's several internal `?`
/// sites individually - is what guarantees every current AND future internal
/// failure path carries the marker, with no site left un-wrapped by omission.
pub(super) fn plan_landing_failed(unit: &str, e: Error) -> Error {
    Error(fault_text(
        format!(
            "{PLAN_LANDING_MARKER}unit {unit:?}: landing its plan-stage commits onto the run \
             branch failed"
        ),
        e.0,
    ))
}

/// The sentinel a LAND-REFUSED-FOR-LOCAL-CHANGES failure ([`RunCtx::land_refused`](super::RunCtx::land_refused), spec 103
/// criterion 8: A REFUSED LANDING NAMES ITS PATHS) embeds in its error so
/// [`run_wave`](super::RunCtx::run_wave) recognizes it through its own error wrapping and routes it
/// through a DEDICATED arm - like [`DEGENERATE_MARKER`], [`MISMATCH_MARKER`] and
/// [`PLAN_LANDING_MARKER`] it uses control characters no real error text carries.
/// `Worktree::land`'s `LandOutcome::Blocked` means `git merge --ff-only` in the RUN
/// checkout refused because local content (untracked, or a tracked file dirtied but never
/// committed) sits at one of the landed paths - a CONDUCTOR-SIDE fault around the run
/// checkout's own local state, never a defect in the unit's own code: its branch is
/// untouched and still fast-forwardable the moment the blocking paths are cleared. Routed
/// exactly like the other conductor-side infra faults: the dedicated arm propagates the loud
/// halt but emits NO per-unit lesson of its own (the specific, path-naming lesson is already
/// recorded by [`RunCtx::land_refused`](super::RunCtx::land_refused) itself, before this marker is even minted) and
/// charges the unit no remediation attempt (no `UnitFailed`, no `UnitEscalated`). The drive it
/// ends holds the run for the orchestrator ([`held_on_a_fault`](super::held_on_a_fault)).
pub(super) const LAND_REFUSED_MARKER: &str = "\u{1}rigger:land-refused\u{1}";

/// The halt [`RunCtx::land_refused`](super::RunCtx::land_refused) returns once its lesson is recorded: `unit`'s landing was
/// refused for the local changes at `paths`, marked with [`LAND_REFUSED_MARKER`].
pub(super) fn landing_refused(unit: &str, paths: &[String]) -> Error {
    Error(format!(
        "{LAND_REFUSED_MARKER}unit {unit:?}: landing refused for local changes at {}",
        paths.join(", ")
    ))
}

/// The sentinel a FAILED GUARD PROBE embeds in its error (spec 121 criterion 19): a gate's
/// requested shared-cache guard failed its probe, or no slot of its build budget can ever be
/// locked, so the runner returned a [`gate::ProbeFault`] and ran nothing. A local filesystem answer that no wait and no rerun
/// changes, only the operator's fix, so it is a halt over [`HALT_MARKERS`], never the F3
/// infra rerun and never the self-retrying hold: the hold it leaves is the conductor's fault hold,
/// which no probe ends ([`held_on_a_fault`](super::held_on_a_fault)).
pub(super) const PROBE_FAULT_MARKER: &str = "\u{1}rigger:probe-fault\u{1}";

/// The error a gate runner's [`gate::ProbeFault`] travels as: its text, which names the path,
/// the OS error and the operator's fix, marked with [`PROBE_FAULT_MARKER`].
pub(super) fn probe_fault_halt(fault: gate::ProbeFault) -> Error {
    marked(PROBE_FAULT_MARKER, fault)
}

/// The sentinel a CONDUCTOR FAULT in a git step embeds in its error ([`git_step`]): a lifecycle
/// step on a unit's worktree or branch failed (git refused or could not answer it), or git did
/// not answer a content step at all (it could not start, a signal ended it, it died), so the
/// stage cannot go on. The conductor or a person caused it, the unit cannot fix it, and no
/// further attempt changes it, so it is a halt over [`HALT_MARKERS`]: no lesson names the unit,
/// it is charged no attempt, and the run is held ([`held_on_a_fault`](super::held_on_a_fault)).
pub(super) const GIT_STEP_MARKER: &str = "\u{1}rigger:git-step\u{1}";

/// THE CONDUCTOR'S GIT STEP: `step`, the result of a fallible git step the conductor takes on a
/// unit's branch or worktree, or on the run branch it lands one on, classed by what caused its
/// failure. A worktree result reaches a conductor error only through here: the agent interface's
/// `Error` has no conversion from either worktree error, so a step taken outside this helper does
/// not compile. A teardown that discards its result (`let _ =`) takes no step that can halt.
///
/// A LIFECYCLE step answers a plain [`worktree::Error`], and every failure of one is a conductor
/// fault, marked with [`GIT_STEP_MARKER`]: making, re-asserting and discarding a worktree
/// ([`Trees::create`](rigger_domain::worktree::Trees::create), [`UnitTree::ensure_present`](rigger_domain::worktree::UnitTree::ensure_present), [`Trees::discard`](rigger_domain::worktree::Trees::discard)); reading a
/// branch's tip, its ancestry or its work ([`History::branch_tip`], [`History::in_history`],
/// [`History::branch_has_work`]); seeding, rolling back and deleting a branch
/// ([`Trees::create_branch`](rigger_domain::worktree::Trees::create_branch), [`UnitTree::reset_branch_to`](rigger_domain::worktree::UnitTree::reset_branch_to),
/// [`UnitTree::restore_reviewed_sha`](rigger_domain::worktree::UnitTree::restore_reviewed_sha), [`Trees::delete_branch`](rigger_domain::worktree::Trees::delete_branch)); reading what a unit changed
/// ([`UnitTree::left_changed`](rigger_domain::worktree::UnitTree::left_changed), [`UnitTree::committed_since_base`](rigger_domain::worktree::UnitTree::committed_since_base),
/// [`UnitTree::commits_since_base`](rigger_domain::worktree::UnitTree::commits_since_base), [`History::diff_names`], [`UnitTree::landed_as`](rigger_domain::worktree::UnitTree::landed_as)); reading the
/// tracked changes a driver gate left ([`History::tracked_changes`],
/// [`GateStart::refusal`](super::GateStart::refusal)); and the run branch's own moves through
/// [`RunCtx::moving_the_run_branch`](super::RunCtx::moving_the_run_branch) ([`UnitTree::land`](rigger_domain::worktree::UnitTree::land),
/// [`Trees::revert_on_base`](rigger_domain::worktree::Trees::revert_on_base), [`Trees::roll_back`](rigger_domain::worktree::Trees::roll_back)).
///
/// A CONTENT step answers a [`worktree::StepError`]: the checkpoint commit
/// ([`UnitTree::commit_checkpoint`](rigger_domain::worktree::UnitTree::commit_checkpoint)), the merge of the run branch into the unit's worktree
/// ([`UnitTree::merge_into_worktree`](rigger_domain::worktree::UnitTree::merge_into_worktree), [`UnitTree::accept_incoming`](rigger_domain::worktree::UnitTree::accept_incoming)) and a plan-stage landing's
/// cherry-pick ([`UnitTree::pick_onto_run_branch`](rigger_domain::worktree::UnitTree::pick_onto_run_branch)). Its [`StepError::Refused`] is the
/// unit's own work in the way - a hook refusing the commit, a merge refused over the tree's
/// changes, conflict-marker text, a cherry-pick left in progress - and travels as the stage's
/// failure marked with [`CONTENT_REFUSAL_MARKER`]: a unit's stage charges it to the attempt it
/// ended ([`RunCtx::charge_refused_work`](super::RunCtx::charge_refused_work)), a plan landing's halt carries it, and every other
/// stage, and a step on the operator's regenerable paths ([`on_regenerable_paths`]), records it
/// as the base does (a lesson naming the unit from the wave's generic arm); the drive it ends
/// holds the run for the orchestrator ([`held_on_a_fault`](super::held_on_a_fault)). Its
/// [`StepError::Unanswered`] is git not answering, a conductor fault like any lifecycle failure.
///
/// [`StepError::Refused`]: worktree::StepError::Refused
/// [`StepError::Unanswered`]: worktree::StepError::Unanswered
pub(super) fn git_step<T, E: Into<worktree::StepError>>(step: Result<T, E>) -> Result<T, Error> {
    step.map_err(|e| match e.into() {
        worktree::StepError::Unanswered(fault) => marked(GIT_STEP_MARKER, fault),
        refused => marked(CONTENT_REFUSAL_MARKER, refused),
    })
}

/// The branch the checkout at `repo` holds, `None` for a repo-less run or a detached HEAD; a
/// HEAD git cannot read is a git step's halt ([`git_step`]).
pub(super) fn checkout_branch(trees: &dyn History, repo: &str) -> Result<Option<String>, Error> {
    if repo.is_empty() {
        return Ok(None);
    }
    git_step(trees.current_branch(repo))
}

/// The sentinel a CONTENT STEP'S REFUSAL embeds in its error ([`git_step`]): git refused a step
/// the unit's own work stands in (a checkpoint commit, the merge of the run branch into its
/// worktree), or rigger's own guard refused it before git ran. A unit's stage that ends on it,
/// with no halt marker beside it, is charged the attempt it ended and retried
/// ([`RunCtx::charge_refused_work`](super::RunCtx::charge_refused_work)); no reader sees it ([`without_halt_markers`]).
pub(super) const CONTENT_REFUSAL_MARKER: &str = "\u{1}rigger:content-refusal\u{1}";

/// The sentinel the error of a unit charged for a content step's refusal carries
/// ([`RunCtx::charge_refused_work`](super::RunCtx::charge_refused_work)): the drive it ends holds the run on
/// [`UNIT_WORK_REFUSED`](rigger_domain::agent::UNIT_WORK_REFUSED), whose release retries the
/// unit ([`held_on_a_fault`](super::held_on_a_fault)).
pub(super) const UNIT_RETRY_MARKER: &str = "\u{1}rigger:unit-retry\u{1}";

/// `text` without the [`CONTENT_REFUSAL_MARKER`] and the [`UNIT_RETRY_MARKER`]: what a lesson
/// and the operator read.
pub(super) fn without_refusal_markers(text: &str) -> String {
    text.replace(CONTENT_REFUSAL_MARKER, "")
        .replace(UNIT_RETRY_MARKER, "")
}

/// A content step on the operator's REGENERABLE paths (`workflow.regenerate`): the placeholder
/// resolution of a conflicted one ([`UnitTree::accept_incoming`](rigger_domain::worktree::UnitTree::accept_incoming)) and the commit of the
/// regenerated tree. Each handles the operator's generated output by the conductor's own rule,
/// a catch-up commit even after the unit's work has landed, so another attempt of the unit
/// cannot change what refused it: its refusal is no attempt of the unit's, and holds the run
/// uncharged, its lesson kept.
pub(super) fn on_regenerable_paths<T>(step: Result<T, Error>) -> Result<T, Error> {
    step.map_err(|e| Error(without_refusal_markers(&e.0)))
}

/// Whether `e` is a content step's refusal of a unit's own work and nothing else: it carries the
/// [`CONTENT_REFUSAL_MARKER`] and no halt wraps it (a plan landing's, which holds the run
/// uncharged).
pub(super) fn refused_unit_work(e: &Error) -> bool {
    carries_marker(e, CONTENT_REFUSAL_MARKER) && !HALT_MARKERS.iter().any(|m| carries_marker(e, m))
}

/// Git's refusal `e` ([`refused_unit_work`]) as a failure record carries it: every marker
/// stripped, so the next prompt reads git's own words.
pub(super) fn refusal_text(e: &Error) -> String {
    without_halt_markers(Error(strip_failure_marker(e))).0
}

/// The halt sentinels [`run_wave`](super::RunCtx::run_wave) routes through its ONE no-lesson halt arm:
/// each marks an infrastructure or configuration fault that halts the step loudly, with the
/// marker stripped from the operator's message, while charging the unit no attempt (no
/// `UnitFailed`, no `UnitEscalated`) and recording no per-unit lesson that would misattribute
/// the fault to the unit. A new halt joins this list; it never grows an arm of its own.
pub(super) const HALT_MARKERS: [&str; 8] = [
    DEGENERATE_MARKER,
    MISMATCH_MARKER,
    PLAN_LANDING_MARKER,
    LAND_REFUSED_MARKER,
    INFRA_MARKER,
    PROBE_FAULT_MARKER,
    GIT_STEP_MARKER,
    SPAWN_CRASH_MARKER,
];

/// `e` with every [`HALT_MARKERS`] sentinel stripped, and the refusal markers a halt can wrap
/// ([`without_refusal_markers`]): the operator's message a halt reaches `conductor::run`'s caller
/// with, from the wave's halt arm, the deferred gates and the run's fault hold
/// ([`held_on_a_fault`](super::held_on_a_fault)) alike.
pub(super) fn without_halt_markers(e: Error) -> Error {
    Error(without_refusal_markers(
        &HALT_MARKERS.iter().fold(e.0, |msg, m| msg.replace(m, "")),
    ))
}

/// The sentinel an INFRA HALT embeds in its error so [`run_wave`](super::RunCtx::run_wave) routes it
/// through its halt arm over [`HALT_MARKERS`]: a fault of the infrastructure the unit's stage
/// runs on, which no attempt of the unit caused, so the step halts loudly with no lesson naming
/// the unit and no attempt charged. A unit's stage that failed on infrastructure more times
/// than the taxonomy's infra limit allows ([`failure::Taxonomy::infra_limit`](rigger_domain::failure::Taxonomy::infra_limit), F3) carries it,
/// and so does every [`infra_fault`].
pub(super) const INFRA_MARKER: &str = "\u{1}rigger:infra-halt\u{1}";

/// `fault` as an infra halt ([`INFRA_MARKER`]): the isolation guard refusing a reviewer's or a
/// conflict resolver's working directory, the run branch moving under every landing pass, or
/// the store failing a read or a write of the run, or holding a record of it the run cannot
/// read. Its text, the marker stripped, is the text the fault had unmarked, so the run's fault
/// hold reads the same detail.
pub(super) fn infra_fault(fault: impl std::fmt::Display) -> Error {
    marked(INFRA_MARKER, fault)
}

/// The [`infra_fault`] an append of the run's keyed events returns when it wrote `lost` fewer of
/// them than the `handed` it was handed ([`RunCtx::emit_keyed_together`](super::RunCtx::emit_keyed_together)).
pub(super) fn keyed_events_lost(lost: usize, handed: usize) -> Error {
    infra_fault(fault_text(
        format!("an append of this run's keyed events on {STREAM:?} recorded only some of them"),
        format!("{lost} of the {handed} it was handed were not recorded"),
    ))
}

/// The sentinel a sdet-author or review-tier spawn crash embeds in its error: a spawn error that
/// is no park and no refused record (and, for the sdet-author, its opts
/// guard's error too), or a review round whose window ends with a recorded spawn error among its
/// spawns ([`RunCtx::run_reviewer`](super::RunCtx::run_reviewer)). The single lane ([`RunCtx::run_single_stage`](super::RunCtx::run_single_stage)) reads it through
/// [`infra_crash`] as an outage of the unit's stage and reruns the stage uncharged under the F3
/// infra retry ([`CAUSE_INFRA_SPAWN`]), as it does an implementer crash. A conflict-resolver round
/// a store fault ended before its launch returns it too, and the single lane's integrate doors
/// ([`RunCtx::integrate_under_infra_retry`](super::RunCtx::integrate_under_infra_retry)) rerun the merge under the same retry. A speculation
/// candidate's sdet-author crash loses the lane ([`LaneError::Failed`](super::LaneError::Failed)), as a crashed author's
/// does, unless a store fault ended it before its launch, whose mark the crash keeps
/// ([`spawn_crash_of`]), so the drive ends on it, held ([`LaneError::Fault`](super::LaneError::Fault)). Every other caller
/// (a standalone review stage, the plan-critique gate) has no infra retry, so the crash reaches
/// the wave or the run as a halt over [`HALT_MARKERS`]: an outage of the spawn, never the unit's
/// work, so no lesson names the unit, and the marker is stripped from the operator's message.
pub(super) const SPAWN_CRASH_MARKER: &str = "\u{1}rigger:spawn-crashed\u{1}";

/// The error a sdet-author or review-tier spawn crash returns: `message` marked with
/// [`SPAWN_CRASH_MARKER`], every halt marker inside it stripped, so a crash's text (the F3
/// evidence the single lane records, an operator's message) carries none: the sdet-author's
/// crash may wrap its opts guard's [`infra_fault`].
pub(super) fn spawn_crash(message: String) -> Error {
    marked(SPAWN_CRASH_MARKER, without_halt_markers(Error(message)).0)
}

/// The stage error `who`'s spawn error `e` in stage `stage` reads as, its failure class stripped:
/// the sdet author's, a review tier's or the conflict resolver's. The stage and `who` are its
/// first line, the error's own words (an exit status, a signal, a stream's last words) below.
pub(super) fn spawn_failed(stage: &str, who: &str, e: &Error) -> String {
    fault_text(
        format!("stage {stage:?} {who} failed"),
        strip_failure_marker(e),
    )
}

/// The [`spawn_crash`] `who`'s spawn error `e` in stage `stage` returns ([`spawn_failed`]): the
/// sdet author's or the conflict resolver's. One a store fault ended before its launch
/// ([`is_store_fault`]) keeps that mark ahead of the crash's, so a caller with no infra retry,
/// a speculation lane, holds the run on it as the fault no lane made it is.
pub(super) fn spawn_crash_of(stage: &str, who: &str, e: &Error) -> Error {
    let crash = spawn_crash(spawn_failed(stage, who, e));
    if is_store_fault(e) {
        store_fault(crash)
    } else {
        crash
    }
}

/// A sdet seam or review result split for the single lane: `Ok(Err(crash))` when it carries the
/// [`SPAWN_CRASH_MARKER`], `crash` its message with that marker and a store fault's
/// ([`spawn_crash_of`]) stripped so the F3 evidence names it, and every other result as it was.
pub(super) fn infra_crash<T>(r: Result<T, Error>) -> Result<Result<T, String>, Error> {
    match r {
        Err(e) if carries_marker(&e, SPAWN_CRASH_MARKER) => Ok(Err(strip_failure_marker(&Error(
            e.0.replace(SPAWN_CRASH_MARKER, ""),
        )))),
        r => r.map(Ok),
    }
}

/// The `UnitStatus` token of an infra RERUN mark (F3): a unit's stage failed on
/// infrastructure at `(attempt, ordinal)` and was not charged. Keyed by [`infra_mark_key`].
/// Like [`STATUS_REVIEW_ROUND_START`](rigger_domain::ledger::STATUS_REVIEW_ROUND_START) it is deliberately NOT a [`ledger::Status`] variant, so
/// the ledger fold keeps the unit's lifecycle status and only merges the mark's evidence;
/// the count of these marks at the unit's attempt is the next rerun's retry ordinal
/// ([`InfraRetries::recorded`]).
pub(super) const STATUS_INFRA_RETRY: &str = "infra-retry";

/// The `UnitStatus` token of an INFRA HALT mark (F3): the infra rerun at `(attempt, ordinal)`
/// reached the taxonomy's infra limit and the step halted. Not a [`ledger::Status`] variant,
/// exactly like [`STATUS_INFRA_RETRY`].
pub(super) const STATUS_INFRA_HALT: &str = "infra-halt";

/// The replay key of an infra mark ([`STATUS_INFRA_RETRY`] / [`STATUS_INFRA_HALT`]) for the
/// stage run of `unit` at `attempt` under retry `ordinal`, so a re-step re-appends it once.
pub(super) fn infra_mark_key(unit: &str, status: &str, attempt: u32, ordinal: u32) -> String {
    format!("{unit}/{status}#{attempt}~{ordinal}")
}

/// The halt error a unit's stage returns once its infra reruns reach the taxonomy's infra
/// limit (F3): it carries [`INFRA_MARKER`] for [`run_wave`](super::RunCtx::run_wave)'s halt arm and,
/// once the marker is stripped, reads `infra: ` and the unit, the cause and the attempt, the
/// last outage's `evidence` below.
pub(super) fn infra_halt(unit: &str, attempt: u32, cause: &str, evidence: &str) -> Error {
    Error(fault_text(
        format!(
            "{INFRA_MARKER}infra: unit {unit:?} failed on infrastructure ({cause}) at attempt \
             {attempt} past the failure taxonomy's infra limit, so the step halts and the unit is \
             charged no attempt; fix the outage and re-run - the unit resumes at the same attempt \
             with a fresh bound"
        ),
        evidence,
    ))
}

/// The halt error a unit's stage returns once its infra reruns reach the taxonomy's infra limit
/// on an author's missed handover ([`CAUSE_INFRA_HANDOVER`]): [`infra_halt`]'s shape, naming what
/// a handover is, how many `misses` the bound counted, and what the infra-retry marks hold to tell a
/// refused tool call from a session that stopped or printed a last line of its own, and either from an
/// account refused for what its writer had not been told.
pub(super) fn handover_halt(unit: &str, attempt: u32, misses: u32, evidence: &str) -> Error {
    let times = if misses == 1 { "time" } else { "times" };
    Error(fault_text(
        format!(
            "{INFRA_MARKER}infra: unit {unit:?}'s author session ended without its hand-over line \
             ({AUTHOR_HANDOVER_LINE}), the account it owes or an answer about a file it changed at \
             attempt {attempt}, past the failure taxonomy's infra limit, so the step halts and the \
             unit is charged no attempt"
        ),
        format!(
            "It ended so {misses} {times}. Each infra-retry mark records the refusal of an account, where \
             one was refused for what its writer had not been told, or else what was missing, the \
             session's last line and its permission denials: denials mean a tool call the session \
             needed was refused, so grant it; none mean the session stopped early or printed a last line of its own, \
             so check the author persona asks for no final line. Then re-run: the unit resumes at \
             the same attempt with a fresh bound.\n{evidence}"
        ),
    ))
}

/// A unit's infra reruns at one attempt (F3), folded from its [`STATUS_INFRA_RETRY`] and
/// [`STATUS_INFRA_HALT`] marks so a later conductor process over the run resumes the same counts -
/// log-carried, never process state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct InfraRetries {
    /// The retry ordinal the stage's next run carries: one per infra rerun already recorded
    /// at this attempt. It picks the implementer's retry id ([`implementer_retry`](rigger_domain::spawn::implementer_retry)) and the
    /// conflict-resolution rounds of a landing made again, the ids after that one, the gate
    /// keys' suffix ([`gate_key`](super::gate_key)) and the reviewers' retry window ([`review_retry_window`](rigger_domain::spawn::review_retry_window)),
    /// so a rerun is fresh work that never replays the run the outage spoiled.
    pub(super) ordinal: u32,
    /// The infra reruns recorded since this attempt's latest infra halt: the count the
    /// taxonomy's infra limit bounds. A halt resets it, so a relaunch after the outage gets a
    /// fresh bound while the ordinal keeps counting past every spoiled run.
    since_halt: u32,
    /// The reruns since this attempt's latest infra halt that an author's missed handover
    /// caused (marks naming the missed spawn, [`META_SPAWN`]): the count a handover halt
    /// ([`handover_halt`]) names.
    pub(super) misses: u32,
}

impl InfraRetries {
    /// The reruns and halts `unit` recorded at `attempt` in `events` (this run's log), folded
    /// in log order.
    pub(super) fn recorded(events: &[Event], unit: &str, attempt: u32) -> Self {
        unit_status_marks(events, unit, &[STATUS_INFRA_RETRY, STATUS_INFRA_HALT])
            .filter(|(_, at, _)| *at == u64::from(attempt))
            .fold(Self::default(), |infra, (status, _, e)| {
                infra.after(status, e.meta.contains_key(META_SPAWN))
            })
    }

    /// The state after one more infra mark of `status`, `missed` when it records an author's
    /// missed handover: a rerun ([`STATUS_INFRA_RETRY`]) advances both counts and, when
    /// `missed`, the misses; a halt ([`STATUS_INFRA_HALT`]) restarts the bound and the misses
    /// and keeps the ordinal. The one transition the log fold and the live rerun both apply, so
    /// the two can never disagree on the next ordinal.
    pub(super) fn after(self, status: &str, missed: bool) -> Self {
        if status == STATUS_INFRA_RETRY {
            InfraRetries {
                ordinal: self.ordinal + 1,
                since_halt: self.since_halt + 1,
                misses: self.misses + u32::from(missed),
            }
        } else {
            InfraRetries {
                since_halt: 0,
                misses: 0,
                ..self
            }
        }
    }

    /// Whether the infra failure of the run at this state halts rather than reruns: the
    /// reruns recorded since the latest halt reached the taxonomy's infra `limit`.
    pub(super) fn exhausted(self, limit: u32) -> bool {
        self.since_halt >= limit
    }
}

/// The cause wire's (spec 69, criterion 3) closed vocabulary: every `UnitFailed` this
/// conductor emits carries exactly one of these, stamped from the branch that actually
/// failed it - never inferred downstream (status/watch just read it). `gate:<name>` (via
/// [`gate_failure_cause`]) and `infra:<kind>` carry a dynamic suffix; the other two are
/// the fixed tags below.
///
/// - [`CAUSE_REJECT`]: an adjudicator/review verdict rejected the unit - the direct
///   per-unit reject, a standalone/fan-out review reject, a plan-critique DAG-critique
///   reject (which runs no gates at all), a compensation revert (a LATER unit's review
///   proved this one wrong - a deferred reject, since the disqualifying signal is itself
///   a review verdict), and a producer's own commit touching a path outside its output
///   (spec 88 criterion 4: the conductor's OWN scope check refuses the unit's output,
///   the same kind of refusal a review verdict is), and a record the implementer emitted
///   that the emit guard refused ([`Deps::check_emit`](super::Deps::check_emit): the guard refuses the unit's output
///   the same way), but an account refused for what its session had not been told.
/// - [`CAUSE_INTEGRATE_CONFLICT`]: the merge landed cleanly but the POST-MERGE re-gate
///   went red on the tree itself - a batch-mate's already-integrated change combined into a
///   broken tree; an all-infra red there is [`CAUSE_INFRA_GATE`], as any gate's is -
///   or a producer's cherry-pick of its output conflicted with a concurrent operator
///   commit there (spec 88 criterion 4: the same "a conflict blocked landing
///   this unit's work" shape, textual git conflict either way). Distinguished from a
///   plain gate failure at the BRANCH POINT where it is detected (`integration.blocked`
///   or [`PlanCommitOutcome::Conflict`](super::PlanCommitOutcome::Conflict)), never inferred from the shared evidence
///   accumulator both cases populate for the retry prompt.
/// - The `infra:<kind>` causes ([`is_infra_cause`]) name an infrastructure failure of a
///   unit's stage, which is never charged (F3): the stage reruns at the same attempt and
///   records the cause on an [`STATUS_INFRA_RETRY`] mark, never on a `UnitFailed`.
///   [`CAUSE_INFRA_SPAWN`] is a mid-spawn driver crash (a non-zero exit, a non-usage-limit
///   error, a live host's wall-clock stop) of the implementer, the sdet-author or a review
///   tier ([`SPAWN_CRASH_MARKER`]) - the usage-limit case never reaches here at all
///   (spec 06 unit 6: wait-until-reset + re-spawn); [`CAUSE_INFRA_GATE`] a gate red whose
///   every failing gate is of the taxonomy's `infra` class ([`GateOutcome::infra`](super::GateOutcome::infra)), on the
///   unit's own tree or on its landed merge alike;
///   [`CAUSE_INFRA_REVIEW`] an adjudicator reject blaming infrastructure
///   ([`spawn::rejects_for_infra`]); [`CAUSE_INFRA_HANDOVER`] an author session (the
///   implementer or the sdet-author) that ended without its handover line, or a writer that
///   recorded no account it owes or left a file it changed with no answer that fits
///   ([`RunCtx::handover_miss`](super::RunCtx::handover_miss)), whose rerun continues that session, or whose account was refused for what
///   it had not been told ([`HandoverMiss::refused`](super::HandoverMiss::refused)).
/// - [`CAUSE_GIT_REFUSED`]: a content step refused the unit's own work after its session ended
///   (git refusing a checkpoint commit or the merge of the run branch into its worktree, or
///   the conflict-marker guard refusing the commit before git ran): the unit's failure,
///   charged with the refusal as its evidence ([`RunCtx::charge_refused_work`](super::RunCtx::charge_refused_work)), never an
///   outage.
/// - [`CAUSE_UNANSWERED`]: files the builder changed in the unit's meeting and never answered for
///   ([`ledger::CAUSE_UNANSWERED`]).
pub(super) const CAUSE_REJECT: &str = ledger::CAUSE_REJECT;
pub(super) const CAUSE_INTEGRATE_CONFLICT: &str = "integrate-conflict";
pub(super) const CAUSE_INFRA_SPAWN: &str = "infra:spawn";
pub(super) const CAUSE_INFRA_GATE: &str = "infra:gate";
pub(super) const CAUSE_INFRA_REVIEW: &str = "infra:review";
pub(super) const CAUSE_INFRA_HANDOVER: &str = "infra:handover";
pub(super) const CAUSE_GIT_REFUSED: &str = ledger::CAUSE_GIT_REFUSED;
pub(super) const CAUSE_UNANSWERED: &str = ledger::CAUSE_UNANSWERED;

/// The most characters of a missed hand-over's last line its evidence records.
pub(super) const HANDOVER_LAST_LINE_CHARS: usize = 200;

/// Whether a stage failure's `cause` is an infrastructure failure (F3): the ONE predicate a
/// unit's stage asks before it charges a remediation attempt, over every infra source the
/// cause wire names.
pub(super) fn is_infra_cause(cause: &str) -> bool {
    [
        CAUSE_INFRA_SPAWN,
        CAUSE_INFRA_GATE,
        CAUSE_INFRA_REVIEW,
        CAUSE_INFRA_HANDOVER,
    ]
    .contains(&cause)
}

/// The cause a review reject stamps: [`CAUSE_INFRA_REVIEW`] when the adjudicator's verdict
/// line (`reason`, its raw output) blames infrastructure, else [`CAUSE_REJECT`].
pub(super) fn review_failure_cause(reason: &str) -> String {
    if spawn::rejects_for_infra(reason) {
        CAUSE_INFRA_REVIEW.to_string()
    } else {
        CAUSE_REJECT.to_string()
    }
}

/// The [`ledger::gate_cause`] (spec 69, criterion 3) for a plain gate-suite failure: the
/// FIRST failing gate's id, parsed off the `"{gate}: {evidence}"` convention
/// [`RunCtx::run_gates`](super::RunCtx::run_gates) already formats every evidence string with. Falls back to
/// `gate:unknown` on empty evidence - defensive; `run_gates` never returns a failing
/// [`GateOutcome`](super::GateOutcome) with none.
pub(super) fn gate_failure_cause(evidence: &[String]) -> String {
    let name = evidence
        .first()
        .and_then(|e| e.split_once(": "))
        .map(|(name, _)| name)
        .unwrap_or("unknown");
    ledger::gate_cause(name)
}
