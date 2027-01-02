//! Starting, adopting, re-pinning and holding a live run on the record: what [`crate::run`] models,
//! appended to an event store. What a start takes from outside the record, its caller hands it
//! ([`Starting`]).

use std::time::SystemTime;

use crate::agent::{
    cause_row, DispositionRow, CONDUCTOR_FAULT, FAULT_ON_A_PERSONS_HOLD, FAULT_RECURRED, OPERATOR,
    UNIT_WORK_REFUSED, WAITING_FOR_ANSWERS,
};
use crate::hold_probe::is_for_answers;
use crate::ledger::{holds, item_of, project, Hold, RunState};
use crate::messages::{hand_over, Handed};
use crate::run::landing::{self, Landed};
use crate::run::live::run_of_each;
use crate::run::stamp::{made_by_rigger, marked_as};
use crate::telling::{self, Due, Hearer};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{
    Error, Event, EventStore, ExpectedRevision, Position, Revision, TypeSelection, META_GROUP,
};
use crate::retention::PERCEPTION_TYPES;
use crate::run::read::{
    fold_holds, merged_by_position, read_landed, read_run, read_run_at_head, read_run_building,
    HOLD_TYPES,
};
use crate::run::{
    adopted_run, carrying_workflow, current_run, current_run_id, current_run_start,
    effective_definition, fault_detail, read_decisions_from, BuiltElsewhere, Definition, RunHeld,
    RunReleased, RunStart, RunStarted, HOLD_BY_CONDUCTOR, HOLD_BY_HOST, HOLD_BY_OPERATOR,
    HOLD_BY_PROBE, META_DEFINITION, META_DEFINITION_PRIOR, META_RUN_ID, STREAM, TYPE_RUN_HELD,
    TYPE_RUN_RELEASED, TYPE_RUN_STARTED,
};

/// Whether the clone at a path of a host is known to be gone: answered of that host alone.
pub type CloneIsGone = fn(&str, &str) -> bool;

/// What a run's start takes from outside the record.
pub struct Starting {
    /// The id of the run where one is begun: unique to it.
    pub run: String,
    /// When the start is made.
    pub at: SystemTime,
    pub clone_is_gone: CloneIsGone,
}

/// Record a re-pin of the current run's definition from `old` to `new`, for `cause`: the
/// operator's `--rebase-definition` acceptance of on-disk drift (spec 13, unit 1), or the run's
/// own landing moving the definition its checkout holds ([`record_definition_move`]). It rides
/// the existing `DecisionMade` vocabulary (no new event type - the spec-13 global constraint) so
/// it folds into the context graph as a decision, and stamps the re-pinned hash in
/// [`META_DEFINITION`] (and the superseded hash in [`META_DEFINITION_PRIOR`]) so
/// [`effective_definition`] advances and subsequent steps see no drift, and the workflow in it as the
/// run's start carries its own ([`carrying_workflow`], spec 220). Scoped to the run via
/// [`META_RUN_ID`], appended after the run's `RunStarted`, and whose that run's start in
/// `run_events` says the run is, whoever re-pins it ([`marked_as`]).
fn record_rebase(
    store: &dyn EventStore,
    run_events: &[Event],
    run: &str,
    old: &str,
    new: Definition,
    cause: &str,
) -> Result<(), Error> {
    let decision = serde_json::json!({
        "id": format!("definition-rebase-{}", new.hash),
        "summary": format!("{cause} on run {run}; re-pinned {old} -> {}", new.hash),
    });
    let data = serde_json::to_vec(&decision)
        .map_err(|e| Error::Backend(format!("serialize rebase: {e}")))?;
    let ev = Event::new(TYPE_DECISION_MADE, data)
        .with_meta(META_RUN_ID, run)
        .with_meta(META_DEFINITION, new.hash)
        .with_meta(META_DEFINITION_PRIOR, old);
    let ev = carrying_workflow(made_by_rigger(ev), new.workflow);
    let ev = match current_run_start(run_events) {
        Some(start) => marked_as(start, ev),
        None => ev,
    };
    store
        .append(STREAM, ExpectedRevision::Any, std::slice::from_ref(&ev))?
        .one(&format!("the definition re-pin of run {run}"))?;
    Ok(())
}

/// The cause [`record_rebase`] names for the operator's `--rebase-definition`.
const CAUSE_REBASE_FLAG: &str = "rigger --rebase-definition: accepted definition drift";

/// The cause [`record_definition_move`] names for a re-pin the run's own landing made.
const CAUSE_RUN_LANDING: &str = "the run landed a definition change";

