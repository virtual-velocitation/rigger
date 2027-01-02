//! The process half of [`crate::spawn`] (spec 93, criterion 1: THE CORE LANE IS PURE):
//! persisting a spawn request/result to a LIVE run's event store. [`crate::spawn`] keeps
//! the model (`SpawnRequest`/`SpawnResult`/`WaveItem`/`Step`) and the pure fold
//! (`step_result`, `recorded`, `result_of`, ...) - everything a page or a
//! test can compute from an already-read `&[Event]` slice with no store at all. This
//! module is the OTHER half: the handful of functions that actually append to a
//! `&dyn EventStore`, split into its own file (never a function-by-function `#[cfg]`
//! inside `spawn.rs`) so the pure half can compile for `wasm32-unknown-unknown` with no
//! store in reach. `crate::spawn` stays the single vocabulary owner (ids, event
//! types, the request/result shapes); this module only ever appends what `spawn` already
//! knows how to serialize.

// The run stream (the conductor re-exports the same constant as `conductor::STREAM`).
use crate::eventstore::{Error, Event, EventStore, ExpectedRevision, Position, TypeSelection};
use crate::run::STREAM;
use crate::run_store::append_at_head;
use crate::spawn::SpawnEvent;
use crate::spawn::{SpawnRequest, SpawnResult};

/// Park `req` as a [`crate::spawn::TYPE_SPAWN_REQUESTED`] event stamped with the run it
/// belongs to, so the parked spawn is attributable to its run (spec 06, unit 1): the
/// conductor threads the current run id onto every spawn and the replay driver parks
/// through here, so a `SpawnRequested` carries the same `run_id` metadata as the
/// unit/gate events the conductor emits for that run. An empty `run_id` stamps no
/// metadata (a caller outside a run - e.g. the pure-fold tests). This is the single park
/// authority.
///
/// Beside the run id it stamps `marker_root`, the scratch root the park stamps the
/// spawn's liveness marker under ([`crate::spawn::META_MARKER_ROOT`], spec 101), so every
/// marker reader finds the marker where the log says it lives rather than where its own
/// environment resolves. An empty `marker_root` (no scratch root - a repo-less or offline
/// re-drive) stamps none.
///
/// This is exactly what a driver does when it reaches an UNRECORDED spawn at the frontier: the
/// request becomes a durable fact, so a later pass over the log sees the identical call. A
/// serialization failure is surfaced as a backend error rather than panicking.
pub fn park_in_run(
    store: &dyn EventStore,
    req: &SpawnRequest,
    run_id: &str,
    marker_root: &str,
) -> Result<Position, Error> {
    let mut ev = req
        .to_event()
        .map_err(|e| Error::Backend(format!("serialize spawn request {}: {e}", req.id)))?;
    if !run_id.is_empty() {
        ev = ev.with_meta(crate::run::META_RUN_ID, run_id);
    }
    if !marker_root.is_empty() {
        ev = ev.with_meta(crate::spawn::META_MARKER_ROOT, marker_root);
    }
    one_position(store, &req.id, &ev)
}

/// The global position of the ONE event `ev` landed at, appended to the spawn stream.
/// `subject` names WHAT was being recorded - the spawn id - so a failure reads as the
/// thing the operator asked for rather than as an internal type name.
///
/// What an absence means is not decided here: [`crate::eventstore::Appended::one`] decides
/// it, once, for every single-event append in the codebase. This function only names the subject it
/// was recording, so the one failure it can raise says what was lost.
fn one_position(store: &dyn EventStore, subject: &str, ev: &Event) -> Result<Position, Error> {
    store
        .append(STREAM, ExpectedRevision::Any, std::slice::from_ref(ev))?
        .one(&what(&ev.type_, subject))
}

/// How a spawn-stream write names itself in a failure: the event TYPE, the SUBJECT it was
/// about, and the stream it was bound for. One phrasing for every seam in this module, so
/// the compare-and-append half and the plain-append half cannot drift into two vocabularies
/// for the same loss.
fn what(type_: &str, subject: &str) -> String {
    format!("the {type_} of {subject} on {STREAM:?}")
}

