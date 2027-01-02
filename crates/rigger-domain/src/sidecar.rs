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
use crate::contextgraph::{supersedes, Superseders};
use crate::eventstore::{self, Event, EventStore, Position};
use crate::obligations::Ledger;
use crate::prompt_surface::{fill, PEERS_RUN_SHARED, PEERS_RUN_UNREAD};
use crate::run::{
    self,
    accounts::correction_of,
    live::{run_of_each, runs_named},
    part_accounts::{self, Ending, MainLine},
    stamp::{clone_of, is_from, riggers_own},
    META_RUN_ID,
};
use crate::spawn::{review_step_of, spawn_role, unit_of, META_SPAWN};
use crate::telling::is_listed;
use crate::{labels, messages, questions};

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
/// scopes on for [`Sidecar::ranked`].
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
///
/// An obligation an agent of a run stated (spec 250) is LIVE while it is open, in the newest record by which an
/// agent states it, whatever the operator records under its id or in place of it; its older records, and that
/// one once it is closed, read by the rules above.
///
/// What the owner says a part of the project is for (spec 249) reads by none of those rules but by whether it
/// stands ([`part_accounts::endings`]): LIVE while it does, an account over it that is not on the main line yet or
/// not, and HISTORICAL once the owner corrected the part again or accepted the account beside it, the reason
/// `superseded by <id>` of that decision of his, or once an account over it reached the main line, the reason
/// naming the piece and the run that wrote it ([`Ending::line`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Label {
    Live,
    Historical(String),
}

/// The evidence one read holds against its records, gathered over the whole read before
/// what [`is_listed`] leaves out is dropped ([`Sidecar::read`]): every
/// DecisionMade whose `supersedes` names an id ([`Peer::SUPERSEDES`]); for each
/// id, the position of the latest record carrying it in its own `id` field; the read's `RunStarted`,
/// the latest one ([`run::current_run_start`]), `None` when the read holds none; the ids of the runs its
/// records are of ([`run_of_each`]), by which a run is asked for ([`Sidecar::resolved`]); the ids of the
/// runs live on the record, none until a caller names them ([`Sidecar::beside`]); where the agents' records of
/// what is still owed stand ([`Ledger::agents_open`]); and what ended each of the
/// owner's corrections, none until a caller says where the main line is ([`Sidecar::read_beside_live_runs`]).
#[derive(Default)]
struct Evidence {
    superseders: Superseders,
    carriers: HashMap<String, Position>,
    run_started: Option<Event>,
    runs: BTreeSet<String>,
    live_runs: HashSet<String>,
    owed: HashSet<Position>,
    corrections: HashMap<String, Option<Ending>>,
}

impl Evidence {
    /// The evidence `read`, in position order, holds: each event read as every peer kind of
    /// [`KINDS`] ([`Self::gather_kind`]) and into the [`Ledger`].
    fn gather(read: &[Event]) -> Self {
        let mut evidence = Evidence {
            run_started: run::current_run_start(read).cloned(),
            runs: run_of_each(read).flatten().collect(),
            ..Evidence::default()
        };
        let mut ledger = Ledger::default();
        for e in read {
            for kind in &KINDS {
                (kind.gather)(&mut evidence, e);
            }
            ledger.read(e);
        }
        evidence.owed = ledger.agents_open().collect();
        evidence
    }

    /// Gather the evidence `e` holds as a record of kind `T`. It counts only when it decodes as
    /// that kind's peer type ([`Peer::decode`]) and its own id is not empty: its position is then
    /// its id's latest carrier, and it supersedes the id it names, if any ([`Superseders`]).
    fn gather_kind<T: Peer>(&mut self, e: &Event) {
        let Some(record) = T::decode(e) else {
            return;
        };
        let id = (T::ID)(&record);
        if id.is_empty() {
            return;
        }
        self.carriers.insert(id.to_string(), e.position);
        if T::SUPERSEDES {
            self.superseders.gather(id, e);
        }
    }