/// Re-pin run `run` to the definition its own move of the run branch left in the checkout: the
/// checkout's definition hashed `before` the move matched the run's pin and hashes `after` it
/// differently, so the change is the run's own landing (a unit's merge, a compensating revert, a
/// red post-merge rollback, a plan commit) and a relaunch reads it as the run's definition, not as
/// drift. Nothing is recorded, answering false, when `run` is not the current run, the run pinned
/// nothing, the move left the definition as it was, or the checkout already differed from the
/// pin before the move: that difference came from outside the run and still halts the next
/// launch. The re-pin carries `after`'s workflow, none where the caller could not read one. Called
/// with the run branch held against every other move, so nothing lands between the two hashes.
pub fn record_definition_move(
    store: &dyn EventStore,
    run: &str,
    before: &str,
    after: Definition,
) -> Result<bool, Error> {
    if before == after.hash {
        return Ok(false);
    }
    let events = read_run(store, STREAM)?;
    if current_run_id(&events).as_deref() != Some(run) {
        return Ok(false);
    }
    let pinned = effective_definition(&current_run(&events));
    if pinned.is_empty() || pinned != before {
        return Ok(false);
    }
    record_rebase(store, &events, run, before, after, CAUSE_RUN_LANDING)?;
    Ok(true)
}

/// Ensure a run is active for `criteria`, returning its run id.
///
/// If the latest run of the clone `store` is for ([`EventStore::whose`]), the newest on the
/// record for a store that is nobody's, was started for the SAME criteria, that run is
/// ADOPTED (resumed): nothing is appended, so a resume, an idle re-run, and a replay
/// step are all idempotent - no duplicate RunStarted fragments the run, and the
/// driver's `done` detection is preserved. Otherwise a FRESH run BEGINS: a new
/// RunStarted stamped with `criteria` is appended and its id returned.
///
/// The criteria are the per-campaign fingerprint. They are the one signal derivable
/// from the log alone that distinguishes "continue the campaign in flight" from "a new
/// campaign over the same store", without re-minting on every step (which would split
/// one campaign across many runs). A legacy store with no RunStarted begins its first
/// run here; its prior events stay before that boundary and never become live work
/// (Gap 11: a new run no longer resurrects history's zombies).
pub fn ensure_started(
    store: &dyn EventStore,
    criteria: &[String],
    starting: Starting,
) -> Result<String, Error> {
    // The UNPINNED run start: an empty definition never drifts, so this only ever adopts or
    // mints - the historical behavior. The conductor calls this (definition pinning is
    // enforced once at the CLI boundary via [`ensure_started_pinned`]), so the two never
    // fight over the boundary: the CLI ensures the pinned run, the conductor adopts it. The
    // conductor does not resolve the run-branch base, its tip, or spec path (all three are
    // the CLI's concern), so it passes them empty here: in every real run entry the CLI has
    // already minted the RunStarted WITH its resolved base/tip and spec via
    // [`ensure_started_pinned`], and this call then ADOPTS it, so a mint here (empty
    // base/base_tip/spec) only happens on a path that has none of them to persist.
    Ok(
        ensure_started_pinned(store, criteria, "", false, "", "", "", starting)?
            .run()
            .to_string(),
    )
}

