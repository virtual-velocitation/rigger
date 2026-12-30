//! Live cross-agent awareness: a read of the run's decisions, lessons and findings from the
//! shared event log, so no agent works blind to its peers. It never crosses the
//! file-isolation boundary - worktrees isolate the files, the event stream shares the
//! decisions.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::contextgraph;
use crate::contextgraph::query::referenced_id;
use crate::eventstore::{self, Event, EventStore, Position};
use crate::run::{
    self,
    stamp::{clone_of, is_from, riggers_own},
    META_RUN_ID,
};
use crate::spawn::{review_step_of, spawn_role, unit_of, META_SPAWN};
use rigger_domain::{labels, listening, messages, obligations, questions, telling};

pub mod memory;

/// A peer's decision, as the side-car surfaces it to an agent.
#[derive(Clone, Debug, Deserialize)]
pub struct PeerDecision {
    pub id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub governs: Vec<String>,
}

/// The note a show surface gives beside a record it read from the log ([`Sidecar::site_of`]).
pub const LOGGED_SITE_NOTE: &str = "read from the event log: the graph no longer holds this record";

/// A peer reviewer's finding, as the side-car surfaces it to a concurrent reviewer.
/// This is how concurrent lenses see each other's findings LIVE: a lens emits a
/// ReviewFinding, and a fellow lens re-checking `rigger_peers` scoped to its files reads it
/// back on its next read, which sees every record committed before it - the same channel
/// that surfaces peer decisions, scoped on the files the finding's `about` names.
#[derive(Clone, Debug, Deserialize)]
pub struct PeerFinding {
    pub id: String,
    #[serde(default)]
    pub by: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub about: Vec<String>,
    /// The file (or `file:line` cite) it names beside `about`.
    #[serde(default)]
    pub file: Option<String>,
    /// The unit it was raised on.
    #[serde(default)]
    pub unit: String,
    /// Whether the reviewer marked it as its sign-off (`"sign_off": true`) rather than a
    /// finding about the code; absent, as on every older finding, it reads as an ordinary one.
    #[serde(default)]
    pub sign_off: bool,
}

/// A lesson a prior run's escalation recorded, as the side-car surfaces it. Lessons
/// fold ABOUT the files the failed unit touched, so they scope on `about` exactly like
/// a [`PeerFinding`], and `rigger peers <file>` lists them beside the file's decisions and
/// findings (ranked with them under the reply's one budget).
#[derive(Clone, Debug, Deserialize)]
pub struct PeerLesson {
    pub id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub about: Vec<String>,
    /// The file (or `file:line` cite) it names beside `about`.
    #[serde(default)]
    pub file: Option<String>,
}

/// A peer record the side-car surfaces: the event type it folds from, and the files it
/// scopes on for [`Sidecar::peers_for`].
pub trait Peer: DeserializeOwned {
    /// The event type every record of this kind is decoded from.
    const EVENT_TYPE: &'static str;
    /// The noun a reader names this kind by: `decision`, `lesson` or `finding`.
    const NOUN: &'static str;
    /// The references a record of this kind is scoped on, each naming the node id
    /// [`referenced_id`] reads from it.
    const SCOPE: fn(&Self) -> &[String];
    /// The record's id, the one `rigger graph --show <id>` resolves.
    const ID: fn(&Self) -> &str;
    /// The record's summary.
    const SUMMARY: fn(&Self) -> &str;
    /// The reviewer a record names as its author, empty for a kind that names none.
    const BY: fn(&Self) -> &str = |_| "";
    /// Whether the record is a reviewer's marked sign-off, which ranks with ceremony
    /// ([`is_ceremony`]); false for a kind that carries no such mark.
    const SIGN_OFF: fn(&Self) -> bool = |_| false;
    /// Every location the fold ties a record of this kind to, each read through
    /// [`referenced_id`] by [`Sidecar::site_of`]: its [`Self::SCOPE`] unless the kind names more.
    const LOCATIONS: fn(&Self) -> Vec<&str> =
        |r| (Self::SCOPE)(r).iter().map(String::as_str).collect();
    /// The attrs the fold gives a record of this kind's node: its summary unless the kind
    /// carries more.
    const ATTRS: fn(&Self) -> Vec<(&'static str, &str)> = |r| vec![("summary", (Self::SUMMARY)(r))];
    /// Whether a record of this kind supersedes the id its string `supersedes` names, the
    /// evidence of [`Label`]'s first rule; false for a kind whose `supersedes` names nothing.
    const SUPERSEDES: bool = false;
    /// Whether a record of this kind recorded before the read's `RunStarted` reads HISTORICAL, unless a
    /// run still live recorded it, [`Label`]'s third rule; false for a kind that takes no label by its run.
    const LABELLED_BY_RUN: bool = false;
    /// Whether a record of this kind recorded before the read's `RunStarted` ranks below this run's
    /// records, unless a run still live recorded it ([`Rank`]'s `earlier_run`); true unless the kind ranks as
    /// this run's record does whichever run recorded it.
    const RANKED_BY_RUN: bool = true;

    /// The record of this kind `e` holds: its body decoded ([`Event::decode`]) when it is of
    /// [`Self::EVENT_TYPE`], `None` for an event of another type or a body that does not decode.
    fn decode(e: &Event) -> Option<Self> {
        if e.type_ != Self::EVENT_TYPE {
            return None;
        }
        e.decode()
    }

    /// Every record of this kind in `seen`, in stream order - each matching event's body
    /// decoded ([`Self::decode`]), an undecodable one skipped.
    fn collect(seen: &[Event]) -> Vec<Self> {
        seen.iter().filter_map(Self::decode).collect()
    }
}

impl Peer for PeerDecision {
    const EVENT_TYPE: &'static str = contextgraph::TYPE_DECISION_MADE;
    const NOUN: &'static str = "decision";
    const SCOPE: fn(&Self) -> &[String] = |d| &d.governs;
    const ID: fn(&Self) -> &str = |d| &d.id;
    const SUMMARY: fn(&Self) -> &str = |d| &d.summary;
    const SUPERSEDES: bool = true;
}

impl Peer for PeerFinding {
    const EVENT_TYPE: &'static str = contextgraph::TYPE_REVIEW_FINDING;
    const NOUN: &'static str = "finding";
    const SCOPE: fn(&Self) -> &[String] = |f| &f.about;
    const ID: fn(&Self) -> &str = |f| &f.id;
    const SUMMARY: fn(&Self) -> &str = |f| &f.summary;
    const BY: fn(&Self) -> &str = |f| &f.by;
    const SIGN_OFF: fn(&Self) -> bool = |f| f.sign_off;
    const LOCATIONS: fn(&Self) -> Vec<&str> = |f| about_and_file(&f.about, &f.file);
    const ATTRS: fn(&Self) -> Vec<(&'static str, &str)> =
        |f| vec![("summary", &f.summary), ("by", &f.by), ("unit", &f.unit)];
    const LABELLED_BY_RUN: bool = true;
}

impl Peer for PeerLesson {
    const EVENT_TYPE: &'static str = contextgraph::TYPE_LESSON_LEARNED;
    const NOUN: &'static str = "lesson";
    const SCOPE: fn(&Self) -> &[String] = |l| &l.about;
    const ID: fn(&Self) -> &str = |l| &l.id;
    const SUMMARY: fn(&Self) -> &str = |l| &l.summary;
    const LOCATIONS: fn(&Self) -> Vec<&str> = |l| about_and_file(&l.about, &l.file);
    const RANKED_BY_RUN: bool = false;
}

/// One peer kind's passes over a record, each the generic one instantiated at that kind, so every
/// pass over all the kinds reads the one list [`KINDS`].
struct PeerKind {
    gather: fn(&mut Evidence, &Event),
    site: fn(&Event, &str) -> Option<contextgraph::EntitySite>,
    rank_into: fn(&Sidecar, &RankContext<'_>, &mut Vec<(Rank, RankedPeer)>),
    remember: for<'a> fn(&Sidecar, &'a Event) -> Option<Remembered<'a>>,
}

impl PeerKind {
    const fn of<T: Peer>() -> Self {
        PeerKind {
            gather: Evidence::gather_kind::<T>,
            site: record_site::<T>,
            rank_into: Sidecar::rank_into::<T>,
            remember: Sidecar::remember::<T>,
        }
    }
}

/// Every peer kind the side-car reads.
const KINDS: [PeerKind; 3] = [
    PeerKind::of::<PeerDecision>(),
    PeerKind::of::<PeerLesson>(),
    PeerKind::of::<PeerFinding>(),
];

/// A lesson's or finding's locations as the fold reads them: each `about` reference, then its
/// `file`.
fn about_and_file<'a>(about: &'a [String], file: &'a Option<String>) -> Vec<&'a str> {
    about.iter().chain(file).map(String::as_str).collect()
}

/// What a peer record reads as (spec 145): LIVE, or HISTORICAL with the reason the log's
/// recorded evidence gives, the rules checked in this order. The reason is `superseded by <id>`
/// when a DecisionMade recorded after the record, obligation or not, names its id in a string
/// `supersedes`, `<id>` being the earliest such decision's, whichever run recorded the record.
/// Failing that, it is `restated later` when a decision, lesson or finding recorded after the
/// record, obligation or not, carries its id in its own `id` field. Failing both, it is `recorded
/// before this run` when the record is a finding recorded before the read's `RunStarted` by no run
/// that is live beside this one (spec 215, [`Sidecar::beside`]); a decision or a lesson takes no label
/// by its run, and a read holding no `RunStarted` labels nothing by this rule. An empty id is never evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Live,
    Historical(String),
}

/// The evidence one read holds against its records, gathered over the whole read before
/// obligations, questions, answers and claims leave it ([`Sidecar::read`]): for each id, every
/// DecisionMade whose `supersedes` names it ([`Peer::SUPERSEDES`]), as that decision's [`Event::position`] and own id; for each
/// id, the position of the latest record carrying it in its own `id` field; the read's `RunStarted`,
/// the latest one ([`run::current_run_start`]), `None` when the read holds none; and the ids of the
/// runs live on the record, none until a caller names them ([`Sidecar::beside`]).
#[derive(Default)]
struct Evidence {
    superseders: HashMap<String, Vec<(Position, String)>>,
    carriers: HashMap<String, Position>,
    run_started: Option<Event>,
    live_runs: HashSet<String>,
}

impl Evidence {
    /// The evidence `read`, in position order, holds: each event read as every peer kind of
    /// [`KINDS`] ([`Self::gather_kind`]).
    fn gather(read: &[Event]) -> Self {
        let mut evidence = Evidence {
            run_started: run::current_run_start(read).cloned(),
            ..Evidence::default()
        };
        for e in read {
            for kind in &KINDS {
                (kind.gather)(&mut evidence, e);
            }
        }
        evidence
    }

    /// Gather the evidence `e` holds as a record of kind `T`. It counts only when it decodes as
    /// that kind's peer type ([`Peer::decode`]) and its own id is not empty: its position is then
    /// its id's latest carrier, and it supersedes the id it names, if any ([`supersedes`]).
    fn gather_kind<T: Peer>(&mut self, e: &Event) {
        let Some(record) = T::decode(e) else {
            return;
        };
        let id = (T::ID)(&record);
        if id.is_empty() {
            return;
        }
        self.carriers.insert(id.to_string(), e.position);
        let Some(named) = supersedes::<T>(id, e) else {
            return;
        };
        self.superseders
            .entry(named)
            .or_default()
            .push((e.position, id.to_string()));
    }

