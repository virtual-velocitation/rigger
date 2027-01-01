//! THE RUN READS A ONE-SHOT COMMAND FOLDS (spec 101): the current run's own events, with the
//! knowledge a fold carries over from other runs only where the command folds it (spec 190), and
//! their questions alone where it shows no more of them (spec 206), read through the
//! [`EventStore`] interface so the store - never the caller - refuses what a command must not materialize. [`crate::run`] folds
//! the slice this hands back ([`crate::run::current_run`] and friends); this module decides which
//! events reach it. A use case over the interface only: it names no adapter and touches no file.
//!
//! THE CURRENT RUN IS THE READER'S OWN (spec 215): the one whoever the store is for has
//! ([`EventStore::whose`], [`own_run`]), whichever other runs are live on the record: a driver's and
//! its agents' the run they were started for, a person's the newest their clone started, and for a
//! store that names nobody the newest on the record. A clone that has started none on a record others
//! did reads no run. A run's start is found in its clone's group of starts ([`Stamp::starts_group`],
//! spec 242), so the log before it is not read to find it. No read hands back another run's start, nor
//! any of its records but the knowledge the read carries over ([`own_and_carried`]), but those that
//! answer which runs are live ([`read_live_starts`]), what the ones other clones have are at work on
//! ([`read_live_elsewhere`]) and what each makes its clone listen to ([`read_listening`]).
//!
//! A READER THAT ASKS AGAIN AND AGAIN, as the dashboard does, holds what it read and reads on from there
//! ([`HeldRun`], spec 242).

use std::collections::BTreeMap;
use std::time::SystemTime;