/// Ensure a run is active for `criteria` AND enforce its definition pin (spec 13, unit 1).
///
/// This is the single adopt-or-mint authority; [`ensure_started`] is the unpinned
/// convenience over it (an empty definition, `rebase == false`). `definition` is the current
/// on-disk definition, its hash (`main::definition_hash`) with the workflow in it, which the record
/// that pins it carries (spec 220) and nothing here compares; an empty hash disables pinning (the
/// drift check is skipped and nothing is pinned), so an un-pinned caller behaves exactly as before
/// this feature.
///
/// - Same-criteria run in the store (a RESUME / live-run step): the run is ADOPTED and its
///   [`effective_definition`] is compared to `definition`. Agreement (or either side empty -
///   an unpinned run, or pinning disabled) is [`RunStart::Ready`]. A mismatch is definition
///   DRIFT: with `rebase` it records the supersession ([`record_rebase`]) and re-pins
///   ([`RunStart::Rebased`]); without `rebase` it is [`RunStart::Drifted`] and the caller
///   HALTS loudly. The mid-campaign prompt edit that silently changes replay semantics - the
///   sharpest exposure spec 13 names - can no longer pass unnoticed.
/// - Same-criteria run whose recorded spec names another item than `spec_path` does, on a
///   non-empty `base_tip` (spec 165): the run is NOT adopted, its pin is not read and nothing is
///   appended ([`RunStart::OnAnotherItem`]), since the caller's item lacks the run's integrated
///   units. A caller that anchored no item hands an empty `base_tip`, and no item is compared.
/// - No matching run (a NEW campaign / empty store): a FRESH run is minted pinning
///   `definition` and returned as [`RunStart::Ready`]. New runs are always free - only a LIVE
///   run pins (R1's edit-to-reconfigure holds for run boundaries).
/// - No matching run, and a live run of another clone builds the item `spec_path` names (spec 215):
///   no run is begun ([`RunStart::BuiltElsewhere`], [`begin`]). A clone's own run is adopted whoever
///   else builds its item.
///
/// `base` is the resolved run-branch base to persist on a freshly-minted RunStarted (spec 38,
/// criterion 3): it flows through to [`begin`] and is stamped as `META_BASE` so
/// status/dash later name the run's actual base. It is used ONLY on the mint path - an ADOPTED
/// run keeps the base its original start stamped, so a resume never re-stamps or overwrites it.
///
/// `base_tip` is the run branch's tip commit sha AT THE MOMENT this run started: it
/// flows through to [`begin`] and is persisted in the RunStarted BODY as
/// `RunStarted::base_tip`, read back by `current_run_base_tip` and exported as
/// `$RIGGER_RUN_BASE` to every gate command and every spawn. Unlike `base` (an operator-chosen REF such as
/// `origin/main`, meaningful only at anchor time), this is the resolved commit the run branch
/// actually anchored the run branch's tip at - what the check-in stage's gates diff the whole
/// spec's work against, never a `git merge-base` with the run branch (already HEAD there,
/// once the checkin stage's own worktree branches off it after every implement unit has
/// integrated). Mint-only, exactly like `base`: an ADOPTED run keeps its original stamp.
///
/// `spec_path` is the spec file path this run was launched with (spec 82, criterion 1): it
/// flows through to [`begin`] and is persisted in the RunStarted body, mirroring `base`'s
/// mint-only persistence - an ADOPTED run keeps its original start's spec, never re-stamped.
pub fn ensure_started_pinned<'a>(
    store: &dyn EventStore,
    criteria: &[String],
    definition: impl Into<Definition<'a>>,
    rebase: bool,
    base: &str,
    base_tip: &str,
    spec_path: &str,
    starting: Starting,
) -> Result<RunStart, Error> {
    let definition = definition.into();
    let events = read_run(store, STREAM)?;
    // THE MINT DECISION (spec 112): adopt the clone's latest run when its criteria match and, for a run
    // entry naming a spec (it passes the spec path), it did not stop on a spec defect; else mint.
    if let Some(run) = adopted_run(&events, criteria, false, !spec_path.is_empty()) {
        if !base_tip.is_empty() {
            let recorded = item_of(&run.spec);
            let current = item_of(spec_path);
            if recorded != current {
                return Ok(RunStart::OnAnotherItem {
                    run: run.run,
                    recorded,
                    current,
                });
            }
        }
        let pinned = effective_definition(&current_run(&events));
        // Free when pinning is disabled (`definition` empty), the run is unpinned
        // (`pinned` empty - a legacy start), or the pin agrees with what is on disk.
        if definition.hash.is_empty() || pinned.is_empty() || pinned == definition.hash {
            return Ok(RunStart::Ready(run.run));
        }
        // Definition drift on a LIVE run.
        if rebase {
            record_rebase(
                store,
                &events,
                &run.run,
                &pinned,
                definition,
                CAUSE_REBASE_FLAG,
            )?;
            return Ok(RunStart::Rebased {
                run: run.run,
                pinned,
                current: definition.hash.to_string(),
            });
        }
        return Ok(RunStart::Drifted {
            run: run.run,
            pinned,
            current: definition.hash.to_string(),
        });
    }
    // A new campaign / empty store: a fresh run is free of any pin - it pins the current definition
    // and persists the resolved run-branch base, its tip, and the spec path.
    let begun = begin(
        store, criteria, definition, base, base_tip, spec_path, starting,
    )?;
    Ok(begun.map_or_else(RunStart::BuiltElsewhere, RunStart::Ready))
}