    /// The [`Label`] of the record of kind `T` and id `id` that `record` holds, by [`Label`]'s
    /// rules in their order: HISTORICAL when a decision recorded after it supersedes its id,
    /// naming the earliest, so a decision naming its own id supersedes only its earlier records;
    /// else HISTORICAL when a record recorded after it carries its id; else HISTORICAL when its
    /// kind is labelled by its run ([`Peer::LABELLED_BY_RUN`], a finding) and it is an earlier run's
    /// ([`Self::of_an_earlier_run`]); LIVE otherwise.
    fn label<T: Peer>(&self, id: &str, record: &Event) -> Label {
        if let Some(by) = self.superseder(id, record) {
            return Label::Historical(format!("superseded by {by}"));
        }
        if self
            .carriers
            .get(id)
            .is_some_and(|at| *at > record.position)
        {
            return Label::Historical("restated later".to_string());
        }
        if T::LABELLED_BY_RUN && self.of_an_earlier_run(record) {
            return Label::Historical("recorded before this run".to_string());
        }
        Label::Live
    }

    /// The id of the earliest decision recorded after `record` that supersedes its id, `id`.
    fn superseder(&self, id: &str, record: &Event) -> Option<&str> {
        let (_, by) = self.superseders_after(id, record.position).next()?;
        Some(by)
    }

    /// Every decision recorded after `at` that supersedes `id`, by its position and its own id, the
    /// earliest first, as the read [`Self::gather`] took them from is.
    fn superseders_after(&self, id: &str, at: Position) -> impl Iterator<Item = (Position, &str)> {
        let named = self.superseders.get(id).into_iter().flatten();
        let read = named.map(|(position, by)| (*position, by.as_str()));
        read.filter(move |(position, _)| *position > at)
    }

    /// Whether `record`'s position is before the read's `RunStarted`; false when the read holds
    /// none.
    fn before_this_run(&self, record: &Event) -> bool {
        (self.run_started.as_ref()).is_some_and(|start| record.position < start.position)
    }

    /// Whether `record` is from before the read's `RunStarted` and of no run live beside its run.
    fn of_an_earlier_run(&self, record: &Event) -> bool {
        let live = |run| self.live_runs.contains(run);
        self.before_this_run(record) && !record.meta.get(META_RUN_ID).is_some_and(live)
    }

    /// The clone the read's `RunStarted` names, by its path and its host.
    fn own_clone(&self) -> Option<(&str, &str)> {
        self.run_started.as_ref().and_then(clone_of)
    }
}

/// The id the record of kind `T` and id `id` that `e` holds supersedes: for a kind that supersedes
/// ([`Peer::SUPERSEDES`]) and an `id` that is not empty, the one its `supersedes` names when that is a
/// string [`contextgraph::superseded`] admits; any other value names nothing.
fn supersedes<T: Peer>(id: &str, e: &Event) -> Option<String> {
    if !T::SUPERSEDES || id.is_empty() {
        return None;
    }
    let payload: serde_json::Value = e.decode()?;
    let named = payload.get("supersedes")?.as_str();
    named.and_then(contextgraph::superseded).map(str::to_string)
}

/// Whether `e` is ceremony: a decision recorded as review bookkeeping rather than as a ruling
/// about the code - a judging seat's verdict (its [`META_SPAWN`] role is a review step, see
/// [`review_step_of`]) or a definition re-pin (it carries [`run::META_DEFINITION`]). A review
/// finding is ceremony only when its reviewer marked it as a sign-off ([`Peer::SIGN_OFF`]); any
/// other finding is the content a verdict rests on, whatever its id or summary says.
fn is_ceremony(e: &Event) -> bool {
    e.type_ == contextgraph::TYPE_DECISION_MADE
        && (e
            .meta
            .get(META_SPAWN)
            .is_some_and(|spawn| review_step_of(spawn_role(spawn)).is_some())
            || e.meta.contains_key(run::META_DEFINITION))
}

/// Whether `e` is listed among what peers decided and found: every record but an obligation
/// ([`obligations::is_obligation`], spec 138), which is the operator's ledger, and a question about
/// a spec, an answer to one or a claim on one ([`questions::concerns_a_question`], spec 201): a
/// question's recommendation would read as a ruling, and an answer or a claim reads with its
/// question; and the entry saying what a session at work was told ([`telling::is_a_telling`], spec
/// 211) and a clone's choice of what it listens to ([`listening::is_a_listening`], spec 223), which
/// rule nothing. The one rule the peer reads and `rigger prime` leave a record out by.
pub fn is_listed(e: &Event) -> bool {
    !obligations::is_obligation(e)
        && !questions::concerns_a_question(e)
        && !telling::is_a_telling(e)
        && !listening::is_a_listening(e)
}

/// `site` with the question its id raised, answered or claimed on among the records `seen`
/// ([`question_records`]), when it did any, under [`contextgraph::ATTR_QUESTION`] as
/// [`questions::line`] prints it, with every answer to it and every claim on it. When the record
/// shown, the latest of the site's id ([`latest_of`]), is itself that question, the site's summary is the one
/// [`questions::asked`] reads it with, so a restatement passed over, one an answer already stood
/// against, words nothing. Any other record shown, an answer, a claim or a later ruling, lesson or finding
/// under the question's id, keeps its own summary, or none.
fn with_question(mut site: contextgraph::EntitySite, seen: &[Event]) -> contextgraph::EntitySite {
    let asked = questions::asked(seen);
    let named = |q: &&questions::Asked| {
        q.id == site.id
            || q.answers.iter().any(|a| a.id == site.id)
            || q.claims.iter().any(|c| c.id == site.id)
    };
    let Some(question) = asked.iter().find(named) else {
        return site;
    };
    let shows_it = |(shown, _): (&Event, _)| questions::is_question(shown);
    if question.id == site.id && latest_of(seen, &site.id).is_some_and(shows_it) {
        let summary = question.summary.clone();
        site.attrs.insert("summary".to_string(), summary);
    }
    let attr = contextgraph::ATTR_QUESTION.to_string();
    site.attrs.insert(attr, questions::line(question));
    site
}

/// The latest record in `seen`, whatever its kind, whose id is `id`, and the site it reads as
/// ([`record_site`]).
fn latest_of<'a>(seen: &'a [Event], id: &str) -> Option<(&'a Event, contextgraph::EntitySite)> {
    let read = |e: &'a Event| Some((e, KINDS.iter().find_map(|kind| (kind.site)(e, id))?));
    seen.iter().rev().find_map(read)
}

/// The records a show reads the question of an id from, given `held`, the records of that id on
/// `stream`: `held` itself, or, when one of them concerns a question, those and what the fold of a
/// question reads ([`questions::read_log`]), in log order, since each answer to a question holds an
/// id of its own and names the question in its payload alone, and what a claim on it holds is told
/// by the run.
fn question_records(
    store: &dyn EventStore,
    stream: &str,
    held: Vec<Event>,
) -> Result<Vec<Event>, eventstore::Error> {
    if !held.iter().any(questions::concerns_a_question) {
        return Ok(held);
    }
    let read = questions::read_log(store, stream)?;
    Ok(run::read::merged_by_position(read, held))
}

/// How many distinct files of `scope` the references `refs` name, each side read through
/// [`referenced_id`].
fn files_named(scope: &HashSet<&str>, refs: &[String]) -> usize {
    refs.iter()
        .map(|f| referenced_id(f))
        .filter(|f| scope.contains(f))
        .collect::<HashSet<_>>()
        .len()
}

/// What the record `e` holds, naming the places `refs`, says it is about (spec 223): a message's
/// labels; for any other record the files and the specs it names, and the run that recorded it.
fn about_labels(e: &Event, refs: &[String]) -> Vec<labels::Label> {
    if let Some(message) = messages::message(e) {
        return message.about.into_iter().collect();
    }
    let new = |kind, value: &String| labels::Label::new(kind, value);
    let run = e.meta.get(META_RUN_ID);
    let files = refs.iter().map(|f| new(labels::Kind::File, f));
    let specs = refs.iter().filter_map(|f| labels::Label::of_named_spec(f));
    let run = run.map(|run| new(labels::Kind::Run, run));
    files.chain(specs).chain(run).collect()
}

/// One peer record of any kind, as [`Sidecar::ranked`] and [`Sidecar::memory`] hand it back: what a
/// reader needs to name it on one line and read the whole of it by id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RankedPeer {
    /// Its kind's [`Peer::NOUN`].
    pub noun: &'static str,
    /// Its id, the one `rigger graph --show <id>` resolves.
    pub id: String,
    /// The reviewer it names as its author, empty for a kind that names none.
    pub by: String,
    pub summary: String,
    /// What it reads as on the read's evidence ([`Label`]).
    pub label: Label,
}

/// One record of the project's memory (spec 304), as [`Sidecar::memory`] hands it back.
#[derive(Clone, Debug)]
pub struct Remembered<'a> {
    pub peer: RankedPeer,
    /// The places it names, as it writes them ([`Peer::LOCATIONS`]).
    pub places: Vec<String>,
    /// The decision [`Label`]'s first rule names, where that rule marks it.
    pub replaced_by: Option<ReplacedBy>,
    /// The id it supersedes ([`supersedes`]).
    pub replaces: Option<String>,
    /// The event that holds it, which says when it was recorded and, by its stamps, of which run.
    pub event: &'a Event,
}

/// The decision that superseded a record, apart from the words of the record's [`Label`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReplacedBy {
    pub id: String,
    /// Whether the memory holds a record of that id: it holds no obligation, which may supersede one.
    pub listed: bool,
}

/// The decisions that replaced a record, by their ids ([`Sidecar::replacements`]).
#[derive(Debug, PartialEq, Eq)]
pub struct Replacements {
    /// The steps to its latest replacement, each the earliest decision recorded after the one before
    /// it that supersedes that one.
    pub steps: Vec<String>,
    /// Every other decision recorded after it that supersedes it, once, the earliest first.
    pub others: Vec<String>,
}

/// Who recorded a record; neither where nothing says ([`Remembered::recorder`]).
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Recorder {
    /// The reviewer a finding names.
    pub reviewer: Option<String>,
    /// The agent or the person who recorded it, where that is not the reviewer, or rigger.
    pub by: Option<String>,
}

impl Remembered<'_> {
    /// WHO RECORDED IT: the reviewer it names, beside the agent its stamps name
    /// ([`questions::stamped_by`]) where that is another; else the name its body gives in `by`, else
    /// that agent, else rigger for one of rigger's own ([`riggers_own`]).
    pub fn recorder(&self) -> Recorder {
        let stamped = questions::stamped_by(self.event);
        let reviewer = Some(self.peer.by.as_str()).filter(|by| !by.is_empty());
        let body: Option<serde_json::Value> = self.event.decode();
        let named = body.as_ref().and_then(|body| body.get("by")?.as_str());
        let by = match reviewer {
            Some(reviewer) => stamped.filter(|agent| *agent != reviewer),
            None => {
                (named.filter(|by| !by.is_empty()).or(stamped)).or_else(|| riggers_own(self.event))
            }
        };
        Recorder {
            reviewer: reviewer.map(str::to_string),
            by: by.map(str::to_string),
        }
    }
}

/// Where a record ranks in [`Sidecar::ranked`], best first: the derived order compares the
/// fields top to bottom, so each field breaks the ties of the one above it.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Rank {
    /// Ceremony ranks below every ruling, finding and lesson ([`is_ceremony`], or a finding
    /// marked as a sign-off).
    ceremony: bool,
    /// The calling unit's own records rank first, those of another clone's unit of the same name not
    /// among them.
    other_unit: bool,
    /// A HISTORICAL record ([`Label::Historical`]) ranks below every LIVE one.
    historical: bool,
    /// A decision or finding recorded before the read's `RunStarted` ranks below this run's records,
    /// unless a run live beside it recorded it ([`Sidecar::beside`]); a lesson ranks as this run's record does, whichever run recorded it, and a read
    /// holding no `RunStarted` ranks no record here.
    earlier_run: bool,
    /// A record meeting more of the labels and files asked for ranks higher.
    met: Reverse<usize>,
    /// The newer record ranks higher.
    at: Reverse<usize>,
}

/// Sidecar is ONE read of the run's peer records (spec 101): the run's own events from its
/// boundary and every run's carried-over decisions, lessons and findings, as
/// [`crate::run::read::read_run`] hands them back less every obligation, question, answer and
/// claim ([`Sidecar::read`]) - never a replay of the whole log from position 0, so
/// a one-shot `rigger peers` or an MCP `rigger_peers` call costs the run and its carry-over, not
/// the project's history. A caller that wants what peers recorded since reads again: each call
/// sees every record committed before it. The default holds no record, as over a project with no log.
#[derive(Default)]
pub struct Sidecar {
    seen: Vec<Event>,
    evidence: Evidence,
}