use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
use crate::eventstore::{
    newest_of_group, Error, Event, EventStore, Position, Revision, TypeSelection,
};
use crate::hold_probe::{owed_probe, OwedProbe};
use crate::labels::{Kind, Label, Listens};
use crate::ledger::{
    self, item_of, spec_stem, Hold, RunState, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::listening::{self, Chosen};
use crate::progress::{self, closed_after_release};
use crate::questions::concerns_a_question;
use crate::retention::PERCEPTION_TYPES;

use super::live::{
    files_at_work, listened_to, live_runs, own_and_carried, own_run, records_of, standing_starts,
    started_run,
};
use super::stamp::{clone_of, is_from, orchestrator_of, CloneId, Stamp};
use super::{
    BuiltElsewhere, LiveElsewhere, RunStarted, TYPE_RUN_HELD, TYPE_RUN_RELEASED, TYPE_RUN_STARTED,
};

/// The CARRIED-OVER KNOWLEDGE: the event types a fold consults across runs - the decisions, the
/// lessons (the playbooks distill from them) and the review findings - read by type over the
/// whole stream, however many runs came before.
pub const CARRY_OVER_TYPES: [&str; 3] =
    [TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING];

/// The lifecycle types criterion ADOPTION consults across runs (spec 88: a criterion's abandoned
/// attempt from an earlier run is adopted): the run boundaries that scope each attempt to its
/// spec, the unit starts that name a criterion, the integrations and compensated failures that
/// settle one, and the unit statuses that record an adoption or a quarantined branch. Read by
/// type over the whole stream, beside [`CARRY_OVER_TYPES`], so an adopting step never
/// materializes a prior run's other events.
pub const ADOPTION_TYPES: [&str; 5] = [
    TYPE_RUN_STARTED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_STATUS,
];

/// The types a run's HOLD folds from ([`read_current_hold`], and every hold writer's re-read of
/// what landed behind it): the hold events, and the run boundaries, which tell the reader's own run
/// and slice the read to it, one its clone started between the hold read's store calls included. A
/// boundary leaves the hold a fold carries untouched.
pub const HOLD_TYPES: [&str; 3] = [TYPE_RUN_STARTED, TYPE_RUN_HELD, TYPE_RUN_RELEASED];

/// The current run's own events, from its boundary forward, with perception
/// ([`PERCEPTION_TYPES`]: the derived index types and the ledger entry that stands for them)
/// excluded at the store, together with the carried-over knowledge of every run by type - in log
/// (position) order, each event once.
///
/// A LOG PREFIX, whatever a concurrent writer appends. The carried-over knowledge is read first
/// and the run slice second, and the slice refuses only the perception types, so it holds the run's
/// own decisions, lessons and findings too. Every carried-over event at or after the boundary was
/// committed before the slice read began, so the slice holds it as well, and merging the two
/// reads by position and dropping the repeated positions leaves exactly every non-perception event
/// of the run up to the slice's head plus the other runs' carried-over events up to it: an event
/// appended between the two reads is in the slice, never missing beside a later one.
///
/// The run slice starts at the boundary's POSITION ([`EventStore::read_stream_typed`] anchors
/// `from` on the event at that revision), so a row a stale writer reissued after the boundary at a
/// low revision is read where the log recorded it, and a fold over this sees the disorder. A
/// command that folds [`crate::run::current_run`] over this sees exactly the run's own records, and
/// a cross-run fold of decisions, lessons and findings sees every one of them; what it is never
/// handed is another run's other events or any perception event.
///
/// The boundary is the own run's `RunStarted` (`read_from_boundary`). With no run started yet the
/// whole stream is the run, so everything but the perception types is read.
pub fn read_run(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    Ok(read_run_at_head(store, stream)?.0)
}

/// [`read_run`] with only the questions, answers and claims of the other runs in
/// place of all their knowledge ([`EventStore::read_question_records`], spec 206), a log prefix as
/// it is: what `rigger status` and the dashboard fold, which show the run and the questions about
/// it, the dashboard for its own project as it holds it ([`HeldRun`]). The question folds
/// ([`crate::questions::asked`] and those over it) answer the same over either read.
pub fn read_run_with_questions(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    Ok(Held::first(store, stream)?.run)
}

/// THE RUN HELD BY A READER THAT ASKS FOR IT AGAIN AND AGAIN (spec 242): each asking is answered what
/// [`read_run_with_questions`] would answer then, and after the first from what was recorded on the
/// stream since the one before, read by the stream alone, never by type.
#[derive(Default)]
pub struct HeldRun {
    /// `None` before the first asking.
    held: Option<Held>,
}

impl HeldRun {
    /// The run of the reader `store` is for, as it stands on `stream`. Where going on fails a first read is
    /// made, which may answer all the same: a perception record that cannot be decoded is one the store
    /// never hands it. An asking that fails leaves what is held, and the next reads what it missed.
    pub fn read(&mut self, store: &dyn EventStore, stream: &str) -> Result<&[Event], Error> {
        let stands = match &mut self.held {
            Some(held) => held.go_on(store, stream).unwrap_or(false),
            None => false,
        };
        if !stands {
            self.held = Some(Held::first(store, stream)?);
        }
        Ok(self.held.as_ref().map_or(&[], |held| &held.run))
    }
}

/// What a [`HeldRun`] holds.
struct Held {
    /// The run and the questions it carries over, as they are answered.
    run: Vec<Event>,
    /// Each start read, another run's included: whose a later record is, and whether any run has started,
    /// are told by these, and `run` holds its own alone.
    starts: Vec<Event>,
    /// The record the next read goes on from, `None` for the stream's start: none that `run` or `starts`
    /// lacks stands before it.
    last: Option<Place>,
}

/// Where a record stands on its stream, and by its id which one does.
#[derive(Clone, PartialEq)]
struct Place {
    revision: Revision,
    position: Position,
    id: String,
}

impl Place {
    fn of(event: &Event) -> Self {
        Place {
            revision: event.revision,
            position: event.position,
            id: event.id.clone(),
        }
    }
}

/// How many records [`Held::go_on`] is handed at once.
const BATCH: usize = 500;

impl Held {
    /// THE FIRST READ: the run from its boundary, and the questions of every run.
    fn first(store: &dyn EventStore, stream: &str) -> Result<Self, Error> {
        let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
        let carried = || store.read_question_records(stream);
        let (log, last) = read_from_boundary(store, stream, store.whose(), of_a_run, carried)?;
        Ok(Held::of(log, last, store.whose()))
    }

    /// What is held of `log`, read up to `last`, for whoever `whose` names.
    fn of(log: Vec<Event>, last: Option<Place>, whose: Option<&Stamp>) -> Self {
        let starts = log.iter().filter(|event| event.type_ == TYPE_RUN_STARTED);
        Held {
            starts: starts.cloned().collect(),
            run: own_and_carried(log, whose, concerns_a_question),
            last,
        }
    }

    /// Read into what is held what was recorded since, and answer whether it is now what a first read
    /// gives. It is not, and is left as it was, where the record it goes on from is gone or another stands
    /// there, so the log is another or an earlier copy of itself; where the stream's last record is one
    /// this read does not reach, at a revision below that record's; and where the run answered is another
    /// by now, since what was read of that one may have been left out as another run's.
    fn go_on(&mut self, store: &dyn EventStore, stream: &str) -> Result<bool, Error> {
        let from = self.last.as_ref().map_or(0, |last| last.revision);
        let (mut since, mut newest) = (Vec::new(), None);
        store.read_stream_batched(stream, from, BATCH, &mut |events, head| {
            since.extend_from_slice(events);
            newest = Some(head);
            Ok(())
        })?;
        let last = since.iter().max_by_key(|event| event.position);
        let last = last.map(Place::of);
        let is_gone = self.last.is_some() && since.first().map(Place::of) != self.last;
        if is_gone || newest > last.as_ref().map(|last| last.position) {
            return Ok(false);
        }
        let from = self.last.as_ref().map(|last| last.position);
        since.retain(|event| {
            Some(event.position) > from && !PERCEPTION_TYPES.contains(&event.type_.as_str())
        });
        // What a first read took past that record was read again now, and is held only as it stands now.
        let held = self.run.iter().chain(&self.starts);
        let held: Vec<_> = held.filter(|e| Some(e.position) <= from).collect();
        if since.is_empty() && held.len() == self.run.len() + self.starts.len() {
            self.last = last;
            return Ok(true);
        }
        let held = held.into_iter().cloned().collect();
        let next = Held::of(merged_by_position(held, since), last, store.whose());
        let start = |held: &Held| super::current_run_start(&held.run).map(Place::of);
        let is_one_run = start(&next) == start(self);
        if is_one_run {
            *self = next;
        }
        Ok(is_one_run)
    }
}

/// THE RECORDS OF ONE ID: each decision, lesson and finding ([`CARRY_OVER_TYPES`]) on `stream`
/// whose id is `id`, in log order ([`EventStore::read_by_record_id`]).
pub fn read_records(store: &dyn EventStore, stream: &str, id: &str) -> Result<Vec<Event>, Error> {
    store.read_by_record_id(stream, &CARRY_OVER_TYPES, id)
}

/// Two reads of one stream merged into one, in position order with one event per position:
/// where both hold a position, `preferred`'s copy is kept. Every read of the run merges what it
/// carries over with the run slice through it, a write what landed behind its read, and `rigger
/// replay`, `rigger stats` and the console's list of runs ([`crate::run::list`]) the log's
/// read (preferred) with the episode archive's, so a row both files hold after a move stopped
/// between its two commits is read once.
pub fn merged_by_position(preferred: Vec<Event>, other: Vec<Event>) -> Vec<Event> {
    let mut events = preferred;
    events.extend(other);
    // A stable sort keeps `preferred`'s copy ahead of `other`'s at a shared position, and the
    // dedup keeps the first of each run of equal positions.
    events.sort_by_key(|e| e.position);
    events.dedup_by_key(|e| e.position);
    events
}

/// [`read_run`]'s read and the newest revision it read of the stream, `None` on an empty one: the
/// head a compare-and-append over that read pins to, and the revision a launch close stamps.
/// Perception events stay out of the read, so it can lag the stream's true head, and a close orders
/// against `RunHeld` and `RunReleased` alone. Another run's records past the boundary count, though
/// the read hands them back only where they are carried over.
pub fn read_run_at_head(
    store: &dyn EventStore,
    stream: &str,
) -> Result<(Vec<Event>, Option<Revision>), Error> {
    let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
    let carried = || store.read_stream_typed(stream, 0, TypeSelection::Only(&CARRY_OVER_TYPES));
    let (read, _) = read_from_boundary(store, stream, store.whose(), of_a_run, carried)?;
    let head = read.iter().map(|e| e.revision).max();
    Ok((own_and_carried(read, store.whose(), is_carried), head))
}

/// `run`, a read of the run ([`read_run`]), with what landed on `stream` from the revision `from` on,
/// read by `landed` alone: what the read would hand back now, as far as those types go. Another run's
/// records among them are left out as the read leaves them, and a run the reader's clone started
/// since, where `landed` admits its start, takes the place of the one before it. The one difference: a
/// reader whose clone had started no run is handed no start by `run`, so where none is in `landed`
/// either nothing says that others' runs did, and what landed is handed back whole.
pub fn read_landed(
    store: &dyn EventStore,
    stream: &str,
    run: Vec<Event>,
    from: Revision,
    landed: TypeSelection<'_>,
) -> Result<Vec<Event>, Error> {
    let landed = store.read_stream_typed(stream, from, landed)?;
    let log = merged_by_position(run, landed);
    Ok(own_and_carried(log, store.whose(), is_carried))
}

/// Whether `event` is of the carried-over knowledge ([`CARRY_OVER_TYPES`]).
fn is_carried(event: &Event) -> bool {
    CARRY_OVER_TYPES.contains(&event.type_.as_str())
}

/// THE CURRENT RUN, READ ONCE: its records from its boundary with the perception types refused
/// (`read_own`, spec 190), and its id, empty when the reader has none - the one read every command,
/// tool and step that folds the current run alone shares, materializing no earlier run's events.
pub fn read_current_run(
    store: &dyn EventStore,
    stream: &str,
) -> Result<(Vec<Event>, String), Error> {
    let run = read_own(
        store,
        stream,
        store.whose(),
        TypeSelection::Except(&PERCEPTION_TYPES),
    )?;
    let id = super::current_run_id(&run).unwrap_or_default();
    Ok((run, id))
}

/// A run-stream read's slice of the current run ([`crate::run::current_run`]) and the run's id
/// ([`crate::run::current_run_id`], empty when no run has started): what [`read_current_run`]
/// answers, for a caller that folds one read over more than the current run too, as
/// `rigger watch`'s poll folds the open obligations over it.
pub fn current_of(read: &[Event]) -> (Vec<Event>, String) {
    let run_id = super::current_run_id(read).unwrap_or_default();
    (super::current_run(read).into_owned(), run_id)
}

/// THE CURRENT RUN'S ID, READ ALONE: [`crate::run::current_run_id`] of the run's `RunStarted`,
/// read from its boundary by `read_own`, `None` when the reader has none - the read a
/// supervisor beat stamps its run by every interval, which wants one id and never the runs
/// before it or the run's other events.
pub fn read_current_run_id(store: &dyn EventStore, stream: &str) -> Result<Option<String>, Error> {
    let start = read_own(
        store,
        stream,
        store.whose(),
        TypeSelection::Only(&[TYPE_RUN_STARTED]),
    )?;
    Ok(super::current_run_id(&start))
}

/// THE RUN A SESSION'S OWN RECORDS ARE OF: the one it was `handed`, else, for a session handed none, the
/// reader's current run ([`read_current_run_id`]), empty when it has none.
pub fn read_session_run_id(
    store: &dyn EventStore,
    stream: &str,
    handed: Option<&str>,
) -> Result<String, Error> {
    match handed {
        Some(run) => Ok(run.to_string()),
        None => Ok(read_current_run_id(store, stream)?.unwrap_or_default()),
    }
}

/// THE RUN LIVE IN A CLONE: the id of the own run ([`own_run`]) of the clone `clone` names while it is
/// live ([`live_runs`]), `None` when it is not or the clone has started none. The clone asks for
/// itself, so it is not gone.
pub fn read_live_run_of(
    store: &dyn EventStore,
    stream: &str,
    clone: &Stamp,
) -> Result<Option<String>, Error> {
    let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
    let (since, _) = read_from_boundary(store, stream, Some(clone), of_a_run, || Ok(Vec::new()))?;
    let live = live_runs(&since, |_, _| false);
    let own = own_run(&since, clone).filter(|own| live.contains(own));
    Ok(own.and_then(started_run))
}

/// THE STARTS OF THE RUNS LIVE ON THE RECORD ([`live_runs`]), whichever clone reads it, but those of a
/// clone that is `gone`, asked by its path and host.
pub fn read_live_starts(
    store: &dyn EventStore,
    stream: &str,
    gone: impl Fn(&str, &str) -> bool,
) -> Result<Vec<Event>, Error> {
    read_live(store, stream, gone, |_| true, |start, _| start.clone())
}

/// THE RUN THAT BUILDS A SPEC ELSEWHERE: the first live run ([`live_runs`], a clone `gone` asked by
/// its path and host) another clone than `clone` started on a spec of the item `spec` names, or `None`
/// where there is none. A `spec` that names no item, as a run of no spec has, is built by nobody, and
/// a run whose start names no clone is every clone's own, so no other's. Two specs whose file names
/// give an item no name of its own ([`spec_stem`] is empty) are one only where their paths are.
pub fn read_run_building(
    store: &dyn EventStore,
    stream: &str,
    spec: &str,
    clone: &Stamp,
    gone: impl Fn(&str, &str) -> bool,
) -> Result<Option<BuiltElsewhere>, Error> {
    if spec.is_empty() {
        return Ok(None);
    }
    let item = item_of(spec);
    let is_named = !spec_stem(spec).is_empty();
    let builds_it = |theirs: &str| theirs == spec || (is_named && item_of(theirs) == item);
    let elsewhere = |start: &Event| {
        let (path, host) = clone_of(start).filter(|by| *by != clone.clone_id())?;
        let RunStarted { run, spec, .. } = start.decode()?;
        builds_it(&spec).then(|| BuiltElsewhere {
            run,
            clone: path.to_string(),
            host: host.to_string(),
            item: item.clone(),
        })
    };
    let asked = |start: &Event| elsewhere(start).is_some();
    let live = read_live(store, stream, gone, asked, |start, _| elsewhere(start))?;
    Ok(live.into_iter().flatten().next())
}

/// THE RUNS OTHER CLONES HAVE LIVE (spec 216): each live run ([`live_runs`], a clone `gone` asked by its
/// path and host) another clone than `clone` started, in the order they started, with what its start
/// says of it and the files its pieces at work name. A run whose start names no clone is every
/// clone's own, so no other's.
pub fn read_live_elsewhere(
    store: &dyn EventStore,
    stream: &str,
    clone: &Stamp,
    gone: impl Fn(&str, &str) -> bool,
) -> Result<Vec<LiveElsewhere>, Error> {
    let asked = |start: &Event| clone_of(start).is_some_and(|by| by != clone.clone_id());
    let live = read_live(store, stream, gone, asked, |start, runs| {
        let (path, host) = clone_of(start)?;
        let RunStarted { run, spec, .. } = start.decode()?;
        Some(LiveElsewhere {
            files: files_at_work(&records_of(runs, &run)),
            run,
            clone: path.to_string(),
            host: host.to_string(),
            orchestrator: orchestrator_of(start),
            spec,
        })
    })?;
    Ok(live.into_iter().flatten().collect())
}

/// WHAT EACH CLONE CHOSE TO LISTEN TO (spec 223), read from the choices alone ([`listening::chosen`]).
pub fn read_chosen(store: &dyn EventStore, stream: &str) -> Result<Chosen, Error> {
    let choices = store.read_group(stream, listening::GROUP, 0)?;
    Ok(listening::chosen(&choices))
}

/// [`listening_by`] the record as it stands.
pub fn read_listening(
    store: &dyn EventStore,
    stream: &str,
    named: &BTreeMap<CloneId, String>,
    chosen: &Chosen,
    gone: impl Fn(&str, &str) -> bool,
) -> Result<BTreeMap<CloneId, Listens>, Error> {
    let runs = read_standing_runs(store, stream, &gone, |_| true)?;
    Ok(listening_by(&runs, named, chosen, gone))
}

/// WHAT EACH CLONE LISTENS TO (spec 223), of the clones `named`, each beside the name its orchestrator
/// carries: what it chose, by `chosen` ([`read_chosen`]), and what its work gives it, that name and what
/// each run live in it, by `runs` ([`read_standing_runs`]), makes it listen to ([`listened_to`]). A clone
/// `gone`, asked by its path and host, has no live run.
pub fn listening_by(
    runs: &[Event],
    named: &BTreeMap<CloneId, String>,
    chosen: &Chosen,
    gone: impl Fn(&str, &str) -> bool,
) -> BTreeMap<CloneId, Listens> {
    let of_each = |(clone, name): (&CloneId, &String)| {
        let its = chosen.iter().filter(|(_, by)| by.contains(clone));
        let listens = Listens {
            chosen: its.map(|(label, _)| label.clone()).collect(),
            given: [Label::new(Kind::To, name)].into(),
        };
        (clone.clone(), listens)
    };
    let mut listening: BTreeMap<_, _> = named.iter().map(of_each).collect();
    for start in live_runs(runs, gone) {
        let Some(RunStarted { run, spec, .. }) = start.decode() else {
            continue;
        };
        let labels = listened_to(&run, &spec, &records_of(runs, &run));
        for ((path, host), listens) in &mut listening {
            if is_from(start, (path, host)) {
                listens.given.extend(labels.iter().cloned());
            }
        }
    }
    listening
}

/// What `told` makes of the start of each live run ([`live_runs`]) that `asked` picks, and of the
/// records read ([`read_standing_runs`]), which hold every one of that run's but perception.
fn read_live<T>(
    store: &dyn EventStore,
    stream: &str,
    gone: impl Fn(&str, &str) -> bool,
    asked: impl Fn(&Event) -> bool,
    told: impl Fn(&Event, &[Event]) -> T,
) -> Result<Vec<T>, Error> {
    let runs = read_standing_runs(store, stream, &gone, &asked)?;
    let live = live_runs(&runs, gone).into_iter();
    let picked = live.filter(|start| asked(start));
    Ok(picked.map(|start| told(start, &runs)).collect())
}

/// The records the live runs ([`live_runs`]) that `asked` picks are told by. The starts are read alone,
/// then every run from the first picked one no later start ends, to tell which are done, perception
/// refused; so no run its clone has followed since is read whole unless one that stands began before
/// it, and where none picked stands the starts are all that is read, and there are no records.
pub fn read_standing_runs(
    store: &dyn EventStore,
    stream: &str,
    gone: impl Fn(&str, &str) -> bool,
    asked: impl Fn(&Event) -> bool,
) -> Result<Vec<Event>, Error> {
    let starts = store.read_stream_typed(stream, 0, TypeSelection::Only(&[TYPE_RUN_STARTED]))?;
    let standing = standing_starts(&starts, &gone);
    let Some(first) = standing.into_iter().find(|start| asked(start)) else {
        return Ok(Vec::new());
    };
    let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
    store.read_stream_typed(stream, first.revision, of_a_run)
}

/// Read into `runs`, what [`read_standing_runs`] answered when the record held every revision below
/// `from`, what landed since, so a reader that asks again reads none of it twice.
pub fn read_on(
    store: &dyn EventStore,
    stream: &str,
    runs: &mut Vec<Event>,
    from: Revision,
) -> Result<(), Error> {
    let from = runs.last().map_or(from, |last| last.revision + 1);
    let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
    runs.extend(store.read_stream_typed(stream, from, of_a_run)?);
    Ok(())
}

/// THE RECORDS OF A CLONE'S OWN RUN, READ ONCE: [`read_current_run`]'s records for the clone `clone`
/// names, whoever the store is for: live or not, none for a clone that started no run on a record
/// others did, and the whole stream where no run has started.
pub fn read_own_run(
    store: &dyn EventStore,
    stream: &str,
    clone: &Stamp,
) -> Result<Vec<Event>, Error> {
    let of_a_run = TypeSelection::Except(&PERCEPTION_TYPES);
    read_own(store, stream, Some(clone), of_a_run)
}

/// The events of `selection` alone of the own run of whoever `whose` names: the read the current-run
/// read, the hold read and the run-id read take, so none of them materializes the runs before the
/// current one or the types it does not fold.
fn read_own(
    store: &dyn EventStore,
    stream: &str,
    whose: Option<&Stamp>,
    selection: TypeSelection<'_>,
) -> Result<Vec<Event>, Error> {
    let (read, _) = read_from_boundary(store, stream, whose, selection, || Ok(Vec::new()))?;
    Ok(own_and_carried(read, whose, |_| false))
}

/// THE ONE READ OF THE RUN, every other in this module the records [`own_and_carried`] keeps of it:
/// what `carried` reads of every run, read first, then the events `selection` picks from the
/// boundary on, merged by position ([`merged_by_position`]). `selection` admits the run boundaries.
///
/// The boundary is a start at or before that of the own run ([`own_run`]) of whoever `whose` names, which
/// of them is its own being told over what is read from there ([`own_and_carried`]). The start its
/// clone's group holds ([`grouped_start`]) is asked for first: one the clone started later in no group,
/// or one that names no clone, stands after it and is read with it. Where the group has none, the own
/// start is found over the starts alone, so the run of another clone is never read to learn that it is
/// not the reader's: the record's newest start ([`EventStore::last_position`]'s answer) is tried first,
/// and is the reader's own on a record of one clone; where it is another clone's, the reader's own is
/// found among them all; where there is none, the starts alone are read, which say that others' runs
/// did start. With no run started the whole stream is the run, and `carried` is not read. For a
/// `whose` of nobody the boundary is the record's newest start, and no group is asked.
///
/// Beside them, the record a later read may go on from, `None` for the stream's start: the last one read.
/// Where that would pass over what landed between the calls, as it may where the own start was found only
/// after `carried` was read, and where none was, it is the newest start, which stood before `carried` was
/// read.
fn read_from_boundary(
    store: &dyn EventStore,
    stream: &str,
    whose: Option<&Stamp>,
    selection: TypeSelection<'_>,
    carried: impl FnOnce() -> Result<Vec<Event>, Error>,
) -> Result<(Vec<Event>, Option<Place>), Error> {
    let grouped = match whose {
        Some(whose) => grouped_start(store, stream, whose)?,
        None => None,
    };
    let found = match grouped {
        Some(_) => grouped,
        None => store.last_position(stream, TYPE_RUN_STARTED)?,
    };
    let Some(mut boundary) = found else {
        let stream = store.read_stream_typed(stream, 0, selection)?;
        let last = stream.last().map(Place::of);
        return Ok((stream, last));
    };
    let carried = carried()?;
    let mut reached = None;
    if let (Some(whose), None) = (whose, grouped) {
        let starts =
            |from| store.read_stream_typed(stream, from, TypeSelection::Only(&[TYPE_RUN_STARTED]));
        let own = |starts: &[Event]| own_run(starts, whose).map(|start| start.revision);
        let newest = starts(boundary)?;
        reached = newest.first().map(Place::of);
        boundary = match own(&newest) {
            Some(own) => own,
            None => {
                let starts = starts(0)?;
                match own(&starts) {
                    Some(own) => own,
                    None => return Ok((merged_by_position(carried, starts), reached)),
                }
            }
        };
    }
    let run = store.read_stream_typed(stream, boundary, selection)?;
    let last = match reached {
        Some(reached) if reached.revision < boundary => Some(reached),
        _ => run.last().map(Place::of),
    };
    Ok((merged_by_position(carried, run), last))
}

/// The revision of the start the group of `whose`'s clone ([`Stamp::starts_group`]) holds for it
/// ([`own_run`]): that of the run `whose` names, else the newest. The newest is asked first and is nearly
/// always the one, so the group is read whole only for a run its clone has started another since. `None`
/// where the group holds no such start.
fn grouped_start(
    store: &dyn EventStore,
    stream: &str,
    whose: &Stamp,
) -> Result<Option<Revision>, Error> {
    let group = whose.starts_group();
    let Some(newest) = newest_of_group(store, stream, &group)? else {
        return Ok(None);
    };
    let own = |starts: &[Event]| own_run(starts, whose).map(|start| start.revision);
    match own(&[newest]) {
        None if whose.run().is_some() => Ok(own(&store.read_group(stream, &group, 0)?)),
        own => Ok(own),
    }
}

/// THE RUN'S HOLD, READ ONCE (spec 105): the hold the current run leaves open, the read every
/// launch gate and every poll through a hold decides on; an ending, whose close carries the run
/// stream's head, reads [`read_current_hold_at_head`] instead. It reads only [`HOLD_TYPES`] from
/// the run's boundary (`read_own`), so a read made
/// at every launch decision and through the whole of a hold never materializes the carried-over
/// knowledge or the run's other events. `None` proves the run unheld; a read or a fold that fails
/// answers the store's error, a fold's through [`fold_holds`] naming the run's hold, since a run
/// not proved unheld launches nothing.
pub fn read_current_hold(store: &dyn EventStore, stream: &str) -> Result<Option<Hold>, Error> {
    let mut state = RunState::new();
    fold_holds(&mut state, &read_current_hold_events(store, stream)?)?;
    Ok(state.hold)
}

/// THE MANUAL HOLD ON THE CURRENT RUN: [`read_current_hold`]'s hold when it is [`Hold::manual`],
/// the operator's or the conductor's, on a fault of its own or for the questions a run left with
/// nothing but waiting waits for, which `rigger release` ends, whoever resolves it first; `None`
/// when the run is unheld or held for a probe to release. A read that fails answers the store's
/// error, and each caller decides what an unread hold means to it.
pub fn read_manual_hold(store: &dyn EventStore, stream: &str) -> Result<Option<Hold>, Error> {
    Ok(read_current_hold(store, stream)?.filter(|hold| hold.manual))
}

/// The current run's [`HOLD_TYPES`] events ([`read_current_run_typed`]): what the hold read folds
/// and what the hold controller finds the open hold and its run in.
fn read_current_hold_events(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    read_current_run_typed(store, stream, &HOLD_TYPES)
}

/// The current run's events of `types` alone, read from its boundary (`read_own`): the read a step
/// takes when it looks up a few types of the run and never its other events. `types` names
/// [`TYPE_RUN_STARTED`], which tells the reader's own run.
pub fn read_current_run_typed(
    store: &dyn EventStore,
    stream: &str,
    types: &[&str],
) -> Result<Vec<Event>, Error> {
    read_own(store, stream, store.whose(), TypeSelection::Only(types))
}

/// THE ONE HOLD FOLD: the [`HOLD_TYPES`] among `events` folded into `state` by
/// [`RunState::apply`], since a hold reads nothing else, which every hold writer folds the run it
/// read and what landed behind it through. A body no fold applies answers the store's error,
/// naming the run's hold.
pub fn fold_holds(state: &mut RunState, events: &[Event]) -> Result<(), Error> {
    events
        .iter()
        .filter(|e| HOLD_TYPES.contains(&e.type_.as_str()))
        .try_for_each(|e| state.apply(e))
        .map_err(|e| Error::Backend(format!("fold the run's hold: {e}")))
}

/// The hold [`read_current_hold`] answers and the head of the one read that answered it: the
/// stamp a close this hold decided carries, so a `RunReleased` landing after the read lies past the
/// close. It reads the run's slice ([`read_run_at_head`]) rather than the hold types alone, so its
/// head is the run stream's head, the stamp every other close carries, and closes keep one order.
/// An ending reads it once, never a poll.
pub fn read_current_hold_at_head(
    store: &dyn EventStore,
    stream: &str,
) -> Result<(Option<Hold>, Option<Revision>), crate::agent::Error> {
    let (read, head) = read_run_at_head(store, stream)?;
    Ok((ledger::project(&super::current_run(&read))?.hold, head))
}

/// THE PROBE THE CURRENT RUN'S OPEN HOLD IS OWED (spec 105 RELEASE), read for every poll of the
/// hold controller: [`owed_probe`] at `now` of the current run's [`HOLD_TYPES`] events on
/// `stream`, read from its boundary, and, only when they end on an open hold, the run's progress
/// lines on `progress`, beside the run's id the probe's line is stamped with (empty when no run
/// has started); `None` when no probe is owed. An unheld run and a released hold read no
/// progress, and no poll materializes the carried-over knowledge or the run's other events.
pub fn read_owed_probe(
    store: &dyn EventStore,
    stream: &str,
    progress: &dyn EventStore,
    now: SystemTime,
) -> Result<Option<(OwedProbe, String)>, Error> {
    let run_events = read_current_hold_events(store, stream)?;
    if ledger::holds(&run_events)
        .last()
        .is_none_or(|span| span.release.is_some())
    {
        return Ok(None);
    }
    let run = super::current_run_id(&run_events).unwrap_or_default();
    let progress_events = progress::read_run(progress, &run)?;
    Ok(owed_probe(&run_events, &progress_events, now).map(|owed| (owed, run)))
}

/// The hold the first `RunReleased` of the run on `store`'s `stream` past revision `stamp`
/// ended, the hold the run's current events before that release project to, with how long it
/// stood, or `None` when no release lies past `stamp` or the one that does ended no hold. A
/// release lies past `stamp` when a close so stamped does not follow it
/// ([`closed_after_release`]).
pub fn released_past(
    store: &dyn EventStore,
    stream: &str,
    stamp: Revision,
) -> Result<Option<(Hold, u64)>, crate::agent::Error> {
    let (events, _) = read_current_run(store, stream)?;
    let Some(at) = events.iter().position(|event| {
        event.type_ == TYPE_RUN_RELEASED && !closed_after_release(Some(stamp), Some(event.revision))
    }) else {
        return Ok(None);
    };
    let released: super::RunReleased = serde_json::from_slice(&events[at].data)?;
    let hold = ledger::project(&events[..at])?.hold;
    Ok(hold.map(|hold| (hold, released.held_for_s)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ingest::DERIVED_INDEX_TYPES;
    use crate::retention::{GenerationIngested, TYPE_GENERATION_INGESTED};
    use crate::test_support::{
        a_harm, a_question, answering, asking_about, claiming, ev, ev_at, group_looked_in,
        on_piece, plain_records, positions_of, raising, run_started, stamped, starts_group,
        types_of, CountedRead, HandBuiltLog, OneShotFixture, ReadCountingStore, ReadsFailWhenArmed,
        SilentStore, ONE_SHOT_PERCEPTION_TYPES,
    };
    use std::sync::atomic::AtomicBool;

    const STREAM: &str = "run";

    /// A hand-built ledger entry of `gc/src/a.rs` at `generation`.
    fn entry(generation: &str) -> Event {
        let entry = GenerationIngested {
            prefix: "gc".to_string(),
            file: "src/a.rs".to_string(),
            generation: generation.to_string(),
            blob: "b1".to_string(),
            excluded: false,
        };
        Event::new(
            TYPE_GENERATION_INGESTED,
            serde_json::to_vec(&entry).unwrap(),
        )
    }

    /// One event of each derived type, then a ledger entry at `generation`: all of perception.
    fn perception(generation: &str) -> Vec<Event> {
        let mut events: Vec<Event> = DERIVED_INDEX_TYPES.iter().map(|t| ev(t, "{}")).collect();
        events.push(entry(generation));
        events
    }

    /// THE CURRENT RUN OF A READ: `current_of` splits a read into its latest run's slice, from
    /// that run's `RunStarted`, and the run's id; with no run started, the whole read and an empty
    /// id.
    #[test]
    fn current_of_splits_a_read_into_its_latest_runs_slice_and_id() {
        let (a, b) = (ev("A", "{}"), ev("B", "{}"));
        let (r1, r2) = (run_started("r1", &[]), run_started("r2", &[]));
        // (the case, the read, the slice, the id)
        let cases: [(&str, Vec<Event>, Vec<Event>, &str); 4] = [
            ("an empty read", vec![], vec![], ""),
            (
                "no run started",
                vec![a.clone(), b.clone()],
                vec![a.clone(), b.clone()],
                "",
            ),
            (
                "one run started",
                vec![a.clone(), r1.clone(), b.clone()],
                vec![r1.clone(), b.clone()],
                "r1",
            ),
            (
                "two runs started",
                vec![r1.clone(), a.clone(), r2.clone(), b.clone()],
                vec![r2.clone(), b.clone()],
                "r2",
            ),
        ];
        for (case, read, slice, id) in cases {
            assert_eq!(current_of(&read), (slice, id.to_string()), "{case}");
        }
    }

    /// THE RUN LIVE IN A CLONE, AND THE RECORDS OF A CLONE'S OWN RUN: each is read once, from the
    /// clone's own start, which is the record's newest or, where that is another's and no group holds it, is
    /// found among the starts; so another clone's later run is read only as far as it stands behind the own start. No
    /// read hands back an earlier run's events or perception, and the records are the clone's own
    /// run's alone, live or not.
    #[test]
    fn the_run_live_in_a_clone_and_its_records_are_read_from_its_own_start() {
        use super::super::stamp::{META_CLONE, META_HOST};
        let start = |run: &str, clone: &str| {
            run_started(run, &[])
                .with_meta(META_CLONE, clone)
                .with_meta(META_HOST, "host")
        };
        let of = |run: &str, type_: &str| {
            ev(type_, r#"{"id":"u1"}"#).with_meta(crate::run::META_RUN_ID, run)
        };
        let mut events = vec![
            start("a-1", "/work/a"),
            of("a-1", "UnitStarted"),
            start("a-2", "/work/a"),
            start("b-1", "/work/b"),
            of("a-2", "UnitStarted"),
            of("b-1", "UnitStarted"),
            of("b-1", "UnitIntegrated"),
        ];
        events.extend(perception("h1"));
        let log = HandBuiltLog::new(STREAM, events);
        let boundary = CountedRead::LastPosition {
            stream: STREAM.to_string(),
            event_type: "RunStarted".to_string(),
        };
        let run_from = |from, materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only: false,
            types: PERCEPTION_TYPES.map(String::from).to_vec(),
            materialized,
        };
        let starts = |from, materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only: true,
            types: vec!["RunStarted".to_string()],
            materialized,
        };
        let newest = [boundary, starts(3, 1)];
        // (the clone, the run live in it, the positions of its own run's records, the reads that
        // answered)
        type Row<'a> = (&'a str, Option<&'a str>, &'a [Position], Vec<CountedRead>);
        let rows: [Row; 3] = [
            (
                "/work/b",
                None,
                &[4, 6, 7],
                [&newest[..], &[run_from(3, 4)]].concat(),
            ),
            (
                "/work/a",
                Some("a-2"),
                &[3, 5],
                [&newest[..], &[starts(0, 3), run_from(2, 5)]].concat(),
            ),
            (
                "/work/c",
                None,
                &[],
                [&newest[..], &[starts(0, 3)]].concat(),
            ),
        ];
        for (clone, live, own, reads) in rows {
            let reads = [group_looked_in(STREAM, clone, None), reads].concat();
            let store = ReadCountingStore::new(&log);
            let clone_stamp = Stamp::of_clone(clone, "host", None);
            let answer = read_live_run_of(&store, STREAM, &clone_stamp).unwrap();
            assert_eq!(answer.as_deref(), live, "{clone}");
            assert_eq!(store.reads(), reads, "{clone}");
            let store = ReadCountingStore::new(&log);
            let records = read_own_run(&store, STREAM, &clone_stamp).unwrap();
            assert_eq!(positions_of(&records), own, "{clone}");
            assert_eq!(store.reads(), reads, "{clone}");
        }
        assert_eq!(
            read_live_run_of(&SilentStore, STREAM, &Stamp::of_clone("/w", "h", None)).unwrap(),
            None,
            "an empty record"
        );
    }

    /// A CLONE'S OWN START IS FOUND IN ITS GROUP (spec 242): where the group holds one the reader can use,
    /// its run is read from there, whichever clone started the newest, and a later start in no group is
    /// among what is read; where it holds none, the start is searched for among them all. Either way the
    /// run live in the clone and its own run's records are those the same log in no group gives.
    #[test]
    fn a_clones_own_run_is_read_from_the_start_its_group_holds() {
        use crate::eventstore::META_GROUP;
        let of = |run: &str, event: Event| {
            let clone = format!("/work/{}", &run[..1]);
            stamped(event, [run, &clone, "host", "me"])
        };
        let bare = |run: &str| of(run, run_started(run, &[]));
        let start = |run: &str| {
            let clone = format!("/work/{}", &run[..1]);
            bare(run).with_meta(META_GROUP, starts_group(&clone))
        };
        let unit = |run: &str| of(run, ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#));
        let old = || ev(TYPE_RUN_STARTED, r#"{"run":"old"}"#);
        let typed = |from, only, types: &[&str], materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only,
            types: types.iter().map(|type_| type_.to_string()).collect(),
            materialized,
        };
        let run_from = |from, materialized| typed(from, false, &PERCEPTION_TYPES, materialized);
        // The search among `of` starts, the newest at the revision `newest`.
        let searched = |newest, of| {
            let boundary = CountedRead::LastPosition {
                stream: STREAM.to_string(),
                event_type: TYPE_RUN_STARTED.to_string(),
            };
            let starts = |from, materialized| typed(from, true, &[TYPE_RUN_STARTED], materialized);
            vec![boundary, starts(newest, 1), starts(0, of)]
        };
        let found = |at| group_looked_in(STREAM, "/work/a", Some(at));
        let in_none = |clone| group_looked_in(STREAM, clone, None);
        // The newest start of the clone `a`, at the position `newest`, then its whole group, `of` starts.
        let whole = |newest, of| {
            let group = CountedRead::Group {
                stream: STREAM.to_string(),
                group: starts_group("/work/a"),
                after: 0,
                materialized: of,
            };
            [found(newest), vec![group]].concat()
        };
        let a = Stamp::of_clone("/work/a", "host", None);
        let c = Stamp::of_clone("/work/c", "host", None);
        let handed = |run| a.of_run(run, &[]);
        let twice = || {
            [
                start("a-1"),
                unit("a-1"),
                start("a-2"),
                unit("a-2"),
                start("b-1"),
            ]
        };
        // (the case, the log, the reader, the run live in its clone, the positions of its own run's
        // records, the reads that answered)
        type Row<'a> = (
            &'a str,
            Vec<Event>,
            Stamp,
            Option<&'a str>,
            &'a [Position],
            Vec<CountedRead>,
        );
        let rows: [Row; 9] = [
            (
                "another clone's run is the newest",
                vec![
                    start("b-1"),
                    start("a-1"),
                    start("b-2"),
                    unit("b-2"),
                    unit("a-1"),
                ],
                a.clone(),
                Some("a-1"),
                &[2, 5],
                [found(2), vec![run_from(1, 4)]].concat(),
            ),
            (
                "a clone that started no run",
                vec![start("a-1"), start("b-1")],
                c,
                None,
                &[],
                [in_none("/work/c"), searched(1, 2)].concat(),
            ),
            (
                "its run is in no group",
                vec![bare("a-1"), start("b-1"), unit("a-1")],
                a.clone(),
                Some("a-1"),
                &[1, 3],
                [in_none("/work/a"), searched(1, 2), vec![run_from(0, 3)]].concat(),
            ),
            (
                "its later run is in no group",
                vec![
                    start("a-1"),
                    unit("a-1"),
                    bare("a-2"),
                    start("b-1"),
                    unit("a-2"),
                ],
                a.clone(),
                Some("a-2"),
                &[3, 5],
                [found(1), vec![run_from(0, 5)]].concat(),
            ),
            (
                "a start that names no clone is the newest",
                vec![start("a-1"), unit("a-1"), old(), ev("RunNote", "{}")],
                a.clone(),
                Some("old"),
                &[3, 4],
                [found(1), vec![run_from(0, 4)]].concat(),
            ),
            (
                "another clone's start after one that names none",
                vec![start("a-1"), unit("a-1"), old(), start("b-1")],
                a.clone(),
                Some("a-1"),
                &[1, 2],
                [found(1), vec![run_from(0, 4)]].concat(),
            ),
            (
                "a session handed the earlier of its clone's two runs",
                twice().to_vec(),
                handed("a-1"),
                None,
                &[1, 2],
                [whole(3, 2), vec![run_from(0, 5)]].concat(),
            ),
            (
                "a session handed the later of them",
                twice().to_vec(),
                handed("a-2"),
                Some("a-2"),
                &[3, 4],
                [found(3), vec![run_from(2, 3)]].concat(),
            ),
            (
                "a session handed an earlier run that is in no group",
                vec![bare("a-1"), unit("a-1"), start("a-2")],
                handed("a-1"),
                None,
                &[1, 2],
                [whole(3, 1), searched(2, 2), vec![run_from(0, 3)]].concat(),
            ),
        ];
        for (case, log, whose, live, own, reads) in rows {
            let in_no_group = log.iter().cloned().map(|mut event| {
                event.meta.remove(META_GROUP);
                event
            });
            let in_no_group = HandBuiltLog::new(STREAM, in_no_group.collect());
            let log = HandBuiltLog::new(STREAM, log);
            let store = ReadCountingStore::new(&log);
            for store in [&store as &dyn EventStore, &in_no_group] {
                let records = read_own_run(store, STREAM, &whose).unwrap();
                assert_eq!(positions_of(&records), own, "{case}");
            }
            assert_eq!(store.reads(), reads, "{case}");
            for store in [&log, &in_no_group] {
                let answer = read_live_run_of(store, STREAM, &whose).unwrap();
                assert_eq!(answer.as_deref(), live, "{case}");
            }
        }
    }

    /// THE STARTS OF THE LIVE RUNS: every clone's, whoever the store is for, read from the first start no
    /// later start ends, so no run a clone has since followed is read; one that is done or whose clone is
    /// gone is not among them, and where every clone is gone, or no run has started, the starts alone are
    /// read. Perception is refused.
    #[test]
    fn the_live_runs_are_read_from_the_first_start_no_later_one_ends() {
        let of = |run: &str, clone: &str, event: Event| stamped(event, [run, clone, "host", "me"]);
        let start = |run: &str, clone: &str| of(run, clone, run_started(run, &[]));
        let u1 = |run: &str, clone: &str, type_: &str| of(run, clone, ev(type_, r#"{"id":"u1"}"#));
        let mut events = vec![
            start("a-1", "/work/a"),
            u1("a-1", "/work/a", "UnitStarted"),
            start("b-1", "/work/b"),
            start("a-2", "/work/a"),
            start("c-1", "/work/c"),
            u1("b-1", "/work/b", "UnitStarted"),
            u1("c-1", "/work/c", "UnitStarted"),
            u1("c-1", "/work/c", "UnitIntegrated"),
        ];
        events.extend(perception("h1"));
        let log = HandBuiltLog::new(STREAM, events);
        let reads = |only: bool, from, types: &[&str], materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only,
            types: types.iter().map(|type_| type_.to_string()).collect(),
            materialized,
        };
        let starts = reads(true, 0, &["RunStarted"], 4);
        let runs = |from, materialized| reads(false, from, &PERCEPTION_TYPES, materialized);
        // (the clones that are gone, the live runs, the reads that answered)
        type Row<'a> = (&'a [&'a str], &'a [&'a str], Vec<CountedRead>);
        let rows: [Row; 3] = [
            (&[], &["b-1", "a-2"], vec![starts.clone(), runs(2, 6)]),
            (&["/work/b"], &["a-2"], vec![starts.clone(), runs(3, 5)]),
            (&["/work/a", "/work/b", "/work/c"], &[], vec![starts]),
        ];
        for (gone, live, reads) in rows {
            let store = ReadCountingStore::new(&log);
            let is_gone = |clone: &str, host: &str| host == "host" && gone.contains(&clone);
            let starts = read_live_starts(&store, STREAM, is_gone).unwrap();
            let runs: Vec<_> = starts
                .iter()
                .map(|e| &*e.meta[crate::run::META_RUN_ID])
                .collect();
            assert_eq!(runs, live, "gone: {gone:?}");
            assert_eq!(store.reads(), reads, "gone: {gone:?}");
        }
        let none = read_live_starts(&SilentStore, STREAM, |_, _| false).unwrap();
        assert_eq!(none, vec![], "an empty record");
    }

    /// THE RUNS OTHER CLONES HAVE LIVE (spec 216): given the runs of several clones, one of them another
    /// machine's at the same path, a done one, one of a clone that is gone and one from before the
    /// stamps, when a clone asks, then it is told of each other clone's live run alone, in the order they
    /// started, with its orchestrator, its spec and the files of its own units; and the runs are read
    /// once, from the first start another clone still has standing.
    #[test]
    fn a_clone_reads_each_live_run_of_another_with_its_orchestrator_spec_and_files() {
        let of = |event: Event, [run, clone, host]: [&str; 3]| {
            stamped(event, [run, clone, host, &format!("{run}'s")])
        };
        let start = |whose: [&str; 3], spec: &str| {
            let body = serde_json::json!({"run": whose[0], "spec": spec});
            of(ev(TYPE_RUN_STARTED, &body.to_string()), whose)
        };
        let u1 = |type_: &str, whose: [&str; 3]| {
            let named = [format!("{}.rs", whose[0])];
            let body = serde_json::json!({"id": "u1", "precise": named, "safe": ["wide.rs"]});
            of(ev(type_, &body.to_string()), whose)
        };
        let radius = "BlastRadiusComputed";
        let a = ["a-1", "/work/a", "host"];
        let b = ["b-1", "/work/b", "host"];
        let c = ["c-1", "/work/a", "elsewhere"];
        let done = ["d-1", "/work/d", "host"];
        let gone = ["e-1", "/work/e", "host"];
        let log = HandBuiltLog::new(
            STREAM,
            vec![
                ev(TYPE_RUN_STARTED, r#"{"run":"old"}"#),
                start(a, "specs/a.md"),
                start(b, "specs/b.md"),
                start(c, ""),
                start(done, "specs/d.md"),
                start(gone, "specs/e.md"),
                u1(TYPE_UNIT_STARTED, a),
                u1(radius, a),
                u1(TYPE_UNIT_STARTED, b),
                u1(radius, b),
                u1(TYPE_UNIT_STARTED, c),
                u1(TYPE_UNIT_STARTED, done),
                u1(TYPE_UNIT_INTEGRATED, done),
            ],
        );
        let live = |[run, clone, host]: [&str; 3], spec: &str, files: &[&str]| LiveElsewhere {
            run: run.to_string(),
            clone: clone.to_string(),
            host: host.to_string(),
            orchestrator: format!("{run}'s"),
            spec: spec.to_string(),
            files: files.iter().map(|file| file.to_string()).collect(),
        };
        let a = live(a, "specs/a.md", &["a-1.rs"]);
        let b = live(b, "specs/b.md", &["b-1.rs"]);
        let c = live(c, "", &[]);
        let typed = |only, from, types: &[&str], materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only,
            types: types.iter().map(|type_| type_.to_string()).collect(),
            materialized,
        };
        // (the clone that asks, the runs it is told of, the revision they are read from, how many)
        let rows = [
            ("/work/a", vec![b.clone(), c.clone()], 2, 11),
            ("/work/b", vec![a.clone(), c.clone()], 1, 12),
            ("/work/new", vec![a, b, c], 1, 12),
        ];
        let is_gone = |path: &str, host: &str| (path, host) == ("/work/e", "host");
        for (asks, told, from, read) in rows {
            let store = ReadCountingStore::new(&log);
            let clone = Stamp::of_clone(asks, "host", None);
            let answer = read_live_elsewhere(&store, STREAM, &clone, is_gone).unwrap();
            assert_eq!(answer, told, "{asks}");
            let reads = [
                typed(true, 0, &["RunStarted"], 6),
                typed(false, from, &PERCEPTION_TYPES, read),
            ];
            assert_eq!(store.reads(), reads, "{asks}");
        }
        let alone = Stamp::of_clone("/work/a", "host", None);
        let none = read_live_elsewhere(&SilentStore, STREAM, &alone, is_gone).unwrap();
        assert_eq!(none, [], "an empty record");
    }

    /// WHAT EACH CLONE LISTENS TO (spec 223): the label it chose, though its work gives it that one too;
    /// and, apart, its orchestrator's name, and its own live run, that run's spec and the file its piece
    /// at work names; never another clone's, nor those of a run that is done or whose clone is gone; and a
    /// run whose start names no clone is every clone's while none follows.
    #[test]
    fn a_clone_listens_to_its_orchestrators_name_and_to_its_own_live_run() {
        let of = |event: Event, [run, clone]: [&str; 2]| stamped(event, [run, clone, "host", "x"]);
        let start = |run: &str| {
            let body = serde_json::json!({"run": run, "spec": format!("specs/{run}.md")});
            ev(TYPE_RUN_STARTED, &body.to_string())
        };
        let u1 = |type_: &str| {
            ev(
                type_,
                r#"{"id":"u1","precise":["p.rs"],"safe":["wide.rs"]}"#,
            )
        };
        let [a, b, c] = [["1-a", "/work/a"], ["2-b", "/work/b"], ["3-c", "/work/c"]];
        let stamped_runs = vec![
            of(start(a[0]), a),
            of(start(b[0]), b),
            of(start(c[0]), c),
            of(u1(TYPE_UNIT_STARTED), a),
            of(u1("BlastRadiusComputed"), a),
            of(u1(TYPE_UNIT_STARTED), b),
            of(u1(TYPE_UNIT_INTEGRATED), b),
        ];
        let unstamped = [stamped_runs.clone(), vec![start("4-old")]].concat();
        let of_a = ["file:p.rs", "spec:1", "run:1-a"];
        let old = ["spec:4", "run:4-old"];
        for (case, log, of_a, of_others) in [
            ("no run", vec![], &[][..], &[][..]),
            ("a run of each", stamped_runs, &of_a, &[]),
            (
                "one from before the stamps last",
                unstamped,
                &["file:p.rs", "spec:1", "spec:4", "run:1-a", "run:4-old"],
                &old,
            ),
        ] {
            let log = HandBuiltLog::new(STREAM, log);
            let names = ["a", "b", "c"];
            let clone = |name: &str| (format!("/work/{name}"), "host".to_string());
            let named = names.map(|name| (clone(name), format!("{name}'s"))).into();
            let gone = |path: &str, _: &str| path == "/work/c";
            let spec: Label = "spec:1".parse().unwrap();
            let chosen = [(spec.clone(), [clone("a"), clone("c"), clone("d")].into())].into();
            let listening = read_listening(&log, STREAM, &named, &chosen, gone).unwrap();
            for (name, of_run) in names.into_iter().zip([of_a, of_others, of_others]) {
                let chose = (name != "b").then(|| spec.clone());
                let of_clone = &listening[&clone(name)];
                assert_eq!(
                    of_clone.chosen,
                    chose.into_iter().collect(),
                    "{case}, {name}"
                );
                let listens = of_clone.given.iter().map(|label| label.to_string());
                let name = format!("to:{name}'s");
                let expected: Vec<_> = of_run.iter().copied().chain([&*name]).collect();
                assert_eq!(listens.collect::<Vec<_>>(), expected, "{case}, {name}");
            }
            assert_eq!(listening.len(), names.len(), "{case}");
        }
    }

    /// READERS SKIP PERCEPTION, with a `RunStarted` before the entry: the run slice refuses the
    /// five perception types from the boundary, so the entry and every derived event recorded in
    /// the run are absent, as an earlier run's are, and the run's own events are all there.
    #[test]
    fn a_generation_ingested_after_the_run_started_is_absent_from_the_runs_slice() {
        let mut events = vec![ev("DecisionMade", r#"{"id":"d-prior"}"#), entry("h0")];
        events.push(ev("RunStarted", r#"{"run":"r2"}"#));
        events.push(ev("UnitStarted", r#"{"id":"u1"}"#));
        events.extend(perception("h1"));
        events.push(ev("DecisionMade", r#"{"id":"d-run"}"#));
        let log = HandBuiltLog::new(STREAM, events);
        let store = ReadCountingStore::new(&log);

        let (slice, run_id) = read_current_run(&store, STREAM).unwrap();
        assert_eq!(
            types_of(&slice),
            ["RunStarted", "UnitStarted", "DecisionMade"]
        );
        assert_eq!(positions_of(&slice), [3, 4, 10]);
        assert_eq!(run_id, "r2");
        assert_eq!(
            store.reads(),
            [
                CountedRead::LastPosition {
                    stream: STREAM.to_string(),
                    event_type: "RunStarted".to_string(),
                },
                CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 2,
                    only: false,
                    types: PERCEPTION_TYPES.map(String::from).to_vec(),
                    materialized: 3,
                },
            ]
        );
        assert_eq!(
            positions_of(&read_run(&log, STREAM).unwrap()),
            [1, 3, 4, 10]
        );
    }

    /// READERS SKIP PERCEPTION, with no `RunStarted`: the whole stream is the run, and its one
    /// read refuses the five perception types, so the entry and every derived event are absent.
    #[test]
    fn a_generation_ingested_with_no_run_started_is_absent_from_the_runs_slice() {
        let mut events = vec![ev("UnitStarted", r#"{"id":"u1"}"#)];
        events.extend(perception("h1"));
        events.push(ev("DecisionMade", r#"{"id":"d-run"}"#));
        let log = HandBuiltLog::new(STREAM, events);
        let store = ReadCountingStore::new(&log);

        let (slice, run_id) = read_current_run(&store, STREAM).unwrap();
        assert_eq!(types_of(&slice), ["UnitStarted", "DecisionMade"]);
        assert_eq!(positions_of(&slice), [1, 7]);
        assert_eq!(run_id, "");
        assert_eq!(
            store.reads(),
            [
                CountedRead::LastPosition {
                    stream: STREAM.to_string(),
                    event_type: "RunStarted".to_string(),
                },
                CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 0,
                    only: false,
                    types: PERCEPTION_TYPES.map(String::from).to_vec(),
                    materialized: 2,
                },
            ]
        );
    }

    /// THE COST OF WHAT STATUS AND THE DASHBOARD READ (spec 206): over logs that differ only in how
    /// many decisions, lessons and findings that are not questions the runs before the current one
    /// hold, `read_run_with_questions` makes the same calls, each handing back as many events - the
    /// earlier runs' question and answer and the run's own question, and the run's own events - and
    /// answers the same events; `read_run` hands back three more for each. With no run started it
    /// reads the whole stream but perception, and no question apart from it.
    #[test]
    fn the_events_a_read_with_questions_costs_do_not_grow_with_the_plain_records_before_the_run() {
        let decided = |payload: serde_json::Value| ev(TYPE_DECISION_MADE, &payload.to_string());
        let log = |plain: usize| {
            let events = [
                vec![
                    run_started("r1", &[]),
                    decided(raising("q-1", "wait?", &a_question())),
                ],
                plain_records(plain),
                vec![
                    decided(answering("a-1", "q-1", "wait")),
                    run_started("r2", &[]),
                    decided(raising("q-2", "wait?", &a_question())),
                    ev(TYPE_LESSON_LEARNED, r#"{"id":"l-run"}"#),
                ],
            ];
            HandBuiltLog::new(STREAM, events.concat())
        };
        for plain in [0, 1, 7] {
            let log = log(plain);
            let store = ReadCountingStore::new(&log);
            let read = read_run_with_questions(&store, STREAM).unwrap();
            let after = 3 * plain as u64;
            assert_eq!(
                positions_of(&read),
                [2, 3 + after, 4 + after, 5 + after, 6 + after],
                "{plain}"
            );
            let cost = OneShotFixture {
                boundary: 3 + after as i64,
                run_events: 3,
                carry_over: 4 + 3 * plain,
            };
            assert_eq!(
                store.reads(),
                cost.read_with_questions(STREAM, 3),
                "{plain}"
            );
            let whole = ReadCountingStore::new(&log);
            read_run(&whole, STREAM).unwrap();
            assert_eq!(whole.materialized(), 7 + 3 * plain, "{plain}");
        }

        let events = [plain_records(1), perception("h0")].concat();
        let log = HandBuiltLog::new(STREAM, events);
        let read = read_run_with_questions(&log, STREAM).unwrap();
        assert_eq!(positions_of(&read), [1, 2, 3], "no run started");
    }

    /// WHAT IS SHOWN OF QUESTIONS IS THE SAME OVER EITHER READ (spec 206): over a log of earlier runs'
    /// questions, answers and claims among other records, and of a run with a piece handed back for
    /// one of them, every fold status and the dashboard make of the log answers over
    /// `read_run_with_questions` what it answers over `read_run`.
    #[test]
    fn the_folds_over_a_read_with_questions_answer_as_over_the_run_with_all_it_carries_over() {
        use crate::questions::{asked, before_the_run, open_about_run, waiting};
        let decided = |payload: serde_json::Value| ev(TYPE_DECISION_MADE, &payload.to_string());
        let start = |run: &str| {
            let started = serde_json::json!({"run": run, "spec": "specs/x.md"});
            ev(TYPE_RUN_STARTED, &started.to_string())
        };
        let claim = |id: &str, on: &str| decided(claiming(id, on, on_piece(a_harm(), "u1")));
        let events = [
            vec![decided(asking_about("q-1", "specs/x.md")), start("r1")],
            plain_records(2),
            vec![
                decided(asking_about("q-2", "specs/x.md")),
                claim("c-1", "q-2"),
                decided(answering("a-2", "q-2", "wait")),
                decided(asking_about("q-3", "specs/y.md")),
                start("r2"),
                ev(TYPE_UNIT_STARTED, r#"{"id":"u1","agent":"worker"}"#),
                claim("c-2", "q-1"),
                ev("UnitEscalated", r#"{"id":"u1"}"#),
            ],
            plain_records(1),
        ];
        let log = HandBuiltLog::new(STREAM, events.concat());
        let (whole, narrow) = (
            read_run(&log, STREAM).unwrap(),
            read_run_with_questions(&log, STREAM).unwrap(),
        );
        assert_eq!(whole.len() - narrow.len(), 6, "the plain records left out");
        let folds = |read: &[Event]| {
            let root = std::path::Path::new("/repo");
            (
                current_of(read),
                asked(read),
                waiting(read),
                before_the_run(read),
                open_about_run(read, root),
            )
        };
        let shown = folds(&narrow);
        assert_eq!(
            shown.2.keys().map(String::as_str).collect::<Vec<_>>(),
            ["u1"],
            "the piece waits"
        );
        let open: Vec<&str> = (shown.4.iter().flatten()).map(|q| q.id.as_str()).collect();
        assert_eq!(open, ["q-1"]);
        assert_eq!(shown, folds(&whole));
    }

    /// The hold [`read_current_hold`] answers is the one the current run's slice leaves open:
    /// none on an empty log or an unheld run, the open hold's latest cause, none once it is
    /// released and none for an earlier run's.
    #[test]
    fn the_current_hold_is_the_one_the_current_runs_slice_leaves_open() {
        let started = || ev("RunStarted", r#"{"run":"r1"}"#);
        let held = |cause: &str| ev(TYPE_RUN_HELD, &format!(r#"{{"cause":"{cause}"}}"#));
        let released = || ev(TYPE_RUN_RELEASED, "{}");
        for (name, events, cause) in [
            ("an empty log", vec![], None),
            ("an unheld run", vec![started()], None),
            (
                "a hold",
                vec![started(), held("rate_limit")],
                Some("rate_limit"),
            ),
            (
                "a hold whose cause moved",
                vec![started(), held("rate_limit"), held("billing_error")],
                Some("billing_error"),
            ),
            (
                "a released hold",
                vec![started(), held("rate_limit"), released()],
                None,
            ),
            (
                "a hold of an earlier run",
                vec![started(), held("rate_limit"), started()],
                None,
            ),
        ] {
            let log = HandBuiltLog::new(STREAM, events);
            let hold = read_current_hold(&log, STREAM).unwrap();
            assert_eq!(
                hold.as_ref().map(|hold| hold.latest.cause.as_str()),
                cause,
                "{name}"
            );
        }
    }

    /// A run-id read, a supervisor beat's every interval, asks the store for the run's
    /// `RunStarted` alone, from the boundary [`EventStore::last_position`] finds, the whole stream
    /// with no run started: the runs before the current one are never walked, and the answer is
    /// the current run's id.
    #[test]
    fn a_run_id_read_asks_only_the_runs_started_from_its_boundary() {
        let started = |run: &str| ev("RunStarted", &format!(r#"{{"run":"{run}"}}"#));
        let unit = || ev("UnitStarted", r#"{"id":"u1"}"#);
        // (row, the log, the boundary the read starts from, the events it materializes, the id)
        for (name, events, from, materialized, run) in [
            (
                "a run after an earlier one",
                vec![started("r1"), unit(), started("r2"), unit()],
                2,
                1,
                Some("r2"),
            ),
            ("a stream with no run started", vec![unit()], 0, 0, None),
        ] {
            let log = HandBuiltLog::new(STREAM, events);
            let store = ReadCountingStore::new(&log);

            let id = read_current_run_id(&store, STREAM).unwrap();
            assert_eq!(id.as_deref(), run, "{name}");
            assert_eq!(
                store.reads(),
                [
                    CountedRead::LastPosition {
                        stream: STREAM.to_string(),
                        event_type: "RunStarted".to_string(),
                    },
                    CountedRead::Typed {
                        stream: STREAM.to_string(),
                        from,
                        only: true,
                        types: vec!["RunStarted".to_string()],
                        materialized,
                    },
                ],
                "{name}"
            );
        }
    }

    /// A hold read asks the store for the run's `RunStarted`, `RunHeld` and `RunReleased` from
    /// the boundary [`EventStore::last_position`] finds, the whole stream with no run started,
    /// and nothing else (op-105-hold-read-reads-only-the-hold): no carried-over decision,
    /// lesson or finding and no other event of the run is materialized, and the answer is the
    /// hold the current run leaves open.
    #[test]
    fn a_hold_read_reads_only_the_runs_hold_types_from_its_boundary() {
        let started = |run: &str| ev("RunStarted", &format!(r#"{{"run":"{run}"}}"#));
        let held = |cause: &str| ev(TYPE_RUN_HELD, &format!(r#"{{"cause":"{cause}"}}"#));
        let hold_types = [TYPE_RUN_STARTED, TYPE_RUN_HELD, TYPE_RUN_RELEASED];
        // (row, the log, the boundary the read starts from, the events it materializes, the
        // open hold's cause)
        for (name, events, from, materialized, cause) in [
            (
                "a held run after an earlier one",
                vec![
                    started("r1"),
                    held("rate_limit"),
                    ev("DecisionMade", r#"{"id":"d-prior"}"#),
                    started("r2"),
                    ev("UnitStarted", r#"{"id":"u1"}"#),
                    held("billing_error"),
                    ev("LessonLearned", r#"{"id":"l-run"}"#),
                ],
                3,
                2,
                "billing_error",
            ),
            (
                "a held stream with no run started",
                vec![
                    ev("UnitStarted", r#"{"id":"u1"}"#),
                    held("rate_limit"),
                    ev("DecisionMade", r#"{"id":"d-run"}"#),
                ],
                0,
                1,
                "rate_limit",
            ),
        ] {
            let log = HandBuiltLog::new(STREAM, events);
            let store = ReadCountingStore::new(&log);

            let hold = read_current_hold(&store, STREAM).unwrap();
            assert_eq!(
                hold.as_ref().map(|hold| hold.latest.cause.as_str()),
                Some(cause),
                "{name}"
            );
            assert_eq!(
                store.reads(),
                [
                    CountedRead::LastPosition {
                        stream: STREAM.to_string(),
                        event_type: "RunStarted".to_string(),
                    },
                    CountedRead::Typed {
                        stream: STREAM.to_string(),
                        from,
                        only: true,
                        types: hold_types.map(String::from).to_vec(),
                        materialized,
                    },
                ],
                "{name}"
            );
        }
    }

    /// The hold controller's poll asks the run store for the run's `RunStarted`, `RunHeld` and
    /// `RunReleased` alone, from the boundary [`EventStore::last_position`] finds, and the
    /// progress store for the run's lines only when that read ends on an open hold: an unheld
    /// run and a released hold read no progress, and no poll materializes the carried-over
    /// knowledge or the run's other events.
    #[test]
    fn an_owed_probe_read_asks_the_hold_types_and_the_progress_of_an_open_hold_alone() {
        let started = |run: &str| ev("RunStarted", &format!(r#"{{"run":"{run}"}}"#));
        let held = || ev(TYPE_RUN_HELD, r#"{"cause":"rate_limit","by":"host"}"#);
        let released = || ev(TYPE_RUN_RELEASED, r#"{"by":"host"}"#);
        let unit = || ev("UnitStarted", r#"{"id":"u1"}"#);
        // (row, the log, the boundary the read starts from, the events it materializes, whether
        // a probe is owed and the progress read)
        for (name, events, from, materialized, owed) in [
            (
                "an unheld run after a held one",
                vec![started("r0"), held(), started("r1"), unit()],
                2,
                1,
                false,
            ),
            (
                "a released hold",
                vec![started("r1"), unit(), held(), released()],
                0,
                3,
                false,
            ),
            (
                "an open hold",
                vec![started("r1"), unit(), held()],
                0,
                2,
                true,
            ),
        ] {
            let log = HandBuiltLog::new(STREAM, events);
            let store = ReadCountingStore::new(&log);
            let progress_store = ReadCountingStore::new(&SilentStore);

            let probe = read_owed_probe(&store, STREAM, &progress_store, SystemTime::now());
            let run = probe.unwrap().map(|(_, run)| run);
            assert_eq!(run, owed.then(|| "r1".to_string()), "{name}");
            assert_eq!(
                store.reads(),
                [
                    CountedRead::LastPosition {
                        stream: STREAM.to_string(),
                        event_type: "RunStarted".to_string(),
                    },
                    CountedRead::Typed {
                        stream: STREAM.to_string(),
                        from,
                        only: true,
                        types: HOLD_TYPES.map(String::from).to_vec(),
                        materialized,
                    },
                ],
                "{name}"
            );
            let progress_read = CountedRead::Stream {
                stream: progress::stream_of("r1"),
                from: 0,
                forward: true,
                materialized: 0,
            };
            let expected = if owed { vec![progress_read] } else { vec![] };
            assert_eq!(
                progress_store.reads(),
                expected,
                "{name}: the progress read"
            );
        }
    }

    /// A run [`read_current_hold`] cannot prove unheld answers an error, never `None`: a failed
    /// read and a hold event no fold can apply each name their own failure.
    #[test]
    fn a_hold_read_that_fails_answers_its_error() {
        let armed = AtomicBool::new(true);
        let log = HandBuiltLog::new(STREAM, vec![]);
        let unreadable = ReadsFailWhenArmed {
            inner: &log,
            armed: &armed,
        };
        let unfoldable = HandBuiltLog::new(STREAM, vec![ev(TYPE_RUN_HELD, "not a hold")]);
        for (name, store, error) in [
            (
                "a failed read",
                &unreadable as &dyn EventStore,
                "event store: the run read failed",
            ),
            (
                "a hold no fold applies",
                &unfoldable as &dyn EventStore,
                "event store: fold the run's hold: expected ident at line 1 column 2",
            ),
        ] {
            assert_eq!(
                read_current_hold(store, STREAM).unwrap_err().to_string(),
                error,
                "{name}"
            );
        }
    }

    /// THE READERS' MERGE (spec 143): two reads, each in position order, merged into one in
    /// position order with one event per position, the first read's copy kept where both hold a
    /// position, as a reader keeps the log's copy over the episode archive's.
    #[test]
    fn merged_by_position_keeps_the_logs_copy() {
        let log = |position| ev_at(position, "Log", serde_json::json!({}));
        let archive = |position| ev_at(position, "Archive", serde_json::json!({}));
        // (row, the log's read, the archive's read, the merge as (position, type))
        let cases = [
            (
                "interleaved inputs",
                vec![log(2), log(5)],
                vec![archive(1), archive(3), archive(6)],
                vec![
                    (1, "Archive"),
                    (2, "Log"),
                    (3, "Archive"),
                    (5, "Log"),
                    (6, "Archive"),
                ],
            ),
            (
                "an overlap the log's copy wins",
                vec![log(2), log(4)],
                vec![archive(1), archive(2), archive(4)],
                vec![(1, "Archive"), (2, "Log"), (4, "Log")],
            ),
            (
                "an empty archive",
                vec![log(3), log(7)],
                vec![],
                vec![(3, "Log"), (7, "Log")],
            ),
            (
                "an empty log",
                vec![],
                vec![archive(1), archive(4)],
                vec![(1, "Archive"), (4, "Archive")],
            ),
        ];
        for (case, preferred, other, expected) in cases {
            let merged = merged_by_position(preferred, other);
            assert_eq!(
                merged
                    .iter()
                    .map(|e| (e.position, e.type_.as_str()))
                    .collect::<Vec<_>>(),
                expected,
                "{case}"
            );
        }
    }

    /// The fixture's spelled-out list is the perception list, name for name and in order.
    #[test]
    fn the_one_shot_fixtures_perception_list_is_the_perception_types() {
        assert_eq!(ONE_SHOT_PERCEPTION_TYPES, PERCEPTION_TYPES);
    }

    #[test]
    fn the_carried_over_and_adoption_types_are_exactly_these() {
        assert_eq!(
            CARRY_OVER_TYPES,
            ["DecisionMade", "LessonLearned", "ReviewFinding"]
        );
        assert_eq!(
            ADOPTION_TYPES,
            [
                "RunStarted",
                "UnitStarted",
                "UnitIntegrated",
                "UnitFailed",
                "UnitStatus"
            ]
        );
    }
}
