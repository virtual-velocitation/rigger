//! The agents of a run (spec 324): which of five states the request of one is in. `core`, like the
//! module above it.

use serde::Serialize;

use crate::eventstore::Event;
use crate::progress::{self, ENDED_STOPPED};
use crate::spawn::{SpawnResult, WaveItem};

/// The state of a request, the first of these that fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum State {
    /// It is at work ([`progress::requests_at_work`]).
    Working,
    /// It was stopped for silence, and nothing but an error is recorded since.
    Silent,
    /// Its latest result is any other error.
    Failed,
    /// It has any other result.
    Done,
    NoResult,
}

/// The state of the request `id` of a run whose requests at work are `at_work`
/// ([`progress::requests_at_work`]) and whose launch records are among `progress_events`. `results` are
/// those recorded for `id`, in log order.
///
/// A liveness fault says that the request was stopped for silence. In a run that is not held the host
/// then records its own error over the fault, so an error over one is silent too while the latest launch
/// of `id` closed as [`ENDED_STOPPED`]. With no fault on record a launch so closed was not stopped for
/// silence, as that of a first turn its meeting ended was not.
pub fn state_of(
    id: &str,
    at_work: &[WaveItem],
    results: &[SpawnResult],
    progress_events: &[Event],
) -> State {
    if at_work.iter().any(|agent| agent.id == id) {
        return State::Working;
    }
    let is_over_a_fault = || {
        let under = |result: &&SpawnResult| !result.is_error() || result.is_liveness_fault();
        (results.iter().rfind(under)).is_some_and(SpawnResult::is_liveness_fault)
    };
    let was_stopped = || {
        let launches = progress::launch_records_of(progress_events, id);
        let latest = progress::latest_launch_of(&launches);
        (latest.last()).is_some_and(|launch| launch.ended.as_deref() == Some(ENDED_STOPPED))
    };
    match results.last() {
        None => State::NoResult,
        Some(latest) if latest.is_liveness_fault() => State::Silent,
        Some(latest) if !latest.is_error() => State::Done,
        Some(_) if is_over_a_fault() && was_stopped() => State::Silent,
        Some(_) => State::Failed,
    }
}