impl Sidecar {
    /// Read the peer records of the current run on `stream`, leaving out every obligation, question,
    /// answer and claim ([`is_listed`]). One pass first gathers the evidence each record's [`Label`] reads
    /// over the whole read, those included, so an obligation's `supersedes` and its id are
    /// evidence: the superseding decisions' positions, the latest position of each id's carrier,
    /// and the read's latest `RunStarted`; every before and after it compares is an
    /// [`Event::position`], never an index into the read, which leaving records out makes shorter.
    pub fn read(store: &dyn EventStore, stream: &str) -> Result<Self, eventstore::Error> {
        let mut seen = run::read::read_run(store, stream)?;
        let evidence = Evidence::gather(&seen);
        seen.retain(is_listed);
        Ok(Sidecar { seen, evidence })
    }

    /// [`Self::read`] [`beside`](Self::beside) the runs live on the record, whose clone is not `gone`
    /// ([`run::read::read_live_starts`]): what every surface that lists the peers answers from.
    pub fn read_beside_live_runs(
        store: &dyn EventStore,
        stream: &str,
        gone: impl Fn(&str, &str) -> bool,
    ) -> Result<Self, eventstore::Error> {
        let live = || run::read::read_live_starts(store, stream, gone);
        Self::read(store, stream)?.beside(live)
    }

    /// This read, told which runs are live on the record (spec 215): a finding or a decision one of
    /// them recorded before this run began is a peer's as this run's are, not an earlier run's.
    /// `live_runs` answers their starts ([`run::read::read_live_starts`]), and is asked only where a
    /// record of another clone stands before this run's start, so a record of one clone costs nothing.
    pub fn beside<E>(
        mut self,
        live_runs: impl FnOnce() -> Result<Vec<Event>, E>,
    ) -> Result<Self, E> {
        let evidence = &self.evidence;
        let is_anothers = |e: &Event| {
            let clone = clone_of(e);
            clone.is_some() && clone != evidence.own_clone() && evidence.before_this_run(e)
        };
        if self.seen.iter().any(is_anothers) {
            let starts = live_runs()?;
            let runs = starts.iter().filter_map(|e| e.meta.get(META_RUN_ID));
            self.evidence.live_runs = runs.cloned().collect();
        }
        Ok(self)
    }

    /// Every peer record of kind `T` this read holds ([`Peer::collect`] over the whole read):
    /// the concurrent decisions an agent should be aware of before it acts, the findings a
    /// concurrent reviewer should be aware of before it renders its own, or the lessons a prior
    /// run's escalations recorded about the files an agent is touching.
    pub fn peers<T: Peer>(&self) -> Vec<T> {
        T::collect(&self.seen)
    }

    /// The decision, lesson or finding whose id is `id`, read from the log as a show surface
    /// prints a graph node, for an id the graph no longer holds (a `rigger reset --runs` prune
    /// drops it from the graph, and the log keeps every decision, lesson and finding): its kind,
    /// the distinct locations it names ([`Peer::LOCATIONS`]) as its degree, and the fold's attrs
    /// ([`Peer::ATTRS`]), with no doc and no referrer; a restated id reads as its latest record,
    /// whatever its kind.
    pub fn site_of(&self, id: &str) -> Option<contextgraph::EntitySite> {
        latest_of(&self.seen, id).map(|(_, site)| site)
    }

    /// [`Self::site_of`] of `id` over `stream`'s log, read for that id alone
    /// ([`run::read::read_records`]): the decisions, lessons and findings whose id is `id`.
    /// A run read holds every one of them, as it reads the carry-over types over the whole
    /// stream, but this by-id read keeps an obligation, a question, an answer and a
    /// claim, which [`Self::read`] drops, so `rigger graph --show <id>` still resolves one, a
    /// question, an answer to it or a claim on it as the question whole ([`questions::line`]). A
    /// show surface's read of a record the graph no longer holds, or of an id no record holds, costs
    /// those records and never the run or its carry-over, but for one that concerns a question, which
    /// costs what the fold of a question reads beside them ([`question_records`]).
    pub fn logged_site(
        store: &dyn EventStore,
        stream: &str,
        id: &str,
    ) -> Result<Option<contextgraph::EntitySite>, eventstore::Error> {
        let sidecar = Sidecar {
            seen: run::read::read_records(store, stream, id)?,
            evidence: Evidence::default(),
        };
        let Some(site) = sidecar.site_of(id) else {
            return Ok(None);
        };
        let seen = question_records(store, stream, sidecar.seen)?;
        Ok(Some(with_question(site, &seen)))
    }

    /// The records [`Self::stated_question`] reads the question of the node `id` from, over
    /// `stream`'s log ([`question_records`]).
    pub fn records_stating(
        store: &dyn EventStore,
        stream: &str,
        id: &str,
    ) -> Result<Vec<Event>, eventstore::Error> {
        question_records(store, stream, run::read::read_records(store, stream, id)?)
    }

    /// `site`, a node the graph holds, with the question its id raised, answered or claimed on, whole
    /// ([`questions::line`]), from the records `read` answers for that id
    /// ([`Self::records_stating`]): the graph folds a question, an answer and a claim as decisions and
    /// keeps neither who recorded one nor when. A node of another kind concerns no question, so
    /// nothing is read for one.
    pub fn stated_question<E>(
        site: contextgraph::EntitySite,
        read: impl FnOnce(&str) -> Result<Vec<Event>, E>,
    ) -> Result<contextgraph::EntitySite, E> {
        if site.kind != contextgraph::KIND_DECISION {
            return Ok(site);
        }
        let seen = read(&site.id)?;
        Ok(with_question(site, &seen))
    }

    /// The peer records of kind `T` scoped to an agent's blast-radius (§5.3): a peer record is
    /// relevant only when the files its [`Peer::SCOPE`] references name (a decision's `governs`,
    /// a finding's or lesson's `about`) intersect the files the agent's blast-radius names, each
    /// side read through [`referenced_id`] - so a record citing `a.rs:12` is scoped on `a.rs`. The
    /// record comes back with its references as written. An empty `blast_radius` means "no
    /// scope" and returns every record (the unscoped [`Self::peers`] behavior), so a caller that
    /// does not know its files still sees its peers.
    pub fn peers_for<T: Peer>(&self, blast_radius: &[String]) -> Vec<T> {
        let all = self.peers::<T>();
        if blast_radius.is_empty() {
            return all;
        }
        let scope: HashSet<&str> = blast_radius.iter().map(|f| referenced_id(f)).collect();
        all.into_iter()
            .filter(|p| files_named(&scope, (T::SCOPE)(p)) > 0)
            .collect()
    }

    /// Every decision, lesson and finding that meets one of `asked` ([`labels::Label::meets`]), each
    /// argument a label or a file ([`labels::Label::asked`]) and what a record is about read by
    /// [`about_labels`]; every record when `asked` is empty. Nothing a clone listens to is read. They come
    /// ranked best first for the spawn `caller` (`None` when the caller is no spawn): ceremony
    /// last ([`is_ceremony`], and every finding marked as a sign-off), then the caller's own unit's
    /// records first, then LIVE records before HISTORICAL ones ([`Label`]), then this run's records,
    /// those of the runs live beside it ([`Self::beside`]) and every lesson before a decision or finding
    /// of an earlier run, then those meeting more of `asked`, then the newest. A reader that keeps a prefix of this
    /// list keeps the most relevant records.
    pub fn ranked(&self, asked: &[String], caller: Option<&str>) -> Vec<RankedPeer> {
        let scope: BTreeSet<labels::Label> =
            asked.iter().map(|a| labels::Label::asked(a)).collect();
        let context = RankContext {
            scope,
            unit: caller.and_then(unit_of),
        };
        let mut ranked: Vec<(Rank, RankedPeer)> = Vec::new();
        for kind in &KINDS {
            (kind.rank_into)(self, &context, &mut ranked);
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0));
        ranked.into_iter().map(|(_, peer)| peer).collect()
    }

    /// Push every record of kind `T` that `context`'s scope admits onto `ranked`, each beside
    /// its [`Rank`].
    fn rank_into<T: Peer>(&self, context: &RankContext<'_>, ranked: &mut Vec<(Rank, RankedPeer)>) {
        for (at, e) in self.seen.iter().enumerate() {
            let Some(record) = T::decode(e) else {
                continue;
            };
            let about = about_labels(e, (T::SCOPE)(&record));
            let meets = |asked: &&labels::Label| about.iter().any(|label| label.meets(asked));
            let met = context.scope.iter().filter(meets).count();
            if !context.scope.is_empty() && met == 0 {
                continue;
            }
            let peer = self.peer(&record, e);
            let own_clone = self.evidence.own_clone();
            let own = context.unit.is_some()
                && e.meta.get(META_SPAWN).and_then(|s| unit_of(s)) == context.unit
                && own_clone.is_none_or(|clone| is_from(e, clone));
            let rank = Rank {
                ceremony: is_ceremony(e) || (T::SIGN_OFF)(&record),
                other_unit: !own,
                historical: matches!(peer.label, Label::Historical(_)),
                earlier_run: T::RANKED_BY_RUN && self.evidence.of_an_earlier_run(e),
                met: Reverse(met),
                at: Reverse(at),
            };
            ranked.push((rank, peer));
        }
    }

    /// `record`, which `e` holds, as a reader names it, its [`Label`] on this read's evidence.
    fn peer<T: Peer>(&self, record: &T, e: &Event) -> RankedPeer {
        let id = (T::ID)(record);
        RankedPeer {
            noun: T::NOUN,
            id: id.to_string(),
            by: (T::BY)(record).to_string(),
            summary: (T::SUMMARY)(record).to_string(),
            label: self.evidence.label::<T>(id, e),
        }
    }

    /// THE PROJECT'S MEMORY (spec 304): every decision, lesson and finding this read holds, the newest
    /// first, each read as [`Self::ranked`] reads it.
    pub fn memory(&self) -> Vec<Remembered<'_>> {
        let read = |e| KINDS.iter().find_map(|kind| (kind.remember)(self, e));
        let mut memory: Vec<Remembered> = self.seen.iter().rev().filter_map(read).collect();
        let ids: HashSet<String> = memory.iter().map(|r| r.peer.id.clone()).collect();
        for by in memory.iter_mut().filter_map(|r| r.replaced_by.as_mut()) {
            by.listed = ids.contains(&by.id);
        }
        memory
    }

    /// The decisions that replaced `record`, obligations among them, on the evidence its [`Label`] reads.
    pub fn replacements(&self, record: &Remembered<'_>) -> Replacements {
        let first = (record.event.position, record.peer.id.as_str());
        let after = |&(at, id): &(Position, &str)| self.evidence.superseders_after(id, at).next();
        // Each step is recorded after the one before it, so the steps end.
        let chain = std::iter::successors(after(&first), after);
        let steps: Vec<String> = chain.map(|(_, by)| by.to_string()).collect();
        let mut others: Vec<String> = Vec::new();
        for (_, by) in self.evidence.superseders_after(first.1, first.0) {
            if !steps.iter().chain(&others).any(|id| id == by) {
                others.push(by.to_string());
            }
        }
        Replacements { steps, others }
    }

    /// The record of kind `T` that `e` holds, for [`Self::memory`], which says whether what replaced it
    /// is listed.
    fn remember<'a, T: Peer>(&self, e: &'a Event) -> Option<Remembered<'a>> {
        let record = T::decode(e)?;
        let by = self.evidence.superseder((T::ID)(&record), e);
        Some(Remembered {
            peer: self.peer(&record, e),
            places: (T::LOCATIONS)(&record)
                .into_iter()
                .map(String::from)
                .collect(),
            replaced_by: by.map(|id| ReplacedBy {
                id: id.to_string(),
                listed: false,
            }),
            replaces: supersedes::<T>((T::ID)(&record), e),
            event: e,
        })
    }
}