/// Begin a FRESH run for `criteria`, whatever run came before it: mint a `RunStarted` and
/// append it, returning the new run id, or the live run of another clone that builds the item
/// `spec_path` names, for which none is begun (spec 215).
///
/// Unlike [`ensure_started`], this never adopts the latest run even when its criteria
/// match. It is the operator's explicit "start over" (`rigger run --fresh`) - the evented
/// recovery from a run wedged in a terminal state whose spec is UNCHANGED. A plan-critique
/// escalation is terminal within its run slice (the resume short-circuit holds the fan-out
/// forever), and the escalation-recovery every other case relies on - fix the spec, so its
/// criteria change and `ensure_started` mints a fresh run - does not apply when the spec is
/// correct and the escalation was a defect since fixed. Without this, `ensure_started`
/// would adopt the wedged run on every relaunch.
///
/// This is additive, not destructive: the prior run stays in the log as history and
/// cross-run context (its decisions and findings remain visible through the whole-stream
/// graph and `rigger peers`); the new boundary simply begins a clean slice AFTER it, so
/// the conductor folds ready work from an empty prior state (`current_run` scopes to the
/// new boundary) and the wedged gate runs anew. It does not touch the git run branch, so a
/// fresh run starts over atop whatever that branch already holds.
///
/// `definition` is the on-disk definition whose hash the new run PINS (spec 13, unit 1): a fresh
/// boundary is always free (it never drifts against a prior pin), and pinning the current
/// definition here is what lets a later live-run step detect a mid-campaign edit. Its workflow is
/// the one the run is recorded as started with (spec 220).
///
/// `base` is the resolved run-branch base to persist as `META_BASE` metadata on the new
/// RunStarted (spec 38, criterion 3), so status/dash/the end-of-run summary all read one base.
/// Pass `""` from a path with no run-branch base (an offline replay, the conductor's unpinned
/// adopt-or-mint); an empty base is simply not stamped and the reader falls back to live
/// resolution.
///
/// `base_tip` is the run branch's tip commit sha AT THE MOMENT this run started,
/// persisted in the new RunStarted's BODY as `RunStarted::base_tip` - read back by
/// `current_run_base_tip` and exported to every gate command and every spawn as `$RIGGER_RUN_BASE`, the
/// coordinate the check-in stage's gates diff the whole spec's work against. Pass `""` from
/// a path with no real run branch (an offline replay, the conductor's unpinned adopt-or-mint);
/// an empty tip decodes back as `None` and a gate script's own `test -n "$RIGGER_RUN_BASE"` guard
/// refuses loud rather than sweeping nothing.
///
/// `spec_path` is the spec file path to persist in the new RunStarted's body (spec 82,
/// criterion 1), so `rigger status`/`rigger dash` - which run without the launching `--spec`
/// argv - can derive this run's per-run-unique PR head name. Pass `""` from a path with no
/// spec (an offline replay, a no-spec workflow run); the head-name derivation then degrades to
/// the run-short-id alone.
///
/// A hold open on the run it ends, an operator hold included, is released first, by the host
/// (spec 105), the release naming that run and whose it is (spec 215): every mint path comes through
/// here, and the release and the `RunStarted` stay two appends, so a `rigger hold` landing between
/// them stands in the slice it landed in, never swept by the release.
///
/// Whether another clone builds the item ([`read_run_building`], asked for the clone `store` says it
/// is, so nobody does for a store that is no clone's) is decided inside the compare-and-append of
/// each: it is read after the head the append is pinned to, so of two clones that start at once the
/// one whose start lands second reads the first's and begins nothing. A start another run already
/// holds off releases no hold; one that lands between the two appends leaves the release standing.
///
/// The start stands in the group of the clone `store` says it is ([`Stamp::starts_group`]), by which
/// every read of that clone's own run finds it (spec 242).
///
/// [`Stamp::starts_group`]: crate::run::stamp::Stamp::starts_group
pub fn begin(
    store: &dyn EventStore,
    criteria: &[String],
    definition: Definition,
    base: &str,
    base_tip: &str,
    spec_path: &str,
    starting: Starting,
) -> Result<Result<String, BuiltElsewhere>, Error> {
    let building = || match store.whose() {
        Some(clone) => read_run_building(store, STREAM, spec_path, clone, starting.clone_is_gone),
        None => Ok(None),
    };
    let mut elsewhere = None;
    append_on_hold(store, TYPE_RUN_RELEASED, |read| {
        elsewhere = building()?;
        if elsewhere.is_some() {
            return Ok(None);
        }
        let release = released(read, HOLD_BY_HOST, starting.at, |_| true)?;
        Ok(release.map(|ev| match &read.start {
            Some(ended) => marked_as(ended, ev),
            None => ev,
        }))
    })?;
    let started = RunStarted {
        run: starting.run,
        criteria: criteria.to_vec(),
        definition: definition.hash.to_string(),
        workflow: definition.workflow.to_string(),
        base: base.to_string(),
        base_tip: base_tip.to_string(),
        spec: spec_path.to_string(),
    };
    let mut ev = serialized(TYPE_RUN_STARTED, started.to_event())?;
    if let Some(clone) = store.whose() {
        ev = ev.with_meta(META_GROUP, clone.starts_group());
    }
    if elsewhere.is_none() {
        let what = format!("the {TYPE_RUN_STARTED} of run {}", started.run);
        append_at_head(store, TypeSelection::Only(&HOLD_TYPES), &what, |_| {
            elsewhere = building()?;
            Ok(elsewhere.is_none().then(|| ev.clone()))
        })?;
    }
    Ok(elsewhere.map_or(Ok(started.run), Err))
}

/// One sighting of a hold-class cause by a live launch (spec 105).
pub struct HoldSighting<'a> {
    /// The category sighted, or `api-unstable`.
    pub cause: &'a str,
    /// The sighting line's error text, empty when no line sighted it.
    pub detail: &'a str,
    /// The launch's model, or the last one it fell to, empty for the default model.
    pub model: &'a str,
}

/// Record `sighting` as a `RunHeld {by: host}`, its action and need for a person read from the
/// cause's row as [`sighted`] escalates it, when the hold it reads leaves it something to say:
/// with no hold open, it holds the run; on an operator hold, it appends nothing; on a hold of the
/// same cause, or on a sighting whose category asks no one, it appends nothing; otherwise the
/// run's cause moves to the new category.
pub fn record_hold_sighting(store: &dyn EventStore, sighting: &HoldSighting) -> Result<(), Error> {
    append_on_hold(store, TYPE_RUN_HELD, |read| {
        sighted(
            read,
            sighting.cause,
            sighting.detail,
            HOLD_BY_HOST,
            sighting.model,
        )
        .map(|body| serialized(TYPE_RUN_HELD, body.to_event()))
        .transpose()
    })
    .map(drop)
}

/// Record a failed probe's `category` (the last `api_retry` category of the canary's stream) as a
/// `RunHeld {by: probe}` whose detail is the category, carrying the hold's latest model forward,
/// when it moves the open hold's cause ([`sighted`]): on a hold of the same cause, on a category
/// that asks no one, on an operator hold and on an unheld run it appends nothing (spec 105
/// RELEASE).
pub fn record_failed_probe(store: &dyn EventStore, category: &str) -> Result<(), Error> {
    append_on_hold(store, TYPE_RUN_HELD, |read| {
        read.open
            .as_ref()
            .and_then(|hold| sighted(read, category, category, HOLD_BY_PROBE, &hold.latest.model))
            .map(|body| serialized(TYPE_RUN_HELD, body.to_event()))
            .transpose()
    })
    .map(drop)
}

