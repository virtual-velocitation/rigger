//! The agents of a run (spec 324): which of five states the request of one is in, and one agent's page,
//! both told from the run's records and its progress records alone, with no clock.

use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::brief::is_a_decision;
use super::unix_seconds;
use crate::contextgraph::TYPE_REVIEW_FINDING;
use crate::eventstore::Event;
use crate::ledger;
use crate::obligations::Decision;
use crate::progress::{self, ENDED_STOPPED};
use crate::spawn::{
    self, SpawnEvent, SpawnRequest, SpawnResult, WaveItem, META_SPAWN, META_TURNS,
    TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};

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
    /// It has none, and is not at work: one left open in a run that is done among them.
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

/// One agent of a run: what its latest request asked of it and what became of it. Every time is in Unix
/// seconds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentPage {
    pub id: String,
    pub unit: String,
    /// The role its id names ([`spawn::spawn_role`]), which its stage need not say.
    pub role: String,
    /// The criterion its request carries ([`SpawnRequest::title`]), empty where it carries none.
    pub criterion: String,
    /// The task it was given, whole.
    pub task: String,
    /// The instructions it was given, whole, empty where it was given none.
    pub instructions: String,
    pub requested_at: u64,
    pub state: State,
    /// Whether a launch of it continued a session, which was sent words no record holds.
    pub resumed: bool,
    /// Whether it is a later turn of a session kept open, with no launch of its own: what it recorded is
    /// on the page of the agent that session was launched as.
    pub session_of_another: bool,
    /// The findings and the decisions stamped with its id, in log order.
    pub records: Vec<Recorded>,
    /// What it came to, none while it is at work, when a liveness fault may still be its latest result.
    pub result: Option<Outcome>,
}

/// A record an agent made.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Recorded {
    Finding {
        at: u64,
        id: String,
        /// Every location it names, as written: each entry of its `about`, then its `file` where that is not
        /// among them.
        locations: Vec<String>,
        words: String,
    },
    /// One the brief tells too ([`is_a_decision`]).
    Decision { at: u64, id: String, words: String },
}

/// An agent's latest result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Outcome {
    /// The seconds from its request to this, none where it was asked for again since.
    pub ran_s: Option<u64>,
    pub output: String,
    /// The error it ended in, why the host stopped it where that was for silence; empty for neither.
    pub error: String,
    /// Its token figure ([`spawn::tokens_of`]).
    pub tokens: Option<u64>,
    /// How many turns its session took, none where the result does not say.
    pub turns: Option<u64>,
}

/// What a page holds of a `ReviewFinding`.
#[derive(Deserialize)]
struct Finding {
    id: String,
    #[serde(default)]
    about: Vec<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    summary: String,
}

/// The page of the agent `id` of the run whose records are `events` and whose launch records are among
/// `progress_events`, `None` where no request of the run has that id. A request or a result of the run that
/// cannot be read leaves no page, nor does a finding or a decision of the agent's.
pub fn about_agent(
    id: &str,
    events: &[Event],
    progress_events: &[Event],
) -> Result<Option<AgentPage>, serde_json::Error> {
    let mut asked: Option<(SystemTime, SpawnRequest)> = None;
    let mut answered = SystemTime::UNIX_EPOCH;
    let (mut results, mut records) = (Vec::new(), Vec::new());
    for event in events {
        let is_its = event.meta.get(META_SPAWN).is_some_and(|spawn| spawn == id);
        let at = unix_seconds(event.recorded_at);
        match event.type_.as_str() {
            TYPE_SPAWN_REQUESTED => {
                let request = SpawnRequest::from_event(event)?;
                if request.id == id {
                    asked = Some((event.recorded_at, request));
                }
            }
            TYPE_SPAWN_RESULT => {
                let result = SpawnResult::from_event(event)?;
                if result.id == id {
                    answered = event.recorded_at;
                    results.push(result);
                }
            }
            TYPE_REVIEW_FINDING if is_its => {
                let finding: Finding = serde_json::from_slice(&event.data)?;
                let mut locations = finding.about;
                let file = finding.file.filter(|file| !file.is_empty());
                locations.extend(file.filter(|file| !locations.contains(file)));
                records.push(Recorded::Finding {
                    at,
                    id: finding.id,
                    locations,
                    words: finding.summary,
                });
            }
            _ if is_its && is_a_decision(event) => {
                let decision: Decision = serde_json::from_slice(&event.data)?;
                records.push(Recorded::Decision {
                    at,
                    id: decision.id,
                    words: decision.summary,
                });
            }
            _ => {}
        }
    }
    let Some((requested, request)) = asked else {
        return Ok(None);
    };
    let run = ledger::project(events)?;
    let at_work = progress::requests_at_work(events, progress_events, &run)?;
    let state = state_of(id, &at_work, &results, progress_events);
    let latest = results.pop().filter(|_| state != State::Working);
    let launches = progress::launch_records_of(progress_events, id);
    Ok(Some(AgentPage {
        role: spawn::spawn_role(id).to_string(),
        requested_at: unix_seconds(requested),
        state,
        resumed: launches.iter().any(|launch| launch.resumed_from.is_some()),
        session_of_another: spawn::turn_of(id).is_some() && launches.is_empty(),
        records,
        result: latest.map(|result| Outcome {
            ran_s: (answered.duration_since(requested).ok()).map(|ran| ran.as_secs()),
            tokens: spawn::tokens_of(&result),
            turns: result.meta.get(META_TURNS).and_then(Value::as_u64),
            output: result.output,
            error: result.error,
        }),
        id: request.id,
        unit: request.unit,
        criterion: request.title,
        task: request.prompt,
        instructions: request.system_prompt,
    }))
}
