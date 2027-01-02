//! The process half of [`crate::run`] (spec 93, criterion 1: THE CORE LANE IS PURE):
//! starting, adopting, re-pinning and holding a LIVE run against a real event store.
//! [`crate::run`] keeps the model (`RunStarted`, `RunOf`, `RunStart`) and the pure folds
//! (`current_run`, `current_run_id`, `current_run_base`, `current_run_base_tip`,
//! `run_attribution`, `effective_definition`) - everything computable from an
//! already-read `&[Event]` slice. This module is the OTHER half: the functions that
//! mint a fresh run id (`uuid::Uuid::new_v4`, a banned `core` import) and append to a
//! `&dyn EventStore`, split into its own file (never a function-by-function `#[cfg]`
//! inside `run.rs`) so the pure half can compile for `wasm32-unknown-unknown`.
//! `crate::run` stays the single vocabulary owner (the event type, the metadata keys,
//! the `RunStarted`/`RunStart` shapes); this module only ever appends what `run` already
//! knows how to serialize.

use std::time::SystemTime;

use rigger_domain::agent::{
    cause_row, DispositionRow, CONDUCTOR_FAULT, FAULT_ON_A_PERSONS_HOLD, FAULT_RECURRED, OPERATOR,
    UNIT_WORK_REFUSED, WAITING_FOR_ANSWERS,
};
use rigger_domain::hold_probe::is_for_answers;
use rigger_domain::ledger::{holds, item_of, project, Hold, RunState};
use rigger_domain::messages::{hand_over, Handed};
use rigger_domain::run::landing::{self, Landed};
use rigger_domain::run::live::run_of_each;
use rigger_domain::run::stamp::{made_by_rigger, marked_as};
use rigger_domain::telling::{self, Due, Hearer};
use rigger_os::host::clone_is_gone;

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
/// driver's `done` detection is preserved. Otherwise a FRESH run BEGINS: a new uuid
/// RunStarted stamped with `criteria` is appended and its id returned.
///
/// The criteria are the per-campaign fingerprint. They are the one signal derivable
/// from the log alone that distinguishes "continue the campaign in flight" from "a new
/// campaign over the same store", without re-minting on every step (which would split
/// one campaign across many runs). A legacy store with no RunStarted begins its first
/// run here; its prior events stay before that boundary and never become live work
/// (Gap 11: a new run no longer resurrects history's zombies).
pub fn ensure_started(store: &dyn EventStore, criteria: &[String]) -> Result<String, Error> {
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
        ensure_started_pinned(store, criteria, "", false, "", "", "")?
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
    let begun = begin(store, criteria, definition, base, base_tip, spec_path)?;
    Ok(begun.map_or_else(RunStart::BuiltElsewhere, RunStart::Ready))
}