/// The `RunHeld` of `cause` by `by` a host sighting or a failed probe appends over `read`, `None`
/// when it says nothing to the open hold ([`Hold::moved_by`], asked by the cause's row's
/// [`DispositionRow::asks`]). Its row is the cause's as [`escalated`] holds it: a category recurs
/// when any hold the current run released held it on the same cause ([`HoldRead::recurs`]), since
/// a category names its fault whichever line sighted it.
fn sighted(read: &HoldRead, cause: &str, detail: &str, by: &str, model: &str) -> Option<RunHeld> {
    let row = cause_row(cause);
    let recurred = read.recurs(|released| released.cause == cause);
    let open = read.open.as_ref();
    let body = held_on(escalated(row, recurred, open), cause, detail, by, model);
    Hold::moved_by(open, &body, row.asks()).then_some(body)
}

/// Hold the current run on a fault of the conductor's own that ended its drive (`fault`, its
/// text; spec 105): one `RunHeld {by: conductor}` of cause `conductor-fault`, the fault's lines as
/// its detail ([`fault_detail`]), carrying the open hold's latest model forward. The hold is for
/// the orchestrator, the cause's row as [`escalated`] holds it, a fault recurring when any hold the
/// current run released named the same fault ([`RunHeld::same_fault`], [`HoldRead::recurs`]), so
/// faults F, G, F reach a person on the second F. It lands over any open hold,
/// an operator hold included, since the fault is news to whoever releases it; an open hold whose
/// latest `RunHeld` already names the same fault takes nothing, so a relaunch meeting the fault
/// again adds no second hold.
pub fn hold_on_a_fault(store: &dyn EventStore, fault: &str) -> Result<(), Error> {
    hold_on_a_fault_of(store, fault, cause_row(CONDUCTOR_FAULT))
}

/// [`hold_on_a_fault`] for git refusing a unit's own work, the unit charged the attempt the
/// refusal ended: its action is [`UNIT_WORK_REFUSED`]'s, whose release retries the unit. Each
/// attempt's refusal is its own fault (its first line names the attempt), so the unit's retry
/// bound, not a recurrence, decides when a person is needed.
pub fn hold_on_refused_unit_work(store: &dyn EventStore, fault: &str) -> Result<(), Error> {
    hold_on_a_fault_of(store, fault, UNIT_WORK_REFUSED)
}

/// The conductor's fault hold of `fault` standing on `row`, as [`escalated`] holds it.
fn hold_on_a_fault_of(
    store: &dyn EventStore,
    fault: &str,
    row: DispositionRow,
) -> Result<(), Error> {
    let detail = fault_detail(fault);
    append_on_hold(store, TYPE_RUN_HELD, |read| {
        let open = read.open.as_ref();
        let model = open.map_or("", |hold| hold.latest.model.as_str());
        let held = held_by(CONDUCTOR_FAULT, &detail, HOLD_BY_CONDUCTOR, model);
        if open.is_some_and(|hold| hold.latest.same_fault(&held)) {
            return Ok(None);
        }
        let recurred = read.recurs(|released| released.same_fault(&held));
        let row = escalated(row, recurred, open);
        let body = held_on(row, CONDUCTOR_FAULT, &detail, HOLD_BY_CONDUCTOR, model);
        serialized(TYPE_RUN_HELD, body.to_event()).map(Some)
    })
    .map(drop)
}

/// Hold the current run, of which nothing is left but waiting, for the orchestrator (spec 202): one
/// `RunHeld {by: conductor}` of cause `waiting-for-answers`, its action `left`, what is left to have
/// answered ([`crate::questions::left_to_answer`]), carrying the open hold's latest model
/// forward. No hold the run released makes it a person's ([`escalated`] is for faults): a run that
/// waits again has failed at nothing. It takes over a hold a probe ends, since no driver is left to
/// probe it, and one for what was left before; the same hold open already takes nothing, and nor
/// does a manual hold of another cause, whose release brings the run back to hold itself then.
pub fn hold_for_answers(store: &dyn EventStore, left: &str) -> Result<(), Error> {
    append_on_hold(store, TYPE_RUN_HELD, |read| {
        let open = read.open.as_ref();
        if open.is_some_and(|hold| hold.manual && !is_for_answers(hold)) {
            return Ok(None);
        }
        let model = open.map_or("", |hold| hold.latest.model.as_str());
        let body = RunHeld {
            action: left.to_string(),
            ..held_by(WAITING_FOR_ANSWERS, "", HOLD_BY_CONDUCTOR, model)
        };
        if open.is_some_and(|hold| hold.latest == body) {
            return Ok(None);
        }
        serialized(TYPE_RUN_HELD, body.to_event()).map(Some)
    })
    .map(drop)
}