    /// The [`Label`] of the record of kind `T` and id `id` that `record` holds: of a correction of the owner's,
    /// by what ended it ([`Self::ending`]); LIVE of an agent's that is still owed ([`Self::is_owed`]); of any
    /// other, by [`Label`]'s rules in their order: HISTORICAL when a decision recorded after it supersedes its id,
    /// naming the earliest, so a decision naming its own id supersedes only its earlier records;
    /// else HISTORICAL when a record recorded after it carries its id; else HISTORICAL when its
    /// kind is labelled by its run ([`Peer::LABELLED_BY_RUN`], a finding) and it is an earlier run's
    /// ([`Self::of_an_earlier_run`]); LIVE otherwise.
    fn label<T: Peer>(&self, id: &str, record: &Event) -> Label {
        if self.is_owed(record) {
            return Label::Live;
        }
        if let Some(by) = self.superseder(id, record) {
            return Label::Historical(format!("superseded by {by}"));
        }
        if let Some(ending) = self.ending(id, record) {
            return match ending {
                None => Label::Live,
                Some(ending) => Label::Historical(ending.line().trim().to_string()),
            };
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

    /// Whether `record` is the newest by which an agent states an obligation that is open.
    fn is_owed(&self, record: &Event) -> bool {
        self.owed.contains(&record.position)
    }

    /// What ended the correction of the owner's that `record`, of the id `id`, is, none within where it stands;
    /// `None` where it is none, or the read was not told.
    fn ending(&self, id: &str, record: &Event) -> Option<Option<&Ending>> {
        let ending = self.corrections.get(id)?;
        correction_of(record).map(|_| ending.as_ref())
    }

    /// The id of the earliest decision recorded after `record` that supersedes its id, `id`; of a correction of
    /// the owner's, that of the decision by which he ended it, if he did; none of an agent's that is still
    /// owed.
    fn superseder(&self, id: &str, record: &Event) -> Option<&str> {
        if self.is_owed(record) {
            return None;
        }
        if let Some(ending) = self.ending(id, record) {
            return ending?.by_the_owner();
        }
        let (_, by) = self.superseders.after(id, record.position).next()?;
        Some(by)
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

/// Whether `e` is ceremony: a decision recorded as review bookkeeping rather than as a ruling
/// about the code - a judging seat's verdict (its [`META_SPAWN`] role is a review step, see
/// [`review_step_of`]), unless it is a message the seat sent ([`messages::message`]), or a definition
/// re-pin (it carries [`run::META_DEFINITION`]). A review
/// finding is ceremony only when its reviewer marked it as a sign-off ([`Peer::SIGN_OFF`]); any
/// other finding is the content a verdict rests on, whatever its id or summary says.
fn is_ceremony(e: &Event) -> bool {
    e.type_ == contextgraph::TYPE_DECISION_MADE
        && (e
            .meta
            .get(META_SPAWN)
            .is_some_and(|spawn| review_step_of(spawn_role(spawn)).is_some())
            && messages::message(e).is_none()
            || e.meta.contains_key(run::META_DEFINITION))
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

/// The places `named` by the record `e` holds, and, of a correction of the owner's, which names none so, the files
/// it is of ([`run::accounts::Corrected::files`]).
fn with_corrected<'a>(named: impl IntoIterator<Item = &'a str>, e: &Event) -> Vec<String> {
    let corrected = correction_of(e).map(|one| one.of.files());
    let named = named.into_iter().map(String::from);
    named.chain(corrected.into_iter().flatten()).collect()
}

/// What the record `e` holds, naming the places `refs` ([`with_corrected`]), says it is about (spec 223): a message's
/// labels; for any other record the files and the specs it names, and the run that recorded it.
fn about_labels(e: &Event, refs: &[String]) -> Vec<labels::Label> {
    if let Some(message) = messages::message(e) {
        return message.about.into_iter().collect();
    }
    let run = e.meta.get(META_RUN_ID);
    let files = labels::Label::of_files(refs.iter().map(String::as_str));
    let specs = refs.iter().filter_map(|f| labels::Label::of_named_spec(f));
    let run = run.map(|run| labels::Label::new(labels::Kind::Run, run));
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
    /// Whether it is an agent's obligation that is open, in the newest words an agent stated it with (spec
    /// 250). Such a record is always LIVE.
    pub owed: bool,
}

/// One record of the project's memory (spec 304), as [`Sidecar::memory`] hands it back.
#[derive(Clone, Debug)]
pub struct Remembered<'a> {
    pub peer: RankedPeer,
    /// The places it names, as it writes them ([`Peer::LOCATIONS`]), and of a correction of the owner's the files
    /// it is of.
    pub places: Vec<String>,
    /// The decision [`Label`] names as what superseded it, where one did.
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
    /// Whether the memory holds a record of that id: of the obligations, which may supersede one, it holds
    /// an ask and those an agent recorded alone.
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
    /// A message that meets what is asked for ranks above every other record.
    no_message_asked_for: bool,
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
/// [`crate::run::read::read_run`] hands them back less what [`is_listed`] leaves out
/// ([`Sidecar::read`]) - never a replay of the whole log from position 0, so
/// a one-shot `rigger peers` or an MCP `rigger_peers` call costs the run and its carry-over, not
/// the project's history. A caller that wants what peers recorded since reads again: each call
/// sees every record committed before it. The default holds no record, as over a project with no log.
#[derive(Default)]
pub struct Sidecar {
    seen: Vec<Event>,
    evidence: Evidence,
}

impl Sidecar {
    /// Read the peer records of the current run on `stream`, leaving out what [`is_listed`] does,
    /// every obligation of the operator's but an ask, every question, answer to one and claim, and every
    /// account among them. One pass first gathers the evidence each record's [`Label`] reads
    /// over the whole read, those included, so an obligation's `supersedes` and its id are
    /// evidence, and what is still owed is told: the superseding decisions' positions, the latest position of each id's carrier,
    /// the read's latest `RunStarted` and the runs its records are of, one of which may have no peer record; every before and after it compares is an
    /// [`Event::position`], never an index into the read, which leaving records out makes shorter.
    pub fn read(store: &dyn EventStore, stream: &str) -> Result<Self, eventstore::Error> {
        let mut seen = run::read::read_run(store, stream)?;
        let evidence = Evidence::gather(&seen);
        seen.retain(is_listed);
        Ok(Sidecar { seen, evidence })
    }

    /// [`Self::read`] [`beside`](Self::beside) the runs live on the record, whose clone is not `gone`
    /// ([`run::read::read_live_starts`]), and told which of the owner's corrections it holds stand on the main line
    /// `line` shows ([`part_accounts::endings`]), which is read only where it holds one: what every surface that
    /// lists the peers answers from.
    pub fn read_beside_live_runs(
        store: &dyn EventStore,
        stream: &str,
        gone: impl Fn(&str, &str) -> bool,
        line: &dyn MainLine,
    ) -> Result<Self, eventstore::Error> {
        let live = || run::read::read_live_starts(store, stream, gone);
        let mut read = Self::read(store, stream)?.beside(live)?;
        if read.seen.iter().any(|e| correction_of(e).is_some()) {
            read.evidence.corrections = part_accounts::endings(store, stream, line)?;
        }
        Ok(read)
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
    /// stream, but this by-id read keeps an obligation of the operator's, a question, an answer and a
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

    /// `asked` with the label of each run in it naming that run by its whole id, as [`Self::ranked`] reads it
    /// (spec 250): the one a peers read is asked for by its id or by the start of it ([`runs_named`]), looked for
    /// among the runs the records read are of, and among those a message's label names only where none of the
    /// first fits. An id that fits several runs, or none, is refused with why.
    pub fn resolved(
        &self,
        asked: BTreeSet<labels::Label>,
    ) -> Result<BTreeSet<labels::Label>, String> {
        let whole = |label: labels::Label| match label.kind() {
            labels::Kind::Run => self.run_asked(label.value()),
            _ => Ok(label),
        };
        asked.into_iter().map(whole).collect()
    }

    /// The label of the one run `asked` names, as [`Self::resolved`] looks for it.
    fn run_asked(&self, asked: &str) -> Result<labels::Label, String> {
        let of_messages: BTreeSet<String>;
        let mut named = runs_named(self.evidence.runs.iter().map(String::as_str), asked);
        if named.is_empty() {
            let messages = self.seen.iter().filter_map(messages::message);
            let about = messages.flat_map(|message| message.about);
            let runs = about.filter(|label| label.kind() == labels::Kind::Run);
            of_messages = runs.map(|run| run.value().to_string()).collect();
            named = runs_named(of_messages.iter().map(String::as_str), asked);
        }
        match named[..] {
            [run] => Ok(labels::Label::new(labels::Kind::Run, run)),
            [] => Err(fill(PEERS_RUN_UNREAD, &[("asked", asked)])),
            _ => {
                let slots = [("asked", asked), ("runs", &named.join(", "))];
                Err(fill(PEERS_RUN_SHARED, &slots))
            }
        }
    }

    /// The id of each run whose label is in `asked`, as [`Self::resolved`] answers it, that no record
    /// [`Self::ranked`] lists meets.
    pub fn runs_with_nothing<'a>(&self, asked: &'a BTreeSet<labels::Label>) -> Vec<&'a str> {
        let has_none = |run: &&labels::Label| {
            let alone = BTreeSet::from([(*run).clone()]);
            self.ranked(&alone, None).is_empty()
        };
        (asked.iter())
            .filter(|label| label.kind() == labels::Kind::Run)
            .filter(has_none)
            .map(labels::Label::value)
            .collect()
    }

    /// Every decision, lesson and finding that meets one of `asked` ([`labels::Label::meets`]), the
    /// labels and files a caller names ([`labels::Label::asked`]), a run by its whole id
    /// ([`Self::resolved`]), what a record is about read by
    /// [`about_labels`]; every record when `asked` is empty. Nothing a clone listens to is read. They come
    /// ranked best first for the spawn `caller` (`None` when the caller is no spawn): the messages that
    /// meet one of `asked` before every other record, so a reply's bound leaves none out for one of those, ceremony
    /// last ([`is_ceremony`], and every finding marked as a sign-off), then the caller's own unit's
    /// records first, then LIVE records before HISTORICAL ones ([`Label`]), then this run's records,
    /// those of the runs live beside it ([`Self::beside`]) and every lesson before a decision or finding
    /// of an earlier run, then those meeting more of `asked`, then the newest. A reader that keeps a prefix of this
    /// list keeps the most relevant records.
    pub fn ranked(&self, asked: &BTreeSet<labels::Label>, caller: Option<&str>) -> Vec<RankedPeer> {
        let context = RankContext {
            asked,
            unit: caller.and_then(unit_of),
        };
        let mut ranked: Vec<(Rank, RankedPeer)> = Vec::new();
        for kind in &KINDS {
            (kind.rank_into)(self, &context, &mut ranked);
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0));
        ranked.into_iter().map(|(_, peer)| peer).collect()
    }

    /// Push every record of kind `T` that meets what `context` asks for onto `ranked`, each beside
    /// its [`Rank`].
    fn rank_into<T: Peer>(&self, context: &RankContext<'_>, ranked: &mut Vec<(Rank, RankedPeer)>) {
        for (at, e) in self.seen.iter().enumerate() {
            let Some(record) = T::decode(e) else {
                continue;
            };
            let scope = (T::SCOPE)(&record).iter().map(String::as_str);
            let about = about_labels(e, &with_corrected(scope, e));
            let meets = |asked: &&labels::Label| about.iter().any(|label| label.meets(asked));
            let met = context.asked.iter().filter(meets).count();
            if !context.asked.is_empty() && met == 0 {
                continue;
            }
            let peer = self.peer(&record, e);
            let own_clone = self.evidence.own_clone();
            let own = context.unit.is_some()
                && e.meta.get(META_SPAWN).and_then(|s| unit_of(s)) == context.unit
                && own_clone.is_none_or(|clone| is_from(e, clone));
            let rank = Rank {
                no_message_asked_for: met == 0 || messages::message(e).is_none(),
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
            owed: self.evidence.is_owed(e),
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

    /// The decisions that replaced `record`, obligations among them, on the evidence its [`Label`] reads; none
    /// where that names none.
    pub fn replacements(&self, record: &Remembered<'_>) -> Replacements {
        if record.replaced_by.is_none() {
            return Replacements {
                steps: Vec::new(),
                others: Vec::new(),
            };
        }
        let first = (record.event.position, record.peer.id.as_str());
        let after = |&(at, id): &(Position, &str)| self.evidence.superseders.after(id, at).next();
        // Each step is recorded after the one before it, so the steps end.
        let chain = std::iter::successors(after(&first), after);
        let steps: Vec<String> = chain.map(|(_, by)| by.to_string()).collect();
        let mut others: Vec<String> = Vec::new();
        for (_, by) in self.evidence.superseders.after(first.1, first.0) {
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
            places: with_corrected((T::LOCATIONS)(&record), e),
            replaced_by: by.map(|id| ReplacedBy {
                id: id.to_string(),
                listed: false,
            }),
            replaces: (T::SUPERSEDES)
                .then(|| supersedes((T::ID)(&record), e))
                .flatten(),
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
    asked: &'a BTreeSet<labels::Label>,
    unit: Option<&'a str>,
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let ranked = sidecar.ranked(&BTreeSet::new(), None).into_iter();
        assert_eq!(
            ranked.map(|p| (p.noun, p.id, p.label)).collect::<Vec<_>>(),
            [
                ("finding", "f-3".to_string(), Label::Live),
                ("finding", "f-2".to_string(), before_this_run()),
                ("finding", "f-1".to_string(), before_this_run()),
            ]
        );
    }

    /// A CORRECTION OF THE OWNER'S IN THE MEMORY names the files it is of, those a group had a member in once each,
    /// and is in force until he ends it: what an agent's record names or restates ends none, and the memory names
    /// what replaced it only where he did that. A read that holds none asks git nothing.
    #[test]
    fn a_correction_is_remembered_by_its_files_until_the_owner_ends_it() {
        use crate::run::STREAM;
        use crate::test_support::{ev_value, AskedLine, HandBuiltLog, LineSeen};
        use serde_json::{json, Value};
        let decision = |id: &str, more: Value| {
            let mut data = json!({"id": id, "summary": "s"});
            data.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            ev_value(contextgraph::TYPE_DECISION_MADE, data)
        };
        let corrects = |id: &str, key: &str, mut entry: Value, over: Option<&str>| {
            entry["account"] = json!("words");
            let mut more = json!({"account": {"of": "correction", key: [entry]}});
            if let Some(over) = over {
                more["supersedes"] = json!(over);
            }
            decision(id, more)
        };
        let by_an_agent = |event: Event| event.with_meta(META_SPAWN, "u/implementer#0");
        let members = ["src/b.rs", "src/a.rs::f", "src/a.rs"];
        let group = json!({"of": "group", "member": "src/b.rs", "members": members});
        let read = |events: Vec<Event>| {
            let log = HandBuiltLog::new(STREAM, events);
            let shown = LineSeen::default();
            let line = AskedLine::of(&shown);
            let read = Sidecar::read_beside_live_runs(&log, STREAM, |_, _| false, &line).unwrap();
            assert!(!line.is_asked());
            read
        };
        let memory = read(vec![
            corrects("file-1", "files", json!({"path": "src/a.rs"}), None),
            corrects("group", "parts", group, None),
            corrects("system", "parts", json!({"of": "system"}), None),
            corrects(
                "file-2",
                "files",
                json!({"path": "src/a.rs"}),
                Some("file-1"),
            ),
            by_an_agent(decision("agents", json!({"supersedes": "group"}))),
            by_an_agent(decision("system", json!({}))),
        ]);
        let listed = memory.memory();
        let told: Vec<_> = (listed.iter())
            .map(|one| {
                let replaced_by = one.replaced_by.as_ref().map(|by| (&*by.id, by.listed));
                let steps = memory.replacements(one).steps;
                let places: Vec<&str> = one.places.iter().map(String::as_str).collect();
                (&*one.peer.id, places, &one.peer.label, replaced_by, steps)
            })
            .collect();
        let live = || &Label::Live;
        let ended = Label::Historical("superseded by file-2".to_string());
        assert_eq!(
            told,
            [
                ("system", vec![], live(), None, vec![]),
                ("agents", vec![], live(), None, vec![]),
                ("file-2", vec!["src/a.rs"], live(), None, vec![]),
                ("system", vec![], live(), None, vec![]),
                ("group", vec!["src/a.rs", "src/b.rs"], live(), None, vec![]),
                (
                    "file-1",
                    vec!["src/a.rs"],
                    &ended,
                    Some(("file-2", true)),
                    vec!["file-2".to_string()]
                ),
            ]
        );
        let none = read(vec![decision("ruling", json!({"governs": ["src/a.rs"]}))]);
        assert_eq!(none.memory()[0].peer.label, Label::Live);
    }
}
