//! A run's brief (spec 323): where the run stands and what came of it, told from its records alone, with
//! no clock. It reads the run through the fold the Theater and [`super::next`] read it through, so a piece
//! stands here as it does there. What came of it is told from records no archive takes from the log, but
//! for two things its plan says: whether it ended, where it told no closing account, and, where its
//! workflow is not on record either, which of its units plan and are no piece.

use std::borrow::Cow;
use std::time::{Duration, SystemTime};

use serde::Serialize;

use super::next::{self, Next, Place, State, Tally};
use super::theater::{DeclaredStage, Piece};
use super::{unix_seconds, RunRead};
use crate::contextgraph::{Superseders, TYPE_DECISION_MADE};
use crate::eventstore::Event;
use crate::ledger::{
    self, RunState, Unit, UnitIntegrated, CAUSE_GATE_PREFIX, CAUSE_GIT_REFUSED, CAUSE_REJECT,
    CAUSE_UNKNOWN, META_CONTRADICTION, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
};
use crate::messages;
use crate::metrics;
use crate::obligations::Decision;
use crate::progress;
use crate::questions;
use crate::reply::first_sentence;
use crate::run::accounts::{self, Checked, PieceAccount, RunAccount};
use crate::run::{graph_node_id, landing, TYPE_RUN_STARTED};
use crate::spawn::{
    SpawnEvent, SpawnRequest, SpawnResult, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};
use crate::telling;

/// Where a run stands, and what came of it.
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
    /// is told to stand anywhere.
    pub planning: Vec<Piece>,
    /// Its pieces, in that order.
    pub pieces: Vec<Piece>,
    /// How many requests are at work ([`progress::requests_at_work`]), none of a run that is done or
    /// stopped.
    pub at_work: usize,
    pub next: Next,
    /// How many of its records that tell of a unit, a hold or an agent do not decode, and are left out.
    pub unread: usize,
    pub closing: Closing,
    /// What each piece says its change does, in the order last told; none for a run from before accounts.
    pub accounts: Option<Part<PieceAccount>>,
    /// Its pieces that landed, each at its last landing, in the order of those.
    pub landed: Part<Landed>,
    /// Every attempt of a unit that failed, a stage's own among them, in log order.
    pub failed: Part<Failed>,
    /// Its decisions, in log order.
    pub decisions: Part<Taken>,
}

/// A part of what came of a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Part<T> {
    pub entries: Vec<T>,
    /// How many of the records that may hold an entry do not decode, which tells a part with none from one
    /// that could not be read.
    pub unread: usize,
}

/// A run's closing account as [`accounts::closing`] tells it, and who checked it, or that it cannot be told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "kebab-case")]
pub enum Closing {
    NotRecorded,
    NotYet,
    NotWritten,
    /// None is on the log, and with its plan not to be read nothing says whether the run ended without one
    /// ([`Brief::without_its_plan`]).
    CannotTell,
    Written {
        account: RunAccount,
        checked: Checked,
    },
    /// The account of its one piece, which serves as the run's.
    OnePiece {
        account: PieceAccount,
        checked: Checked,
    },
}

impl From<accounts::Closing> for Closing {
    fn from(closing: accounts::Closing) -> Self {
        match closing {
            accounts::Closing::NotRecorded => Closing::NotRecorded,
            accounts::Closing::NotYet => Closing::NotYet,
            accounts::Closing::NotWritten => Closing::NotWritten,
            accounts::Closing::Written(account, checked) => Closing::Written { account, checked },
            accounts::Closing::OnePiece(account, agent) => Closing::OnePiece {
                account,
                checked: Checked::By(agent),
            },
        }
    }
}

/// A piece that landed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Landed {
    pub unit: String,
    /// The first sentence of its account ([`first_sentence`]), empty where it has none.
    pub account: String,
    /// What was asked of a piece with no account: the first sentence of its criterion. Empty where it has an
    /// account, or its start names no criterion.
    pub asked: String,
    /// The first 7 characters of the commit of its work ([`UnitIntegrated::branch_commit`]), an earlier
    /// run's where that run landed it and empty where there is none.
    pub commit: String,
    /// When, in Unix seconds, by the time the run's story gives it.
    pub at: u64,
    /// How many of its attempts were rejected before.
    pub rejects: usize,
    /// Whether its account says that something was not done.
    pub left_undone: bool,
}