/// The row a hold of `row`'s cause stands on (spec 105): `row` itself, save that a hold for the
/// orchestrator ([`DispositionRow::for_orchestrator`]) is held for a person where `recurred`, a
/// hold the current run released holding it on the same fault, says the orchestrator's fix did
/// not hold ([`FAULT_RECURRED`]), or where the hold open now (`open`) already waits on a person
/// ([`FAULT_ON_A_PERSONS_HOLD`]).
fn escalated(row: DispositionRow, recurred: bool, open: Option<&Hold>) -> DispositionRow {
    if !row.for_orchestrator() {
        row
    } else if recurred {
        FAULT_RECURRED
    } else if open.is_some_and(|hold| hold.latest.needs_person) {
        FAULT_ON_A_PERSONS_HOLD
    } else {
        row
    }
}

/// The `RunHeld` of `cause` written by `by`, its action and need for a person read from the
/// cause's row of the disposition table.
fn held_by(cause: &str, detail: &str, by: &str, model: &str) -> RunHeld {
    held_on(cause_row(cause), cause, detail, by, model)
}

/// The `RunHeld` of `cause` written by `by`, its action and need for a person `row`'s.
fn held_on(row: DispositionRow, cause: &str, detail: &str, by: &str, model: &str) -> RunHeld {
    RunHeld {
        cause: cause.to_string(),
        detail: detail.to_string(),
        action: row.action.to_string(),
        needs_person: row.needs_person,
        by: by.to_string(),
        model: model.to_string(),
    }
}

/// Why `rigger hold` holds nothing (spec 105): the current run is not live.
#[derive(Debug, PartialEq, Eq)]
pub enum NotLive {
    /// The clone has started no run: an empty store, and one other clones' runs alone are on.
    NoRun,
    /// The current run, named by its id, is done.
    Done(String),
}

impl std::fmt::Display for NotLive {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotLive::NoRun => f.write_str("this clone has started no run"),
            NotLive::Done(run) => write!(f, "run {run} is done"),
        }
    }
}

/// Hold the current run for the operator (`rigger hold`, spec 105): one `RunHeld {by: operator}`
/// of cause `operator`, its action the operator's `reason`, carrying the open hold's latest model
/// forward, empty when no hold is open. A live run, a started run not done, takes it on every
/// call, a held run too, and the hold answers the run's id; a run not live takes nothing and is
/// answered [`NotLive`]. Liveness is decided inside the compare-and-append ([`append_at_head`]),
/// over the run's slice it pins and every type but perception's landing behind it, since a
/// unit's events decide done: a run minted or turning done between the read and the append is
/// re-decided, and the answer names the run the hold landed on.
pub fn hold_by_operator(
    store: &dyn EventStore,
    reason: &str,
) -> Result<Result<String, NotLive>, Error> {
    let mut live = Err(NotLive::NoRun);
    append_at_head(
        store,
        TypeSelection::Except(&PERCEPTION_TYPES),
        TYPE_RUN_HELD,
        |read| {
            let events = current_run(read);
            let run = project(&events).map_err(|e| Error::Backend(format!("fold the run: {e}")))?;
            live = match current_run_id(&events) {
                None => Err(NotLive::NoRun),
                Some(run_id) if run.done() => Err(NotLive::Done(run_id)),
                Some(run_id) => Ok(run_id),
            };
            if live.is_err() {
                return Ok(None);
            }
            let model = run
                .hold
                .as_ref()
                .map_or("", |hold| hold.latest.model.as_str());
            let body = RunHeld {
                action: reason.to_string(),
                ..held_by(OPERATOR, "", HOLD_BY_OPERATOR, model)
            };
            serialized(TYPE_RUN_HELD, body.to_event()).map(Some)
        },
    )?;
    Ok(live)
}

/// Release the current run's open hold, an operator hold included, as `RunReleased` by `by`,
/// carrying how long it stood at the caller's `now`: the done run's and the mint's release by the
/// host, `rigger release`'s by the operator (spec 105). With no hold open it appends nothing.
/// Answers whether it appended.
pub fn release_hold(store: &dyn EventStore, by: &str, now: SystemTime) -> Result<bool, Error> {
    release_if(store, by, now, |_| true)
}

/// Release the hold a passing probe read, as `RunReleased {by: probe}` carrying how long it stood
/// at the controller's `now`, only while the hold's latest `RunHeld` is the one at `probed`: a
/// hold re-declared since, by any writer and of any cause, a released hold and an unheld run take
/// nothing (spec 105 RELEASE).
pub fn release_probed_hold(
    store: &dyn EventStore,
    probed: Revision,
    now: SystemTime,
) -> Result<(), Error> {
    release_if(store, HOLD_BY_PROBE, now, |hold| hold.revision == probed).map(drop)
}

/// Release the hold the current run took for its questions ([`hold_for_answers`]) as `RunReleased` by
/// `by`, carrying how long it stood at `now` (spec 202): the conductor's, since the run goes on or has
/// nothing left to have answered, and the operator's, whose answer brings the run back. An unheld run
/// and a hold whose latest `RunHeld` is of another cause take nothing.
pub fn release_answers_hold(
    store: &dyn EventStore,
    by: &str,
    now: SystemTime,
) -> Result<(), Error> {
    release_if(store, by, now, is_for_answers).map(drop)
}