/// Persist a recorded spawn result to the run's event log as a
/// [`crate::spawn::TYPE_SPAWN_RESULT`] event, returning its global position. This is
/// exactly what `rigger result <id>` does once the parked agent has run: the outcome becomes
/// a durable fact, so a later pass replays it instead of re-running the agent.
pub fn record_result(store: &dyn EventStore, res: &SpawnResult) -> Result<Position, Error> {
    let ev = res
        .to_event()
        .map_err(|e| Error::Backend(format!("serialize spawn result {}: {e}", res.id)))?;
    one_position(store, &res.id, &ev)
}

/// Record `res` to the run's event log ONLY when the spawn has no result yet, as a
/// single atomic compare-and-append that never clobbers a result already recorded. Returns
/// `Some(position)` when it recorded, `None` when a result already existed (the idempotent
/// no-op).
///
/// The headless host records a stalled session's liveness fault through this, so the fault
/// lands IFF the worker did not already self-report. A check in one read and a write in
/// another leaves a TOCTOU window: a self-report (or a reviewer's already-emitted approve)
/// landing between the read and the write is clobbered by the later write - since
/// [`record_result`]/[`crate::spawn::result_of`] are last-write-wins - discarding an
/// approved unit's result on the next replay. Collapsing the check and the write into one
/// atomic operation closes that window.
///
/// Atomicity rests on the store's optimistic concurrency (the interface's only cross-backend
/// primitive): read the current run ([`crate::run::read::read_run`], spec 101 - never the
/// whole log), and if no [`crate::spawn::TYPE_SPAWN_RESULT`] for `res.id` is present, append
/// under an [`ExpectedRevision`] pinned to the newest revision just read. A concurrent append
/// that landed after the read (the racing self-report, or any other writer - a derived event
/// the run read never materializes included) makes that expectation CONFLICT, and the conflict
/// names the stream's actual head; only a result among the events that landed can change the
/// answer, so the results recorded past the pinned revision are read by type, re-decided, and
/// the append is re-pinned to that head. The write lands at most once and a self-report that
/// won the race is honored (the re-check sees it and returns `None`). Only a genuine
/// [`Error::Conflict`] retries; any other backend error surfaces.
pub fn record_result_if_absent(
    store: &dyn EventStore,
    res: &SpawnResult,
) -> Result<Option<Position>, Error> {
    record_result_unless(store, res, crate::spawn::result_of)
}

/// Record `res` to the run's event log unless the current run already ENDED the spawn: a
/// standing result that is no liveness fault ([`crate::spawn::ended_by`]). Returns
/// `Some(position)` when it recorded, `None` when a real result already stood.
///
/// A relaunched session's real result calls this, so it supersedes the liveness fault the
/// host recorded for the session it replaced, while the same result again,
/// or one a racing writer landed first, lands nothing. Every liveness-fault write keeps
/// [`record_result_if_absent`], which a fault already standing also stops. The atomicity is
/// that function's: the same compare-and-append, deciding over the real results alone.
pub fn record_result_unless_ended(
    store: &dyn EventStore,
    res: &SpawnResult,
) -> Result<Option<Position>, Error> {
    record_result_unless(store, res, crate::spawn::ended_by)
}

/// The one compare-and-append both conditional result writes share, through
/// [`append_at_head`]: append `res` unless `standing` finds a result of its id in the current
/// run, re-deciding over the results that landed past the pinned revision whenever a concurrent
/// append moves the stream, so a racing writer that recorded THIS id is never clobbered. `None`
/// means a result already stood; a store that wrote nothing is a different answer, raised as the
/// failure it is by [`append_at_head`]'s report.
fn record_result_unless(
    store: &dyn EventStore,
    res: &SpawnResult,
    standing: fn(&[Event], &str) -> Result<Option<SpawnResult>, serde_json::Error>,
) -> Result<Option<Position>, Error> {
    let ev = res
        .to_event()
        .map_err(|e| Error::Backend(format!("serialize spawn result {}: {e}", res.id)))?;
    let answered = |events: &[Event]| -> Result<bool, Error> {
        Ok(standing(events, &res.id)
            .map_err(|e| Error::Backend(format!("decode results for {}: {e}", res.id)))?
            .is_some())
    };
    append_at_head(
        store,
        TypeSelection::Only(&[crate::spawn::TYPE_SPAWN_RESULT]),
        &what(&ev.type_, &res.id),
        |read| Ok((!answered(read)?).then(|| ev.clone())),
    )
}
