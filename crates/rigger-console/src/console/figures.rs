//! The figures of a run (spec 325): which run it is and how big it is, as the Run card of the console's
//! rail shows them beside every view, and what its strip says of it: when it last moved, how many of its
//! pieces await a finding audit and what its agents spent, as the frontier, churn and budget chips do.
//! `core`, like the module above it.

use serde::Serialize;

use super::next::{states_of, State};
use super::{unix_seconds, RunRead};
use crate::blocker;
use crate::contextgraph::TYPE_REVIEW_FINDING;
use crate::eventstore::Event;
use crate::ledger;
use crate::metrics;
use crate::progress;
use crate::run;

/// The metadata key under which a record of the page's feed is marked a decision of its run (spec 325),
/// saying its id. Which record is one is the rule the Briefing and an agent's page go by, which the
/// page's core does not compile: the dash applies it, and no record of a store carries the key.
pub const META_DECISION: &str = "decision";

/// A decision as the Run card names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Decided {
    pub id: String,
    /// When it was recorded, in Unix seconds.
    pub at: u64,
}

/// What [`figures`] answers of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Figures {
    /// The path of the spec it was started from, as its start gives it, empty where it was from none.
    pub spec: String,
    /// The name of that spec ([`ledger::spec_stem`]).
    pub name: String,
    /// The number of that spec ([`ledger::spec_number`]), `None` where its name begins with none.
    pub number: Option<String>,
    /// The base on its start record, `None` where that holds none.
    pub base: Option<String>,
    /// Whether it is done, as what is next in it says ([`State::Done`]).
    pub done: bool,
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
    /// How many of its pieces await a finding audit ([`blocker::awaits_finding_audit`]).
    pub awaiting_audit: usize,
    /// How many decisions it took, whoever made them: its records marked [`META_DECISION`].
    pub decisions: usize,
    /// The newest of those, `None` where it took none.
    pub latest: Option<Decided>,
    /// What its agents' results report of the tokens they spent, as its Briefing has it.
    pub tokens: metrics::RunTokens,
}

/// The figures of the current run of `read`, over its records alone. `progress_events` and
/// `configured_max_retries` are as [`super::next::next`] takes them.
pub fn figures(
    read: &[Event],
    progress_events: &[Event],
    configured_max_retries: u32,
) -> Result<Figures, serde_json::Error> {
    let read = RunRead::current(read, configured_max_retries)?;
    let done = states_of(&read).contains(&State::Done);
    let RunRead { events, run, .. } = read;
    let at_work = progress::requests_at_work(&events, progress_events, &run)?;
    let findings = events.iter().filter(|e| e.type_ == TYPE_REVIEW_FINDING);
    let second = |event: &Event| unix_seconds(event.recorded_at);
    let marked = events.iter().filter_map(|e| {
        let id = e.meta.get(META_DECISION)?.clone();
        let at = unix_seconds(e.recorded_at);
        Some(Decided { id, at })
    });
    let decided: Vec<Decided> = marked.collect();
    let metrics = metrics::project(&events);
    Ok(Figures {
        name: ledger::spec_stem(&run.spec_path),
        number: ledger::spec_number(&run.spec_path),
        base: run::current_run_base(&events),
        done,
        spawns: metrics.spawns_requested(),
        tokens: metrics.tokens,
        at_work: at_work.into_iter().map(|agent| agent.id).collect(),
        findings: findings.count(),
        moved: progress::last_sign(&events).map(second),
        newest: events.last().map(second),
        awaiting_audit: (run.units.values())
            .filter(|unit| blocker::awaits_finding_audit(unit))
            .count(),
        decisions: decided.len(),
        latest: decided.last().cloned(),
        spec: run.spec_path,
    })
}