/// Release the current run's open hold where it is one `ends` says to end: one `RunReleased` by
/// `by`, carrying how long the hold stood at `now`. Answers whether it appended.
fn release_if(
    store: &dyn EventStore,
    by: &str,
    now: SystemTime,
    ends: impl Fn(&Hold) -> bool,
) -> Result<bool, Error> {
    append_on_hold(store, TYPE_RUN_RELEASED, |read| {
        released(read, by, now, &ends)
    })
}

/// The `RunReleased` by `by` at `now` of the hold `read` found open, where it is one `ends` says to
/// end: of the run that hold is of (spec 215), which may be done, as the last unit of a held run
/// closed by hand leaves it.
fn released(
    read: &HoldRead,
    by: &str,
    now: SystemTime,
    ends: impl Fn(&Hold) -> bool,
) -> Result<Option<Event>, Error> {
    let Some(hold) = read.open.as_ref().filter(|hold| ends(hold)) else {
        return Ok(None);
    };
    let body = RunReleased {
        by: by.to_string(),
        held_for_s: held_for_s(hold.since, now),
    };
    let release = serialized(TYPE_RUN_RELEASED, body.to_event())?;
    Ok(Some(match &read.held_run {
        Some(run) => release.with_meta(META_RUN_ID, run),
        None => release,
    }))
}

/// The revision a launch close stamps: the newest of the current run's slice, the head a hold
/// writer pins to, `None` on an empty stream. Perception events stay out of the read, so it can
/// lag the stream's true head, and a close orders against `RunHeld` and `RunReleased` alone.
pub fn run_stream_head(store: &dyn EventStore) -> Result<Option<Revision>, Error> {
    Ok(read_run_at_head(store, STREAM)?.1)
}

/// THE ONE COMPARE-AND-APPEND every conditional run-stream writer goes through: append what
/// `decide` makes of the run read ([`read_run_at_head`]) at the revision it was read at. A conflict
/// sends `decide` back over that read with what landed from the pinned revision on, read
/// by `landed` alone ([`read_landed`]), re-pinned to the conflict's actual revision, so a concurrent
/// writer's event of those types is never missed, and an event of any other type or of another live
/// run landing behind the read costs one retry. `what` names the append for the store's report of an
/// append it did not write.
/// Answers the appended event's position, `None` when `decide` left it nothing to say.
pub fn append_at_head(
    store: &dyn EventStore,
    landed: TypeSelection<'_>,
    what: &str,
    mut decide: impl FnMut(&[Event]) -> Result<Option<Event>, Error>,
) -> Result<Option<Position>, Error> {
    let (mut read, mut head) = read_run_at_head(store, STREAM)?;
    loop {
        let Some(ev) = decide(&read)? else {
            return Ok(None);
        };
        let expected = match head {
            Some(revision) => ExpectedRevision::Exact(revision),
            None => ExpectedRevision::NoStream,
        };
        match store.append(STREAM, expected, std::slice::from_ref(&ev)) {
            Ok(appended) => return appended.one(what).map(Some),
            Err(Error::Conflict { actual, .. }) => {
                read = read_landed(store, STREAM, read, head.unwrap_or(0), landed)?;
                head = Some(actual);
            }
            Err(e) => return Err(e),
        }
    }
}

/// TELL THE AGENT AT WORK `hearer` what the operator recorded since its session began (spec 211), and each
/// message sent and each decision an agent of another piece made since about what it listens to (spec 225):
/// answers what it is told now of what is due ([`telling::due`]), a page of `page` units or, with none, all of
/// it ([`hand_over`], spec 245), having recorded that it was, and which answers
/// the look left out ([`telling::entry`], spec 242). What is told is decided in one compare-and-append
/// ([`append_at_head`]) with its entry, so of calls made at once one tells a record, and the next its own page.
///
/// It is asked before every tool call of every session, and nearly every time nothing is due, so it
/// first decides over the decisions recorded since the session began alone, a message being one, with the
/// records that concern a question only while one of them is an answer still to be told, and reads the run
/// only once something is handed over. An answer it leaves out with nothing handed over is entered with no read of the
/// run, so one look reads the questions for it and no later one does. It never asks whether a run is live.
pub fn tell(
    store: &dyn EventStore,
    hearer: &Hearer,
    page: Option<usize>,
) -> Result<Handed<Due>, Error> {
    let mut since = read_decisions_from(store, STREAM, hearer.at.began_at)?;
    if telling::holds_an_untold_answer(&since, hearer) {
        since = merged_by_position(store.read_question_records(STREAM)?, since);
    }
    let due = telling::due(&since, hearer);
    let mut handed = hand_over(&due, telling::words, page);
    if handed.given.is_empty() {
        // Nothing to compare against: calls made at once enter the same answers left out, which is harmless.
        if let Some(entry) = telling::entry(&since, &due, &handed.given, hearer) {
            let appended = store.append(STREAM, ExpectedRevision::Any, &[entry])?;
            appended.one("the answers a session at work left out")?;
        }
        return Ok(handed);
    }
    let landed = TypeSelection::Except(&PERCEPTION_TYPES);
    append_at_head(store, landed, "what a session at work was told", |read| {
        let due = telling::due(read, hearer);
        handed = hand_over(&due, telling::words, page);
        Ok(telling::entry(read, &due, &handed.given, hearer))
    })?;
    Ok(handed)
}