/// An attempt of a unit that failed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Failed {
    pub unit: String,
    /// Which attempt it was, from 1, as the Theater numbers them.
    pub attempt: u32,
    pub cause: String,
    /// Why, as its cause has it ([`reasons`]); none where the cause is all there is to say.
    pub reasons: Vec<String>,
}

/// A decision taken in a run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Taken {
    pub id: String,
    /// Who recorded it ([`questions::recorder_of`]), none where nothing says.
    pub by: Option<String>,
    /// Its summary, whole.
    pub words: String,
    /// The first record of the run made after it that replaces it ([`Superseders`]), which is none of these
    /// decisions where it is an obligation.
    pub replaced_by: Option<String>,
}

/// The brief of the run whose records are `run`, every one of them in log order from its first start, in
/// the stages `declared`, `None` where its workflow is not on record. `configured_max_retries` is as
/// [`super::fold`] takes it.
pub fn brief(
    run: &[Event],
    configured_max_retries: u32,
    declared: Option<Vec<DeclaredStage>>,
) -> Result<Brief, serde_json::Error> {
    let (events, left_out) = readable(run);
    let asked_before = questions::asked_before(&events);
    let waiting = questions::waiting(&[&asked_before[..], &events].concat());
    let read = RunRead::of(Cow::Owned(events), waiting, configured_max_retries)?;

    let workflow_recorded = declared.is_some();
    let units = next::units_of(&read, declared.unwrap_or_default());
    let next = next::of(&read, &units)?;
    let at_work = match next::is_over(&next.states) {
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

    let accounts = accounts::pieces(run);
    let (mut landed, failed) = came(&read.events, accounts.as_deref().unwrap_or_default())?;
    landed.retain(|landed| {
        let is_it = |piece: Piece| piece.id == landed.unit;
        read.run.landed(&landed.unit) && units_at(Place::Piece).any(is_it)
    });
    let unread_of = |type_: &str| left_out.iter().filter(|e| e.type_ == type_).count();
    let decisions = decisions(run);
    let accounts = accounts.map(|entries| Part {
        entries,
        unread: decisions.unread,
    });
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
        unread: left_out.len(),
        closing: accounts::closing(run).into(),
        accounts,
        landed: Part {
            entries: landed,
            unread: unread_of(TYPE_UNIT_INTEGRATED),
        },
        failed: Part {
            entries: failed,
            unread: unread_of(TYPE_UNIT_FAILED),
        },
        decisions,
    })
}

impl Brief {
    /// Whether the run is done.
    pub fn is_done(&self) -> bool {
        self.next.states.contains(&State::Done)
    }