/// The site [`Sidecar::site_of`] reads from `e` when it holds a record of kind `T` whose id is
/// `id`.
fn record_site<T: Peer>(e: &Event, id: &str) -> Option<contextgraph::EntitySite> {
    let record = T::decode(e).filter(|r| (T::ID)(r) == id)?;
    let attrs = (T::ATTRS)(&record)
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .map(|(key, value)| (key.to_string(), value.to_string()))
        .collect();
    let degree = (T::LOCATIONS)(&record)
        .into_iter()
        .map(referenced_id)
        .collect::<HashSet<_>>()
        .len();
    Some(contextgraph::EntitySite {
        id: id.to_string(),
        kind: T::NOUN.to_string(),
        file: None,
        line: 0,
        degree,
        attrs,
        unresolved: Vec::new(),
        doc_comment: None,
        referrers: Vec::new(),
    })
}

/// What [`Sidecar::ranked`] ranks every record against: the labels and files asked for and the
/// calling spawn's unit.
struct RankContext<'a> {
    scope: BTreeSet<labels::Label>,
    unit: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::ExpectedRevision;
    use crate::test_support::{seed_one_shot_fixture, ReadCountingStore};

    /// THE LIVE RUNS ARE READ ONLY WHERE A RECORD MAY BE OF ONE (spec 215): given a read whose records
    /// from before its run are all of its own clone, or from before the stamps, or that holds no run, the
    /// live runs are never asked for; given one another clone's run recorded before it, they are, a read
    /// of them that fails is the read's error, and that record reads LIVE only while its run is one.
    #[test]
    fn the_live_runs_are_asked_for_only_beside_an_earlier_record_of_another_clones() {
        use crate::test_support::{lens_finding, run_started, stamped as stamped_as};
        let of =
            |run: &str, clone: &str, event: Event| stamped_as(event, [run, clone, "host", "me"]);
        let start = |run: &str, clone: &str| of(run, clone, run_started(run, &[]));
        let label = |log: &[Event], live: &dyn Fn() -> Result<Vec<Event>, eventstore::Error>| {
            let store = Store::open(":memory:").unwrap();
            store.append("run", ExpectedRevision::Any, log).unwrap();
            let sidecar = Sidecar::read(&store, "run").unwrap().beside(live)?;
            let mut ranked = sidecar.ranked(&[], None);
            Ok::<_, eventstore::Error>(ranked.remove(0).label)
        };
        let earlier = || Label::Historical("recorded before this run".to_string());
        let never = || -> Result<Vec<Event>, eventstore::Error> { panic!("nothing asks") };
        for (case, log, reads) in [
            (
                "this clone's earlier run's",
                vec![
                    start("a-1", "/work/a"),
                    of("a-1", "/work/a", lens_finding("f-1")),
                    start("a-2", "/work/a"),
                ],
                earlier(),
            ),
            (
                "from before the stamps",
                vec![lens_finding("f-1"), start("a-2", "/work/a")],
                earlier(),
            ),
            (
                "another clone's, recorded since",
                vec![
                    start("a-2", "/work/a"),
                    of("b-1", "/work/b", lens_finding("f-1")),
                ],
                Label::Live,
            ),
            (
                "no run",
                vec![of("b-1", "/work/b", lens_finding("f-1"))],
                Label::Live,
            ),
        ] {
            assert_eq!(label(&log, &never).unwrap(), reads, "{case}");
        }
        let theirs = start("b-1", "/work/b");
        let found = of("b-1", "/work/b", lens_finding("f-1"));
        let log = [theirs.clone(), found, start("a-2", "/work/a")];
        assert_eq!(
            label(&log, &|| Ok(vec![theirs.clone()])).unwrap(),
            Label::Live
        );
        assert_eq!(label(&log, &|| Ok(vec![])).unwrap(), earlier());
        let failed = label(&log, &|| Err(eventstore::Error::Backend("no".to_string())));
        assert!(
            matches!(&failed, Err(eventstore::Error::Backend(why)) if why == "no"),
            "{failed:?}"
        );
    }

    /// THE SIDECAR BEHIND `rigger peers` READS FROM THE BOUNDARY (spec 101): over a log holding
    /// 200,000 ledger entries and two superseded runs before the boundary, one read costs exactly
    /// the run's events plus the typed carry-over, and still surfaces every run's decisions,
    /// lessons and findings, each decision and lesson LIVE whichever run recorded it, as no record
    /// supersedes or restates another.
    #[test]
    fn the_sidecar_reads_the_run_from_its_boundary_and_the_carry_over_by_type() {
        let inner = Store::open(":memory:").unwrap();
        let fixture = seed_one_shot_fixture(&inner, "run", &[]);
        let store = ReadCountingStore::new(&inner);
        let sidecar = Sidecar::read(&store, "run").unwrap();
        assert_eq!(store.reads(), fixture.read("run"));
        assert_eq!(store.materialized(), fixture.cost());

        let decisions: Vec<String> = sidecar
            .peers::<PeerDecision>()
            .into_iter()
            .map(|d| d.id)
            .collect();
        assert_eq!(decisions, ["d-a", "d-c"]);
        let lessons: Vec<String> = sidecar
            .peers::<PeerLesson>()
            .into_iter()
            .map(|l| l.id)
            .collect();
        assert_eq!(lessons, ["l-a"]);
        let findings: Vec<String> = sidecar
            .peers::<PeerFinding>()
            .into_iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(findings, ["f-b", "f-c"]);
    }

    #[test]
    fn surfaces_a_decision_recorded_before_the_read() {
        let store = Store::open(":memory:").unwrap();
        let data =
            serde_json::to_vec(&serde_json::json!({"id": "d1", "summary": "chose X"})).unwrap();
        store
            .append(
                "run",
                ExpectedRevision::Any,
                &[Event::new(contextgraph::TYPE_DECISION_MADE, data)],
            )
            .unwrap();
        let decisions = Sidecar::read(&store, "run")
            .unwrap()
            .peers::<PeerDecision>();
        assert_eq!(decisions.len(), 1);
        assert_eq!(decisions[0].id, "d1");
        assert_eq!(decisions[0].summary, "chose X");
    }

    /// Appends two `type_` events built by `payload(id, file)` - `ids[0]` about a.rs, `ids[1]`
    /// about b.rs - reads them back as `P`, asserts an empty blast-radius returns both, and
    /// returns the peers scoped to a.rs.
    fn peers_scoped_to_a_rs<P: Peer>(
        type_: &str,
        ids: [&str; 2],
        payload: impl Fn(&str, &str) -> serde_json::Value,
    ) -> Vec<P> {
        peers_scoped_to(type_, ids, ["a.rs", "b.rs"], "a.rs", payload)
    }

    /// Appends two `type_` events built by `payload(id, file)`, `ids[i]` naming `files[i]`, reads
    /// them back as `P`, asserts an empty blast-radius returns both, and returns the peers scoped
    /// to `blast_radius`.
    fn peers_scoped_to<P: Peer>(
        type_: &str,
        ids: [&str; 2],
        files: [&str; 2],
        blast_radius: &str,
        payload: impl Fn(&str, &str) -> serde_json::Value,
    ) -> Vec<P> {
        let store = Store::open(":memory:").unwrap();
        for (id, file) in ids.into_iter().zip(files) {
            let data = serde_json::to_vec(&payload(id, file)).unwrap();
            store
                .append("run", ExpectedRevision::Any, &[Event::new(type_, data)])
                .unwrap();
        }
        let sidecar = Sidecar::read(&store, "run").unwrap();

        // An empty blast-radius returns every record.
        let all = sidecar.peers_for::<P>(&[]);
        assert_eq!(all.len(), 2);

        sidecar.peers_for::<P>(&[blast_radius.into()])
    }

    /// The ids of the `P` records the side-car scopes to `blast_radius`, out of two built by
    /// `payload(id, file)`: `on-a` citing `a.rs:12` and `on-b` citing `b.rs:12-20`.
    fn ids_citing_lines_scoped_to<P: Peer>(
        type_: &str,
        blast_radius: &str,
        payload: impl Fn(&str, &str) -> serde_json::Value,
        id: fn(&P) -> &str,
    ) -> Vec<String> {
        peers_scoped_to::<P>(
            type_,
            ["on-a", "on-b"],
            ["a.rs:12", "b.rs:12-20"],
            blast_radius,
            payload,
        )
        .iter()
        .map(|p| id(p).to_string())
        .collect()
    }

    /// A record citing a line of a file, or a span of its lines, is scoped on that file: the
    /// decision, finding and lesson citing `a.rs:12` come back for the blast-radius `a.rs` and for
    /// another line of it, `a.rs:40`, while those citing `b.rs:12-20` do not.
    #[test]
    fn a_record_citing_lines_of_a_file_is_scoped_on_that_file() {
        for blast_radius in ["a.rs", "a.rs:40"] {
            let scoped = [
                ids_citing_lines_scoped_to::<PeerDecision>(
                    contextgraph::TYPE_DECISION_MADE,
                    blast_radius,
                    |id, file| serde_json::json!({"id": id, "summary": "x", "governs": [file]}),
                    |d| &d.id,
                ),
                ids_citing_lines_scoped_to::<PeerFinding>(
                    contextgraph::TYPE_REVIEW_FINDING,
                    blast_radius,
                    |id, file| serde_json::json!({"id": id, "by": "lens", "summary": "x", "about": [file]}),
                    |f| &f.id,
                ),
                ids_citing_lines_scoped_to::<PeerLesson>(
                    contextgraph::TYPE_LESSON_LEARNED,
                    blast_radius,
                    |id, file| serde_json::json!({"id": id, "summary": "x", "about": [file]}),
                    |l| &l.id,
                ),
            ];
            assert_eq!(
                scoped,
                [["on-a"], ["on-a"], ["on-a"]],
                "the decision, finding and lesson scoped to {blast_radius}"
            );
        }
    }

    /// A question is read from the log for a decision's node alone, by the node's id, and a read
    /// that fails is its error; a node of another kind, and one whose records raised none, come
    /// back as they were. What a raised one prints is the periphery's.
    #[test]
    fn a_stated_question_is_read_for_a_decisions_node_alone() {
        let node = |id: &str, kind: &str| contextgraph::EntitySite {
            id: id.to_string(),
            kind: kind.to_string(),
            file: None,
            line: 0,
            degree: 0,
            attrs: Default::default(),
            unresolved: Vec::new(),
            doc_comment: None,
            referrers: Vec::new(),
        };
        let failing = |site| Sidecar::stated_question(site, |id| Err(format!("read {id}")));
        for kind in [
            contextgraph::KIND_FINDING,
            contextgraph::KIND_LESSON,
            "unit",
            "function",
        ] {
            assert_eq!(failing(node("n-1", kind)), Ok(node("n-1", kind)), "{kind}");
        }
        let decision = || node("d-1", contextgraph::KIND_DECISION);
        assert_eq!(failing(decision()), Err("read d-1".to_string()));
        let decided = Sidecar::stated_question(decision(), |_| Ok::<_, String>(vec![]));
        assert_eq!(decided, Ok(decision()));
    }

    /// A SHOW PRINTS THE SUMMARY OF THE RECORD IT SHOWS, from the log and from the graph's node,
    /// which folded it: an answer's own, or none where it has none, and that of a ruling or a lesson
    /// recorded later under the question's id, each though the question once read with that very
    /// summary. A question restated past the guard, once an answer stood for it, alone gives way to
    /// the summary its answer was given to, one it was asked without included.
    #[test]
    fn a_show_prints_the_summary_of_its_record_and_a_question_the_one_its_answer_was_given_to() {
        use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED};
        use crate::test_support::{a_question, answering, raising};
        use serde_json::{json, Value};
        let ask = |summary: &str| (TYPE_DECISION_MADE, raising("q-1", summary, &a_question()));
        let summed = |summary: &str| json!({"id": "q-1", "summary": summary});
        let answer = || (TYPE_DECISION_MADE, answering("a-1", "q-1", "go on"));
        let answer_reading = |summary: &str| {
            let mut answer = answer();
            answer.1["summary"] = json!(summary);
            answer
        };
        // (the case, the records in order, the id shown, the summary its last record folds, the
        // summary shown, empty for none)
        type Row<'a> = (&'a str, Vec<(&'a str, Value)>, &'a str, &'a str, &'a str);
        let rows: Vec<Row> = vec![
            (
                "a question restated once answered",
                vec![ask("wait?"), answer(), ask("stop?")],
                "q-1",
                "stop?",
                "wait?",
            ),
            (
                "one asked with no summary, restated once answered",
                vec![ask(""), answer(), ask("stop?")],
                "q-1",
                "stop?",
                "",
            ),
            (
                "one restated with no summary once answered",
                vec![ask("wait?"), answer(), ask("")],
                "q-1",
                "",
                "wait?",
            ),
            (
                "an answer reading as its question first did",
                vec![ask("wait?"), ask("stop?"), answer_reading("wait?")],
                "a-1",
                "wait?",
                "wait?",
            ),
            (
                "an answer with no summary to a question first asked with none",
                vec![ask(""), ask("stop?"), answer()],
                "a-1",
                "",
                "",
            ),
            (
                "a ruling under the question's id",
                vec![ask("wait?"), (TYPE_DECISION_MADE, summed("ruled"))],
                "q-1",
                "ruled",
                "ruled",
            ),
            (
                "a ruling reading as the question first did",
                vec![
                    ask("wait?"),
                    ask("stop?"),
                    (TYPE_DECISION_MADE, summed("wait?")),
                ],
                "q-1",
                "wait?",
                "wait?",
            ),
            (
                "a lesson reading as the question first did",
                vec![
                    ask("wait?"),
                    ask("stop?"),
                    (TYPE_LESSON_LEARNED, summed("wait?")),
                ],
                "q-1",
                "wait?",
                "wait?",
            ),
        ];
        let (mut got, mut expected) = (Vec::new(), Vec::new());
        for (case, records, id, folded, summary) in rows {
            let store = Store::open(":memory:").unwrap();
            let records: Vec<Event> = (records.into_iter())
                .map(|(type_, payload)| stamped(type_, payload, &[]))
                .collect();
            store
                .append("run", ExpectedRevision::Any, &records)
                .unwrap();
            let logged = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
            let mut node = logged.clone();
            node.kind = contextgraph::KIND_DECISION.to_string();
            node.attrs = [("summary".to_string(), folded.to_string())].into();
            let stated =
                Sidecar::stated_question(node, |id| Sidecar::records_stating(&store, "run", id));
            for (source, site) in [("the log", logged), ("the graph", stated.unwrap())] {
                let shown = site.attrs.get("summary").cloned().unwrap_or_default();
                let asks = site.attrs.contains_key(contextgraph::ATTR_QUESTION);
                got.push((case, source, shown, asks));
                expected.push((case, source, summary.to_string(), true));
            }
        }
        assert_eq!(got, expected, "the summary shown, and that its question is");
    }

    /// A record a superseded run left in the log reads back by its id as the show surfaces print
    /// a graph node: its kind, the distinct locations it names (a lesson's or finding's `about`
    /// and `file`, a decision's `governs`) as its degree, and the attrs the fold gives it, with no
    /// doc and no referrer; a restated id reads as its latest record, whatever its kind, so the
    /// decision `d-old` restated as a lesson reads as that lesson, and an id no record holds reads
    /// as none.
    #[test]
    fn site_of_reads_a_record_by_id_from_the_log() {
        let store = Store::open(":memory:").unwrap();
        store
            .append("run", ExpectedRevision::Any, &logged_records())
            .unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let site = |id: &str, kind: &str, degree: usize, attrs: &[(&str, &str)]| {
            Some(contextgraph::EntitySite {
                id: id.to_string(),
                kind: kind.to_string(),
                file: None,
                line: 0,
                degree,
                attrs: attrs
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
                unresolved: Vec::new(),
                doc_comment: None,
                referrers: Vec::new(),
            })
        };
        assert_eq!(
            ["f-old", "d-old", "f-file", "l-old", "nope"].map(|id| sidecar.site_of(id)),
            [
                site(
                    "f-old",
                    contextgraph::KIND_FINDING,
                    2,
                    &[("by", "lens:sdet"), ("summary", "restated")]
                ),
                site(
                    "d-old",
                    contextgraph::KIND_LESSON,
                    2,
                    &[("summary", "restated as a lesson")]
                ),
                site(
                    "f-file",
                    contextgraph::KIND_FINDING,
                    1,
                    &[
                        ("by", "adversary"),
                        ("summary", "at a line"),
                        ("unit", "u1")
                    ]
                ),
                site(
                    "l-old",
                    contextgraph::KIND_LESSON,
                    2,
                    &[("summary", "learned")]
                ),
                None,
            ]
        );
    }

    /// The records [`site_of_reads_a_record_by_id_from_the_log`] reads by id, oldest first: a
    /// superseded run's finding `f-old` and its restatement, decision `d-old` and its restatement
    /// as a lesson, finding `f-file` naming a file alone and lesson `l-old`, then the next run's
    /// boundary.
    fn logged_records() -> Vec<Event> {
        use serde_json::json;
        vec![
            crate::test_support::run_started("r1", &[]),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-old", "by": "lens:sdet", "summary": "first",
                       "about": ["a.rs", "a.rs:3", "b.rs"]}),
                &[],
            ),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-old", "by": "lens:sdet", "summary": "restated",
                       "about": ["a.rs:3", "b.rs"]}),
                &[],
            ),
            stamped(
                contextgraph::TYPE_DECISION_MADE,
                json!({"id": "d-old", "summary": "chose X", "governs": ["a.rs"]}),
                &[],
            ),
            stamped(
                contextgraph::TYPE_LESSON_LEARNED,
                json!({"id": "d-old", "summary": "restated as a lesson",
                       "about": ["a.rs", "b.rs"]}),
                &[],
            ),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-file", "by": "adversary", "unit": "u1", "summary": "at a line",
                       "file": "c.rs:9"}),
                &[],
            ),
            stamped(
                contextgraph::TYPE_LESSON_LEARNED,
                json!({"id": "l-old", "summary": "learned", "about": ["a.rs"], "file": "d.rs"}),
                &[],
            ),
            crate::test_support::run_started("r2", &[]),
        ]
    }

    /// THE LOGGED SITE READS ITS ID ALONE: a show surface's read of a record the graph no longer
    /// holds, one that is not an obligation, hands back the record [`Sidecar::site_of`] reads from
    /// the whole run, and the store hands back only the decisions, lessons and findings holding
    /// that id - none for an id no record holds, and never an event of another type that carries
    /// the id.
    #[test]
    fn a_logged_site_reads_only_the_records_holding_its_id() {
        let inner = Store::open(":memory:").unwrap();
        let mut events = logged_records();
        events.extend(seed_carry_over(40));
        events.push(stamped(
            crate::ledger::TYPE_UNIT_STATUS,
            serde_json::json!({"id": "d-old", "status": "s"}),
            &[],
        ));
        inner.append("run", ExpectedRevision::Any, &events).unwrap();
        let whole = Sidecar::read(&inner, "run").unwrap();
        for (id, records) in [("f-old", 2), ("d-old", 2), ("l-old", 1), ("nope", 0)] {
            let store = ReadCountingStore::new(&inner);
            let site = Sidecar::logged_site(&store, "run", id).unwrap();
            assert_eq!(
                site,
                whole.site_of(id),
                "{id}: the record the whole read holds"
            );
            assert_eq!(
                store.materialized(),
                records,
                "{id}: the store hands back the records holding the id alone"
            );
        }
    }

    /// A QUESTION IS SHOWN WITH ITS ANSWERS, which hold ids of their own: the logged site of a
    /// question, and of each answer to it, holds the whole question with every answer and "I don't
    /// know" given to it, for the records of the id and one read of the log's decisions. A decision
    /// costs its own records alone and holds no question.
    #[test]
    fn a_logged_question_or_answer_is_read_with_every_answer() {
        use crate::test_support::{a_question, answering, not_knowing, raising};
        let decisions = [
            raising("q-1", "wait?", &a_question()),
            answering("a-1", "q-1", "wait"),
            raising("q-2", "stop?", &a_question()),
            answering("a-2", "q-1", "go on"),
            not_knowing("a-3", "q-1"),
            serde_json::json!({"id": "d-1", "summary": "chose"}),
        ]
        .map(|payload| stamped(contextgraph::TYPE_DECISION_MADE, payload, &[]));
        let inner = Store::open(":memory:").unwrap();
        inner
            .append("run", ExpectedRevision::Any, &decisions)
            .unwrap();
        let lesson = serde_json::json!({"id": "l-1", "summary": "s", "about": ["a.rs"]});
        let lesson = stamped(contextgraph::TYPE_LESSON_LEARNED, lesson, &[]);
        inner
            .append("run", ExpectedRevision::Any, &[lesson])
            .unwrap();
        let asked = questions::asked(&run::read::read_run(&inner, "run").unwrap());
        let whole = |at: usize| Some(questions::line(&asked[at]));
        assert_eq!(asked[0].answers.len(), 3, "the first question's answers");
        let by_type = decisions.len();
        // (the id, the question its site holds, the events the store hands back)
        for (id, question, read) in [
            ("q-1", whole(0), 1 + by_type),
            ("a-1", whole(0), 1 + by_type),
            ("a-3", whole(0), 1 + by_type),
            ("q-2", whole(1), 1 + by_type),
            ("d-1", None, 1),
        ] {
            let store = ReadCountingStore::new(&inner);
            let site = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
            let shown = site.attrs.get(contextgraph::ATTR_QUESTION).cloned();
            assert_eq!((shown, store.materialized()), (question, read), "{id}");
        }
    }

    /// A QUESTION IS SHOWN WITH WHAT EACH CLAIM ON IT HOLDS (spec 202): the logged site of a
    /// question, and of a claim made on it under an id of its own, holds the question's line as the
    /// run's own read says it, its piece landed or the run it was claimed in over included, which
    /// the decisions alone do not tell.
    #[test]
    fn a_logged_question_or_claim_is_read_with_what_the_run_says_it_holds() {
        use crate::test_support::{
            a_harm, a_question, claiming, raising, run_started, what_an_answer_does,
        };
        use serde_json::json;
        let decided = |payload, meta: &[(&str, &str)]| {
            stamped(contextgraph::TYPE_DECISION_MADE, payload, meta)
        };
        let store = Store::open(":memory:").unwrap();
        let append = |events: &[Event]| {
            store.append("run", ExpectedRevision::Any, events).unwrap();
        };
        append(&[
            run_started("r1", &[]),
            decided(raising("q-1", "wait?", &a_question()), &[]),
            decided(
                claiming("c-1", "q-1", a_harm()),
                &[(META_SPAWN, "u1/implementer#0")],
            ),
        ]);
        // (what is recorded before the read, what each site's line says the claim does)
        let does = what_an_answer_does("u1");
        for (next, holds, does) in [
            (None, "it holds u1", &*does),
            (
                Some(stamped("UnitIntegrated", json!({"id": "u1"}), &[])),
                "it holds no piece, since u1 has landed",
                "",
            ),
            (
                Some(run_started("r2", &[])),
                "it holds no piece, since it was made in another run, and a claim holds only \
                 in the run it is made in",
                "",
            ),
        ] {
            append(&next.into_iter().collect::<Vec<_>>());
            let read = questions::asked(&run::read::read_run(&store, "run").unwrap());
            let line = questions::line(&read[0]);
            let ending = format!(
                ": {holds} (harm that cannot be undone: every stored row is dropped){does}"
            );
            assert!(line.ends_with(&ending), "{line}");
            for id in ["q-1", "c-1"] {
                let site = Sidecar::logged_site(&store, "run", id).unwrap().unwrap();
                assert_eq!(
                    site.attrs.get(contextgraph::ATTR_QUESTION),
                    Some(&line),
                    "{id}"
                );
            }
        }
    }

    /// `n` decisions, lessons and findings, each under its own id, as a run carries over.
    fn seed_carry_over(n: usize) -> Vec<Event> {
        let kinds = [
            contextgraph::TYPE_DECISION_MADE,
            contextgraph::TYPE_LESSON_LEARNED,
            contextgraph::TYPE_REVIEW_FINDING,
        ];
        (0..n)
            .map(|i| {
                stamped(
                    kinds[i % kinds.len()],
                    serde_json::json!({"id": format!("other-{i}"), "summary": "s"}),
                    &[],
                )
            })
            .collect()
    }

    /// One `type_` event carrying `body`, stamped with each `(key, value)` of `meta`.
    fn stamped(type_: &str, body: serde_json::Value, meta: &[(&str, &str)]) -> Event {
        meta.iter().fold(
            Event::new(type_, serde_json::to_vec(&body).unwrap()),
            |e, (key, value)| e.with_meta(*key, *value),
        )
    }

    /// A log holding a record of every rank tier, oldest first: `d-prior`, unit u1's ruling from
    /// before the run; the run's `RunStarted`; `d-verdict`, u1's adjudicator verdict; `d-rebase`, a
    /// definition re-pin; `d-own` and `f-own`, u1's ruling and lens finding; `f-signoff`, u1's
    /// lens sign-off, marked `sign_off`; `f-review-complete`, u2's lens finding whose id and summary
    /// read as a sign-off but which carries no mark; `d-both`, u2's ruling
    /// on a.rs and a line of b.rs; `d-peer`, u2's ruling on a.rs; `l-a`, a lesson about a.rs;
    /// `d-off`, a ruling on c.rs alone; `d-sup`, u1's ruling on a.rs; and `s-new`, u2's ruling on
    /// a.rs, which supersedes `d-sup`. Ranked for `caller` over `files`, as `(id, label)` pairs.
    fn ranked_ids(files: &[&str], caller: Option<&str>) -> Vec<(String, Label)> {
        use serde_json::json;
        let decision = |id: &str, governs: &[&str], meta: &[(&str, &str)]| {
            stamped(
                contextgraph::TYPE_DECISION_MADE,
                json!({"id": id, "summary": id, "governs": governs}),
                meta,
            )
        };
        let events = [
            decision("d-prior", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
            crate::test_support::run_started("r1", &[]),
            decision("d-verdict", &["a.rs"], &[(META_SPAWN, "u1/adjudicator#0")]),
            decision("d-rebase", &["a.rs"], &[(run::META_DEFINITION, "h2")]),
            decision("d-own", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-own", "by": "lens:sdet", "summary": "f", "about": ["a.rs"]}),
                &[(META_SPAWN, "u1/lens:sdet#0")],
            ),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-signoff", "by": "lens:sdet", "summary": "s", "about": ["a.rs"],
                       "sign_off": true}),
                &[(META_SPAWN, "u1/lens:sdet#0")],
            ),
            stamped(
                contextgraph::TYPE_REVIEW_FINDING,
                json!({"id": "f-review-complete", "by": "lens:sdet",
                       "summary": "REVIEW COMPLETE: approve", "about": ["a.rs"]}),
                &[(META_SPAWN, "u2/lens:sdet#0")],
            ),
            decision(
                "d-both",
                &["a.rs", "b.rs:3"],
                &[(META_SPAWN, "u2/implementer#0")],
            ),
            decision("d-peer", &["a.rs"], &[(META_SPAWN, "u2/implementer#0")]),
            stamped(
                contextgraph::TYPE_LESSON_LEARNED,
                json!({"id": "l-a", "summary": "l", "about": ["a.rs"]}),
                &[],
            ),
            decision("d-off", &["c.rs"], &[]),
            decision("d-sup", &["a.rs"], &[(META_SPAWN, "u1/implementer#0")]),
            stamped(
                contextgraph::TYPE_DECISION_MADE,
                json!({"id": "s-new", "summary": "s-new", "governs": ["a.rs"],
                       "supersedes": "d-sup"}),
                &[(META_SPAWN, "u2/implementer#0")],
            ),
        ];
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, &events).unwrap();
        let files: Vec<String> = files.iter().map(|f| f.to_string()).collect();
        Sidecar::read(&store, "run")
            .unwrap()
            .ranked(&files, caller)
            .into_iter()
            .map(|p| (p.id, p.label))
            .collect()
    }

    /// Asserts [`ranked_ids`] over `files` for `caller` is `expected`, `d-sup` reading
    /// `HISTORICAL: superseded by s-new` and every other id LIVE, `d-prior` and the lesson `l-a`
    /// included, as no other record supersedes or restates another and every finding follows the
    /// run's `RunStarted`.
    fn assert_ranked(files: &[&str], caller: Option<&str>, expected: &[&str]) {
        let expected: Vec<(String, Label)> = expected
            .iter()
            .map(|id| match *id {
                "d-sup" => (
                    id.to_string(),
                    Label::Historical("superseded by s-new".into()),
                ),
                _ => (id.to_string(), Label::Live),
            })
            .collect();
        assert_eq!(ranked_ids(files, caller), expected);
    }

    crate::test_cases! {
        /// For a spawn of unit u1: u1's own records first, the LIVE ones newest first, the prior
        /// run's ruling below them and u1's HISTORICAL `d-sup` below that but above every other
        /// unit's LIVE record, then the rest by the files they name and then by age, the lesson
        /// ranking with the other records, and every judging seat's verdict, marked sign-off and
        /// definition re-pin last, u1's own first among them; a finding whose text reads as a
        /// sign-off but carries no mark ranks as a finding; the c.rs ruling is out of scope.
        ranked_puts_the_callers_own_unit_first_and_ceremony_last: assert_ranked(
            &["a.rs", "b.rs"],
            Some("u1/implementer#1"),
            &[
                "f-own", "d-own", "d-prior", "d-sup", "d-both", "s-new", "l-a", "d-peer",
                "f-review-complete", "f-signoff", "d-verdict", "d-rebase",
            ],
        );
        /// With no calling spawn, no unit is raised: the record naming both files leads, then
        /// the other LIVE records and the lesson newest first, the prior run's ruling the oldest of
        /// them, then the HISTORICAL `d-sup`, and the ceremony last, newest first, below it.
        ranked_without_a_caller_orders_by_files_named_then_age: assert_ranked(
            &["a.rs", "b.rs"],
            None,
            &[
                "d-both", "s-new", "l-a", "d-peer", "f-review-complete", "f-own", "d-own",
                "d-prior", "d-sup", "f-signoff", "d-rebase", "d-verdict",
            ],
        );
        /// Unscoped, every record is in and none names a passed file, so age orders each tier.
        ranked_unscoped_holds_every_record_newest_first_within_a_tier: assert_ranked(
            &[],
            None,
            &[
                "s-new", "d-off", "l-a", "d-peer", "d-both", "f-review-complete", "f-own",
                "d-own", "d-prior", "d-sup", "f-signoff", "d-rebase", "d-verdict",
            ],
        );
    }

    /// SUPERSEDED BY A LATER DECISION (spec 145, rule (a)): over a log whose first two records are
    /// obligations, a record reads `HISTORICAL: superseded by <id>` when a DecisionMade recorded
    /// after it, obligation or not, names its id in a string `supersedes`, the reason naming the
    /// earliest such decision, and LIVE otherwise. Its rows, oldest first: `d-twice`, which `s-2`
    /// and then `s-1` supersede; `f-sup` and `l-sup`, a finding and a lesson `s-f` and `s-l`
    /// supersede; `d-self`, whose later record's `supersedes` names its own id, so that record
    /// reads LIVE; `d-list`, the first empty-id decision and `d-gov`, which a list-valued
    /// `supersedes`, an empty one and a decision whose string `governs` does not decode name, so
    /// nothing supersedes them; `d-anon`, which a decision with an empty id names, so nothing
    /// supersedes it either; `r-x`, superseded by `s-r` and recorded again directly after it, so
    /// its later record reads LIVE; `d-owed`, which the obligation `o-3` supersedes; and `d-kept`,
    /// which a later finding `f-says` and a later lesson `l-says` name in their own `supersedes`, so
    /// it reads LIVE, as only a decision supersedes. No obligation and no undecodable decision is
    /// listed. The log is the shared [`superseding_log`](crate::test_support::superseding_log).
    #[test]
    fn a_record_a_later_decision_supersedes_reads_historical_naming_the_earliest() {
        let historical = |by: &str| Label::Historical(format!("superseded by {by}"));
        let expected: Vec<(&str, String, Label)> = [
            ("lesson", "l-says", Label::Live),
            ("finding", "f-says", Label::Live),
            ("decision", "d-kept", Label::Live),
            ("decision", "r-x", Label::Live),
            ("decision", "s-r", Label::Live),
            ("decision", "", Label::Live),
            ("decision", "s-blank", Label::Live),
            ("decision", "s-list", Label::Live),
            ("decision", "d-self", Label::Live),
            ("decision", "s-l", Label::Live),
            ("decision", "s-f", Label::Live),
            ("decision", "s-1", Label::Live),
            ("decision", "s-2", Label::Live),
            ("decision", "d-anon", Label::Live),
            ("decision", "d-gov", Label::Live),
            ("decision", "", Label::Live),
            ("decision", "d-list", Label::Live),
            ("decision", "r-x", historical("s-r")),
            ("decision", "d-owed", historical("o-3")),
            ("decision", "d-self", historical("d-self")),
            ("lesson", "l-sup", historical("s-l")),
            ("finding", "f-sup", historical("s-f")),
            ("decision", "d-twice", historical("s-2")),
        ]
        .into_iter()
        .map(|(noun, id, label)| (noun, id.to_string(), label))
        .collect();
        assert_eq!(
            labelled(&crate::test_support::superseding_log(), &[]),
            expected
        );
    }

    /// AN EARLIER RUN'S FINDING READS HISTORICAL (spec 145, rule (c)): over a log whose first two
    /// records are the obligations `o-1` and `o-2`, then decision `d-early`, lesson `l-early` and
    /// findings `f-early` and `f-sup`, then a `RunStarted`, then finding `f-run` and decision
    /// `s-f`, which supersedes `f-sup`: `f-early` reads `HISTORICAL: recorded before this run`,
    /// `f-sup` reads `superseded by s-f`, `d-early` and `l-early` read LIVE, as no rule by run
    /// labels a decision or a lesson, and `f-run` reads LIVE, as its position is past the
    /// `RunStarted`'s though its index in the read, which leaving the obligations out shortens, is
    /// not. Over the same records with no `RunStarted`, `f-early` reads LIVE too. The log is the
    /// shared [`earlier_run_log`](crate::test_support::earlier_run_log).
    #[test]
    fn an_earlier_runs_finding_reads_historical_and_its_decision_and_lesson_live() {
        let before_this_run = Label::Historical("recorded before this run".to_string());
        let superseded = Label::Historical("superseded by s-f".to_string());
        // (the case, whether the log holds the `RunStarted`, the labelled list)
        let cases = [
            (
                "a RunStarted",
                true,
                vec![
                    ("decision", "s-f", Label::Live),
                    ("finding", "f-run", Label::Live),
                    ("lesson", "l-early", Label::Live),
                    ("decision", "d-early", Label::Live),
                    ("finding", "f-sup", superseded.clone()),
                    ("finding", "f-early", before_this_run),
                ],
            ),
            (
                "no RunStarted",
                false,
                vec![
                    ("decision", "s-f", Label::Live),
                    ("finding", "f-run", Label::Live),
                    ("finding", "f-early", Label::Live),
                    ("lesson", "l-early", Label::Live),
                    ("decision", "d-early", Label::Live),
                    ("finding", "f-sup", superseded),
                ],
            ),
        ];
        for (case, started, expected) in cases {
            let expected: Vec<(&str, String, Label)> = expected
                .into_iter()
                .map(|(noun, id, label)| (noun, id.to_string(), label))
                .collect();
            assert_eq!(
                labelled(&crate::test_support::earlier_run_log(started), &[]),
                expected,
                "{case}"
            );
        }
    }

    /// TWO RUNSTARTED IN ONE READ (spec 145, rule (c)): over a read of finding `f-1`, run `r1`'s
    /// `RunStarted`, finding `f-2`, run `r2`'s `RunStarted` and finding `f-3`, at positions 1 to 5,
    /// the later `RunStarted` is the boundary, so `f-2` reads `recorded before this run` as `f-1`
    /// does and a boundary at the first fails; and it is compared as a position, so a boundary
    /// taken as its index in the read, one below its position here, reads `f-2` LIVE and fails.
    /// The read is built by hand, as a store's run read starts at its last `RunStarted`.
    #[test]
    fn a_read_holding_two_run_started_takes_the_latest_as_its_boundary() {
        use crate::test_support::{lens_finding, positioned, run_started};
        let read = positioned(vec![
            lens_finding("f-1"),
            run_started("r1", &[]),
            lens_finding("f-2"),
            run_started("r2", &[]),
            lens_finding("f-3"),
        ]);
        let before_this_run = || Label::Historical("recorded before this run".to_string());
        let sidecar = Sidecar {
            evidence: Evidence::gather(&read),
            seen: read,
        };
        assert_eq!(
            triples(sidecar.ranked(&[], None)),
            [
                ("finding", "f-3".to_string(), Label::Live),
                ("finding", "f-2".to_string(), before_this_run()),
                ("finding", "f-1".to_string(), before_this_run()),
            ]
        );
    }

    /// `events` appended to a fresh store, read back and ranked over `files` with no caller, as
    /// [`triples`].
    fn labelled(events: &[Event], files: &[String]) -> Vec<(&'static str, String, Label)> {
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, events).unwrap();
        triples(Sidecar::read(&store, "run").unwrap().ranked(files, None))
    }

    /// Each of `ranked` as its `(noun, id, label)` triple, in order.
    fn triples(ranked: Vec<RankedPeer>) -> Vec<(&'static str, String, Label)> {
        ranked
            .into_iter()
            .map(|p| (p.noun, p.id, p.label))
            .collect()
    }

    /// THE MEMORY IS WHAT THE PEERS LIST (spec 304): over each log the labels are told on, the memory
    /// holds each record the unscoped ranked list holds, read alike to its label, and no other,
    /// newest first.
    #[test]
    fn the_memory_holds_what_the_ranked_list_holds_newest_first() {
        use crate::test_support::{
            earlier_run_log, restating_log, run_boundary_log, superseding_log,
        };
        for (case, log, holds) in [
            ("superseding", superseding_log(), 23),
            ("an earlier run", earlier_run_log(true), 6),
            ("no run", earlier_run_log(false), 6),
            ("restating", restating_log(), 15),
            ("a run's boundary", run_boundary_log(), 6),
        ] {
            let store = Store::open(":memory:").unwrap();
            store.append("run", ExpectedRevision::Any, &log).unwrap();
            let sidecar = Sidecar::read(&store, "run").unwrap();
            let memory = sidecar.memory();
            let at: Vec<Position> = memory.iter().map(|r| r.event.position).collect();
            assert!(at.is_sorted_by(|a, b| a > b), "{case}: {at:?}");
            assert_eq!(at.len(), holds, "{case}");
            let in_one_order = |peers: Vec<RankedPeer>| {
                let mut read: Vec<String> = peers.iter().map(|p| format!("{p:?}")).collect();
                read.sort();
                read
            };
            let remembered = memory.into_iter().map(|r| r.peer).collect();
            assert_eq!(
                in_one_order(remembered),
                in_one_order(sidecar.ranked(&[], None)),
                "{case}"
            );
        }
    }

    /// WHAT THE MEMORY GIVES BESIDE THE PEER'S LINE (spec 304): the places a record names as it writes
    /// them, a lesson's or a finding's file after what it is about; and, of a record a decision
    /// superseded, that decision's id and whether a listed record carries it, which an obligation's
    /// does not unless another record has the same id. A record historical for another reason, and
    /// one in force, name no such decision.
    #[test]
    fn the_memory_gives_each_records_places_and_what_replaced_it() {
        use contextgraph::{
            TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
            TYPE_REVIEW_FINDING as FINDING,
        };
        use serde_json::json;
        let owed = json!({"owner": "op", "reason": "r", "closes": "c"});
        let events = [
            stamped(
                DECISION,
                json!({"id": "d-1", "summary": "one", "governs": ["src/a.rs:12", "src/b.rs::f"]}),
                &[],
            ),
            stamped(
                FINDING,
                json!({"id": "f-1", "by": "lens", "summary": "two", "about": ["src/a.rs"],
                       "file": "src/c.rs:3"}),
                &[],
            ),
            stamped(
                LESSON,
                json!({"id": "l-1", "summary": "three", "file": "docs/x.md"}),
                &[],
            ),
            stamped(DECISION, json!({"id": "d-2", "summary": "four"}), &[]),
            stamped(
                DECISION,
                json!({"id": "d-3", "summary": "five", "supersedes": "d-1"}),
                &[],
            ),
            stamped(
                DECISION,
                json!({"id": "o-1", "summary": "s", "supersedes": "f-1", "owed": owed}),
                &[],
            ),
            stamped(
                DECISION,
                json!({"id": "o-2", "summary": "s", "supersedes": "l-1", "owed": owed}),
                &[],
            ),
            stamped(LESSON, json!({"id": "o-2", "summary": "six"}), &[]),
            stamped(DECISION, json!({"id": "d-2", "summary": "seven"}), &[]),
        ];
        let store = Store::open(":memory:").unwrap();
        store.append("run", ExpectedRevision::Any, &events).unwrap();
        let sidecar = Sidecar::read(&store, "run").unwrap();
        let by = |id: &str, listed: bool| {
            let id = id.to_string();
            Some(ReplacedBy { id, listed })
        };
        let superseded = |id: &str| Label::Historical(format!("superseded by {id}"));
        let restated = || Label::Historical("restated later".to_string());
        // (the summary, the places, the label, what replaced it)
        let expected: [(&str, &[&str], Label, Option<ReplacedBy>); 7] = [
            ("seven", &[], Label::Live, None),
            ("six", &[], Label::Live, None),
            ("five", &[], Label::Live, None),
            ("four", &[], restated(), None),
            ("three", &["docs/x.md"], superseded("o-2"), by("o-2", true)),
            (
                "two",
                &["src/a.rs", "src/c.rs:3"],
                superseded("o-1"),
                by("o-1", false),
            ),
            (
                "one",
                &["src/a.rs:12", "src/b.rs::f"],
                superseded("d-3"),
                by("d-3", true),
            ),
        ];
        let memory = sidecar.memory();
        let read: Vec<_> = (memory.iter())
            .map(|r| {
                let places: Vec<&str> = r.places.iter().map(String::as_str).collect();
                (
                    r.peer.summary.clone(),
                    places,
                    r.peer.label.clone(),
                    r.replaced_by.clone(),
                )
            })
            .collect();
        let expected = expected
            .map(|(summary, places, label, by)| (summary.to_string(), places.to_vec(), label, by));
        assert_eq!(read, expected);
    }

    /// THE STEPS FROM A RECORD TO ITS LATEST REPLACEMENT (spec 304): each is the earliest decision
    /// recorded after the one before it that supersedes that one's id, an obligation among them, so a
    /// decision recorded before the one it names is no step and an id that comes round again ends. Every
    /// decision beside the steps that supersedes the record's own id is told apart from them, once however
    /// often it was recorded, and each decision says what it replaces.
    #[test]
    fn a_records_steps_lead_to_its_latest_replacement() {
        use crate::test_support::decision;
        use serde_json::json;
        // (the id of a decision, what it supersedes, whether it is an obligation), oldest first
        type Log = &'static [(&'static str, &'static str, bool)];
        // of each listed record, oldest first: its steps, the others that supersede it
        type Told = &'static [(&'static [&'static str], &'static [&'static str])];
        let rows: [(&str, Log, Told); 9] = [
            (
                "a chain of three",
                &[("a", "", false), ("b", "a", false), ("c", "b", false)],
                &[(&["b", "c"], &[]), (&["c"], &[]), (&[], &[])],
            ),
            (
                "several replacing one",
                &[
                    ("a", "", false),
                    ("b", "a", false),
                    ("c", "a", false),
                    ("d", "b", false),
                    ("e", "a", false),
                ],
                &[
                    (&["b", "d"], &["c", "e"]),
                    (&["d"], &[]),
                    (&[], &[]),
                    (&[], &[]),
                    (&[], &[]),
                ],
            ),
            (
                "one that replaces it and its replacement",
                &[
                    ("a", "", false),
                    ("b", "a", false),
                    ("c", "b", false),
                    ("c", "a", false),
                ],
                &[(&["b", "c"], &[]), (&["c"], &[]), (&[], &[]), (&[], &[])],
            ),
            (
                "a replacement recorded twice",
                &[("a", "", false), ("b", "a", false), ("b", "a", false)],
                &[(&["b"], &[]), (&[], &[]), (&[], &[])],
            ),
            (
                "one recorded before what it names",
                &[("a", "", false), ("c", "b", false), ("b", "a", false)],
                &[(&["b"], &[]), (&[], &[]), (&[], &[])],
            ),
            (
                "an id restated between two",
                &[
                    ("a", "", false),
                    ("b", "a", false),
                    ("a", "", false),
                    ("c", "a", false),
                ],
                &[(&["b"], &["c"]), (&[], &[]), (&["c"], &[]), (&[], &[])],
            ),
            (
                "one that names itself",
                &[("a", "", false), ("a", "a", false)],
                &[(&["a"], &[]), (&[], &[])],
            ),
            (
                "an id that comes round again",
                &[("a", "", false), ("b", "a", false), ("a", "b", false)],
                &[(&["b", "a"], &[]), (&["a"], &[]), (&[], &[])],
            ),
            (
                "an obligation among them",
                &[("a", "", false), ("o", "a", true), ("d", "o", false)],
                &[(&["o", "d"], &[]), (&[], &[])],
            ),
        ];
        for (case, log, told) in rows {
            let event = |&(id, supersedes, owed): &(&str, &str, bool)| {
                let mut body = json!({"id": id, "summary": "s", "supersedes": supersedes});
                if owed {
                    body["owed"] = json!({"owner": "op", "reason": "r", "closes": "c"});
                }
                decision(body)
            };
            let events: Vec<Event> = log.iter().map(event).collect();
            let store = Store::open(":memory:").unwrap();
            store.append("run", ExpectedRevision::Any, &events).unwrap();
            let sidecar = Sidecar::read(&store, "run").unwrap();
            let mut memory = sidecar.memory();
            memory.reverse();
            let listed = log.iter().filter(|(.., owed)| !owed);
            let named: Vec<Option<&str>> = (listed)
                .map(|&(_, supersedes, _)| Some(supersedes).filter(|id| !id.is_empty()))
                .collect();
            let replaces: Vec<Option<&str>> =
                memory.iter().map(|r| r.replaces.as_deref()).collect();
            assert_eq!(replaces, named, "{case}: what each replaces");
            let read: Vec<Replacements> = memory.iter().map(|r| sidecar.replacements(r)).collect();
            let strings = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
            let want: Vec<Replacements> = (told.iter())
                .map(|(steps, others)| Replacements {
                    steps: strings(steps),
                    others: strings(others),
                })
                .collect();
            assert_eq!(read, want, "{case}");
        }
    }

    /// ONLY A DECISION REPLACES (spec 304): what a lesson or a finding names in a `supersedes` of its
    /// own is replaced by nothing, as the label reads it, and neither is what a decision of no id names.
    #[test]
    fn a_record_that_supersedes_nothing_replaces_nothing() {
        use contextgraph::{
            TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
            TYPE_REVIEW_FINDING as FINDING,
        };
        use serde_json::json;
        // (the kind, its id, what it says it supersedes, what it replaces)
        for (kind, id, supersedes, replaces) in [
            (DECISION, "r", json!("a"), Some("a")),
            (DECISION, "", json!("a"), None),
            (DECISION, "r", json!(["a"]), None),
            (LESSON, "r", json!("a"), None),
            (FINDING, "r", json!("a"), None),
        ] {
            let events = [
                stamped(DECISION, json!({"id": "a", "summary": "s"}), &[]),
                stamped(kind, json!({"id": id, "supersedes": supersedes}), &[]),
            ];
            let store = Store::open(":memory:").unwrap();
            store.append("run", ExpectedRevision::Any, &events).unwrap();
            let sidecar = Sidecar::read(&store, "run").unwrap();
            let memory = sidecar.memory();
            assert_eq!(memory[0].replaces.as_deref(), replaces, "{kind} {id:?}");
            let steps = sidecar.replacements(&memory[1]).steps;
            assert_eq!(steps.len(), replaces.iter().len(), "{kind} {id:?}");
        }
    }

    /// WHO RECORDED A RECORD (spec 304): the reviewer a finding names, and beside it the agent its
    /// stamps name where that is another; else the name the body gives, before the agent its stamps
    /// name, the actor before the spawn's role; else rigger, of what rigger's own writers alone stamp;
    /// and nobody where none of these stands, the orchestrator a stamp names never among them.
    #[test]
    fn a_record_says_who_recorded_it_in_one_order() {
        use crate::eventstore::META_REPLAY_KEY;
        use contextgraph::{
            META_ACTOR, TYPE_DECISION_MADE as DECISION, TYPE_LESSON_LEARNED as LESSON,
            TYPE_REVIEW_FINDING as FINDING,
        };
        use run::stamp::{META_CLONE, META_RIGGERS_OWN};
        use serde_json::json;
        type Stamps = &'static [(&'static str, &'static str)];
        const SPAWN: Stamps = &[(META_SPAWN, "u1/lens:sdet#0~retry1")];
        const BOTH: Stamps = &[
            (META_ACTOR, "implementer"),
            (META_SPAWN, "u1/lens:sdet#0"),
            ("orchestrator", "console"),
        ];
        const OWN: Stamps = &[(META_CLONE, "/work/a"), (META_RIGGERS_OWN, "true")];
        const KEYED: Stamps = &[(META_CLONE, "/work/a"), (META_REPLAY_KEY, "lesson:l-1")];
        const TERMINAL: Stamps = &[(META_CLONE, "/work/a"), ("orchestrator", "console")];
        // (the kinds, the name in the body, the stamps, the reviewer, who else recorded it)
        type Row = (
            &'static [&'static str],
            Option<&'static str>,
            Stamps,
            Option<&'static str>,
            Option<&'static str>,
        );
        let rows: [Row; 13] = [
            (&[FINDING], Some("lens:sdet"), &[], Some("lens:sdet"), None),
            (
                &[FINDING],
                Some("lens:sdet"),
                SPAWN,
                Some("lens:sdet"),
                None,
            ),
            (&[FINDING], Some("me"), SPAWN, Some("me"), Some("lens:sdet")),
            (&[FINDING], Some("me"), OWN, Some("me"), None),
            (&[FINDING], Some(""), SPAWN, None, Some("lens:sdet")),
            (
                &[DECISION, LESSON],
                Some("byran"),
                SPAWN,
                None,
                Some("byran"),
            ),
            (&[DECISION, LESSON], Some("byran"), OWN, None, Some("byran")),
            (
                &[DECISION, LESSON],
                Some(""),
                SPAWN,
                None,
                Some("lens:sdet"),
            ),
            (
                &[DECISION, LESSON, FINDING],
                None,
                BOTH,
                None,
                Some("implementer"),
            ),
            (
                &[DECISION, LESSON, FINDING],
                None,
                OWN,
                None,
                Some("rigger"),
            ),
            (
                &[DECISION, LESSON, FINDING],
                None,
                KEYED,
                None,
                Some("rigger"),
            ),
            (&[DECISION, LESSON, FINDING], None, TERMINAL, None, None),
            (&[DECISION, LESSON, FINDING], None, &[], None, None),
        ];
        for (kinds, by, stamps, reviewer, other) in rows {
            for kind in kinds {
                let mut body = json!({"id": "r", "summary": "s"});
                if let Some(by) = by {
                    body["by"] = json!(by);
                }
                let store = Store::open(":memory:").unwrap();
                let events = [stamped(kind, body, stamps)];
                store.append("run", ExpectedRevision::Any, &events).unwrap();
                let sidecar = Sidecar::read(&store, "run").unwrap();
                let want = Recorder {
                    reviewer: reviewer.map(str::to_string),
                    by: other.map(str::to_string),
                };
                assert_eq!(
                    sidecar.memory()[0].recorder(),
                    want,
                    "{kind} {by:?} {stamps:?}"
                );
            }
        }
    }

    /// RESTATED BY A LATER RECORD (spec 145, rule (b)): a record reads `HISTORICAL: restated later`
    /// when a record of any kind recorded after it, obligation or not, carries its id in its own
    /// `id` field and decodes as its kind's peer type, and an empty id is never evidence. Its rows,
    /// oldest first, before the run's `RunStarted`: decision `d-by-lesson`, which a later lesson
    /// restates; lesson `l-by-decision`, which a later decision restates; decision `d-by-owed`,
    /// which a later obligation restates; `d-gov`, whose id a later decision with a string
    /// `governs`, which does not decode, carries; `d-about`, which a later lesson's `about` names;
    /// an empty-id decision; `d-both`, which `s-both` supersedes and a later record restates, so it
    /// reads `superseded by s-both`, rule (a) checked before (b); and finding `f-x`, which a later
    /// finding restates, so it reads `restated later` and not `recorded before this run`, rule (b)
    /// checked before (c). After the `RunStarted` come those later records, `s-both` and a second
    /// empty-id decision; each listed one reads LIVE, the second empty-id decision beside the
    /// first, and neither the obligation nor the undecodable decision is listed. The log is the
    /// shared [`restating_log`](crate::test_support::restating_log).
    #[test]
    fn a_record_a_later_record_restates_reads_historical_restated_later() {
        let restated = || Label::Historical("restated later".to_string());
        let expected: Vec<(&str, String, Label)> = [
            ("finding", "f-x", Label::Live),
            ("decision", "d-both", Label::Live),
            ("decision", "s-both", Label::Live),
            ("decision", "", Label::Live),
            ("lesson", "l-about", Label::Live),
            ("decision", "l-by-decision", Label::Live),
            ("lesson", "d-by-lesson", Label::Live),
            ("decision", "", Label::Live),
            ("decision", "d-about", Label::Live),
            ("decision", "d-gov", Label::Live),
            ("lesson", "l-by-decision", restated()),
            ("finding", "f-x", restated()),
            (
                "decision",
                "d-both",
                Label::Historical("superseded by s-both".to_string()),
            ),
            ("decision", "d-by-owed", restated()),
            ("decision", "d-by-lesson", restated()),
        ]
        .into_iter()
        .map(|(noun, id, label)| (noun, id.to_string(), label))
        .collect();
        assert_eq!(
            labelled(&crate::test_support::restating_log(), &[]),
            expected
        );
    }

    /// RESTATED INSIDE ONE RUN (spec 145, rule (b)): decision `d-run` recorded twice in a row
    /// reads `HISTORICAL: restated later` at its first record and LIVE at its second, after a
    /// `RunStarted` and in a read holding none alike, so a rule (b) held to records before the run
    /// fails; and the carrier is compared as a position, so one taken as its index in the read, one
    /// below its position here, reads the first record LIVE and fails.
    #[test]
    fn a_record_restated_inside_one_run_reads_historical_restated_later() {
        let d_run =
            || crate::test_support::decision(serde_json::json!({"id": "d-run", "summary": "s"}));
        let expected = [
            ("decision", "d-run".to_string(), Label::Live),
            (
                "decision",
                "d-run".to_string(),
                Label::Historical("restated later".to_string()),
            ),
        ];
        // (the case, what the read holds before the pair)
        let cases = [
            (
                "a RunStarted",
                vec![crate::test_support::run_started("r1", &[])],
            ),
            ("no RunStarted", vec![]),
        ];
        for (case, mut log) in cases {
            log.extend([d_run(), d_run()]);
            assert_eq!(labelled(&log, &[]), expected, "{case}");
        }
    }

    /// THE RUN BOUNDARY RANKS BELOW THE LABEL (spec 145): over a read with no ceremony and no
    /// calling unit, the shared [`run_boundary_log`](crate::test_support::run_boundary_log) ranked
    /// over a.rs and b.rs. Every HISTORICAL record ranks below every LIVE one, `h-late`, recorded
    /// after the `RunStarted`, included, so a rank ordering by run before the label fails; the
    /// earlier-run LIVE `d-two` ranks below `d-one`, recorded directly after the `RunStarted`,
    /// though it names more of the files, so a rank blind to the run fails; and the earlier-run
    /// lesson `l-two` ranks above `d-one`, so a rank counting a lesson's run fails.
    #[test]
    fn the_run_boundary_ranks_below_the_label() {
        let expected: Vec<(&str, String, Label)> = [
            ("lesson", "l-two", Label::Live),
            ("decision", "s-late", Label::Live),
            ("decision", "d-one", Label::Live),
            ("decision", "d-two", Label::Live),
            (
                "decision",
                "h-late",
                Label::Historical("superseded by s-late".to_string()),
            ),
            (
                "finding",
                "f-old",
                Label::Historical("recorded before this run".to_string()),
            ),
        ]
        .into_iter()
        .map(|(noun, id, label)| (noun, id.to_string(), label))
        .collect();
        let files = ["a.rs".to_string(), "b.rs".to_string()];
        assert_eq!(
            labelled(&crate::test_support::run_boundary_log(), &files),
            expected
        );
    }

    crate::test_cases! {
        /// One decision governs a.rs, another governs b.rs: scoped to a.rs, only the a.rs
        /// decision comes back.
        decisions_for_scopes_to_the_blast_radius: {
            let scoped = peers_scoped_to_a_rs::<PeerDecision>(
                contextgraph::TYPE_DECISION_MADE,
                ["da", "db"],
                |id, governs| serde_json::json!({"id": id, "summary": "x", "governs": [governs]}),
            );
            assert_eq!(scoped.len(), 1);
            assert_eq!(scoped[0].id, "da");
        };
        /// A peer reviewer's ReviewFinding is surfaced by the side-car and scoped to a
        /// reviewer's blast-radius the same way decisions are, so concurrent lenses see each
        /// other's findings on their next read.
        findings_for_scopes_to_the_blast_radius: {
            let scoped = peers_scoped_to_a_rs::<PeerFinding>(
                contextgraph::TYPE_REVIEW_FINDING,
                ["fa", "fb"],
                |id, about| {
                    serde_json::json!({"id": id, "by": "lens", "summary": "x", "about": [about]})
                },
            );
            assert_eq!(
                scoped.len(),
                1,
                "a finding about a.rs is returned scoped to a.rs"
            );
            assert_eq!(scoped[0].id, "fa");
        };
        /// A prior run's LessonLearned is surfaced by the side-car and scoped to a
        /// blast-radius the same way decisions and findings are, so `rigger peers` can
        /// recover the lessons elided from a capped prompt section (adj-u1gap17).
        lessons_for_scopes_to_the_blast_radius: {
            let scoped = peers_scoped_to_a_rs::<PeerLesson>(
                contextgraph::TYPE_LESSON_LEARNED,
                ["la", "lb"],
                |id, about| {
                    serde_json::json!({"id": id, "summary": "do not repeat x", "about": [about]})
                },
            );
            assert_eq!(
                scoped.len(),
                1,
                "a lesson about a.rs is returned scoped to a.rs"
            );
            assert_eq!(scoped[0].id, "la");
            assert_eq!(scoped[0].summary, "do not repeat x");
        };
    }
}
