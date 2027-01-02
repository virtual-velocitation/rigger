//! The store half of [`crate::progress`] (spec 93, criterion 1: THE CORE LANE IS PURE):
//! recording one live progress report to a LIVE progress store. [`crate::progress`] keeps
//! the model (`AgentProgress`, `AgentActivity`) and the pure folds (`consolidate`,
//! `launch_records_of`, `latest_launch_of`) -
//! everything computable from already-read `&[Event]` slices, with no store at all. This
//! module is the other half: `record`, the typed writers beside it and the [`append_stamped`]
//! they share, the functions that append to a `&dyn EventStore`, with [`launch_records`],
//! [`latest_launch_records`], [`latest_launch`] and [`next_launch`], the reads a launch decides
//! on, and [`at_work`], the one a session at work is told by, split into their own file
//! (never a function-by-function `#[cfg]` inside `progress.rs`) so the pure half can compile for
//! `wasm32-unknown-unknown`.

use crate::eventstore::{Error, Event, EventStore, ExpectedRevision, Position, TypeSelection};
use crate::progress::{
    self, latest_launch_of, launch_records_of, next_launch_after,
    stop_check_unanswered_since_launch, stop_holds_since_launch, stream_of, AgentProgress,
    RunStamped, SpawnLaunched, StopFailure, TYPE_AGENT_PROGRESS, TYPE_SPAWN_LAUNCHED,
};
use crate::run::stamp::marked_as;

/// Record one progress report to the progress `store`, stamped with `run_id`. Append-only
/// and side-effect-free beyond the one event: a pure write, cheap to call after every
/// significant step. Returns the global position the store issued for the report, or the
/// failure a store that wrote nothing has earned ([`crate::eventstore::Appended::one`]).
pub fn record(
    store: &dyn EventStore,
    run_id: &str,
    id: &str,
    activity: &str,
) -> Result<Position, Error> {
    let progress = AgentProgress {
        id: id.to_string(),
        activity: activity.to_string(),
        revision: None,
    };
    append_stamped(
        store,
        run_id,
        &progress,
        &format!("the progress report of {id}"),
    )
}

/// Record one [`SpawnLaunched`] open-launch report to the progress `store`, stamped with
/// `run_id` (spec 104 criterion 1: THE LAUNCH IS TYPED). The caller's ordering - append
/// this BEFORE starting the child - is what makes the record trustworthy; this function
/// only guarantees the append itself is durable (the position the store issued, or the
/// failure a store that wrote nothing has earned), same contract as [`record`].
pub fn record_launch(
    store: &dyn EventStore,
    run_id: &str,
    launch: &SpawnLaunched,
) -> Result<Position, Error> {
    append_stamped(store, run_id, launch, &launch_record(launch))
}

/// Record `close`, the close of the launch the record `opened` left open, on that record's stream
/// and as whose it says it is ([`marked_as`]), whoever closes it: a start closes the launches of
/// runs and critiques it did not begin.
pub fn record_close_of(
    store: &dyn EventStore,
    opened: &Event,
    close: &SpawnLaunched,
) -> Result<Position, Error> {
    let ev = built(close, "")?;
    append_one(
        store,
        &opened.stream,
        &marked_as(opened, ev),
        &launch_record(close),
    )
}

/// How a launch's record names itself when the store wrote nothing.
fn launch_record(launch: &SpawnLaunched) -> String {
    format!(
        "the launch record of {} (launch {})",
        launch.spawn, launch.launch
    )
}

/// The ordinal the next launch of `spawn` takes (spec 105 criterion 1): the ordinal of its
/// [`latest_launch`] plus one, or 0 when the run holds no record of it. A failed read is the caller's to surface, since a launch that cannot name its
/// ordinal could overwrite a prior launch's transcript.
pub fn next_launch(store: &dyn EventStore, run_id: &str, spawn: &str) -> Result<u32, Error> {
    Ok(next_launch_after(
        latest_launch(store, run_id, spawn)?.as_ref(),
    ))
}