/// RECORD THAT RIGGER FOUND `landed` ([`landing::entry`]), of the run `start` starts, unless one is on
/// record of that run already: of two clones that find it at once, one records it.
pub fn record_landing(store: &dyn EventStore, start: &Event, landed: &Landed) -> Result<(), Error> {
    let decisions = TypeSelection::Only(&[TYPE_DECISION_MADE]);
    append_at_head(store, decisions, "a run's landing", |read| {
        let on_record = landing::recorded(read, &landed.run).is_some();
        Ok((!on_record).then(|| landing::entry(start, landed)))
    })
    .map(drop)
}

/// The current run's hold as one read of [`append_on_hold`] folds it.
struct HoldRead {
    /// The current run's start, `None` when no run has started.
    start: Option<Event>,
    /// The hold open now, `None` when the run is unheld.
    open: Option<Hold>,
    /// The run that hold's latest `RunHeld` is of ([`run_of_each`]), `None` when the run is unheld and
    /// for a hold of no run.
    held_run: Option<String>,
    /// Every `RunHeld` of every hold the current run released, in log order. A `RunHeld` that does
    /// not decode never reaches it: [`fold_holds`] answers the store's error for it first.
    released: Vec<RunHeld>,
}

impl HoldRead {
    /// Whether any `RunHeld` of any hold the current run released is the fault `same` recognizes:
    /// the one recurrence rule, which holds a fault the orchestrator's release did not fix for a
    /// person ([`escalated`]) however many holds of other faults were released since, and whatever
    /// later `RunHeld` moved the hold it was released in.
    fn recurs(&self, same: impl Fn(&RunHeld) -> bool) -> bool {
        self.released.iter().any(same)
    }
}

/// Append what `decide` makes of the current run's hold through [`append_at_head`], the hold
/// read ([`HoldRead`]) from the run's slice and forward through the [`HOLD_TYPES`] that land
/// behind it, the open hold folded by [`fold_holds`] and the released ones read by [`holds`]:
/// every `RunHeld` and `RunReleased` but the operator's hold goes through here (spec 105), so a
/// concurrent writer's hold or release is never missed; [`hold_by_operator`] folds the whole run
/// behind its read through [`append_at_head`] itself, to decide liveness too. `what` names the
/// event type for the store's report of an append it did not write. Answers whether it appended:
/// `false` when `decide` left it nothing to say.
fn append_on_hold(
    store: &dyn EventStore,
    what: &str,
    mut decide: impl FnMut(&HoldRead) -> Result<Option<Event>, Error>,
) -> Result<bool, Error> {
    append_at_head(store, TypeSelection::Only(&HOLD_TYPES), what, |read| {
        let events = current_run(read);
        let mut state = RunState::new();
        fold_holds(&mut state, &events)?;
        let released = holds(&events)
            .into_iter()
            .filter_map(|span| span.release.map(|release| span.first..release.revision))
            .flat_map(|span| {
                events
                    .iter()
                    .filter(move |e| e.type_ == TYPE_RUN_HELD && span.contains(&e.revision))
                    .filter_map(|e| e.decode::<RunHeld>())
            })
            .collect();
        let held = events.iter().position(|e| {
            let open = state.hold.as_ref();
            open.is_some_and(|hold| hold.revision == e.revision)
        });
        decide(&HoldRead {
            start: current_run_start(&events).cloned(),
            open: state.hold,
            held_run: held.and_then(|at| run_of_each(&events).nth(at).flatten()),
            released,
        })
    })
    .map(|appended| appended.is_some())
}

/// The event a run vocabulary type built of `type_`, its serialization failure the store's error.
fn serialized(type_: &str, event: Result<Event, serde_json::Error>) -> Result<Event, Error> {
    event.map_err(|e| Error::Backend(format!("serialize {type_}: {e}")))
}

/// The whole seconds from `since` to `now`, `0` for a clock that went backwards.
fn held_for_s(since: SystemTime, now: SystemTime) -> u64 {
    now.duration_since(since).map_or(0, |held| held.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// `held_for_s` is the whole seconds between its two times, 0 when the second is not behind
    /// the first, whichever clock wrote the hold.
    #[test]
    fn a_holds_length_is_the_whole_seconds_it_stood() {
        let since = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let rows = [
            ("a hold fifty seconds old", 50_500, 50),
            ("a hold a second old", 1_000, 1),
            ("a hold under a second old", 999, 0),
            ("the same instant", 0, 0),
        ];
        for (name, millis, expected) in rows {
            let now = since + Duration::from_millis(millis);
            assert_eq!(held_for_s(since, now), expected, "{name}");
        }
        assert_eq!(
            held_for_s(since, since - Duration::from_secs(5)),
            0,
            "a clock behind the hold's own stamp"
        );
    }
}