/// Begin a FRESH run for `criteria`, whatever run came before it: mint a new uuid `RunStarted` and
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
/// [`Stamp::starts_group`]: rigger_domain::run::stamp::Stamp::starts_group
pub fn begin(
    store: &dyn EventStore,
    criteria: &[String],
    definition: Definition,
    base: &str,
    base_tip: &str,
    spec_path: &str,
) -> Result<Result<String, BuiltElsewhere>, Error> {
    let building = || match store.whose() {
        Some(clone) => read_run_building(store, STREAM, spec_path, clone, clone_is_gone),
        None => Ok(None),
    };
    let mut elsewhere = None;
    append_on_hold(store, TYPE_RUN_RELEASED, |read| {
        elsewhere = building()?;
        if elsewhere.is_some() {
            return Ok(None);
        }
        let release = released(read, HOLD_BY_HOST, SystemTime::now(), |_| true)?;
        Ok(release.map(|ev| match &read.start {
            Some(ended) => marked_as(ended, ev),
            None => ev,
        }))
    })?;
    let started = RunStarted {
        run: uuid::Uuid::new_v4().to_string(),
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

/// [`begin`] for a caller with one answer to a start that begins no run: a run of another clone that
/// builds the item is the store's error, in that run's words.
pub fn start_fresh<'a>(
    store: &dyn EventStore,
    criteria: &[String],
    definition: impl Into<Definition<'a>>,
    base: &str,
    base_tip: &str,
    spec_path: &str,
) -> Result<String, Error> {
    let definition = definition.into();
    begin(store, criteria, definition, base, base_tip, spec_path)?
        .map_err(|elsewhere| Error::Backend(elsewhere.to_string()))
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
/// answered ([`rigger_domain::questions::left_to_answer`]), carrying the open hold's latest model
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
pub(crate) fn append_at_head(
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
    use crate::eventstore::namespace::Namespaced;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::Direction;
    use crate::run::read::CARRY_OVER_TYPES;
    use crate::run::TYPE_RUN_RELEASED;
    use crate::run::{current_run_base, current_run_base_tip, current_run_id};
    use crate::run::{
        RunHeld, RunReleased, HOLD_BY_CONDUCTOR, HOLD_BY_HOST, HOLD_BY_OPERATOR, HOLD_BY_PROBE,
        TYPE_RUN_HELD,
    };
    use crate::test_support::{
        answering, asking_about, ev, insert_pre_ledger_rows, of_u1, payloads_of_type, run_started,
        seed_one_shot_fixture, stamped, started, types_of, CountedRead, LandsBehind,
        ReadCountingStore, SilentAppends,
    };
    use rigger_domain::agent::API_UNSTABLE;
    use rigger_domain::labels::{Kind, Label};
    use rigger_domain::messages::{sent, Named, Saying};
    use rigger_domain::progress::AtWork;
    use rigger_domain::prompt_surface::{fill, TELLING, UNREAD_LEFT, UNREAD_TOO_LONG};
    use rigger_domain::retention::PERCEPTION_TYPES;
    use rigger_domain::run::stamp::Stamp;
    use rigger_domain::spawn::META_SPAWN;
    use serde_json::json;
    use std::path::Path;
    use std::time::{Duration, UNIX_EPOCH};

    const LOGIN: &str = "run claude auth login";
    const RETRIES: &str = "none, the run retries by itself";
    const MODEL: &str = "fix the agent's configured model (in a git repository, in the run's item \
                         tree, committed onto the item), restart rigger run with \
                         --rebase-definition, then run rigger release";

    /// A `RunHeld` event of `cause` by `by` naming `model`, as a writer of the hold left it on the
    /// stream.
    fn held(cause: &str, by: &str, model: &str) -> Event {
        let body = RunHeld {
            cause: cause.to_string(),
            by: by.to_string(),
            model: model.to_string(),
            ..RunHeld::default()
        };
        body.to_event().unwrap()
    }

    /// A `RunHeld` event of `cause` by the host that needs a person, as a sighting of a
    /// person's category left it on the stream.
    fn held_for_a_person(cause: &str) -> Event {
        let body = RunHeld {
            cause: cause.to_string(),
            needs_person: true,
            by: HOLD_BY_HOST.to_string(),
            ..RunHeld::default()
        };
        body.to_event().unwrap()
    }

    /// A `RunReleased` event by the operator, as a writer of the release left it on the stream.
    fn released() -> Event {
        let body = RunReleased {
            by: HOLD_BY_OPERATOR.to_string(),
            held_for_s: 0,
        };
        body.to_event().unwrap()
    }

    /// A store whose run stream holds a started run and then `log`.
    fn run_holding(log: Vec<Event>) -> Store {
        let store = Store::open(":memory:").unwrap();
        ensure_started(&store, &[]).unwrap();
        if !log.is_empty() {
            store.append(STREAM, ExpectedRevision::Any, &log).unwrap();
        }
        store
    }

    /// The run stream, oldest first.
    fn stream(store: &dyn EventStore) -> Vec<Event> {
        store.read_stream(STREAM, 0, Direction::Forward).unwrap()
    }

    /// Every `RunHeld` body on the stream, oldest first.
    fn holds(store: &dyn EventStore) -> Vec<RunHeld> {
        payloads_of_type(&stream(store), TYPE_RUN_HELD)
            .into_iter()
            .map(|body| serde_json::from_value(body).unwrap())
            .collect()
    }

    /// The `RunHeld` the host appends for a sighting of `cause`, with `action` and `needs_person`
    /// from the table, the detail and the model of [`sighting`].
    fn host_hold(cause: &str, action: &str, needs_person: bool) -> RunHeld {
        RunHeld {
            cause: cause.to_string(),
            detail: "the line's text".to_string(),
            action: action.to_string(),
            needs_person,
            by: HOLD_BY_HOST.to_string(),
            model: "opus".to_string(),
        }
    }

    /// A sighting of `cause`, with the detail and the model [`host_hold`] expects.
    fn sighting(cause: &str) -> HoldSighting<'_> {
        HoldSighting {
            cause,
            detail: "the line's text",
            model: "opus",
        }
    }

    /// THE SIGHTINGS' TRANSITIONS (spec 105): a first sighting appends one `RunHeld` carrying the
    /// table's action and person, its detail and its model; a repeated one appends nothing; a
    /// differing one asking someone (a person's, or `model_not_found`, the orchestrator's) appends
    /// one; a differing one asking no one appends nothing; an operator or a conductor hold, however
    /// late a host hold landed on it, takes none; and a released hold, or one standing before the
    /// current run's boundary, is no hold. `model_not_found` is held for the orchestrator, save
    /// for a person where any hold the current run released held it on the same cause, however
    /// many holds of other causes were released after it, so the orchestrator's fix did not hold,
    /// or where the open hold already waits on a person; an outage sighted again after its
    /// release is held as at first.
    #[test]
    fn a_sighting_appends_only_what_the_open_hold_leaves_it_to_say() {
        let login = || host_hold("authentication_failed", LOGIN, true);
        let billing = || host_hold("billing_error", "fix the account's billing", true);
        let model = || host_hold("model_not_found", MODEL, false);
        let model_for_a_person =
            |row: DispositionRow| host_hold("model_not_found", row.action, true);
        let unseen = || held("model_not_found", HOLD_BY_HOST, "");
        let rows: [(&str, Vec<Event>, &str, Option<RunHeld>); 21] = [
            (
                "a first sighting of a hold class",
                vec![],
                "authentication_failed",
                Some(login()),
            ),
            (
                "a first sighting of a wait class",
                vec![],
                "rate_limit",
                Some(host_hold("rate_limit", RETRIES, false)),
            ),
            (
                "a first sighting of api-unstable",
                vec![],
                API_UNSTABLE,
                Some(host_hold(API_UNSTABLE, RETRIES, false)),
            ),
            (
                "a repeated sighting",
                vec![held("authentication_failed", HOLD_BY_HOST, "")],
                "authentication_failed",
                None,
            ),
            (
                "a differing person-needing category",
                vec![held("authentication_failed", HOLD_BY_HOST, "")],
                "billing_error",
                Some(billing()),
            ),
            (
                "the cause the latest hold moved off, sighted again",
                vec![
                    held("authentication_failed", HOLD_BY_HOST, ""),
                    held("billing_error", HOLD_BY_HOST, ""),
                ],
                "authentication_failed",
                Some(login()),
            ),
            (
                "a differing category that needs no person",
                vec![held("authentication_failed", HOLD_BY_HOST, "")],
                "rate_limit",
                None,
            ),
            (
                "api-unstable on an open hold",
                vec![held("rate_limit", HOLD_BY_HOST, "")],
                API_UNSTABLE,
                None,
            ),
            (
                "an operator hold",
                vec![held("operator", HOLD_BY_OPERATOR, "")],
                "authentication_failed",
                None,
            ),
            (
                "an operator hold a host hold landed on",
                vec![
                    held("operator", HOLD_BY_OPERATOR, ""),
                    held("rate_limit", HOLD_BY_HOST, ""),
                ],
                "authentication_failed",
                None,
            ),
            (
                "a conductor hold",
                vec![held(CONDUCTOR_FAULT, HOLD_BY_CONDUCTOR, "")],
                "authentication_failed",
                None,
            ),
            (
                "a released hold",
                vec![held("authentication_failed", HOLD_BY_HOST, ""), released()],
                "authentication_failed",
                Some(login()),
            ),
            (
                "a first sighting of model_not_found",
                vec![],
                "model_not_found",
                Some(model()),
            ),
            (
                "model_not_found on an outage hold",
                vec![held("rate_limit", HOLD_BY_HOST, "")],
                "model_not_found",
                Some(model()),
            ),
            (
                "model_not_found on a hold waiting on a person",
                vec![held_for_a_person("authentication_failed")],
                "model_not_found",
                Some(model_for_a_person(FAULT_ON_A_PERSONS_HOLD)),
            ),
            (
                "model_not_found after a released model_not_found hold",
                vec![unseen(), released()],
                "model_not_found",
                Some(model_for_a_person(FAULT_RECURRED)),
            ),
            (
                "model_not_found after a released model_not_found hold, then a released other",
                vec![
                    unseen(),
                    released(),
                    held("rate_limit", HOLD_BY_HOST, ""),
                    released(),
                ],
                "model_not_found",
                Some(model_for_a_person(FAULT_RECURRED)),
            ),
            (
                "model_not_found after a released hold a person's category moved off it",
                vec![
                    unseen(),
                    held_for_a_person("authentication_failed"),
                    released(),
                ],
                "model_not_found",
                Some(model_for_a_person(FAULT_RECURRED)),
            ),
            (
                "model_not_found after a released model_not_found hold in the run before",
                vec![
                    unseen(),
                    released(),
                    RunStarted::default().to_event().unwrap(),
                    held("rate_limit", HOLD_BY_HOST, ""),
                    released(),
                ],
                "model_not_found",
                Some(model()),
            ),
            (
                "a person's category on a model_not_found hold",
                vec![unseen()],
                "billing_error",
                Some(billing()),
            ),
            (
                "an outage sighted after its own released hold",
                vec![held("rate_limit", HOLD_BY_HOST, ""), released()],
                "rate_limit",
                Some(host_hold("rate_limit", RETRIES, false)),
            ),
        ];
        for (name, log, cause, expected) in rows {
            let store = run_holding(log);
            let before = holds(&store);
            record_hold_sighting(&store, &sighting(cause)).unwrap();
            let mut after = holds(&store);
            let appended = after.split_off(before.len());
            assert_eq!(after, before, "{name}: the holds already on the stream");
            assert_eq!(appended, Vec::from_iter(expected), "{name}");
        }
    }

    /// The fault [`hold_on_a_fault`] is handed, spread over lines as an error's text can be.
    const FAULT: &str = "worktree: git worktree add\n   failed:  the path already exists";

    /// The detail a conductor-fault hold records for [`FAULT`]: its lines, each collapsed.
    const DETAIL: &str = "worktree: git worktree add\nfailed: the path already exists";

    /// The `RunHeld` the conductor appends for a fault of `detail` on a hold whose latest model
    /// was `model`, of the disposition `row`.
    fn fault_hold(row: DispositionRow, detail: &str, model: &str) -> RunHeld {
        RunHeld {
            cause: CONDUCTOR_FAULT.to_string(),
            detail: detail.to_string(),
            action: row.action.to_string(),
            needs_person: row.needs_person,
            by: HOLD_BY_CONDUCTOR.to_string(),
            model: model.to_string(),
        }
    }

    /// A CONDUCTOR FAULT HOLDS THE RUN ONCE, FOR THE ORCHESTRATOR FIRST (spec 105): on an unheld
    /// run, over a hold a probe ends, or after a released hold of another fault, it appends one
    /// `RunHeld {by: conductor}` for the orchestrator, the fault's lines its detail and the
    /// hold's model carried; after any released hold of the same fault in the current run - its
    /// cause and its detail's first line alike, byte for byte, whatever its later lines, and
    /// whichever `RunHeld` of that hold named it - it is held for a person, the orchestrator's fix
    /// not having held, however many released holds of other faults follow it or later faults
    /// landed on it, so faults F, G, F reach a person on the second F; over an open hold
    /// that waits on a person, an operator hold, it is held for that person; and on a hold whose
    /// latest `RunHeld` already names the same fault it appends nothing. A released hold the
    /// current run's boundary stands after, and a hold recorded before details kept their lines,
    /// are no recurrence.
    #[test]
    fn a_conductor_fault_holds_for_the_orchestrator_then_a_person_when_it_recurs() {
        let orchestrator = |model| Some(fault_hold(cause_row(CONDUCTOR_FAULT), DETAIL, model));
        let person = Some(fault_hold(FAULT_RECURRED, DETAIL, ""));
        let named = |detail: &str| {
            let body = fault_hold(cause_row(CONDUCTOR_FAULT), detail, "");
            body.to_event().unwrap()
        };
        let operator = || {
            let body = RunHeld {
                cause: OPERATOR.to_string(),
                action: "the operator's reason".to_string(),
                needs_person: true,
                by: HOLD_BY_OPERATOR.to_string(),
                model: "opus".to_string(),
                ..RunHeld::default()
            };
            body.to_event().unwrap()
        };
        let boundary = || RunStarted::default().to_event().unwrap();
        const OTHER: &str = "plan landing failed";
        const ONE_LINE: &str = "worktree: git worktree add failed: the path already exists";
        let rows: [(&str, Vec<Event>, Option<RunHeld>); 14] = [
            ("an unheld run", vec![], orchestrator("")),
            (
                "a host hold the run retries by itself",
                vec![held(API_UNSTABLE, HOLD_BY_HOST, "sonnet")],
                orchestrator("sonnet"),
            ),
            ("a hold naming the same fault", vec![named(DETAIL)], None),
            (
                "a host hold landed on a hold naming the same fault",
                vec![named(DETAIL), held(API_UNSTABLE, HOLD_BY_HOST, "")],
                orchestrator(""),
            ),
            (
                "a hold naming another fault",
                vec![named(OTHER)],
                orchestrator(""),
            ),
            (
                "a released hold naming the same fault",
                vec![named(DETAIL), released()],
                person.clone(),
            ),
            (
                "a released hold of the same first line, its later lines differing",
                vec![
                    named("worktree: git worktree add\nfailed: locked"),
                    released(),
                ],
                person.clone(),
            ),
            (
                "a released hold naming another fault",
                vec![named(OTHER), released()],
                orchestrator(""),
            ),
            (
                "F, G, F: a released hold of the same fault, another fault landed on it",
                vec![named(DETAIL), named(OTHER), released()],
                person.clone(),
            ),
            (
                "F, G, F: a released hold of the same fault, then a released hold of another",
                vec![named(DETAIL), released(), named(OTHER), released()],
                person.clone(),
            ),
            (
                "a released hold of the same fault in the run before, then a released other",
                vec![
                    named(DETAIL),
                    released(),
                    boundary(),
                    named(OTHER),
                    released(),
                ],
                orchestrator(""),
            ),
            (
                "a released hold of the same fault in the run before",
                vec![named(DETAIL), released(), boundary()],
                orchestrator(""),
            ),
            (
                "a released hold of the same fault recorded on one line",
                vec![named(ONE_LINE), released()],
                orchestrator(""),
            ),
            (
                "an operator hold",
                vec![operator()],
                Some(fault_hold(FAULT_ON_A_PERSONS_HOLD, DETAIL, "opus")),
            ),
        ];
        for (name, log, expected) in rows {
            let store = run_holding(log);
            let before = holds(&store);
            hold_on_a_fault(&store, FAULT).unwrap();
            let mut after = holds(&store);
            let appended = after.split_off(before.len());
            assert_eq!(after, before, "{name}: the holds already on the stream");
            assert_eq!(appended, Vec::from_iter(expected), "{name}");
        }
    }

    /// THE RUN'S OWN HOLD FOR ITS QUESTIONS (spec 202): with nothing left but waiting, a run holds
    /// itself for the orchestrator, naming what is left to answer: an unheld run, one a probe would
    /// have released, whose model it carries, and one held for what was left before. The same hold
    /// open already takes nothing, and neither does a hold only a release by hand ends, the
    /// operator's or a fault's, which keeps its reason; a questions' hold such a one moved is that
    /// one now. After a release it is the orchestrator's again, for the same questions too, and a
    /// fault's recurrence is told as if the questions' hold were not there.
    #[test]
    fn a_run_left_waiting_holds_for_the_orchestrator_beside_no_hold_of_another_reason() {
        const LEFT: &str = "answer q-x";
        let waiting = |left: &str, model: &str| RunHeld {
            cause: "waiting-for-answers".to_string(),
            action: left.to_string(),
            by: HOLD_BY_CONDUCTOR.to_string(),
            model: model.to_string(),
            ..RunHeld::default()
        };
        let waits = |left: &str| waiting(left, "").to_event().unwrap();
        let fault = || {
            let body = fault_hold(cause_row(CONDUCTOR_FAULT), DETAIL, "");
            body.to_event().unwrap()
        };
        let operator = || held(OPERATOR, HOLD_BY_OPERATOR, "");
        let ours = |model| Some(waiting(LEFT, model));
        // (the case, the hold events before it, the hold it takes)
        let rows = [
            ("an unheld run", vec![], ours("")),
            ("the same hold open", vec![waits(LEFT)], None),
            (
                "a hold for what was left before",
                vec![waits("answer q-0")],
                ours(""),
            ),
            (
                "an outage's hold",
                vec![held("rate_limit", HOLD_BY_HOST, "opus")],
                ours("opus"),
            ),
            (
                "a hold for a person that a probe ends",
                vec![held_for_a_person("authentication_failed")],
                ours(""),
            ),
            ("the operator's hold", vec![operator()], None),
            ("a conductor fault's hold", vec![fault()], None),
            (
                "a questions' hold the operator held over",
                vec![waits(LEFT), operator()],
                None,
            ),
            (
                "the same hold released",
                vec![waits(LEFT), released()],
                ours(""),
            ),
            (
                "the same hold released twice",
                vec![waits(LEFT), released(), waits(LEFT), released()],
                ours(""),
            ),
        ];
        for (name, log, expected) in rows {
            let store = run_holding(log);
            let before = holds(&store);
            hold_for_answers(&store, LEFT).unwrap();
            let mut after = holds(&store);
            let appended = after.split_off(before.len());
            assert_eq!(after, before, "{name}: the holds already on the stream");
            assert_eq!(appended, Vec::from_iter(expected), "{name}");
        }

        // A fault that comes back past a questions' hold still goes to a person, and one that is
        // new after it is the orchestrator's.
        for (name, log, row) in [
            (
                "a fault come back",
                vec![fault(), released(), waits(LEFT), released()],
                FAULT_RECURRED,
            ),
            (
                "a new fault",
                vec![waits(LEFT), released()],
                cause_row(CONDUCTOR_FAULT),
            ),
        ] {
            let store = run_holding(log);
            hold_on_a_fault(&store, FAULT).unwrap();
            let landed = holds(&store).pop();
            assert_eq!(landed, Some(fault_hold(row, DETAIL, "")), "{name}");
        }
    }

    /// THE HOLD A RUN TOOK FOR ITS QUESTIONS ENDS WHERE THE RUN GOES ON (spec 202): it is released, by
    /// the conductor or whoever answers, with how long it stood; an unheld run, and a hold whose
    /// latest reason is another, take nothing.
    #[test]
    fn a_run_that_goes_on_releases_the_questions_hold_alone() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let held_at = |cause: &str, by: &str, ago: u64| {
            held(cause, by, "").with_valid_from(now - Duration::from_secs(ago))
        };
        let waits = |ago| held_at("waiting-for-answers", HOLD_BY_CONDUCTOR, ago);
        let rows = [
            ("no hold", vec![], None),
            ("its own hold", vec![waits(900)], Some(900)),
            ("its own hold released", vec![waits(900), released()], None),
            (
                "the operator's hold over its own",
                vec![waits(900), held_at(OPERATOR, HOLD_BY_OPERATOR, 500)],
                None,
            ),
            (
                "an outage's hold",
                vec![held_at("rate_limit", HOLD_BY_HOST, 900)],
                None,
            ),
            (
                "its own hold over an outage's, timed from the earliest",
                vec![held_at("rate_limit", HOLD_BY_HOST, 900), waits(100)],
                Some(900),
            ),
        ];
        for (name, log, expected) in rows {
            for by in [HOLD_BY_CONDUCTOR, HOLD_BY_OPERATOR] {
                let store = run_holding(log.clone());
                let before = stream(&store).len();
                release_answers_hold(&store, by, now).unwrap();
                let landed = stream(&store).split_off(before);
                let landed: Vec<RunReleased> = (landed.iter())
                    .map(|event| event.decode().expect("a release"))
                    .collect();
                let expected = expected.map(|held_for_s| RunReleased {
                    by: by.to_string(),
                    held_for_s,
                });
                assert_eq!(landed, Vec::from_iter(expected), "{name}, by {by}");
            }
        }
    }

    /// A hold left open by the run before the boundary is not this run's: the sighting holds it.
    #[test]
    fn a_hold_ahead_of_the_runs_boundary_is_no_hold_of_this_run() {
        let store = run_holding(vec![held("authentication_failed", HOLD_BY_HOST, "")]);
        let boundary = RunStarted::default().to_event().unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                std::slice::from_ref(&boundary),
            )
            .unwrap();
        record_hold_sighting(&store, &sighting("authentication_failed")).unwrap();
        assert_eq!(
            holds(&store)[1..],
            [host_hold("authentication_failed", LOGIN, true)]
        );
    }

    /// The compare-and-append (spec 105 EVENTS): a writer that lands between a sighting's read
    /// and its append sends it back to read the hold types from its pinned revision, re-decide
    /// and re-pin, once per landing.
    #[test]
    fn a_concurrent_writer_sends_a_sighting_back_to_re_decide() {
        let same = || held("authentication_failed", HOLD_BY_HOST, "");
        let note = || ev("RunNote", "{}");
        let login = || "authentication_failed";
        type Landings = Vec<(usize, Vec<Event>)>;
        let rows: [(&str, Landings, Vec<&str>); 6] = [
            ("an unrelated event", vec![(2, vec![note()])], vec![login()]),
            ("the same sighting", vec![(2, vec![same()])], vec![login()]),
            (
                "an operator hold",
                vec![(2, vec![held("operator", HOLD_BY_OPERATOR, "")])],
                vec!["operator"],
            ),
            (
                "a differing person-needing hold",
                vec![(2, vec![held("billing_error", HOLD_BY_HOST, "")])],
                vec!["billing_error", login()],
            ),
            (
                "a hold and its release",
                vec![(2, vec![same(), released()])],
                vec![login(), login()],
            ),
            (
                "a second writer behind the conflict's own read",
                vec![(2, vec![note()]), (3, vec![same()])],
                vec![login()],
            ),
        ];
        for (name, landings, expected) in rows {
            let inner = run_holding(vec![]);
            // The read of a started run is three calls; the conflict's typed read is the fourth.
            let store = landings
                .into_iter()
                .fold(ReadCountingStore::new(&inner), |store, (at, landing)| {
                    store.interleaving(at, STREAM, landing)
                });
            record_hold_sighting(&store, &sighting("authentication_failed")).unwrap();
            let causes: Vec<String> = holds(&inner).into_iter().map(|h| h.cause).collect();
            assert_eq!(causes, expected, "{name}");
        }
    }

    /// OF TWO CLONES THAT FIND A LANDING AT ONCE ONE RECORDS IT (spec 218): one on record of the run, by
    /// rigger or by hand, leaves nothing to record, whether it stood there or lands between the read
    /// and the append; another record, another run's landing among them, costs a retry alone.
    #[test]
    fn a_landing_is_recorded_once_though_two_clones_find_it_at_once() {
        let landed = |run: &str| Landed {
            run: run.to_string(),
            base: "main".to_string(),
            commit: "c".to_string(),
            pieces: vec![],
        };
        let start = run_started("r", &[]);
        let found = |run: &str| landing::entry(&run_started(run, &[]), &landed(run));
        let by_hand = || decision(serde_json::json!({"id": "d", "landed": landed("r")}));
        // (the case, what is on record, what lands behind the read, the ids then on record)
        let rows = [
            ("none", vec![], vec![], vec!["landing-r"]),
            ("its own", vec![found("r")], vec![], vec!["landing-r"]),
            ("one by hand", vec![by_hand()], vec![], vec!["d"]),
            (
                "its own behind",
                vec![],
                vec![found("r")],
                vec!["landing-r"],
            ),
            ("one by hand behind", vec![], vec![by_hand()], vec!["d"]),
            (
                "another run's behind",
                vec![],
                vec![found("r-2")],
                vec!["landing-r-2", "landing-r"],
            ),
            (
                "a note behind",
                vec![],
                vec![ev("RunNote", "{}")],
                vec!["landing-r"],
            ),
        ];
        for (name, on_record, behind, ids) in rows {
            let inner = Store::open(":memory:").unwrap();
            let log = [vec![start.clone()], on_record].concat();
            inner.append(STREAM, ExpectedRevision::Any, &log).unwrap();
            // The read of a started run is three calls, so what lands past the second is behind it.
            let store = ReadCountingStore::new(&inner);
            let store = match behind.is_empty() {
                true => store,
                false => store.interleaving(2, STREAM, behind),
            };
            record_landing(&store, &start, &landed("r")).unwrap();
            let decisions = crate::run::read_decisions(&inner, STREAM).unwrap();
            let recorded: Vec<String> = (decisions.iter())
                .filter_map(crate::run::graph_node_id)
                .collect();
            assert_eq!(recorded, ids, "{name}");
        }
    }

    /// The session `s` of `u/implementer#0`, launched when the newest decision was at `revision`.
    fn working_since(revision: Revision) -> AtWork {
        AtWork {
            session: "s".to_string(),
            sessions: vec!["s".to_string()],
            spawns: vec!["u/implementer#0".to_string()],
            launched_at: revision,
            began_at: revision,
        }
    }

    /// The ids [`tell`] tells the session `at` from `store`, in a run on `specs/run.md` whose piece names
    /// `a.rs`.
    fn told(store: &dyn EventStore, at: &AtWork) -> Vec<String> {
        told_on("specs/run.md", store, at)
    }

    /// [`told`], in a run on `spec`, or on none where that is empty.
    fn told_on(spec: &str, store: &dyn EventStore, at: &AtWork) -> Vec<String> {
        let hearer = Hearer {
            spawn: "u/implementer#0",
            run: "r",
            at,
            spec,
            root: Path::new("/p"),
            listens: ["file:a.rs".parse().unwrap()].into(),
        };
        let handed = tell(store, &hearer, None).unwrap();
        handed.given.into_iter().map(|due| due.id).collect()
    }

    /// What one call hands the session of [`told`], begun at the record's start, a page of `page` units long:
    /// the ids, and the words.
    fn page_told(store: &dyn EventStore, page: Option<usize>) -> (Vec<String>, String) {
        let at = working_since(0);
        let hearer = Hearer {
            spawn: "u/implementer#0",
            run: "r",
            at: &at,
            spec: "specs/run.md",
            root: Path::new("/p"),
            listens: ["file:a.rs".parse().unwrap()].into(),
        };
        let handed = tell(store, &hearer, page).unwrap();
        assert!(
            handed.given.is_empty() || handed.words.ends_with(&telling::words(&handed.given)),
            "the words of what is given come last"
        );
        let ids = handed.given.into_iter().map(|due| due.id);
        (ids.collect(), handed.words)
    }

    /// How long `text` is as a host measures a page.
    fn units(text: &str) -> usize {
        text.encode_utf16().count()
    }

    /// What a call says first where `count` stay unread.
    fn unread_first(count: usize) -> String {
        fill(UNREAD_LEFT, &[("count", &count.to_string())]) + "\n\n"
    }

    /// An orchestrator's message about `file`, and its id.
    fn message_about(file: &str) -> (String, Event) {
        let saying = Saying {
            text: "hi".to_string(),
            about: [Label::new(Kind::File, file)].into(),
            ..Saying::default()
        };
        let by = Stamp::of_clone("/work/b", "host", None);
        let (id, event) = sent(&saying, &by, None, None, &Named::new(), &[].into());
        (id, by.mark(event))
    }

    /// The `DecisionMade` of `payload`.
    fn decision(payload: serde_json::Value) -> Event {
        Event::new(TYPE_DECISION_MADE, payload.to_string().into_bytes())
    }

    /// The decision `d-peer` about `a.rs` of the agent `spawn` of the run `run`.
    fn decision_of(run: &str, spawn: &str) -> Event {
        let by = Stamp::of_clone("/work/b", "host", None).of_run(run, &[]);
        let decided = decision(serde_json::json!({"id": "d-peer", "governs": ["a.rs"]}));
        by.mark(decided.with_meta(META_SPAWN, spawn))
    }

    /// The ruling `id` on the run's spec.
    fn ruling(id: &str) -> Event {
        decision(serde_json::json!({"id": id, "governs": ["specs/run.md"]}))
    }

    /// A CALL WITH NOTHING DUE READS LITTLE (spec 211) AND RECORDS NOTHING BUT THE ANSWER IT LEAVES OUT (spec
    /// 242): the decisions since the
    /// session began, none older, with the questions' records only beside an answer it was not told,
    /// here one about another spec, and in a run of no spec not then, and never the run; a message about another
    /// file, or a decision of an agent of its own piece, never told, costs no more than any decision (spec
    /// 225).
    #[test]
    fn a_session_with_nothing_due_reads_the_decisions_since_it_began_alone() {
        let decisions = |materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from: 2,
            only: true,
            types: vec![TYPE_DECISION_MADE.to_string()],
            materialized,
        };
        let questions = CountedRead::QuestionRecords {
            stream: STREAM.to_string(),
            materialized: 2,
        };
        const RUNS: &str = "specs/run.md";
        let answer = || Some(decision(answering("a", "q", "wait")));
        // (the spec of the run, the decision recorded since the session began, the reads of one call,
        // whether it enters an answer left out)
        let rows = [
            (RUNS, None, vec![decisions(1)], false),
            (
                RUNS,
                Some(decision(serde_json::json!({"id": "d"}))),
                vec![decisions(2)],
                false,
            ),
            (
                RUNS,
                Some(message_about("b.rs").1),
                vec![decisions(2)],
                false,
            ),
            (
                RUNS,
                Some(decision_of("r", "u/reviewer#0")),
                vec![decisions(2)],
                false,
            ),
            (RUNS, answer(), vec![decisions(2), questions], true),
            ("", answer(), vec![decisions(2)], false),
        ];
        for (spec, since, reads, enters) in rows {
            let asked = decision(asking_about("q", "specs/other.md"));
            let inner = run_holding(vec![asked, ruling("d-old")]);
            if let Some(since) = &since {
                (inner.append(STREAM, ExpectedRevision::Any, std::slice::from_ref(since))).unwrap();
            }
            let before = stream(&inner);
            let store = ReadCountingStore::new(&inner);
            let due = told_on(spec, &store, &working_since(2));
            assert_eq!(due, Vec::<String>::new(), "{spec} {since:?}");
            assert_eq!(store.reads(), reads, "{spec} {since:?}");
            let mut recorded = stream(&inner);
            if enters {
                let entry = recorded.pop().unwrap();
                assert!(telling::is_a_telling(&entry), "{since:?}");
            }
            assert_eq!(recorded, before, "{since:?}");
        }
    }

    /// AN ANSWER A LOOK LEAVES OUT IS DEALT WITH (spec 242): the session's entry holds it apart from what
    /// it was told, its summary too, and no later look of that session reads the log from before it began
    /// for it. The session is still told each answer about its run's spec once, and another is told its own.
    #[test]
    fn an_answer_a_look_leaves_out_is_entered_and_costs_no_later_look_a_read_of_the_log() {
        // (what is recorded after the launch, what the first look tells, what it leaves out, what another
        // session is then told)
        type Ids = &'static [&'static str];
        let rows: [(Vec<Event>, Ids, Ids, Ids); 2] = [
            (
                vec![decision(answering("a-other", "q-other", "wait"))],
                &[],
                &["a-other"],
                &[],
            ),
            (
                vec![
                    decision(answering("a-old", "q", "wait")),
                    decision(answering("a-new", "q", "go on")),
                ],
                &["a-new"],
                &["a-old"],
                &["a-new"],
            ),
        ];
        for (answers, tells, leaves_out, another_is_told) in rows {
            let case = format!("{leaves_out:?} left out");
            let asked = [
                decision(asking_about("q-other", "specs/other.md")),
                decision(asking_about("q", "specs/run.md")),
            ];
            let inner = run_holding(asked.to_vec());
            inner
                .append(STREAM, ExpectedRevision::Any, &answers)
                .unwrap();
            let named = |ids: &[&str]| -> Vec<serde_json::Value> {
                let log = stream(&inner);
                let at = |id: &str| {
                    log.iter()
                        .find(|e| crate::run::graph_node_id(e).as_deref() == Some(id))
                };
                ids.iter()
                    .map(|id| serde_json::json!({"id": id, "position": at(id).unwrap().position}))
                    .collect()
            };
            let (at, other) = (
                working_since(2),
                AtWork {
                    session: "t".to_string(),
                    sessions: vec!["t".to_string()],
                    ..working_since(2)
                },
            );
            let questions = |store: &ReadCountingStore| {
                let reads = store.reads();
                let whole =
                    |read: &&CountedRead| matches!(read, CountedRead::QuestionRecords { .. });
                reads.iter().filter(whole).count()
            };
            let since_it_began = |store: &ReadCountingStore| {
                let reads = store.reads();
                matches!(&reads[..], [CountedRead::Typed { from: 2, .. }])
            };

            let first = ReadCountingStore::new(&inner);
            assert_eq!(told(&first, &at), tells, "{case}");
            assert_eq!(questions(&first), 1, "{case}: {:?}", first.reads());
            let entry = stream(&inner).pop().unwrap();
            assert!(telling::is_a_telling(&entry), "{case}");
            assert!(!telling::is_listed(&entry), "{case}");
            let data: serde_json::Value = entry.decode().unwrap();
            let holds = serde_json::json!({
                "session": "s", "records": named(tells), "left_out": named(leaves_out),
            });
            assert_eq!(data["told"], holds, "{case}");
            let summary = data["summary"].as_str().unwrap();
            let (said_told, said_left) = summary.split_once(telling::LEFT_OUT_SUMMARY).unwrap();
            assert_eq!(
                said_told.contains(telling::TOLD_SUMMARY),
                !tells.is_empty(),
                "{summary}"
            );
            for id in leaves_out {
                assert!(
                    said_left.contains(id) && !said_told.contains(id),
                    "{summary}"
                );
                assert!(!said_left.contains(telling::TOLD_SUMMARY), "{summary}");
            }
            for id in tells {
                assert!(
                    said_told.contains(id) && !said_left.contains(id),
                    "{summary}"
                );
            }

            let second = ReadCountingStore::new(&inner);
            assert_eq!(told(&second, &at), Vec::<String>::new(), "{case}");
            assert!(since_it_began(&second), "{case}: {:?}", second.reads());

            assert_eq!(
                told(&inner, &other),
                another_is_told,
                "{case}: another session"
            );
            let later = decision(answering("a-later", "q", "done"));
            inner
                .append(STREAM, ExpectedRevision::Any, &[later])
                .unwrap();
            assert_eq!(told(&inner, &at), ["a-later"], "{case}");
            assert_eq!(told(&inner, &at), Vec::<String>::new(), "{case}: told once");
        }
    }

    /// A DECISION OF ANOTHER RUN COSTS NO READ OF THAT RUN (spec 225): one of a run that is not live on the record
    /// is told at the reads a ruling is, those of the decisions and of the session's own run.
    #[test]
    fn a_decision_of_another_run_is_told_without_reading_that_run() {
        let typed = |from, only, types: &[&str], materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only,
            types: types.iter().map(|name| name.to_string()).collect(),
            materialized,
        };
        let reads = [
            typed(1, true, &[TYPE_DECISION_MADE], 2),
            CountedRead::LastPosition {
                stream: STREAM.to_string(),
                event_type: TYPE_RUN_STARTED.to_string(),
            },
            typed(0, true, &CARRY_OVER_TYPES, 2),
            typed(0, false, &PERCEPTION_TYPES, 3),
        ];
        let rows = [
            (ruling("d-2"), "d-2"),
            (decision_of("over", "v/implementer#0"), "d-peer"),
        ];
        for (record, id) in rows {
            let inner = run_holding(vec![ruling("d-old"), record]);
            let store = ReadCountingStore::new(&inner);
            assert_eq!(told(&store, &working_since(1)), [id]);
            assert_eq!(store.reads(), reads, "{id}");
        }
    }

    /// WHAT LANDS BETWEEN A CALL'S READ AND ITS ENTRY IS DECIDED AGAIN: a second ruling, a message about its file
    /// or another piece's decision about it, of its own run or of one that is not live, is told with the first,
    /// in one entry, one about another file is not, and the entry of a concurrent call of the session leaves
    /// nothing to tell and no second entry.
    #[test]
    fn a_record_landing_behind_a_calls_read_is_told_once() {
        let at = working_since(0);
        let of_a_twin = run_holding(vec![ruling("d-1")]);
        assert_eq!(told(&of_a_twin, &at), ["d-1"]);
        let twin = stream(&of_a_twin).pop().unwrap();
        // (what lands behind the read of the run, what the call tells, the entries then recorded)
        let (id, message) = message_about("a.rs");
        let rows = [
            (ruling("d-2"), vec!["d-1", "d-2"], 1),
            (message, vec!["d-1", &*id], 1),
            (message_about("b.rs").1, vec!["d-1"], 1),
            (
                decision_of("r", "v/implementer#0"),
                vec!["d-1", "d-peer"],
                1,
            ),
            (
                decision_of("over", "v/implementer#0"),
                vec!["d-1", "d-peer"],
                1,
            ),
            (twin, vec![], 1),
            (ev("RunNote", "{}"), vec!["d-1"], 1),
        ];
        for (landing, expected, entries) in rows {
            let case = format!("{} landing", String::from_utf8_lossy(&landing.data));
            let inner = run_holding(vec![ruling("d-1")]);
            // The first read decides there is something due, and the read of the run is the next
            // three.
            let store = ReadCountingStore::new(&inner).interleaving(3, STREAM, vec![landing]);
            assert_eq!(told(&store, &at), expected, "{case}");
            let recorded = stream(&inner);
            let recorded = recorded.iter().filter(|event| telling::is_a_telling(event));
            assert_eq!(recorded.count(), entries, "{case}");
            assert!(told(&inner, &at).is_empty(), "{case}: told once");
        }
    }

    /// A session launched while the log held no decision is told the first one there is, on a log
    /// with nothing before it too.
    #[test]
    fn a_session_begun_on_a_log_with_no_decision_is_told_the_first() {
        let store = Store::open(":memory:").unwrap();
        let at = working_since(crate::eventstore::NO_STREAM);
        assert!(told(&store, &at).is_empty());
        (store.append(STREAM, ExpectedRevision::NoStream, &[ruling("d-1")])).unwrap();
        assert_eq!(told(&store, &at), ["d-1"]);
        assert!(told(&store, &at).is_empty());
    }

    /// AN ENTRY THE STORE DID NOT WRITE IS AN ERROR THE CALL REPORTS, whether it says what is told or only
    /// what is left out: one lost in silence would have every later look read the questions again.
    #[test]
    fn an_entry_the_store_did_not_write_is_reported() {
        for since in [ruling("d-1"), decision(answering("a-other", "q", "wait"))] {
            let case = String::from_utf8_lossy(&since.data).into_owned();
            let asked = decision(asking_about("q", "specs/other.md"));
            let inner = run_holding(vec![asked, since]);
            let hearer = Hearer {
                spawn: "u/implementer#0",
                run: "r",
                at: &working_since(1),
                spec: "specs/run.md",
                root: Path::new("/p"),
                listens: Default::default(),
            };
            let told = tell(&SilentAppends { inner: &inner }, &hearer, None);
            let why = told.err();
            assert!(matches!(why, Some(Error::Backend(_))), "{case}: {why:?}");
        }
    }

    /// A PAGE OF WHAT A SESSION AT WORK IS DUE (spec 245), rulings, messages, others' decisions and answers alike,
    /// in the order recorded: all of it where it comes to the page exactly; at one unit more the oldest that
    /// fit, behind how many stay unread, those alone entered as told, and an answer that waits in no entry as
    /// left out; then it, and then nothing.
    #[test]
    fn a_call_tells_a_page_and_the_next_the_rest_with_no_answer_lost() {
        let (said, message) = message_about("a.rs");
        let ids = ["d-1", &*said, "d-peer", "a"];
        let holding = || {
            run_holding(vec![
                decision(asking_about("q", "specs/run.md")),
                ruling("d-1"),
                message.clone(),
                decision_of("r", "v/implementer#0"),
                decision(answering("a", "q", "wait")),
            ])
        };
        let (all, words) = page_told(&holding(), None);
        assert_eq!(all, ids);
        let page = units(&words);
        assert_eq!(page_told(&holding(), Some(page)), (all, words));

        let store = holding();
        let (first, words) = page_told(&store, Some(page - 1));
        assert_eq!(first, ids[..3]);
        assert!(words.starts_with(&unread_first(1)), "{words}");
        assert!(units(&words) < page, "{words}");
        let entry = stream(&store).pop().unwrap();
        let told = entry.decode::<serde_json::Value>().unwrap()["told"].take();
        let records = told["records"].as_array().unwrap();
        let named: Vec<_> = records.iter().map(|record| &record["id"]).collect();
        assert_eq!(named, ids[..3]);
        assert_eq!(told.get("left_out"), None, "{told}");
        let (second, words) = page_told(&store, Some(page - 1));
        assert_eq!(second, ["a"]);
        assert!(words.starts_with(TELLING), "no count: {words}");
        let nothing = (vec![], String::new());
        assert_eq!(page_told(&store, Some(page - 1)), nothing);
    }

    /// A RECORD LONGER THAN A PAGE (spec 245) is told by no call that has one, nor is any behind it: those before
    /// it are, and then each call says how many stay unread, at the cost of a call with nothing due, and enters
    /// nothing but, once, an answer that is not for the session. A call with no page tells them all.
    #[test]
    fn a_record_longer_than_a_page_waits_with_those_behind_it_for_a_call_with_none() {
        let long = json!({"id": "d-2", "governs": ["specs/run.md"], "summary": "y".repeat(10_000)});
        let inner = run_holding(vec![ruling("d-1"), decision(long), ruling("d-3")]);
        let page = Some(10_000);
        let (first, words) = page_told(&inner, page);
        assert_eq!(first, ["d-1"]);
        assert!(words.starts_with(&unread_first(2)), "{words}");
        let other = decision(asking_about("q", "specs/other.md"));
        let left_out = decision(answering("a", "q", "wait"));
        inner
            .append(STREAM, ExpectedRevision::Any, &[other, left_out])
            .unwrap();

        let waits = (vec![], fill(UNREAD_TOO_LONG, &[("count", "2")]));
        assert_eq!(page_told(&inner, page), waits);
        let entered = stream(&inner);
        let told = entered.last().unwrap().decode::<serde_json::Value>();
        let told = told.unwrap()["told"].take();
        assert_eq!(told["records"], json!([]));
        assert_eq!(told["left_out"][0]["id"], "a");
        let store = ReadCountingStore::new(&inner);
        assert_eq!(page_told(&store, page), waits);
        let reads = store.reads();
        assert!(
            matches!(&reads[..], [CountedRead::Typed { only: true, .. }]),
            "{reads:?}"
        );
        assert_eq!(stream(&inner), entered, "nothing more is entered");

        assert_eq!(page_told(&inner, None).0, ["d-2", "d-3"]);
        assert_eq!(page_told(&inner, page), (vec![], String::new()));
    }

    /// CALLS MADE AT ONCE WITH MORE THAN A PAGE DUE (spec 245): wherever the other's whole call lands between two
    /// reads of this one's, one tells the first page and the other the next, each with the count that stays unread
    /// behind it, and no record is in both or in neither.
    #[test]
    fn of_two_calls_at_once_each_tells_a_page_of_its_own() {
        // Each longer than the words that count what stays unread.
        let long = |id: &str| {
            let summary = "x".repeat(300);
            decision(json!({"id": id, "governs": ["specs/run.md"], "summary": summary}))
        };
        let holding = || run_holding(["d-1", "d-2", "d-3"].map(long).to_vec());
        let (_, one) = page_told(&run_holding(vec![long("d-1")]), None);
        let page = Some(units(&unread_first(1)) + units(&one));
        let alone = holding();
        let counted = ReadCountingStore::new(&alone);
        page_told(&counted, page);
        for at in 0..counted.reads().len() {
            let inner = holding();
            let counted = ReadCountingStore::new(&inner);
            let (tell, told) = std::sync::mpsc::channel();
            counted.after_call(at, move |inner| tell.send(page_told(inner, page)).unwrap());
            let mut both = vec![page_told(&counted, page)];
            both.push(told.try_recv().expect("the other called"));
            both.sort();
            for ((ids, words), (id, count)) in both.iter().zip([("d-1", 2), ("d-2", 1)]) {
                assert_eq!(ids, &[id], "behind read {at}");
                assert!(words.starts_with(&unread_first(count)), "{words}");
            }
            assert_eq!(page_told(&inner, None).0, ["d-3"], "behind read {at}");
        }
    }

    /// A hold-writer's lost append is an error the caller sees, never a hold it reports recorded.
    #[test]
    fn a_sighting_the_store_did_not_write_is_reported() {
        let err = record_hold_sighting(
            &crate::eventstore::SilentStore,
            &sighting("authentication_failed"),
        )
        .expect_err("a hold the store never wrote is not recorded");
        assert_eq!(
            err.to_string(),
            "event store: reported writing nothing for RunHeld"
        );
    }

    /// THE RELEASE (spec 105): a hold open, an operator hold included, takes one `RunReleased` by
    /// its writer, the host's or the operator's, carrying how long it stood at the caller's `now`,
    /// from its earliest `RunHeld`, and the release answers that it appended; no open hold takes
    /// nothing and the release answers so.
    #[test]
    fn a_release_appends_only_on_an_open_hold() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let held_at = |cause: &str, by: &str, ago: u64| {
            held(cause, by, "").with_valid_from(now - Duration::from_secs(ago))
        };
        let rows: [(&str, Vec<Event>, Option<u64>); 5] = [
            ("no hold", vec![], None),
            (
                "a released hold",
                vec![held_at("rate_limit", HOLD_BY_HOST, 900), released()],
                None,
            ),
            (
                "a host hold",
                vec![held_at("rate_limit", HOLD_BY_HOST, 900)],
                Some(900),
            ),
            (
                "an operator hold",
                vec![held_at("operator", HOLD_BY_OPERATOR, 500)],
                Some(500),
            ),
            (
                "a hold whose cause moved, timed from its earliest",
                vec![
                    held_at("rate_limit", HOLD_BY_HOST, 900),
                    held_at("billing_error", HOLD_BY_HOST, 100),
                ],
                Some(900),
            ),
        ];
        for by in [HOLD_BY_HOST, HOLD_BY_OPERATOR] {
            for (name, log, expected) in rows.clone() {
                let store = run_holding(log);
                let appended_before = stream(&store).len();
                let appended = release_hold(&store, by, now).unwrap();
                assert_eq!(appended, expected.is_some(), "{name} by {by}: the answer");
                let events = stream(&store);
                let mut landed = events[appended_before..].to_vec();
                match expected {
                    None => assert_eq!(types_of(&landed), Vec::<&str>::new(), "{name} by {by}"),
                    Some(ago) => {
                        let event = landed.pop().unwrap();
                        assert_eq!(event.type_, TYPE_RUN_RELEASED, "{name} by {by}");
                        let only = types_of(&landed);
                        assert_eq!(only, Vec::<&str>::new(), "{name} by {by}: one event");
                        let body: RunReleased = serde_json::from_slice(&event.data).unwrap();
                        assert_eq!(body.by, by, "{name} by {by}");
                        assert_eq!(body.held_for_s, ago, "{name} by {by}: seconds held");
                    }
                }
            }
        }
    }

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

    /// The release compares and appends too: a concurrent release leaves nothing to release, and
    /// the release answers that it appended none; a hold landing behind its read leaves one
    /// release, later.
    #[test]
    fn a_concurrent_writer_sends_a_release_back_to_re_decide() {
        let open = || held("rate_limit", HOLD_BY_HOST, "");
        let rows: [(&str, Vec<Event>, Vec<&str>, bool); 3] = [
            (
                "another release",
                vec![released()],
                vec!["RunStarted", "RunHeld", "RunReleased"],
                false,
            ),
            (
                "a second hold",
                vec![held("billing_error", HOLD_BY_HOST, "")],
                vec!["RunStarted", "RunHeld", "RunHeld", "RunReleased"],
                true,
            ),
            (
                "an unrelated event",
                vec![ev("RunNote", "{}")],
                vec!["RunStarted", "RunHeld", "RunNote", "RunReleased"],
                true,
            ),
        ];
        for (name, landing, expected, appends) in rows {
            let inner = run_holding(vec![open()]);
            let store = ReadCountingStore::new(&inner).interleaving(2, STREAM, landing);
            let appended = release_hold(&store, HOLD_BY_HOST, SystemTime::now()).unwrap();
            assert_eq!(types_of(&stream(&inner)), expected, "{name}");
            assert_eq!(appended, appends, "{name}: the answer");
        }
    }

    /// A FAILED PROBE UPGRADES (spec 105 RELEASE, THE EVENTS): a failed canary's category that
    /// asks someone (a person's, or `model_not_found`, the orchestrator's, no probe ever ending
    /// it) and differs from the open hold's cause appends one `RunHeld {by: probe}`, its detail
    /// the category, carrying the hold's latest model forward; any other category, an operator
    /// hold and a run no hold stands on take nothing.
    #[test]
    fn a_failed_probe_upgrades_only_a_differing_cause_asking_someone() {
        let billing = |model: &str| RunHeld {
            cause: "billing_error".to_string(),
            detail: "billing_error".to_string(),
            action: "fix the account's billing".to_string(),
            needs_person: true,
            by: HOLD_BY_PROBE.to_string(),
            model: model.to_string(),
        };
        let cloud = || held("cloud_credential_error", HOLD_BY_HOST, "opus");
        let model = |action: &str, needs_person, model: &str| RunHeld {
            cause: "model_not_found".to_string(),
            detail: "model_not_found".to_string(),
            action: action.to_string(),
            needs_person,
            by: HOLD_BY_PROBE.to_string(),
            model: model.to_string(),
        };
        let rows: [(&str, Vec<Event>, &str, Option<RunHeld>); 12] = [
            ("no hold", vec![], "billing_error", None),
            (
                "a released hold",
                vec![cloud(), released()],
                "billing_error",
                None,
            ),
            (
                "an operator hold",
                vec![held("operator", HOLD_BY_OPERATOR, "")],
                "billing_error",
                None,
            ),
            (
                "the hold's own cause",
                vec![cloud()],
                "cloud_credential_error",
                None,
            ),
            ("a wait-class category", vec![cloud()], "rate_limit", None),
            (
                "no category the stream named",
                vec![cloud()],
                "unknown",
                None,
            ),
            (
                "a differing person-needing category",
                vec![cloud()],
                "billing_error",
                Some(billing("opus")),
            ),
            (
                "the latest RunHeld's model is the one carried",
                vec![cloud(), held("account_on_hold", HOLD_BY_HOST, "sonnet")],
                "billing_error",
                Some(billing("sonnet")),
            ),
            (
                "a hold naming no model carries none",
                vec![held("cloud_credential_error", HOLD_BY_HOST, "")],
                "billing_error",
                Some(billing("")),
            ),
            (
                "model_not_found on an outage hold",
                vec![held("rate_limit", HOLD_BY_HOST, "opus")],
                "model_not_found",
                Some(model(MODEL, false, "opus")),
            ),
            (
                "model_not_found on a hold waiting on a person",
                vec![held_for_a_person("cloud_credential_error")],
                "model_not_found",
                Some(model(FAULT_ON_A_PERSONS_HOLD.action, true, "")),
            ),
            (
                "model_not_found on an outage after a released model_not_found hold",
                vec![
                    held("model_not_found", HOLD_BY_HOST, "opus"),
                    released(),
                    held("rate_limit", HOLD_BY_HOST, "opus"),
                ],
                "model_not_found",
                Some(model(FAULT_RECURRED.action, true, "opus")),
            ),
        ];
        for (name, log, category, expected) in rows {
            let store = run_holding(log);
            let before = holds(&store);
            record_failed_probe(&store, category).unwrap();
            let mut after = holds(&store);
            let appended = after.split_off(before.len());
            assert_eq!(after, before, "{name}: the holds already on the stream");
            assert_eq!(appended, Vec::from_iter(expected), "{name}");
        }
    }

    /// A PASSING PROBE RELEASES (spec 105 RELEASE): `RunReleased {by: probe}`, carrying how long
    /// the hold stood at the controller's `now`, lands only while the hold's latest `RunHeld` is
    /// the one the probe read; a hold re-declared since, a released hold and an unheld run take
    /// nothing.
    #[test]
    fn a_passing_probe_releases_only_the_hold_it_probed() {
        let now = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let held_ago = |cause: &str| {
            held(cause, HOLD_BY_HOST, "").with_valid_from(now - Duration::from_secs(300))
        };
        // (name, log, which event of the log the probe read (`None`: the head), released)
        let rows: [(&str, Vec<Event>, Option<usize>, bool); 5] = [
            (
                "the probed hold",
                vec![held_ago("rate_limit")],
                Some(0),
                true,
            ),
            (
                "a hold whose cause moved after the probe read it",
                vec![
                    held_ago("rate_limit"),
                    held("billing_error", HOLD_BY_HOST, ""),
                ],
                Some(0),
                false,
            ),
            (
                "a hold re-declared with the same cause after the probe read it",
                vec![held_ago("rate_limit"), held("rate_limit", HOLD_BY_HOST, "")],
                Some(0),
                false,
            ),
            (
                "a released hold",
                vec![held_ago("rate_limit"), released()],
                Some(0),
                false,
            ),
            ("an unheld run", vec![], None, false),
        ];
        for (name, log, probed, expected) in rows {
            let store = run_holding(log);
            let events = stream(&store);
            // The run stream holds the run's `RunStarted` ahead of the log.
            let probed = probed.map_or(events.last().unwrap().revision, |at| {
                events[at + 1].revision
            });
            release_probed_hold(&store, probed, now).unwrap();
            let mut landed = stream(&store).split_off(events.len());
            if !expected {
                assert_eq!(types_of(&landed), Vec::<&str>::new(), "{name}");
                continue;
            }
            let event = landed.pop().unwrap();
            assert_eq!(types_of(&landed), Vec::<&str>::new(), "{name}: one event");
            assert_eq!(event.type_, TYPE_RUN_RELEASED, "{name}");
            let body: RunReleased = serde_json::from_slice(&event.data).unwrap();
            assert_eq!(body.by, HOLD_BY_PROBE, "{name}");
            assert_eq!(body.held_for_s, 300, "{name}: seconds held");
        }
    }

    /// The probe's release compares and appends too: a hold re-declared between its read and its
    /// append sends it back to re-read, and it then releases nothing; an unrelated event lands
    /// beside it and the release still lands.
    #[test]
    fn a_hold_re_declared_behind_the_probes_read_is_not_released() {
        let rows: [(&str, Vec<Event>, Vec<&str>); 3] = [
            (
                "a re-declared hold",
                vec![held("rate_limit", HOLD_BY_HOST, "")],
                vec!["RunStarted", "RunHeld", "RunHeld"],
            ),
            (
                "another release",
                vec![released()],
                vec!["RunStarted", "RunHeld", "RunReleased"],
            ),
            (
                "an unrelated event",
                vec![ev("RunNote", "{}")],
                vec!["RunStarted", "RunHeld", "RunNote", "RunReleased"],
            ),
        ];
        for (name, landing, expected) in rows {
            let inner = run_holding(vec![held("rate_limit", HOLD_BY_HOST, "")]);
            let probed = stream(&inner).last().unwrap().revision;
            let store = ReadCountingStore::new(&inner).interleaving(2, STREAM, landing);
            release_probed_hold(&store, probed, SystemTime::now()).unwrap();
            assert_eq!(types_of(&stream(&inner)), expected, "{name}");
        }
    }

    /// `rigger hold` compares and appends too: a hold or a release landing between its read and
    /// its append sends it back to re-decide, so its `RunHeld` carries the model of the hold that
    /// landed, and none behind a release; an unrelated event leaves the model it read.
    #[test]
    fn a_hold_or_release_behind_the_operators_read_re_decides_the_carried_model() {
        let operator = |model: &str| RunHeld {
            cause: OPERATOR.to_string(),
            detail: String::new(),
            action: "pausing".to_string(),
            needs_person: true,
            by: HOLD_BY_OPERATOR.to_string(),
            model: model.to_string(),
        };
        let rows: [(&str, Vec<Event>, Vec<&str>, &str); 3] = [
            (
                "a host hold naming another model",
                vec![held("billing_error", HOLD_BY_HOST, "sonnet")],
                vec!["RunStarted", "RunHeld", "RunHeld", "RunHeld"],
                "sonnet",
            ),
            (
                "a release",
                vec![released()],
                vec!["RunStarted", "RunHeld", "RunReleased", "RunHeld"],
                "",
            ),
            (
                "an unrelated event",
                vec![ev("RunNote", "{}")],
                vec!["RunStarted", "RunHeld", "RunNote", "RunHeld"],
                "opus",
            ),
        ];
        for (name, landing, expected, model) in rows {
            let inner = run_holding(vec![held("rate_limit", HOLD_BY_HOST, "opus")]);
            let store = ReadCountingStore::new(&inner).interleaving(2, STREAM, landing);
            hold_by_operator(&store, "pausing")
                .unwrap()
                .expect("the run is live");
            assert_eq!(types_of(&stream(&inner)), expected, "{name}");
            assert_eq!(holds(&inner).pop(), Some(operator(model)), "{name}");
        }
    }

    /// `rigger hold` decides liveness on the run its hold lands on: a mint landing between its
    /// read and its append sends it back to hold the minted run and answer that run's id, and the
    /// run turning done there takes nothing and is answered done.
    #[test]
    fn a_mint_or_a_done_run_behind_the_operators_read_re_decides_liveness() {
        type Answer = fn(String) -> Result<String, NotLive>;
        let rows: [(&str, Vec<Event>, Vec<&str>, Answer); 2] = [
            (
                "a mint",
                vec![ev(TYPE_RUN_STARTED, r#"{"run":"r2"}"#)],
                vec!["RunStarted", "RunStarted", "RunHeld"],
                |_| Ok("r2".to_string()),
            ),
            (
                "the run turning done",
                vec![
                    ev("UnitStarted", r#"{"id":"u1","agent":"worker"}"#),
                    ev("UnitIntegrated", r#"{"id":"u1","commit":"aaa"}"#),
                ],
                vec!["RunStarted", "UnitStarted", "UnitIntegrated"],
                |run| Err(NotLive::Done(run)),
            ),
        ];
        for (name, landing, expected, answer) in rows {
            let inner = run_holding(vec![]);
            let run = current_run_id(&stream(&inner)).unwrap();
            let store = ReadCountingStore::new(&inner).interleaving(2, STREAM, landing);
            let held = hold_by_operator(&store, "pausing").unwrap();
            assert_eq!(held, answer(run), "{name}");
            assert_eq!(types_of(&stream(&inner)), expected, "{name}");
        }
    }

    /// A TERMINAL'S HOLD IS OF THE RUN IT LANDS ON (spec 215): given the clone's run, when the clone's
    /// next run starts behind the hold's read, or behind the read of whose the hold is, then the
    /// hold that lands says it is of that next run, and answers its id.
    #[test]
    fn a_terminals_hold_names_the_run_it_lands_on() {
        let clone = Stamp::of_clone("/work/a", "host", None);
        for (case, behind) in [("the hold's read", 3), ("the read of whose it is", 4)] {
            let backend = Store::open(":memory:").unwrap();
            let run = Namespaced::new(&backend, "p").stamped(Some(clone.clone()));
            start_fresh(&run, &[], "", "", "", "").unwrap();
            let next = clone.mark(run_started("r2", &[]));
            let store = ReadCountingStore::new(&backend);
            store.after_call(behind, move |inner| {
                let run = Namespaced::new(inner, "p");
                run.append(STREAM, ExpectedRevision::Any, &[next]).unwrap();
            });
            let terminal = Namespaced::new(&store, "p").at_a_terminal(clone.clone());
            let held = hold_by_operator(&terminal, "pausing").unwrap();
            assert_eq!(held, Ok("r2".to_string()), "{case}");
            let events = stream(&terminal);
            assert_eq!(types_of(&events), ["RunStarted", "RunStarted", "RunHeld"]);
            assert_eq!(events[2].meta[META_RUN_ID], "r2", "{case}");
        }
    }

    /// Whose the runs `run-a` and `run-b` of two clones are.
    const OF_A: [&str; 4] = ["run-a", "/work/a", "host", "a"];
    const OF_B: [&str; 4] = ["run-b", "/work/b", "host", "b"];

    /// The store of a terminal in the clone at `clone`, over `backend`.
    fn terminal<'a>(backend: &'a dyn EventStore, clone: &str) -> Namespaced<'a> {
        Namespaced::new(backend, "p").at_a_terminal(Stamp::of_clone(clone, "host", None))
    }

    /// What one writer of a run's hold did over a store, as its answer reads.
    type HoldWrite = fn(&dyn EventStore) -> String;

    /// `rigger hold`: the run it held, else why it held none.
    fn holds_it(store: &dyn EventStore) -> String {
        let held = hold_by_operator(store, "pausing").unwrap();
        held.unwrap_or_else(|why| why.to_string())
    }

    /// `rigger release`: whether it released a hold.
    fn releases_it(store: &dyn EventStore) -> String {
        let released = release_hold(store, HOLD_BY_OPERATOR, SystemTime::now());
        released.unwrap().to_string()
    }

    /// A session's sighting of a rate limit, which says nothing to a hold of that cause.
    fn sights_a_limit(store: &dyn EventStore) -> String {
        record_hold_sighting(store, &sighting("rate_limit")).unwrap();
        String::new()
    }

    /// The type and the run of each event of `store` past its first `seeded`.
    fn left_past(store: &dyn EventStore, seeded: usize) -> Vec<(String, String)> {
        (stream(store).into_iter().skip(seeded))
            .map(|mut e| {
                let run = e.meta.remove(META_RUN_ID);
                (e.type_.to_string(), run.unwrap_or_default())
            })
            .collect()
    }

    /// A CLONE HOLDS AND RELEASES ITS OWN RUN ALONE (spec 215): given two clones' runs on one record,
    /// the second started after the first and their unit of one name, when a person at a terminal
    /// of either, or of a third that has started no run, holds or releases the run, then only that
    /// clone's own run is held or released, whatever stands on the other's.
    #[test]
    fn a_terminal_holds_and_releases_its_own_clones_run_alone() {
        let hold = |whose| stamped(held("rate_limit", HOLD_BY_HOST, ""), whose);
        let (a, b, c) = ("/work/a", "/work/b", "/work/c");
        let no_run = "this clone has started no run";
        /// A row: the case, what the record holds past the two starts, the clone, the write, its
        /// answer, and the type and run of what it left.
        type Row<'a> = (
            &'a str,
            Vec<Event>,
            &'a str,
            HoldWrite,
            &'a str,
            Option<(&'a str, &'a str)>,
        );
        let rows: [Row; 9] = [
            (
                "a hold in the clone that started first",
                vec![],
                a,
                holds_it,
                "run-a",
                Some(("RunHeld", "run-a")),
            ),
            (
                "a hold in the clone that started last",
                vec![],
                b,
                holds_it,
                "run-b",
                Some(("RunHeld", "run-b")),
            ),
            (
                "a hold in a clone that has started no run",
                vec![],
                c,
                holds_it,
                no_run,
                None,
            ),
            (
                "a hold of a done run, the other's same unit at work",
                vec![of_u1("UnitIntegrated", OF_A)],
                a,
                holds_it,
                "run run-a is done",
                None,
            ),
            (
                "a hold of a live run, the other's same unit landed",
                vec![of_u1("UnitIntegrated", OF_B)],
                a,
                holds_it,
                "run-a",
                Some(("RunHeld", "run-a")),
            ),
            (
                "a release, both held",
                vec![hold(OF_A), hold(OF_B)],
                a,
                releases_it,
                "true",
                Some(("RunReleased", "run-a")),
            ),
            (
                "a release, the other alone held",
                vec![hold(OF_B)],
                a,
                releases_it,
                "false",
                None,
            ),
            (
                "a release, the other's hold ended",
                vec![hold(OF_A), hold(OF_B), stamped(released(), OF_B)],
                a,
                releases_it,
                "true",
                Some(("RunReleased", "run-a")),
            ),
            (
                "a release in a clone that has started no run",
                vec![hold(OF_A), hold(OF_B)],
                c,
                releases_it,
                "false",
                None,
            ),
        ];
        for (case, past, clone, write, answer, left) in rows {
            let backend = Store::open(":memory:").unwrap();
            let units = [OF_A, OF_B].map(|whose| of_u1("UnitStarted", whose));
            let log = [vec![started(OF_A), started(OF_B)], units.to_vec(), past].concat();
            let store = terminal(&backend, clone);
            Namespaced::new(&backend, "p")
                .append(STREAM, ExpectedRevision::Any, &log)
                .unwrap();
            assert_eq!(write(&store), answer, "{case}");
            let left: Vec<_> = (left.into_iter())
                .map(|(type_, run)| (type_.to_string(), run.to_string()))
                .collect();
            assert_eq!(left_past(&store, log.len()), left, "{case}");
        }
    }

    /// WHAT ANOTHER RUN LANDS BEHIND A WRITE'S READ DECIDES NOTHING OF IT (spec 215): given this run
    /// and another live on one record, when the other's hold, release, landing or start lands
    /// between a hold write's read and its append, then the write is sent back and still lands on
    /// this run, as it would have alone.
    #[test]
    fn what_another_run_lands_behind_a_hold_writes_read_leaves_the_write_as_it_was() {
        let hold = |whose| stamped(held("rate_limit", HOLD_BY_HOST, ""), whose);
        const OF_C: [&str; 4] = ["run-c", "/work/c", "host", "c"];
        /// A row: the case, what this run holds, the write, what lands behind its read, the
        /// write's answer, and the type of what it left.
        type Row<'a> = (&'a str, Vec<Event>, HoldWrite, Event, &'a str, &'a str);
        let rows: [Row; 5] = [
            (
                "a sighting, the other's hold of the same cause",
                vec![],
                sights_a_limit,
                hold(OF_B),
                "",
                "RunHeld",
            ),
            (
                "a release, the other's release",
                vec![hold(OF_A)],
                releases_it,
                stamped(released(), OF_B),
                "true",
                "RunReleased",
            ),
            (
                "a release, another clone's start",
                vec![hold(OF_A)],
                releases_it,
                started(OF_C),
                "true",
                "RunReleased",
            ),
            (
                "a hold, the other's same unit landed",
                vec![],
                holds_it,
                of_u1("UnitIntegrated", OF_B),
                "run-a",
                "RunHeld",
            ),
            (
                "a hold, another clone's start",
                vec![],
                holds_it,
                started(OF_C),
                "run-a",
                "RunHeld",
            ),
        ];
        for (case, ours, write, lands, answer, left) in rows {
            let backend = Store::open(":memory:").unwrap();
            let runs = [OF_B, OF_A].map(|whose| [started(whose), of_u1("UnitStarted", whose)]);
            let log = [runs.concat(), ours].concat();
            Namespaced::new(&backend, "p")
                .append(STREAM, ExpectedRevision::Any, &log)
                .unwrap();
            let store = ReadCountingStore::new(&backend);
            store.after_call(4, move |inner| {
                let record = Namespaced::new(inner, "p");
                (record.append(STREAM, ExpectedRevision::Any, &[lands])).unwrap();
            });
            let terminal = terminal(&store, "/work/a");
            assert_eq!(write(&terminal), answer, "{case}");
            assert_eq!(
                left_past(&terminal, log.len() + 1),
                [(left.to_string(), "run-a".to_string())],
                "{case}"
            );
        }
    }

    /// A CLONE'S START IS OVER ITS OWN RUN (spec 215): given two clones that each began a run on the
    /// same criteria, when the first resumes, lands a definition change and starts afresh while both
    /// runs are held, then it adopts, re-pins and ends its own run, and the other's stands held;
    /// and a third clone, which has started none, begins one.
    #[test]
    fn a_clones_start_adopts_re_pins_and_ends_its_own_run_alone() {
        use crate::run::read::read_current_hold;
        let criteria = ["one".to_string()];
        let backend = Store::open(":memory:").unwrap();
        let of = |clone: &str| {
            let stamp = Stamp::of_clone(clone, "host", None);
            Namespaced::new(&backend, "p").stamped(Some(stamp))
        };
        let (a, b, c) = (of("/work/a"), of("/work/b"), of("/work/c"));
        let ours = start_fresh(&a, &criteria, "A", "", "", "").unwrap();
        let theirs = start_fresh(&b, &criteria, "B", "", "", "").unwrap();
        assert_eq!(ensure_started(&a, &criteria).unwrap(), ours);
        assert_eq!(ensure_started(&b, &criteria).unwrap(), theirs);

        assert!(record_definition_move(&a, &ours, "A", "A2".into()).unwrap());
        let resumed = ensure_started_pinned(&a, &criteria, "A2", false, "", "", "").unwrap();
        assert_eq!(resumed, RunStart::Ready(ours.clone()));

        for clone in ["/work/a", "/work/b"] {
            sights_a_limit(&terminal(&backend, clone));
        }
        let seeded = stream(&a).len();
        let next = start_fresh(&a, &criteria, "A2", "", "", "").unwrap();
        assert_eq!(
            left_past(&a, seeded),
            [
                (TYPE_RUN_RELEASED.to_string(), ours.clone()),
                (TYPE_RUN_STARTED.to_string(), next.clone()),
            ]
        );
        let held = |store| read_current_hold(store, STREAM).unwrap().is_some();
        assert_eq!((held(&a), held(&b)), (false, true));

        let first = ensure_started(&c, &criteria).unwrap();
        assert!(![ours, theirs, next].contains(&first));
    }

    /// A CLONE'S OWN RUN IS READ FROM ITS OWN START (spec 242): given runs two clones began, the other's
    /// the newest, when the clone's hold, its current run and its run's id are read, then each finds the
    /// start in the clone's group and reads on from there, by the same reads however many records stand
    /// before the two runs.
    #[test]
    fn a_clones_own_run_is_read_from_its_start_however_long_the_record_before_it() {
        use crate::run::read::{read_current_hold, read_current_run, read_current_run_id};
        use crate::test_support::group_looked_in;
        for before in [3, 300] {
            let backend = Store::open(":memory:").unwrap();
            let of = |clone: &str| {
                let stamp = Stamp::of_clone(clone, "host", None);
                Namespaced::new(&backend, "p").stamped(Some(stamp))
            };
            let (a, b) = (of("/work/a"), of("/work/b"));
            Namespaced::new(&backend, "p")
                .append(
                    STREAM,
                    ExpectedRevision::Any,
                    &vec![ev("RunNote", "{}"); before],
                )
                .unwrap();
            let ours = start_fresh(&a, &[], "", "", "", "").unwrap();
            sights_a_limit(&terminal(&backend, "/work/a"));
            let theirs = start_fresh(&b, &[], "", "", "", "").unwrap();
            assert_ne!(ours, theirs);

            let counted = ReadCountingStore::new(&a);
            let hold = read_current_hold(&counted, STREAM).unwrap();
            let (run, current) = read_current_run(&counted, STREAM).unwrap();
            let id = read_current_run_id(&counted, STREAM).unwrap();
            assert_eq!(hold.unwrap().revision, before as Revision + 1);
            assert_eq!(types_of(&run), ["RunStarted", "RunHeld"]);
            assert_eq!((current, id), (ours.clone(), Some(ours)));

            let start = before as Revision;
            let from_it = |only, types: &[&str], materialized| {
                let slice = CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: start,
                    only,
                    types: types.iter().map(|type_| type_.to_string()).collect(),
                    materialized,
                };
                let found = group_looked_in(STREAM, "/work/a", Some(start as Position + 1));
                [found, vec![slice]].concat()
            };
            assert_eq!(
                counted.reads(),
                [
                    from_it(true, &HOLD_TYPES, 3),
                    from_it(false, &PERCEPTION_TYPES, 3),
                    from_it(true, &[TYPE_RUN_STARTED], 2),
                ]
                .concat(),
                "{before} records before"
            );
        }
    }

    /// A START STANDS IN THE GROUP OF ITS OWN CLONE (spec 242), which two clones whose path and host read
    /// as one when run together do not share; one begun through a store that names nobody is in none.
    #[test]
    fn a_start_is_in_the_group_of_the_clone_that_began_it() {
        let backend = Store::open(":memory:").unwrap();
        let of = |(clone, host): (&str, &str)| Some(Stamp::of_clone(clone, host, None));
        let rows = [
            (of(("/work/a", "bhost")), Some("run-starts/7:/work/abhost")),
            (of(("/work/ab", "host")), Some("run-starts/8:/work/abhost")),
            (None, None),
        ];
        for (whose, group) in rows {
            let store = Namespaced::new(&backend, "p").stamped(whose.clone());
            let begun = start_fresh(&store, &[], "", "", "", "").unwrap();
            let start = stream(&store).pop().unwrap();
            assert_eq!(start.meta[META_RUN_ID], begun, "{whose:?}");
            let in_group = start.meta.get(crate::eventstore::META_GROUP);
            let in_group = in_group.map(String::as_str);
            assert_eq!(in_group, group, "{whose:?}");
        }
    }

    /// The start of the run `whose` names, theirs, of the spec at `spec`.
    fn started_on(spec: &str, whose: [&str; 4]) -> Event {
        let start = RunStarted {
            run: whose[0].to_string(),
            spec: spec.to_string(),
            ..RunStarted::default()
        };
        stamped(start.to_event().unwrap(), whose)
    }

    /// The store of a driver in the clone at `/work/a`, whose run is not begun yet, over `backend`.
    fn driver_in_a(backend: &dyn EventStore) -> Namespaced<'_> {
        let stamp = Stamp::of_clone("/work/a", "host", None);
        Namespaced::new(backend, "p").stamped(Some(stamp))
    }

    /// What a start of `specs/x.md` over `store` says when it is refused, `None` when it began a run.
    fn refused_start_of_x(store: &dyn EventStore) -> Option<String> {
        let begun = start_fresh(store, &[], "", "", "", "specs/x.md");
        begun.err().map(|e| e.to_string())
    }

    /// The refusal of a start of `specs/x.md` while the clone `/work/b` on `host` has `run-b` live.
    const BUILT_BY_B: &str = "event store: run run-b of the clone /work/b on host is live and builds \
                              \"rigger/item/x\", so no second run of it is started; it is live until \
                              it is done or that clone starts another run";

    /// A SPEC ANOTHER LIVE RUN BUILDS IS NOT BUILT TWICE (spec 215): given what the record holds of
    /// another clone's runs and of this one's, when this clone begins a run of a spec, then the start
    /// is refused, naming the other's run, and records nothing, only while a live run of another
    /// clone builds that spec's item; else it begins one.
    #[test]
    fn a_start_of_a_spec_another_clones_live_run_builds_is_refused_naming_that_run() {
        const X: &str = "specs/x.md";
        const OF_B2: [&str; 4] = ["run-b2", "/work/b", "host", "b"];
        const OF_C: [&str; 4] = ["run-c", "/work/c", "host", "c"];
        const OF_A_ELSEWHERE: [&str; 4] = ["run-a", "/work/a", "host-2", "a"];
        let host = rigger_os::host::host_name();
        let nothing_there = "/no/clone/stands/here";
        let gone = ["run-g", nothing_there, &host, "g"];
        let elsewhere = format!("not-{host}");
        let unseen = ["run-g", nothing_there, &elsewhere, "g"];
        let unseen_is_live = BUILT_BY_B.replace("run-b", "run-g").replace(
            "/work/b on host",
            &format!("{nothing_there} on {elsewhere}"),
        );
        let elsewhere_is_another = BUILT_BY_B
            .replace("run-b", "run-a")
            .replace("/work/b on host", "/work/a on host-2");
        let hold = stamped(held("operator", HOLD_BY_OPERATOR, ""), OF_A);
        let done = |whose| ["UnitStarted", "UnitIntegrated"].map(|type_| of_u1(type_, whose));
        let old = |spec: &str| {
            let mut start = started_on(spec, OF_B);
            start.meta.clear();
            start
        };
        /// A row: the case, the record, the spec started, and the refusal, `None` where it begins.
        type Row<'a> = (&'a str, Vec<Event>, &'a str, Option<&'a str>);
        // A file name that gives a run's item no name of its own.
        const NAMELESS: &str = "specs/\u{8a2d}\u{8a08}.md";
        let nameless_is_built = BUILT_BY_B.replace("rigger/item/x", "rigger/item/-no-spec");
        let rows: [Row; 18] = [
            ("no run", vec![], X, None),
            ("theirs", vec![started_on(X, OF_B)], X, Some(BUILT_BY_B)),
            (
                "theirs at work",
                vec![started_on(X, OF_B), of_u1("UnitStarted", OF_B)],
                X,
                Some(BUILT_BY_B),
            ),
            (
                "theirs, this clone's own held run of another spec begun since",
                vec![started_on(X, OF_B), started_on("specs/y.md", OF_A), hold],
                X,
                Some(BUILT_BY_B),
            ),
            (
                "theirs, of a spec of that file name elsewhere",
                vec![started_on("other/x.md", OF_B)],
                X,
                Some(BUILT_BY_B),
            ),
            (
                "theirs, a third clone's of another spec begun before and since",
                vec![
                    started_on("specs/y.md", OF_C),
                    started_on(X, OF_B),
                    started_on("specs/z.md", OF_C),
                ],
                X,
                Some(BUILT_BY_B),
            ),
            (
                "theirs done",
                [vec![started_on(X, OF_B)], done(OF_B).to_vec()].concat(),
                X,
                None,
            ),
            (
                "theirs live, a third clone's of the spec before it done",
                [
                    vec![started_on(X, OF_C)],
                    done(OF_C).to_vec(),
                    vec![started_on(X, OF_B)],
                ]
                .concat(),
                X,
                Some(BUILT_BY_B),
            ),
            (
                "theirs left for another spec",
                vec![started_on(X, OF_B), started_on("specs/y.md", OF_B2)],
                X,
                None,
            ),
            (
                "theirs of another spec",
                vec![started_on("specs/y.md", OF_B)],
                X,
                None,
            ),
            (
                "theirs of no spec, as this one",
                vec![started_on("", OF_B)],
                "",
                None,
            ),
            (
                "theirs of a spec whose file name names no item, as this one",
                vec![started_on(NAMELESS, OF_B)],
                NAMELESS,
                Some(&nameless_is_built),
            ),
            (
                "theirs of another such spec",
                vec![started_on("specs/\u{4ed5}\u{69d8}.md", OF_B)],
                NAMELESS,
                None,
            ),
            ("this clone's own", vec![started_on(X, OF_A)], X, None),
            (
                "the run of a clone of this path on another machine",
                vec![started_on(X, OF_A_ELSEWHERE)],
                X,
                Some(&elsewhere_is_another),
            ),
            ("a run from before the stamps", vec![old(X)], X, None),
            (
                "the run of a clone gone from here",
                vec![started_on(X, gone)],
                X,
                None,
            ),
            (
                "the run of a clone another machine cannot be asked about",
                vec![started_on(X, unseen)],
                X,
                Some(&unseen_is_live),
            ),
        ];
        for (case, log, spec, refusal) in rows {
            let backend = Store::open(":memory:").unwrap();
            let record = Namespaced::new(&backend, "p");
            record.append(STREAM, ExpectedRevision::Any, &log).unwrap();
            let begun = start_fresh(&driver_in_a(&backend), &[], "", "", "", spec);
            let left = left_past(&record, log.len());
            match refusal {
                Some(refusal) => {
                    let refused = begun.map_err(|e| e.to_string());
                    assert_eq!(refused, Err(refusal.to_string()), "{case}");
                    assert_eq!(left, [], "{case}: a refused start records nothing");
                }
                None => assert_eq!(
                    left,
                    [(TYPE_RUN_STARTED.to_string(), begun.unwrap())],
                    "{case}"
                ),
            }
        }
    }

    /// TWO CLONES STARTING AT ONCE (spec 215): given a start of a spec no run builds, when another
    /// clone's start of it lands behind any one of the reads this start makes, the last before its own
    /// append included, then this one is refused, naming that run, and that run's start is the record's
    /// one; and where it lands between the release of the hold this start ends and its own start, the
    /// same.
    #[test]
    fn of_two_clones_starting_one_spec_at_once_the_one_that_lands_second_is_refused() {
        let theirs = || [started_on("specs/x.md", OF_B)];
        let lands = move |inner: &dyn EventStore| {
            let record = Namespaced::new(inner, "p");
            record
                .append(STREAM, ExpectedRevision::Any, &theirs())
                .unwrap();
        };
        let alone = Store::open(":memory:").unwrap();
        let counted = ReadCountingStore::new(&alone);
        assert_eq!(refused_start_of_x(&driver_in_a(&counted)), None);
        let reads = counted.reads().len();
        assert!(reads > 1, "a start reads the record before it appends");
        for at in 0..reads {
            let backend = Store::open(":memory:").unwrap();
            let store = ReadCountingStore::new(&backend);
            store.after_call(at, lands);
            let refused = refused_start_of_x(&driver_in_a(&store));
            assert_eq!(refused.as_deref(), Some(BUILT_BY_B), "behind read {at}");
            let record = Namespaced::new(&backend, "p");
            assert_eq!(
                left_past(&record, 0),
                [(TYPE_RUN_STARTED.to_string(), "run-b".to_string())],
                "behind read {at}"
            );
        }

        let backend = Store::open(":memory:").unwrap();
        let record = Namespaced::new(&backend, "p");
        let hold = stamped(held("rate_limit", HOLD_BY_HOST, ""), OF_A);
        let ours = [started_on("specs/y.md", OF_A), hold];
        record.append(STREAM, ExpectedRevision::Any, &ours).unwrap();
        let store = LandsBehind::new(&backend, TYPE_RUN_RELEASED, lands);
        let refused = refused_start_of_x(&driver_in_a(&store));
        assert_eq!(refused.as_deref(), Some(BUILT_BY_B));
        assert_eq!(
            left_past(&record, ours.len()),
            [
                (TYPE_RUN_RELEASED.to_string(), "run-a".to_string()),
                (TYPE_RUN_STARTED.to_string(), "run-b".to_string()),
            ]
        );
    }

    /// The head a launch close stamps: the newest revision of the run stream, none on an empty
    /// one.
    #[test]
    fn the_run_streams_head_is_its_newest_revision() {
        assert_eq!(
            run_stream_head(&Store::open(":memory:").unwrap()).unwrap(),
            None
        );
        let store = run_holding(vec![ev("RunNote", "{}"), ev("RunNote", "{}")]);
        let newest = stream(&store).last().unwrap().revision;
        assert_eq!(run_stream_head(&store).unwrap(), Some(newest));
        assert_eq!(
            stream(&store).len(),
            3,
            "and the head moved past the first two"
        );
        assert_ne!(newest, stream(&store)[0].revision);
    }

    /// A MINT RELEASES (spec 105): with a hold open, an operator hold included, `start_fresh`
    /// appends one `RunReleased {by: host}` ahead of its `RunStarted`; with none, its `RunStarted`
    /// alone.
    #[test]
    fn a_mint_releases_an_open_hold_ahead_of_its_run_started() {
        let rows: [(&str, Vec<Event>, Vec<&str>); 3] = [
            ("no hold", vec![], vec!["RunStarted", "RunStarted"]),
            (
                "a host hold",
                vec![held("rate_limit", HOLD_BY_HOST, "")],
                vec!["RunStarted", "RunHeld", "RunReleased", "RunStarted"],
            ),
            (
                "an operator hold",
                vec![held("operator", HOLD_BY_OPERATOR, "")],
                vec!["RunStarted", "RunHeld", "RunReleased", "RunStarted"],
            ),
        ];
        for (name, log, expected) in rows {
            let store = run_holding(log);
            start_fresh(&store, &[], "", "", "", "").unwrap();
            let events = stream(&store);
            assert_eq!(types_of(&events), expected, "{name}");
            for body in payloads_of_type(&events, TYPE_RUN_RELEASED) {
                assert_eq!(body["by"], HOLD_BY_HOST, "{name}");
            }
        }
    }

    /// A hold on a stream no run was started on is released by the first mint in no run's name.
    #[test]
    fn a_first_mints_release_of_a_hold_before_any_run_names_none() {
        let store = Store::open(":memory:").unwrap();
        let hold = held("rate_limit", HOLD_BY_HOST, "");
        store
            .append(STREAM, ExpectedRevision::Any, &[hold])
            .unwrap();
        start_fresh(&store, &[], "", "", "", "").unwrap();
        let events = stream(&store);
        assert_eq!(types_of(&events), ["RunHeld", "RunReleased", "RunStarted"]);
        assert!(!events[1].meta.contains_key(META_RUN_ID));
    }

    /// The release a mint appends is the ended run's own (spec 215): it names the run whose hold it
    /// ends, not the run the mint begins.
    #[test]
    fn a_mints_release_names_the_run_whose_hold_it_ends() {
        let store = run_holding(vec![held("rate_limit", HOLD_BY_HOST, "")]);
        let ended = current_run_id(&stream(&store)).unwrap();
        let begun = start_fresh(&store, &[], "", "", "", "").unwrap();
        assert_ne!(ended, begun);
        let of: Vec<_> = stream(&store)
            .into_iter()
            .map(|mut e| (e.type_.to_string(), e.meta.remove(META_RUN_ID)))
            .skip(2)
            .collect();
        assert_eq!(
            of,
            [
                (TYPE_RUN_RELEASED.to_string(), Some(ended)),
                (TYPE_RUN_STARTED.to_string(), Some(begun)),
            ]
        );
    }

    /// WHAT A START RECORDS FOR ANOTHER'S RUN IS THAT RUN'S (spec 215): the re-pin of the run it
    /// resumes and the release of the run it ends say whose that run's own start says it is, the
    /// new run's start says the starter, and a run whose start says nothing takes the starter.
    #[test]
    fn a_start_records_for_a_run_as_whose_that_run_is() {
        use rigger_domain::run::stamp::STAMPS;
        let of = |name: &str| Stamp::of_clone("/work/a", "host", Some(name.to_string()));
        let engine = ["/work/a", "host", "engine"];
        let console = ["/work/a", "host", "console"];
        let rows = [
            (
                "a stamped run",
                Some(of("engine")),
                engine.map(Some),
                engine,
            ),
            ("a run from before the stamps", None, [None; 3], console),
        ];
        for (case, starter, start, theirs) in rows {
            let backend = Store::open(":memory:").unwrap();
            let theirs_store = Namespaced::new(&backend, "p").stamped(starter);
            let ended = start_fresh(&theirs_store, &[], "A", "", "", "").unwrap();
            let store = Namespaced::new(&backend, "p").stamped(Some(of("console")));
            ensure_started_pinned(&store, &[], "B", true, "", "", "").unwrap();
            theirs_store
                .append(
                    STREAM,
                    ExpectedRevision::Any,
                    &[held("rate_limit", HOLD_BY_HOST, "").with_meta(META_RUN_ID, &*ended)],
                )
                .unwrap();
            let begun = start_fresh(&store, &[], "B", "", "", "").unwrap();
            let events = stream(&store);
            let said: Vec<_> = (events.iter())
                .filter(|e| e.type_ != TYPE_RUN_HELD)
                .map(|e| {
                    let says = STAMPS.map(|(key, _)| e.meta.get(key).map(String::as_str));
                    (&*e.type_, says[0], [says[1], says[2], says[3]])
                })
                .collect();
            let (ended, theirs) = (Some(&*ended), theirs.map(Some));
            assert_eq!(
                said,
                [
                    (TYPE_RUN_STARTED, ended, start),
                    (TYPE_DECISION_MADE, ended, theirs),
                    (TYPE_RUN_RELEASED, ended, theirs),
                    (TYPE_RUN_STARTED, Some(&*begun), console.map(Some)),
                ],
                "{case}"
            );
        }
    }

    /// A `rigger hold` landing between a mint's release and its `RunStarted` stands: the mint
    /// neither refuses it nor releases it, its two appends keep their order around it, and the
    /// hold stays on the log ahead of the new run's boundary, in the run it landed on.
    #[test]
    fn an_operator_hold_landing_inside_a_mint_stands() {
        let inner = run_holding(vec![held("rate_limit", HOLD_BY_HOST, "")]);
        let store = LandsBehind::new(&inner, TYPE_RUN_RELEASED, |store: &dyn EventStore| {
            store
                .append(
                    STREAM,
                    ExpectedRevision::Any,
                    &[held("operator", HOLD_BY_OPERATOR, "")],
                )
                .unwrap();
        });

        start_fresh(&store, &[], "", "", "", "").expect("the mint lands");

        let events = stream(&inner);
        assert_eq!(
            types_of(&events),
            [
                "RunStarted",
                "RunHeld",
                "RunReleased",
                "RunHeld",
                "RunStarted"
            ]
        );
        assert_eq!(
            payloads_of_type(&events, TYPE_RUN_HELD)[1]["by"],
            "operator"
        );
        let new_run = rigger_domain::ledger::project(&current_run(&events)).unwrap();
        assert_eq!(
            new_run.hold, None,
            "the hold stands in the slice it landed in"
        );
    }

    /// ONE-SHOT COMMANDS READ FROM THE BOUNDARY (spec 101): over a log holding 200,000 ledger
    /// entries and two superseded runs before the boundary, one read of the run costs exactly the
    /// boundary lookup, the carried-over knowledge by type and the run slice from the boundary
    /// with the perception types refused at the store - and a fold over it sees the current run
    /// exactly, each event once and in revision order, with every run's carried-over knowledge.
    #[test]
    fn read_run_costs_the_runs_own_events_plus_the_typed_carry_over() {
        let inner = Store::open(":memory:").unwrap();
        let fixture = seed_one_shot_fixture(&inner, STREAM, &[]);
        let store = ReadCountingStore::new(&inner);
        let events = read_run(&store, STREAM).unwrap();
        assert_eq!(store.reads(), fixture.read(STREAM));
        assert_eq!(store.materialized(), fixture.cost());
        assert_eq!(
            CARRY_OVER_TYPES,
            ["DecisionMade", "LessonLearned", "ReviewFinding"]
        );
        let types: Vec<&str> = events.iter().map(|e| e.type_.as_str()).collect();
        assert_eq!(
            types,
            [
                "DecisionMade",
                "LessonLearned",
                "ReviewFinding",
                "RunStarted",
                "RunNote",
                "DecisionMade",
                "ReviewFinding",
                "RunNote",
            ]
        );
        let revisions: Vec<i64> = events.iter().map(|e| e.revision).collect();
        let mut sorted = revisions.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(revisions, sorted, "each event once, in log order");
        assert_eq!(current_run(&events).len(), 5);
        assert_eq!(current_run(&events)[0].revision, fixture.boundary);
        assert_eq!(current_run_id(&events).as_deref(), Some("run-c"));
    }

    /// A READ OF THE RUN IS A LOG PREFIX (spec 101): a writer that appends a decision and then a
    /// spawn result between the read's two typed reads leaves the read holding both (the
    /// decision is never missing beside the later result), and one that appends after the read's
    /// last call leaves it holding neither - either way the read is every non-perception event of
    /// the run up to one head, in log order.
    #[test]
    fn read_run_is_a_log_prefix_whatever_a_concurrent_writer_appends_between_its_reads() {
        let late = || {
            vec![
                ev("DecisionMade", r#"{"id":"d-late"}"#),
                ev("SpawnResult", r#"{"id":"s-late"}"#),
            ]
        };
        let read_with_writer_after = |call: usize| -> Vec<String> {
            let inner = Store::open(":memory:").unwrap();
            seed_one_shot_fixture(&inner, STREAM, &[]);
            let store = ReadCountingStore::new(&inner).interleaving(call, STREAM, late());
            let events = read_run(&store, STREAM).unwrap();
            let positions: Vec<u64> = crate::test_support::positions_of(&events);
            let mut ordered = positions.clone();
            ordered.sort_unstable();
            ordered.dedup();
            assert_eq!(positions, ordered, "each event once, in log order");
            events.into_iter().map(|e| e.type_).collect()
        };
        let before = [
            "DecisionMade",
            "LessonLearned",
            "ReviewFinding",
            "RunStarted",
            "RunNote",
            "DecisionMade",
            "ReviewFinding",
            "RunNote",
        ];
        assert_eq!(
            read_with_writer_after(1),
            [&before[..], &["DecisionMade", "SpawnResult"]].concat(),
            "a write between the two typed reads is read whole"
        );
        assert_eq!(
            read_with_writer_after(2),
            before,
            "a write after the last read is not read at all"
        );
    }

    /// THE CURRENT RUN IN ONE READ (spec 101): [`read_current_run`] hands back the current run's
    /// slice and its id from exactly one read of the current run (spec 190) - the boundary lookup
    /// and the run's slice from it - materializing the run's own events and no earlier run's.
    #[test]
    fn read_current_run_is_the_current_run_and_its_id_from_one_read() {
        let inner = Store::open(":memory:").unwrap();
        let fixture = seed_one_shot_fixture(&inner, STREAM, &[]);
        let store = ReadCountingStore::new(&inner);
        let (events, run_id) = crate::run::read::read_current_run(&store, STREAM).unwrap();
        assert_eq!(store.reads(), fixture.read_current(STREAM));
        assert_eq!(store.materialized(), fixture.run_events);
        assert_eq!(run_id, "run-c");
        assert_eq!(
            events.iter().map(|e| e.type_.as_str()).collect::<Vec<_>>(),
            [
                "RunStarted",
                "RunNote",
                "DecisionMade",
                "ReviewFinding",
                "RunNote"
            ]
        );

        let empty = Store::open(":memory:").unwrap();
        empty
            .append(
                STREAM,
                ExpectedRevision::NoStream,
                &[ev("UnitStarted", "{}")],
            )
            .unwrap();
        let (events, run_id) = crate::run::read::read_current_run(&empty, STREAM).unwrap();
        assert_eq!(run_id, "", "no run started names no run");
        assert_eq!(
            events.len(),
            1,
            "with no run started the whole stream is the run"
        );
    }

    /// With no run started the whole stream is the run: one typed read from revision 0 refusing
    /// only the perception types, after the boundary lookup found nothing.
    #[test]
    fn read_run_with_no_run_started_reads_every_non_perception_event() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let inner = Store::open(db.to_str().unwrap()).unwrap();
        insert_pre_ledger_rows(
            &db,
            STREAM,
            &[
                ev("UnitStarted", "{}"),
                ev("EdgeInferred", "{}"),
                ev("DecisionMade", "{}"),
                ev("CodeEntityExtracted", "{}"),
            ],
        );
        let store = ReadCountingStore::new(&inner);
        let types: Vec<String> = read_run(&store, STREAM)
            .unwrap()
            .into_iter()
            .map(|e| e.type_)
            .collect();
        assert_eq!(types, ["UnitStarted", "DecisionMade"]);
        assert_eq!(
            store.reads(),
            [
                crate::test_support::CountedRead::LastPosition {
                    stream: STREAM.to_string(),
                    event_type: TYPE_RUN_STARTED.to_string(),
                },
                crate::test_support::CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 0,
                    only: false,
                    types: PERCEPTION_TYPES.iter().map(|t| t.to_string()).collect(),
                    materialized: 2,
                },
            ]
        );
    }

    /// The run reads in LOG order, with or without a boundary: rows a stale writer left at
    /// revisions out of position order come back as the log recorded them (so `rigger watch`
    /// still sees the disorder), never re-sorted into revision order.
    #[test]
    fn read_run_hands_the_run_back_in_log_order_with_and_without_a_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let revisions_read = |seed: &[&str], tail: [(&str, i64); 2]| -> Vec<i64> {
            let path = dir.path().join(format!("{}.db", seed.len()));
            let path = path.to_str().unwrap();
            let store = Store::open(path).unwrap();
            let events: Vec<Event> = seed.iter().map(|t| ev(t, "{}")).collect();
            store
                .append(STREAM, ExpectedRevision::NoStream, &events)
                .unwrap();
            let conn = rusqlite::Connection::open(path).unwrap();
            for (type_, revision) in tail {
                conn.execute(
                    "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, \
                     revision) VALUES (?1, ?2, ?3, X'7b7d', '{}', 0, 0, ?4)",
                    rusqlite::params![STREAM, type_, format!("tail-{revision}"), revision],
                )
                .unwrap();
            }
            read_run(&store, STREAM)
                .unwrap()
                .iter()
                .map(|e| e.revision)
                .collect()
        };
        assert_eq!(
            revisions_read(
                &["UnitStarted", "UnitStatus"],
                [("Note", 1005), ("Note", 1001)]
            ),
            [0, 1, 1005, 1001],
            "no boundary: the whole non-perception stream, in log order"
        );
        assert_eq!(
            revisions_read(
                &["RunStarted", "DecisionMade", "Note"],
                [("DecisionMade", 1005), ("Note", 1001)]
            ),
            [0, 1, 2, 1005, 1001],
            "a boundary: the carry-over and the run slice merged in log order"
        );
    }

    /// How many `RunStarted` boundaries `events` holds.
    fn run_started_count(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|e| e.type_ == TYPE_RUN_STARTED)
            .count()
    }

    /// One `(base, base_tip, spec)` triple a run is started with.
    type Launch<'a> = (&'a str, &'a str, &'a str);

    /// A field of the run's `RunStarted` is stamped ONCE, at mint: a run minted with `mint`
    /// reads back `stamped` through `read` (`stamped_why`); a same-criteria resume passing the
    /// DIFFERENT `adopt` values adopts that run, appends no second boundary and keeps `stamped`
    /// (`kept_why`); and a mint with every value empty reads back `bare` (`bare_why`).
    #[allow(clippy::too_many_arguments)]
    fn assert_stamped_once_at_mint(
        mint: Launch,
        adopt: Launch,
        read: fn(&[Event]) -> Option<String>,
        stamped: &str,
        stamped_why: &str,
        kept_why: &str,
        bare: Option<&str>,
        bare_why: &str,
    ) {
        let store = Store::open(":memory:").unwrap();
        let crit = ["crit".to_string()];
        let (base, tip, spec) = mint;
        let minted = start_fresh(&store, &crit, "def", base, tip, spec).unwrap();
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(read(&events).as_deref(), Some(stamped), "{stamped_why}");

        let (base, tip, spec) = adopt;
        let out = ensure_started_pinned(&store, &crit, "def", false, base, tip, spec).unwrap();
        assert_eq!(
            out.run(),
            minted,
            "the same-criteria resume adopts the minted run rather than re-minting"
        );
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            run_started_count(&events),
            1,
            "adopt appends no second RunStarted"
        );
        assert_eq!(read(&events).as_deref(), Some(stamped), "{kept_why}");

        let bare_store = Store::open(":memory:").unwrap();
        start_fresh(&bare_store, &crit, "def", "", "", "").unwrap();
        let bare_events = bare_store
            .read_stream(STREAM, 0, Direction::Forward)
            .unwrap();
        assert_eq!(read(&bare_events).as_deref(), bare, "{bare_why}");
    }

    crate::test_cases! {
        /// Spec 38, criterion 3: the run-branch base a run anchors on is stamped as `META_BASE`
        /// on its RunStarted at mint, so `rigger status`/`rigger dash` - which cannot see the
        /// run's `--base` flag - read the run's ACTUAL base from the log. It is stamped ONCE (on
        /// the mint) and an adopting resume keeps it, so the base never drifts across steps. A
        /// mint with an EMPTY base (a repo-less path, an offline replay) stamps nothing, so a
        /// reader falls back to live resolution rather than reading an empty string.
        the_resolved_base_is_persisted_on_the_run_start_and_survives_adopt:
            assert_stamped_once_at_mint(
                ("origin/develop", "", ""),
                ("origin/other", "", ""),
                current_run_base,
                "origin/develop",
                "start_fresh stamps the resolved base as RunStarted metadata",
                "adopt keeps the base the original mint stamped; it never re-stamps",
                None,
                "an empty base is not stamped; the reader reports no persisted base",
            );
        /// Spec 91: the run branch's tip commit sha AT run start is persisted in the
        /// RunStarted BODY (unlike `base`, a ref, which lives only in metadata) at mint, so
        /// the checkin stage's `mutation` gate can diff the whole spec against the tree BEFORE
        /// any implement unit began - never a `git merge-base` with the run branch, which has
        /// already moved past this point by the time that stage's own worktree exists. It is
        /// stamped ONCE (on the mint) and an adopting resume keeps it, so the tip never drifts
        /// across steps even as the real run branch advances underneath. A mint with an EMPTY
        /// tip (a repo-less path, an offline replay) decodes back empty, so the reader reports
        /// no persisted tip and the mutation gate's own `test -n` guard refuses loud rather
        /// than sweeping an empty diff.
        the_base_tip_is_persisted_on_the_run_start_and_survives_adopt:
            assert_stamped_once_at_mint(
                ("origin/develop", "abc123deadbeef", ""),
                ("origin/other", "111222deadbeef", ""),
                current_run_base_tip,
                "abc123deadbeef",
                "start_fresh persists the run branch's tip in the RunStarted body",
                "adopt keeps the tip the original mint stamped; it never re-stamps",
                None,
                "an empty tip is not stamped; the reader reports no persisted base tip",
            );
        /// Spec 82, criterion 1: the spec file path a run was launched with is persisted in
        /// the RunStarted BODY at mint (unlike `base`, which lives only in metadata), so
        /// `ledger::RunState::apply`'s plain decode of the event picks it up like `run`/
        /// `criteria`/`definition` - no new parameter threaded through `release_ready`'s
        /// callers. It is stamped ONCE (on the mint) and an adopting resume keeps it,
        /// mirroring `base`'s mint-only persistence. A mint with an EMPTY spec path (an
        /// offline replay, a no-spec workflow run) decodes back as empty - the reader
        /// (`ledger::RunState`) then degrades the PR head-name derivation to the run-short-id
        /// alone.
        the_spec_path_is_persisted_on_the_run_start_and_survives_adopt:
            assert_stamped_once_at_mint(
                ("", "", "specs/82-unique-pr-heads.md"),
                ("", "", "specs/99-other.md"),
                |events| adopted_run(events, &["crit".to_string()], false, true).map(|run| run.spec),
                "specs/82-unique-pr-heads.md",
                "start_fresh persists the launching spec path in the RunStarted body",
                "adopt keeps the spec path the original mint stamped; it never re-stamps",
                Some(""),
                "",
            );
    }

    /// The terminal-for-adoption rule at the store's adopt-or-mint (spec 112, *Relaunch*): a run
    /// entry naming a spec (it passes the spec path) mints past a latest run its plan-critique
    /// gate stopped on a spec defect, while the conductor's own adopt-or-mint, which names none,
    /// adopts that run - and, once the entry has minted, the run the entry ensured.
    #[test]
    fn a_run_entry_naming_a_spec_mints_past_a_stopped_run_the_conductor_adopts() {
        let store = Store::open(":memory:").unwrap();
        let criteria = ["crit".to_string()];
        let stopped = start_fresh(&store, &criteria, "", "", "", "specs/a.md").unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[ev(
                    rigger_domain::ledger::TYPE_UNIT_ESCALATED,
                    r#"{"id":"plan-critique","reason":"amend the spec"}"#,
                )],
            )
            .unwrap();
        let adopted_by_the_conductor = ensure_started(&store, &criteria).unwrap();
        let entry = ensure_started_pinned(&store, &criteria, "", false, "", "", "specs/a.md")
            .unwrap()
            .run()
            .to_string();
        assert_eq!(
            (
                adopted_by_the_conductor == stopped,
                entry != stopped,
                ensure_started(&store, &criteria).unwrap() == entry,
            ),
            (true, true, true),
            "the conductor adopts the stopped run, the entry naming the spec mints past it, and \
             the conductor then adopts the run the entry minted"
        );
    }

    #[test]
    fn ensure_started_mints_a_fresh_run_on_an_empty_store() {
        let store = Store::open(":memory:").unwrap();
        let run = ensure_started(&store, &["crit".to_string()]).unwrap();
        assert!(!run.is_empty(), "a fresh run id is minted");

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let starts: Vec<_> = events
            .iter()
            .filter(|e| e.type_ == TYPE_RUN_STARTED)
            .collect();
        assert_eq!(starts.len(), 1, "exactly one RunStarted is appended");
        assert_eq!(
            starts[0].meta.get(META_RUN_ID).map(String::as_str),
            Some(run.as_str()),
            "the RunStarted carries its own run id in metadata"
        );
        assert_eq!(
            adopted_run(&events, &["crit".to_string()], false, true).map(|started| started.run),
            Some(run),
            "the minted run is the one a same-criteria step adopts"
        );
    }

    #[test]
    fn ensure_started_adopts_the_same_criteria_run_without_re_minting() {
        // Resume / idle re-run / replay step: the same criteria adopt the existing run and
        // append NOTHING, so a run is never fragmented across driver processes.
        let store = Store::open(":memory:").unwrap();
        let first = ensure_started(&store, &["crit".to_string()]).unwrap();
        let again = ensure_started(&store, &["crit".to_string()]).unwrap();
        assert_eq!(first, again, "the same criteria adopt the same run id");

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            run_started_count(&events),
            1,
            "adopting a run appends no second RunStarted"
        );
    }

    #[test]
    fn start_fresh_mints_a_new_run_even_when_the_criteria_match() {
        // `rigger run --fresh`: the operator's explicit "start over". Where `ensure_started`
        // ADOPTS a same-criteria run, `start_fresh` ALWAYS appends a new boundary, so a run
        // wedged in a terminal state (e.g. an escalated plan-critique) whose spec is
        // unchanged can be re-run cleanly. The prior run stays in the log; the new slice
        // begins after it.
        let store = Store::open(":memory:").unwrap();
        let first = ensure_started(&store, &["crit".to_string()]).unwrap();
        // Some residue lands in the first run (a terminal escalation, say).
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[ev(
                    "UnitStatus",
                    r#"{"id":"plan-critique","status":"escalated"}"#,
                )],
            )
            .unwrap();

        let fresh = start_fresh(&store, &["crit".to_string()], "", "", "", "").unwrap();
        assert_ne!(
            first, fresh,
            "start_fresh mints a distinct run even though the criteria are identical"
        );

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            run_started_count(&events),
            2,
            "--fresh appended a second RunStarted rather than adopting the wedged run"
        );
        // The current slice is the fresh boundary onward - the prior run's escalated residue
        // sits BEFORE it and can never seed live work, so the gate runs anew.
        let slice = current_run(&events);
        assert_eq!(current_run_id(&events).as_deref(), Some(fresh.as_str()));
        assert!(
            !slice
                .iter()
                .any(|e| String::from_utf8_lossy(&e.data).contains("escalated")),
            "the prior run's terminal residue is excluded from the fresh run's slice"
        );
        // A subsequent ensure_started (as the conductor calls internally) ADOPTS the fresh
        // boundary - so `rigger run --fresh` drives the clean run it just began.
        let adopted = ensure_started(&store, &["crit".to_string()]).unwrap();
        assert_eq!(
            adopted, fresh,
            "the conductor adopts the freshly-started run"
        );
    }

    #[test]
    fn ensure_started_mints_a_new_run_when_the_criteria_change() {
        // A new campaign (different acceptance criteria) begins a fresh run, so the prior
        // campaign's residue is left behind the new boundary.
        let store = Store::open(":memory:").unwrap();
        let first = ensure_started(&store, &["old".to_string()]).unwrap();
        let second = ensure_started(&store, &["new".to_string()]).unwrap();
        assert_ne!(first, second, "changed criteria begin a distinct run");

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            run_started_count(&events),
            2,
            "the new campaign appended its own RunStarted"
        );
        assert_eq!(current_run_id(&events).as_deref(), Some(second.as_str()));
    }

    #[test]
    fn ensure_started_over_legacy_events_leaves_them_before_the_boundary() {
        // The Gap 11 case: a store holding stale non-terminal units of an aborted
        // pre-run-id run. The first run begins here; the stale units are before the
        // RunStarted, so the current run's slice never contains them.
        let store = Store::open(":memory:").unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[
                    ev("UnitStarted", r#"{"id":"u-zombie"}"#),
                    ev(
                        "SpawnRequested",
                        r#"{"id":"u-zombie/implementer#0","unit":"u-zombie"}"#,
                    ),
                ],
            )
            .unwrap();

        ensure_started(&store, &["crit".to_string()]).unwrap();

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let slice = current_run(&events);
        assert_eq!(slice.len(), 1, "only the RunStarted is in the fresh run");
        assert_eq!(slice[0].type_, TYPE_RUN_STARTED);
        assert!(
            !slice
                .iter()
                .any(|e| String::from_utf8_lossy(&e.data).contains("zombie")),
            "the aborted prior run's zombies are before the boundary and never live"
        );
    }

    // --- Definition pinning (spec 13, unit 1) ---

    #[test]
    fn a_fresh_run_pins_its_definition_hash_at_start() {
        // A new campaign pins the current definition hash on its RunStarted - the anchor a
        // later live-run step re-checks. This is the "a run pins its definition hash at
        // start" done-when, and the fresh-run-is-free path (no prior pin, no halt).
        let store = Store::open(":memory:").unwrap();
        let out = ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "")
            .unwrap();
        assert!(
            matches!(out, RunStart::Ready(_)),
            "a fresh run is always free"
        );

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let started = adopted_run(&events, &["crit".to_string()], false, true).unwrap();
        assert_eq!(
            started.definition, "hash-A",
            "the RunStarted pins the current definition hash"
        );
        assert_eq!(effective_definition(&current_run(&events)), "hash-A");
    }

    #[test]
    fn adopting_a_run_whose_definition_is_unchanged_is_free() {
        // A plain step over an unchanged definition adopts the run and appends nothing - the
        // steady-state resume, unaffected by pinning.
        let store = Store::open(":memory:").unwrap();
        ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "").unwrap();
        let out = ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "")
            .unwrap();
        assert!(
            matches!(out, RunStart::Ready(_)),
            "an unchanged definition adopts, does not drift"
        );
        assert_eq!(
            run_started_count(&store.read_stream(STREAM, 0, Direction::Forward).unwrap()),
            1,
            "adopting appends no second RunStarted"
        );
    }

    #[test]
    fn a_live_run_under_a_drifted_definition_reports_drift_and_appends_nothing() {
        // The sharpest exposure spec 13 names: a mid-campaign definition edit. A live-run
        // step whose on-disk hash differs from the pinned hash is RunStart::Drifted (the CLI
        // then HALTS loudly), and - crucially - drift is a pure READ: nothing is appended, so
        // re-running the drifted step re-surfaces the same halt every time until it is resolved.
        let store = Store::open(":memory:").unwrap();
        ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "").unwrap();
        let before = store
            .read_stream(STREAM, 0, Direction::Forward)
            .unwrap()
            .len();

        let out = ensure_started_pinned(&store, &["crit".to_string()], "hash-B", false, "", "", "")
            .unwrap();
        match out {
            RunStart::Drifted {
                pinned, current, ..
            } => {
                assert_eq!(pinned, "hash-A", "drift names the pinned hash");
                assert_eq!(current, "hash-B", "drift names the on-disk hash");
            }
            other => panic!("expected Drifted, got {other:?}"),
        }
        assert_eq!(
            store
                .read_stream(STREAM, 0, Direction::Forward)
                .unwrap()
                .len(),
            before,
            "a drift halt appends nothing - it re-surfaces on every step until resolved"
        );
    }

    /// A RUN OF ANOTHER ITEM IS NOT ADOPTED (spec 165): on a non-empty `base_tip` a same-criteria
    /// run whose recorded spec names another item answers [`RunStart::OnAnotherItem`], its drifted
    /// pin unread and nothing appended, though a rebase was asked for. A spec moved with its stem
    /// kept, and a caller that anchored no item, re-pin the run, which appends one record.
    #[test]
    fn a_run_of_another_item_is_refused_before_its_pin_and_appends_nothing() {
        // (the spec recorded, the tip handed, the spec handed, the items refused on)
        type Row<'a> = (&'a str, &'a str, &'a str, Option<(&'a str, &'a str)>);
        let rows: [Row; 4] = [
            (
                "specs/foo.md",
                "tip",
                "specs/bar.md",
                Some(("rigger/item/foo", "rigger/item/bar")),
            ),
            (
                "",
                "tip",
                "specs/foo.md",
                Some(("rigger/item/-no-spec", "rigger/item/foo")),
            ),
            ("specs/foo.md", "tip", "moved/foo.md", None),
            ("specs/foo.md", "", "specs/bar.md", None),
        ];
        for row in rows {
            let (recorded, tip, handed, items) = row;
            let store = Store::open(":memory:").unwrap();
            let crit = ["crit".to_string()];
            let run = start_fresh(&store, &crit, "hash-A", "", "tip", recorded).unwrap();
            let out =
                ensure_started_pinned(&store, &crit, "hash-B", true, "", tip, handed).unwrap();
            let (expected, records) = match items {
                Some((recorded, current)) => (
                    RunStart::OnAnotherItem {
                        run,
                        recorded: recorded.to_string(),
                        current: current.to_string(),
                    },
                    1,
                ),
                None => (
                    RunStart::Rebased {
                        run,
                        pinned: "hash-A".to_string(),
                        current: "hash-B".to_string(),
                    },
                    2,
                ),
            };
            let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
            assert_eq!((out, events.len()), (expected, records), "{row:?}");
        }
    }

    #[test]
    fn rebase_definition_records_the_supersession_and_subsequent_steps_are_free() {
        // `--rebase-definition` records the supersession (old -> new) and continues; a plain
        // step AFTER the rebase sees the effective pin advanced to the new hash and no longer
        // halts. This is the "records the supersession and continues" done-when.
        let store = Store::open(":memory:").unwrap();
        ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "").unwrap();

        let out = ensure_started_pinned(&store, &["crit".to_string()], "hash-B", true, "", "", "")
            .unwrap();
        match out {
            RunStart::Rebased {
                pinned, current, ..
            } => {
                assert_eq!((pinned.as_str(), current.as_str()), ("hash-A", "hash-B"));
            }
            other => panic!("expected Rebased, got {other:?}"),
        }

        // The supersession is recorded on the log (old and new hashes both legible) without a
        // second RunStarted moving the run boundary.
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let rebase = events
            .iter()
            .find(|e| e.type_ == TYPE_DECISION_MADE)
            .expect("the rebase is recorded as a DecisionMade (no new event type)");
        assert_eq!(
            rebase.meta.get(META_DEFINITION).map(String::as_str),
            Some("hash-B")
        );
        assert_eq!(
            rebase.meta.get(META_DEFINITION_PRIOR).map(String::as_str),
            Some("hash-A")
        );
        assert_eq!(
            run_started_count(&events),
            1,
            "a rebase does NOT append a second RunStarted (the run boundary is unchanged)"
        );
        assert_eq!(
            effective_definition(&current_run(&events)),
            "hash-B",
            "the effective pin advances to the rebased-to hash"
        );

        // A plain step on the (now new) definition is free - the rebase is not re-litigated.
        let after =
            ensure_started_pinned(&store, &["crit".to_string()], "hash-B", false, "", "", "")
                .unwrap();
        assert!(
            matches!(after, RunStart::Ready(_)),
            "after a rebase, a plain step on the new definition no longer drifts"
        );
    }

    #[test]
    fn an_unpinned_definition_never_drifts() {
        // The back-compat guard: a run started with no pin (empty definition - a legacy run,
        // or the conductor's own unpinned `ensure_started`), and a caller passing no
        // definition (pinning disabled), both take the free path unconditionally.
        let store = Store::open(":memory:").unwrap();
        // A legacy/unpinned run start.
        ensure_started_pinned(&store, &["crit".to_string()], "", false, "", "", "").unwrap();
        // A pinned caller against an unpinned run: free (the run pinned nothing to drift from).
        assert!(matches!(
            ensure_started_pinned(&store, &["crit".to_string()], "hash-Z", false, "", "", "")
                .unwrap(),
            RunStart::Ready(_)
        ));
        // A pin exists but the caller passes no definition (pinning disabled): free.
        let store2 = Store::open(":memory:").unwrap();
        ensure_started_pinned(&store2, &["crit".to_string()], "hash-A", false, "", "", "").unwrap();
        assert!(matches!(
            ensure_started_pinned(&store2, &["crit".to_string()], "", false, "", "", "").unwrap(),
            RunStart::Ready(_)
        ));
    }

    #[test]
    fn ensure_started_is_the_unpinned_convenience_and_still_adopts() {
        // The 2-arg `ensure_started` the conductor calls is unpinned: it delegates to
        // `ensure_started_pinned` with an empty definition, so it never drifts and adopts a
        // same-criteria run exactly as before pinning existed.
        let store = Store::open(":memory:").unwrap();
        let first = ensure_started(&store, &["crit".to_string()]).unwrap();
        let again = ensure_started(&store, &["crit".to_string()]).unwrap();
        assert_eq!(first, again, "unpinned ensure_started adopts the same run");
    }

    #[test]
    fn effective_definition_folds_the_last_rebase_over_the_pinned_start() {
        // The fold rule: the current pin is the RunStarted's definition advanced by the LAST
        // rebase record in the slice - so a run rebased A->B->C is effectively pinned at C.
        let store = Store::open(":memory:").unwrap();
        let run = start_fresh(&store, &["crit".to_string()], "hash-A", "", "", "").unwrap();
        record_rebase(
            &store,
            &[],
            &run,
            "hash-A",
            "hash-B".into(),
            CAUSE_REBASE_FLAG,
        )
        .unwrap();
        record_rebase(
            &store,
            &[],
            &run,
            "hash-B",
            "hash-C".into(),
            CAUSE_REBASE_FLAG,
        )
        .unwrap();
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(effective_definition(&current_run(&events)), "hash-C");
    }

    /// A move of the run branch re-pins the run only when it is the run's own change: the
    /// checkout matched the pin before the move and differs after it. A checkout that already
    /// differed from the pin (an edit from outside the run), a move that left the definition as
    /// it was, an unpinned run and a run that is no longer current record nothing; a landing
    /// rolled back re-pins back, so each move's pin follows the checkout.
    #[test]
    fn a_run_branch_move_re_pins_only_the_runs_own_definition_change() {
        type Row = (
            &'static str,
            &'static str,
            bool,
            &'static [(&'static str, &'static str)],
        );
        // (case, pin, superseded, moves as (before, after)) => (what each move recorded, the pin)
        let rows: [(Row, &[bool], &str); 6] = [
            (
                ("the run's landing re-pins", "A", false, &[("A", "B")]),
                &[true],
                "B",
            ),
            (
                (
                    "an outside edit before the move does not",
                    "A",
                    false,
                    &[("X", "B")],
                ),
                &[false],
                "A",
            ),
            (
                (
                    "an unchanged definition does not",
                    "A",
                    false,
                    &[("A", "A")],
                ),
                &[false],
                "A",
            ),
            (
                ("an unpinned run does not", "", false, &[("A", "B")]),
                &[false],
                "",
            ),
            (
                (
                    "a rolled-back landing re-pins back",
                    "A",
                    false,
                    &[("A", "B"), ("B", "A")],
                ),
                &[true, true],
                "A",
            ),
            (
                ("a superseded run does not", "A", true, &[("A", "B")]),
                &[false],
                "A",
            ),
        ];
        for ((name, pin, superseded, moves), recorded, pinned) in rows {
            let store = Store::open(":memory:").unwrap();
            let run = start_fresh(&store, &["crit".to_string()], pin, "", "", "").unwrap();
            if superseded {
                start_fresh(&store, &["crit".to_string()], pin, "", "", "").unwrap();
            }
            let got: Vec<bool> = moves
                .iter()
                .map(|&(before, after)| {
                    record_definition_move(&store, &run, before, after.into()).unwrap()
                })
                .collect();
            assert_eq!(got, recorded, "{name}: what each move recorded");
            let events = read_run(&store, STREAM).unwrap();
            assert_eq!(
                effective_definition(&current_run(&events)),
                pinned,
                "{name}: the pin"
            );
        }
    }

    /// EVERY PIN CARRIES THE WORKFLOW IT PUTS IN FORCE (spec 220): the start's, the operator's re-pin
    /// and the run's own landing, each as its record's `workflow` metadata, and none on a record whose
    /// writer had none. An adopted run and one that halts on drift record nothing.
    #[test]
    fn a_start_and_each_re_pin_carry_the_workflow_they_put_in_force() {
        let store = Store::open(":memory:").unwrap();
        let of = |hash, workflow| Definition { hash, workflow };
        let ensure = |definition, rebase| {
            ensure_started_pinned(&store, &[], definition, rebase, "", "", "").unwrap()
        };
        let run = ensure(of("A", "one"), false).run().to_string();
        ensure(of("A", "unread"), false);
        ensure(of("B", "unread"), false);
        ensure(of("B", "two"), true);
        for (before, after) in [("B", of("C", "three")), ("C", of("D", ""))] {
            assert!(record_definition_move(&store, &run, before, after).unwrap());
        }
        start_fresh(&store, &[], of("E", "four"), "", "", "").unwrap();
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let carried: Vec<Option<&str>> = (events.iter())
            .map(|e| e.meta.get("workflow").map(String::as_str))
            .collect();
        let each = [Some("one"), Some("two"), Some("three"), None, Some("four")];
        assert_eq!(carried, each);
    }

    #[test]
    fn a_pin_is_scoped_to_its_run_a_fresh_boundary_repins_free() {
        // The new-campaign / --fresh path: a fresh boundary over a DIFFERENT definition is
        // always free (it pins the current hash, drifting against no prior run), and the drift
        // check reads only the CURRENT run's pin - a prior run's pin never leaks across.
        let store = Store::open(":memory:").unwrap();
        // Run 1 pins hash-A.
        ensure_started_pinned(&store, &["crit".to_string()], "hash-A", false, "", "", "").unwrap();
        // A NEW campaign (different criteria) begins its own fresh run pinning the current def.
        let out =
            ensure_started_pinned(&store, &["other".to_string()], "hash-B", false, "", "", "")
                .unwrap();
        assert!(
            matches!(out, RunStart::Ready(_)),
            "a fresh boundary for a new campaign is free even against a different definition"
        );
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            run_started_count(&events),
            2,
            "the new campaign appended its own pinned RunStarted"
        );
        assert_eq!(
            effective_definition(&current_run(&events)),
            "hash-B",
            "the current run's pin is the fresh boundary's, not run 1's"
        );
    }

    /// A RUN BOUNDARY NOBODY CAN LOCATE IS NOT A BOUNDARY, and this module writes the two
    /// events every later read of the log is partitioned by.
    ///
    /// Both writes used to hand their append report to `?;` and throw it away, which
    /// compiled unchanged when the interface stopped promising a position. A store that wrote
    /// nothing then handed `ensure_started` a run id for a run the log does not contain,
    /// and every later `current_run_id` / `current_run_base` / attribution read would
    /// partition the stream against a boundary that was never recorded - silently, and for
    /// the whole run. So both ask the same authority the other single-event seams ask.
    #[test]
    fn a_run_boundary_the_store_did_not_write_is_never_reported_as_started() {
        let silent = crate::eventstore::SilentStore;

        let err = start_fresh(
            &silent,
            &["build the thing".to_string()],
            "hash-A",
            "",
            "",
            "",
        )
        .expect_err("a run whose RunStarted was never written has not started");
        let message = err.to_string();
        assert!(
            message.contains("nothing"),
            "the failure says the store wrote nothing rather than handing back a run id \
             for a boundary the log does not hold: {message}"
        );
        assert!(
            message.contains(TYPE_RUN_STARTED),
            "and names the event whose write was lost: {message}"
        );

        let err = record_rebase(
            &silent,
            &[],
            "run-1",
            "hash-A",
            "hash-B".into(),
            CAUSE_REBASE_FLAG,
        )
        .expect_err("a supersession nobody can locate has not superseded anything");
        let message = err.to_string();
        assert!(
            message.contains("nothing") && message.contains("run-1"),
            "the re-pin that was never recorded says so, and names the run whose definition \
             would otherwise read as advanced: {message}"
        );
    }
}