/// The latest [`SpawnLaunched`] record of `spawn` in the run `run_id` (spec 105, RESUME BY
/// SESSION): the last of its [`latest_launch_records`], so its close once that launch closed and
/// its open record until then, or `None` when the run holds none.
pub fn latest_launch(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<Option<SpawnLaunched>, Error> {
    Ok(latest_launch_records(store, run_id, spawn)?.pop())
}

/// The [`SpawnLaunched`] records of the latest launch of `spawn` in the run `run_id`: those of its
/// [`launch_records`] [`latest_launch_of`] keeps (spec 105, RESUME BY SESSION).
pub fn latest_launch_records(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<Vec<SpawnLaunched>, Error> {
    Ok(latest_launch_of(&launch_records(store, run_id, spawn)?))
}

/// Every [`SpawnLaunched`] record of `spawn` in the run `run_id`, in stream order: the run's
/// launch records, read from its progress stream, folded by [`launch_records_of`] (spec 105,
/// RESUME BY SESSION).
pub fn launch_records(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<Vec<SpawnLaunched>, Error> {
    Ok(launch_records_of(&run_launches(store, run_id)?, spawn))
}

/// The session at work for `spawn` in the run `run_id`: [`progress::at_work`] over the run's launch
/// records, every spawn's, since a session may continue another spawn's.
pub fn at_work(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<Option<progress::AtWork>, Error> {
    Ok(progress::at_work(&run_launches(store, run_id)?, spawn))
}

/// Every [`SpawnLaunched`] event of the run `run_id`, in stream order, and no other record of its
/// progress stream.
fn run_launches(store: &dyn EventStore, run_id: &str) -> Result<Vec<Event>, Error> {
    let launches = TypeSelection::Only(&[TYPE_SPAWN_LAUNCHED]);
    store.read_stream_typed(&stream_of(run_id), 0, launches)
}

/// How many times `rigger hook stop` held the latest session of `spawn` in the run `run_id` from
/// stopping: [`stop_holds_since_launch`] over [`launches_and_lines`]. A failed read is the
/// caller's to surface.
pub fn stop_holds(store: &dyn EventStore, run_id: &str, spawn: &str) -> Result<u32, Error> {
    Ok(stop_holds_since_launch(
        &launches_and_lines(store, run_id, spawn)?,
        spawn,
    ))
}

/// Whether the latest session of `spawn` in the run `run_id` has a stop check no outcome line
/// followed: [`stop_check_unanswered_since_launch`] over [`launches_and_lines`]. A failed read is
/// the caller's to surface.
pub fn stop_check_unanswered(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<bool, Error> {
    Ok(stop_check_unanswered_since_launch(
        &launches_and_lines(store, run_id, spawn)?,
        spawn,
    ))
}

/// The run's launch records and `spawn`'s own progress lines, merged in stream order. The lines
/// are read by their record id (an [`AgentProgress`]'s `id` is its spawn), so a read costs the
/// run's launch records and this spawn's lines, never every spawn's lines of the run.
fn launches_and_lines(
    store: &dyn EventStore,
    run_id: &str,
    spawn: &str,
) -> Result<Vec<Event>, Error> {
    let mut recorded = run_launches(store, run_id)?;
    let lines = store.read_by_record_id(&stream_of(run_id), &[TYPE_AGENT_PROGRESS], spawn)?;
    recorded.extend(lines);
    recorded.sort_by_key(|e| e.position);
    Ok(recorded)
}

/// Record one [`StopFailure`] hook firing to the progress `store`, stamped with `run_id`
/// (spec 104 criterion 5: A FAILURE HAS A CLASS - THE HOOKS' "record" half). Called by
/// `rigger hook stop-failure --spawn <id> --class <category>`, the installed hook command
/// itself; same append contract as [`record`]/[`record_launch`].
pub fn record_stop_failure(
    store: &dyn EventStore,
    run_id: &str,
    stop_failure: &StopFailure,
) -> Result<Position, Error> {
    append_stamped(
        store,
        run_id,
        stop_failure,
        &format!("the stop-failure record of {}", stop_failure.spawn),
    )
}

/// Append `report`, stamped with `run_id`, as the one event of its run's progress stream
/// ([`stream_of`]):
/// the append contract every record above shares, and the writer a record with no wrapper of its
/// own calls directly, as the Claude Code host does for [`crate::progress::ApiRetry`]. `what`
/// names the record if the store wrote nothing ([`crate::eventstore::Appended::one`]).
pub fn append_stamped<R: RunStamped>(
    store: &dyn EventStore,
    run_id: &str,
    report: &R,
    what: &str,
) -> Result<Position, Error> {
    append_one(store, &stream_of(run_id), &built(report, run_id)?, what)
}

/// The event `report` appends as, stamped with `run_id`, its serialization failure the store's error.
fn built<R: RunStamped>(report: &R, run_id: &str) -> Result<Event, Error> {
    report
        .to_stamped_event(run_id)
        .map_err(|e| Error::Backend(format!("serialize {}: {e}", R::EVENT_TYPE)))
}

/// Append `ev` alone to the progress stream `stream`, `what` naming it if the store wrote nothing.
fn append_one(
    store: &dyn EventStore,
    stream: &str,
    ev: &Event,
    what: &str,
) -> Result<Position, Error> {
    store
        .append(stream, ExpectedRevision::Any, std::slice::from_ref(ev))?
        .one(what)
}
