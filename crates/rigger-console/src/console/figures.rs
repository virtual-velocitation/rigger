//! The figures of a run (spec 325): which run it is, how big it is and when it last moved, as the Run card of
//! the console's rail and the strip of signals show them beside every view. `core`, like the module above it.

use serde::Serialize;

use super::{unix_seconds, RunRead};
use crate::contextgraph::TYPE_REVIEW_FINDING;
use crate::eventstore::Event;
use crate::ledger;
use crate::metrics;
use crate::progress;
use crate::run;

/// What [`figures`] answers of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Figures {
    /// The path of the spec it was started from, as its start gives it, empty where it was from none.
    pub spec: String,
    /// The name of that spec ([`ledger::spec_stem`]).
    pub name: String,
    /// The base on its start record, `None` where that holds none.
    pub base: Option<String>,
    /// How many agents it asked for.
    pub spawns: u64,
    /// The ids of its agents at work ([`progress::requests_at_work`]).
    pub at_work: Vec<String>,
    /// How many `ReviewFinding` records it holds.
    pub findings: usize,
    /// When it last moved, in Unix seconds: when its newest sign was recorded ([`progress::last_sign`]),
    /// `None` of no run.
    pub moved: Option<u64>,
    /// When its newest record was recorded, in Unix seconds, `None` of no run: the moment these are its
    /// figures at, which the age of its last move is measured to where that moment is past.
    pub newest: Option<u64>,
}

/// The figures of the current run of `read`, over its records alone. `progress_events` and
/// `configured_max_retries` are as [`super::next::next`] takes them.
pub fn figures(
    read: &[Event],
    progress_events: &[Event],
    configured_max_retries: u32,
) -> Result<Figures, serde_json::Error> {
    let RunRead { events, run, .. } = RunRead::current(read, configured_max_retries)?;
    let at_work = progress::requests_at_work(&events, progress_events, &run)?;
    let findings = events.iter().filter(|e| e.type_ == TYPE_REVIEW_FINDING);
    let second = |event: &Event| unix_seconds(event.recorded_at);
    Ok(Figures {
        name: ledger::spec_stem(&run.spec_path),
        base: run::current_run_base(&events),
        spawns: metrics::project(&events).spawns_requested(),
        at_work: at_work.into_iter().map(|agent| agent.id).collect(),
        findings: findings.count(),
        moved: progress::last_sign(&events).map(second),
        newest: events.last().map(second),
        spec: run.spec_path,
    })
}