    /// This brief of a run whose plan cannot be read, which may have pieces its other records do not
    /// name: neither that it is done nor how many landed of how many, nor that it ended with no closing
    /// account or with that of its one piece.
    pub fn without_its_plan(mut self) -> Self {
        self.tally = None;
        if let Closing::NotWritten | Closing::OnePiece { .. } = self.closing {
            self.closing = Closing::CannotTell;
        }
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

/// The last landing of each unit of the run whose records are `events`, one taken back since included, and
/// each of its failed attempts, both in log order. `accounts` are those of its pieces.
fn came(
    events: &[Event],
    accounts: &[PieceAccount],
) -> Result<(Vec<Landed>, Vec<Failed>), serde_json::Error> {
    let mut state = RunState::new();
    let (mut landed, mut failed) = (Vec::<Landed>::new(), Vec::<Failed>::new());
    for event in events {
        state.apply(event)?;
        if event.type_ == TYPE_UNIT_FAILED {
            let Some(unit) = graph_node_id(event).and_then(|id| state.units.get(&id)) else {
                continue;
            };
            failed.push(Failed {
                unit: unit.id.clone(),
                attempt: unit.at_attempt,
                cause: match unit.cause.is_empty() {
                    true => CAUSE_UNKNOWN.to_string(),
                    false => unit.cause.clone(),
                },
                reasons: reasons(unit, event.meta.get(META_CONTRADICTION)),
            });
        }
        if event.type_ != TYPE_UNIT_INTEGRATED {
            continue;
        }
        let landing: UnitIntegrated = serde_json::from_slice(&event.data)?;
        let unit = &state.units[&landing.id];
        let rejected = |of: &&Failed| of.unit == unit.id && of.cause == CAUSE_REJECT;
        let account = accounts.iter().find(|account| account.unit == unit.id);
        let asked = match account {
            Some(_) => "",
            None => &unit.spec_criterion,
        };
        landed.retain(|earlier| earlier.unit != unit.id);
        landed.push(Landed {
            unit: unit.id.clone(),
            account: account.map_or_else(String::new, |of| first_sentence(&of.summary)),
            asked: first_sentence(asked),
            commit: landing.branch_commit().chars().take(7).collect(),
            at: unix_seconds(event.valid_from),
            rejects: failed.iter().filter(rejected).count(),
            left_undone: account.is_some_and(|of| !of.not_done.trim().is_empty()),
        });
    }
    Ok((landed, failed))
}

/// Why the last attempt of `unit` to fail did, chosen by its cause, since the record of one a gate failed
/// still holds what an earlier review required: what a reject requires changed, or its words where it
/// requires nothing, or, of a landing taken back, the `contradiction` its record carries; git's refusal; or
/// the gate. None for any other cause, or where nothing is said.
fn reasons(unit: &Unit, contradiction: Option<&String>) -> Vec<String> {
    let said = |words: &String| (!words.trim().is_empty()).then(|| words.clone());
    if let Some(gate) = unit.cause.strip_prefix(CAUSE_GATE_PREFIX) {
        return vec![gate.to_string()];
    }
    match unit.cause.as_str() {
        CAUSE_REJECT => {
            let findings = unit.required.iter().filter_map(|item| said(&item.finding));
            let findings: Vec<String> = findings.collect();
            match findings.is_empty() {
                true => (said(&unit.review_reason).or_else(|| said(contradiction?)))
                    .into_iter()
                    .collect(),
                false => findings,
            }
        }
        CAUSE_GIT_REFUSED => said(&unit.refusal).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The decisions of the run whose records are `run`: every `DecisionMade` listed among what was decided
/// ([`telling::is_listed`]) but a message. What replaced one is looked for among every `DecisionMade`, as
/// `rigger peers` looks for it, since what is not listed replaces it all the same.
fn decisions(run: &[Event]) -> Part<Taken> {
    let made = run.iter().filter(|event| event.type_ == TYPE_DECISION_MADE);
    let read = made.clone();
    let read: Vec<(&Event, Decision)> = read.filter_map(|e| Some((e, e.decode()?))).collect();
    let mut superseders = Superseders::default();
    for (event, decision) in &read {
        superseders.gather(&decision.id, event);
    }
    let unread = made.count() - read.len();
    let taken = (read.into_iter())
        .filter(|(event, _)| telling::is_listed(event) && messages::message(event).is_none());
    let entries = taken.map(|(event, Decision { id, summary, .. })| {
        let replaced_by = superseders.after(&id, event.position).next();
        Taken {
            replaced_by: replaced_by.map(|(_, by)| by.to_string()),
            by: questions::recorder_of(event),
            words: summary,
            id,
        }
    });
    Part {
        entries: entries.collect(),
        unread,
    }
}

/// The records of `run` a fold of it can read, under the first of its starts that decodes, and those that
/// do not decode, its starts aside. A later start is left out, since [`questions::waiting`] reads from the
/// last one on, and a run started again is told of whole.
fn readable(run: &[Event]) -> (Vec<Event>, Vec<&Event>) {
    let mut state = RunState::new();
    let (starts, records): (Vec<&Event>, Vec<&Event>) =
        (run.iter()).partition(|event| event.type_ == TYPE_RUN_STARTED);
    let mut read: Vec<Event> = (starts.into_iter())
        .find(|start| state.apply(start).is_ok())
        .into_iter()
        .cloned()
        .collect();
    let decodes = |event: &&Event| match event.type_.as_str() {
        TYPE_SPAWN_REQUESTED => SpawnRequest::from_event(event).is_ok(),
        TYPE_SPAWN_RESULT => SpawnResult::from_event(event).is_ok(),
        _ => state.apply(event).is_ok(),
    };
    let (decoded, left_out): (Vec<&Event>, Vec<&Event>) = records.into_iter().partition(decodes);
    read.extend(decoded.into_iter().cloned());
    (read, left_out)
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
