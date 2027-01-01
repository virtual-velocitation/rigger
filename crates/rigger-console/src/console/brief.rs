//! A run's brief (spec 323): where the run stands, told from its records alone, with no clock. It reads
//! the run through the fold the Theater and [`super::next`] read it through, so a piece stands here as
//! it does there. `core`, like the module above it.

use std::borrow::Cow;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::next::{self, Next, Place, State, Tally};
use super::theater::{DeclaredStage, Piece};
use super::{unix_seconds, RunRead};
use crate::eventstore::Event;
use crate::ledger::{self, RunState};
use crate::metrics;
use crate::progress;
use crate::questions;
use crate::run::{landing, TYPE_RUN_STARTED};
use crate::spawn::{
    SpawnEvent, SpawnRequest, SpawnResult, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};

/// Where a run stands.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Brief {
    /// Its id as every view prints it ([`ledger::short_run_id`]).
    pub run: String,
    /// The name of the spec it was started from ([`ledger::spec_stem`]), empty where it was from none.
    pub name: String,
    /// When its newest record was made, in Unix seconds, one that only says where its work landed left
    /// out: that one may be made days later.
    pub at: u64,
    /// The seconds from its first start to that record, less those it was held for.
    pub elapsed_s: u64,
    /// How many agents it asked for.
    pub spawns: u64,
    /// How many of its pieces landed, none while its plan is being made or names no piece, nor where its
    /// plan cannot be read ([`Brief::without_its_plan`]).
    pub tally: Option<Tally>,
    /// Whether the workflow it was driven by is on record. Without it every unit the run does not plan
    /// in is a piece.
    pub workflow_recorded: bool,
    /// The units it plans in that have not landed, in the Theater's order. While there is one, no piece
    /// is told of.
    pub planning: Vec<Piece>,
    /// Its pieces, in that order.
    pub pieces: Vec<Piece>,
    /// How many requests are at work ([`progress::requests_at_work`]), none of a run that is done or
    /// stopped.
    pub at_work: usize,
    pub next: Next,
    /// How many of its records that tell of a unit, a hold or an agent do not decode, and are left out.
    pub unread: usize,
}

/// The brief of the run whose records are `run`, every one of them in log order from its first start, in
/// the stages `declared`, `None` where its workflow is not on record. `configured_max_retries` is as
/// [`super::fold`] takes it.
pub fn brief(
    run: &[Event],
    configured_max_retries: u32,
    declared: Option<Vec<DeclaredStage>>,
) -> Result<Brief, serde_json::Error> {
    let (events, unread) = readable(run);
    let asked_before = questions::asked_before(&events);
    let waiting = questions::waiting(&[&asked_before[..], &events].concat());
    let read = RunRead::of(Cow::Owned(events), waiting, configured_max_retries)?;

    let workflow_recorded = declared.is_some();
    let units = next::units_of(&read, declared.unwrap_or_default());
    let next = next::of(&read, &units)?;
    let at_work = match next.is_over() {
        true => 0,
        false => progress::requests_at_work(&read.events, &read.run)?.len(),
    };
    let tally = next::tally(&read.run, &units);
    let units_at = |of: Place| {
        let at_it = units.iter().filter(move |(place, _)| *place == of);
        at_it.map(|(_, unit)| unit.clone())
    };
    let planning: Vec<Piece> = units_at(Place::Planning)
        .filter(|unit| !read.run.landed(&unit.id))
        .collect();
    let pieces = match planning.is_empty() {
        true => units_at(Place::Piece).collect(),
        false => Vec::new(),
    };
    let (at, elapsed) = lasted(run);
    Ok(Brief {
        run: ledger::short_run_id(&read.run.run_id),
        name: ledger::spec_stem(&read.run.spec_path),
        at: unix_seconds(at),
        elapsed_s: elapsed.as_secs(),
        spawns: metrics::project(&read.events).spawns_requested(),
        tally,
        workflow_recorded,
        planning,
        pieces,
        at_work,
        next,
        unread,
    })
}

impl Brief {
    /// Whether the run is done.
    pub fn is_done(&self) -> bool {
        self.next.states.contains(&State::Done)
    }

    /// This brief of a run whose plan cannot be read, which may have pieces its other records do not
    /// name: neither that it is done nor how many landed of how many.
    pub fn without_its_plan(mut self) -> Self {
        self.tally = None;
        self.next.states.retain(|state| *state != State::Done);
        self
    }

    /// This brief of a run that nothing moves any more, which its own records cannot say: nothing is
    /// next in it and no agent is at work, beside the states it holds.
    pub fn with_nothing_to_come(mut self) -> Self {
        self.at_work = 0;
        self.next = Next {
            states: self.next.states,
            ..Next::default()
        };
        self
    }
}

/// The records of `run` a fold of it can read, under the first of its starts that decodes, and how many
/// others do not decode. A later start is left out, since [`questions::waiting`] reads from the last one
/// on, and a run started again is told of whole.
fn readable(run: &[Event]) -> (Vec<Event>, usize) {
    let mut state = RunState::new();
    let (starts, records): (Vec<&Event>, Vec<&Event>) =
        (run.iter()).partition(|event| event.type_ == TYPE_RUN_STARTED);
    let all = records.len();
    let mut read: Vec<Event> = (starts.into_iter())
        .find(|start| state.apply(start).is_ok())
        .into_iter()
        .cloned()
        .collect();
    let from = read.len();
    let decodes = |event: &&Event| match event.type_.as_str() {
        TYPE_SPAWN_REQUESTED => SpawnRequest::from_event(event).is_ok(),
        TYPE_SPAWN_RESULT => SpawnResult::from_event(event).is_ok(),
        _ => state.apply(event).is_ok(),
    };
    read.extend(records.into_iter().filter(decodes).cloned());
    let unread = all - (read.len() - from);
    (read, unread)
}

/// When the newest record of `run` was made, one that is a landing left out, and how long the run took
/// until then from its first start, its holds left out: each that ended by the length its release says,
/// or where that does not decode by the records' own times, and an open one up to that record.
fn lasted(run: &[Event]) -> (SystemTime, Duration) {
    let started = run
        .first()
        .map_or(SystemTime::UNIX_EPOCH, |e| e.recorded_at);
    let newest = run.iter().rfind(|event| !landing::is_a_landing(event));
    let newest = newest.map_or(started, |event| event.recorded_at);
    let since = |from: SystemTime, to: SystemTime| to.duration_since(from).unwrap_or_default();
    let held = ledger::holds(run).into_iter().map(|span| {
        let Some(release) = span.release else {
            return since(span.since, newest);
        };
        (release.held_for_s).map_or(since(span.since, release.at), Duration::from_secs)
    });
    let elapsed = since(started, newest).saturating_sub(held.sum());
    (newest, elapsed)
}
