//! ANY NUMBER OF RUNS ON ONE RECORD (spec 215): the run a record belongs to, the runs an id names, the run that is a clone's
//! own, the runs that are live, the files one is at work on (spec 216), what one makes its clone listen
//! to (spec 223), where one meets another in a file (spec 222), the piece an agent works on and what it
//! listens to there (spec 225), every run on record with whether it stands (spec 239) and the runs that
//! ended, each a pure fold of the run stream and each answered here alone.
//! A start says which clone it was made from ([`super::stamp`]). One from before the stamps names
//! none and is read as it always was: the newest run on the record is every clone's own, until a
//! stamped start follows it.

use std::collections::{BTreeMap, BTreeSet};

use super::stamp::{clone_of, is_from, orchestrator_of, Stamp, META_CLONE};
use super::{windows, RunStarted, META_RUN_ID, TYPE_RUN_STARTED};
use crate::eventstore::{Event, Position};
use crate::glob::any_glob_matches;
use crate::labels::{Kind, Label};
use crate::ledger::{RunState, TYPE_DAG_RECORDED, TYPE_UNIT_STARTED};
use crate::metrics::{named_files, TYPE_BLAST_RADIUS_COMPUTED};
use crate::spawn::unit_of;

/// The run each of `events` belongs to, in their order: the one it names; none for a record that
/// names its clone and no run, which is the project's; and for a record that says neither, from
/// before the stamps, the run it stands in ([`windows`]).
pub fn run_of_each(events: &[Event]) -> impl Iterator<Item = Option<String>> + '_ {
    windows(events).map(|(e, window)| said_run(e).map_or(window, |run| run.map(str::to_string)))
}

/// The run `record` says it is of: `Some(None)` for one that names its clone and no run, and `None`
/// for one that says neither, which is never read here from where it stands ([`run_of_each`] does).
pub fn said_run(record: &Event) -> Option<Option<&str>> {
    match record.meta.get(META_RUN_ID) {
        Some(run) if !run.is_empty() => Some(Some(run)),
        _ => record.meta.contains_key(META_CLONE).then_some(None),
    }
}

/// The ids among `runs`, in their order, that `asked` names as a person types one: the one it is, else each
/// that starts with it.
pub fn runs_named<'r>(runs: impl IntoIterator<Item = &'r str>, asked: &str) -> Vec<&'r str> {
    let opened = runs.into_iter().filter(|run| run.starts_with(asked));
    let opened: Vec<&str> = opened.collect();
    match opened.iter().find(|run| **run == asked) {
        Some(run) => vec![run],
        None => opened,
    }
}

/// The start of the own run of whoever `whose` names, live or not: that of the run it names, for a
/// run's driver and its agents; else, for its clone, the newest start on the record where that names
/// no clone and the newest that clone made where it does. `None` where there is no such start.
pub fn own_run<'e>(events: &'e [Event], whose: &Stamp) -> Option<&'e Event> {
    let Some(run) = whose.run() else {
        let own = |start: &&Event| is_from(start, whose.clone_id());
        return last_starts(events).into_iter().rfind(own);
    };
    let mut starts = events.iter().filter(|e| e.type_ == TYPE_RUN_STARTED);
    starts.rfind(|start| started_run(start).as_deref() == Some(run))
}

/// The records of the run `run` among `events` ([`run_of_each`]), in their order, wherever another
/// run's stand between them.
pub fn records_of(events: &[Event], run: &str) -> Vec<Event> {
    let run = Some(run.to_string());
    let of_each = events.iter().zip(run_of_each(events));
    let its = of_each.filter(|(e, of)| is_among(e, of, &run));
    its.map(|(e, _)| e.clone()).collect()
}

/// The records of every run among `events`, by its id, each run's as [`records_of`] gives them.
pub fn records_of_each(events: &[Event]) -> BTreeMap<String, Vec<Event>> {
    let mut runs: BTreeMap<String, Vec<Event>> = BTreeMap::new();
    for (event, of) in events.iter().zip(run_of_each(events)) {
        if is_among(event, &of, &of) {
            if let Some(run) = of {
                runs.entry(run).or_default().push(event.clone());
            }
        }
    }
    runs
}

/// Whether `record`, of the run `of` ([`run_of_each`]), is among the records of `run`. A start that
/// does not decode is among no other run's: it says nothing of the run it stands in, and a reader of
/// that run's start would find it in place of the run's own.
fn is_among(record: &Event, of: &Option<String>, run: &Option<String>) -> bool {
    of == run && (record.type_ != TYPE_RUN_STARTED || started_run(record) == *run)
}

/// The records of the own run ([`own_run`]) of the clone `clone` names, or every one of `events` where
/// no run has started.
pub fn own_records(events: &[Event], clone: &Stamp) -> Vec<Event> {
    own_and_carried(events.to_vec(), Some(clone), |_| false)
}

/// What whoever `whose` names reads of `log`: the records of its own run ([`own_run`]), the newest
/// run's for a `whose` of nobody, and of what is of another run or of none only what `carried` says
/// every run reads, never another run's start, so the one start a fold finds in it is the own run's.
/// Every one of `log` where no run has started on it, as on a critique's own stream.
pub(super) fn own_and_carried(
    mut log: Vec<Event>,
    whose: Option<&Stamp>,
    carried: impl Fn(&Event) -> bool,
) -> Vec<Event> {
    let starts = |e: &Event| e.type_ == TYPE_RUN_STARTED;
    let Some(newest) = log.iter().rfind(|e| starts(e)) else {
        return log;
    };
    let own = match whose {
        Some(whose) => own_run(&log, whose),
        None => Some(newest),
    };
    let has_own = own.is_some();
    let own = own.and_then(started_run);
    let of_each = log.iter().zip(run_of_each(&log));
    let mut keeps = of_each
        .map(|(e, of)| (has_own && is_among(e, &of, &own)) || (carried(e) && !starts(e)))
        .collect::<Vec<_>>()
        .into_iter();
    log.retain(|_| keeps.next() == Some(true));
    log
}

/// The starts of the live runs, in log order: each the last of its clone, its run not proved done and
/// its clone not `gone`, asked by the clone's path and host. A start that names no clone is live only
/// while no start follows it, and is never asked about.
pub fn live_runs(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Vec<&Event> {
    let mut live = standing_starts(events, gone);
    let done = |run: &str| {
        let of_each = events.iter().zip(run_of_each(events));
        is_done(
            of_each
                .filter(|(_, of)| of.as_deref() == Some(run))
                .map(|(e, _)| e),
        )
    };
    live.retain(|start| started_run(start).is_some_and(|run| !done(&run)));
    live
}

/// The files the pieces at work name, by `records`, one run's own ([`records_of`]), each once and in path
/// order: those each unit started and not landed names, in its criteria or by its planner, in the latest
/// radius recorded of it ([`named_files`]), never one it only might touch. A unit the run plans in is no piece of its work.
/// Empty while no such unit has one recorded.
pub fn files_at_work(records: &[Event]) -> Vec<String> {
    let (state, mut named) = named_by_piece(records);
    named.retain(|unit, _| !state.landed(unit));
    let files: BTreeSet<String> = named.into_values().flatten().collect();
    files.into_iter().collect()
}

/// The run `records`, its own, fold to, and the files each piece it started names, landed or not, by the
/// latest radius recorded of it ([`named_files`]).
fn named_by_piece(records: &[Event]) -> (RunState, BTreeMap<String, Vec<String>>) {
    let state = folded(records);
    let mut named: BTreeMap<_, _> = records.iter().filter_map(named_files).collect();
    named.retain(|unit, _| is_piece(&state, unit));
    (state, named)
}

/// The files each piece `records`, one run's own, started for a criterion names ([`named_by_piece`]). A piece
/// started for none names no file, whatever is recorded of it, since that was read off its stage's name.
fn named_by_criteria(records: &[Event]) -> BTreeMap<String, Vec<String>> {
    let (state, mut named) = named_by_piece(records);
    named.retain(|unit, _| !state.units[unit].spec_criterion.is_empty());
    named
}

/// The types of a run's records [`heard_by`] reads, after that of its start, which a read of the run is
/// told by.
pub const PIECE_TYPES: [&str; 4] = [
    TYPE_RUN_STARTED,
    TYPE_DAG_RECORDED,
    TYPE_UNIT_STARTED,
    TYPE_BLAST_RADIUS_COMPUTED,
];

/// WHAT AN AGENT AT WORK LISTENS TO (spec 225), by `records`, its run's own ([`records_of`]): each file the
/// piece the spawn `spawn` works on names ([`named_by_criteria`]), landed or not, and nothing
/// for one that works on no piece.
pub fn heard_by(records: &[Event], spawn: &str) -> BTreeSet<Label> {
    let named = unit_of(spawn).and_then(|unit| named_by_criteria(records).remove(unit));
    let files = named.unwrap_or_default().into_iter();
    files.map(|file| Label::new(Kind::File, &file)).collect()
}

/// What `records`, one run's own, fold to.
fn folded(records: &[Event]) -> RunState {
    let mut state = RunState::new();
    for record in records {
        // A record no fold applies says nothing of the other pieces.
        let _ = state.apply(record);
    }
    state
}

/// Whether `unit` is a piece of the work of the run `state` is of: one it started and does not plan in.
fn is_piece(state: &RunState, unit: &str) -> bool {
    state.units.contains_key(unit) && !state.planning.contains(unit)
}

/// THE PIECE AN AGENT WORKS ON (spec 225): the unit the spawn `spawn` was started for, by `records`, its
/// run's own ([`records_of`]), `None` where that is no piece of the run's work, as a planner's is not.
pub fn piece_of<'s>(records: &[Event], spawn: &'s str) -> Option<&'s str> {
    let state = folded(records);
    unit_of(spawn).filter(|unit| is_piece(&state, unit))
}

/// A live run, beside the orchestrator its start names.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LiveRun {
    pub run: String,
    pub orchestrator: String,
}

/// Two live runs with started pieces whose criteria name the same files, listed ones aside.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meeting {
    /// In the order of their ids, so the two name one pair alike.
    pub runs: [LiveRun; 2],
    /// Those a piece of each names and no glob lists, in path order.
    pub files: BTreeSet<String>,
}

/// WHERE A RUN MEETS THE OTHERS (specs 222 and 245), by `events`, which hold every live run's records: each
/// other live run ([`live_runs`], a clone `gone` asked by its path and host) than the own run ([`own_run`]) of
/// whoever `whose` names, one of whose started pieces names in its criteria a file that one of the own run's
/// names ([`named_by_criteria`]), whether or not either has landed: one meeting for each, of all those files. A
/// file a glob of `list_files` matches is none of them (spec 314). A run whose start names no clone is every
/// clone's own, so it meets none.
pub fn meetings(
    events: &[Event],
    whose: &Stamp,
    list_files: &[String],
    gone: impl Fn(&str, &str) -> bool,
) -> Vec<Meeting> {
    let mut live = live_runs(events, gone);
    live.retain(|start| clone_of(start).is_some());
    let own = own_run(events, whose);
    let Some(own) = live.iter().position(|start| Some(*start) == own) else {
        return Vec::new();
    };
    let Some((ours, mut files)) = with_its_files(live.remove(own), events) else {
        return Vec::new();
    };
    files.retain(|file| !any_glob_matches(list_files, file));
    let meets = |start: &Event| {
        let (theirs, named) = with_its_files(start, events)?;
        let files: BTreeSet<String> = files.intersection(&named).cloned().collect();
        let mut runs = [ours.clone(), theirs];
        runs.sort();
        (!files.is_empty()).then_some(Meeting { runs, files })
    };
    live.into_iter().filter_map(meets).collect()
}

/// The run `start` starts, with each file a piece it has started for a criterion names; `None` for a start that
/// does not decode.
fn with_its_files(start: &Event, events: &[Event]) -> Option<(LiveRun, BTreeSet<String>)> {
    let run = started_run(start)?;
    let named = named_by_criteria(&records_of(events, &run));
    let live = LiveRun {
        run,
        orchestrator: orchestrator_of(start),
    };
    Some((live, named.into_values().flatten().collect()))
}

/// WHAT A LIVE RUN MAKES ITS CLONE LISTEN TO (spec 223), by `records`, its own ([`records_of`]): the run
/// `run`, the spec at `spec`, none for a run of none, and each file its pieces at work name
/// ([`files_at_work`]). None is recorded where the project's grounder
/// keeps no index.
pub fn listened_to(run: &str, spec: &str, records: &[Event]) -> BTreeSet<Label> {
    let files = files_at_work(records);
    let files = files.iter().map(|file| Label::new(Kind::File, file));
    let run = [Label::new(Kind::Run, run)];
    run.into_iter()
        .chain(Label::of_spec(spec))
        .chain(files)
        .collect()
}

/// The runs that have not ended for a reset, live or done: the newest of each clone ([`kept`]).
pub struct Kept {
    runs: BTreeSet<String>,
    /// The place in the log of the first of their starts, `None` where no run is kept.
    pub(super) since: Option<usize>,
}

/// The runs `rigger reset --runs` keeps whole (spec 215), whichever clone resets: the newest run of
/// each clone that is not `gone`, asked as [`live_runs`] asks it, so each clone's own and every live
/// run is among them. `None` while no run has started, when nothing has ended.
pub fn kept(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Option<Kept> {
    if !events.iter().any(|e| e.type_ == TYPE_RUN_STARTED) {
        return None;
    }
    let starts = standing_starts(events, gone);
    let first = |e: &Event| starts.first().is_some_and(|start| std::ptr::eq(*start, e));
    Some(Kept {
        since: events.iter().position(first),
        runs: starts
            .iter()
            .filter_map(|start| started_run(start))
            .collect(),
    })
}

impl Kept {
    /// Whether the record at the place `at` in the log, of the run `run` ([`run_of_each`]), is kept:
    /// one of a run by that run alone, wherever it stands, and one of no run once a kept run has
    /// started, since no kept run was there to read an earlier one.
    pub fn holds(&self, at: usize, run: Option<&str>) -> bool {
        match run {
            Some(run) => self.runs.contains(run),
            None => self.since.is_some_and(|since| at >= since),
        }
    }
}

/// The positions of the rows of `events`, the log in position order, that no kept run ([`kept`]) holds:
/// what `rigger reset --runs` moves the episodic ones of to their archive. A row above the newest
/// start is never among them, so the log keeps its last row, which the next revision is read from.
/// `None` while no run has started.
pub fn ended_rows(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Option<Vec<Position>> {
    let kept = kept(events, gone)?;
    let newest = events.iter().rposition(|e| e.type_ == TYPE_RUN_STARTED)?;
    let below = events[..newest].iter().zip(run_of_each(events)).enumerate();
    let ended = below.filter(|(at, (_, run))| !kept.holds(*at, run.as_deref()));
    Some(ended.map(|(_, (e, _))| e.position).collect())
}

/// The starts no later start ends ([`last_starts`]) but those whose clone is `gone`, asked by its
/// path and host; one that names no clone is never asked about.
pub(super) fn standing_starts(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Vec<&Event> {
    let mut starts = last_starts(events);
    starts.retain(|start| !clone_of(start).is_some_and(|(path, host)| gone(path, host)));
    starts
}

/// One run on record ([`runs_on_record`]).
#[cfg(any(feature = "store", not(feature = "core")))]
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct OnRecord {
    pub(crate) started: RunStarted,
    /// Its first start: one driven on from its record starts again under its id.
    pub(crate) start: Event,
    /// Where the start that ended it stands, `None` while none has.
    pub(crate) followed: Option<Position>,
    /// Whether its clone is gone today; never said of a start that names no clone.
    pub(crate) is_gone: bool,
}

#[cfg(any(feature = "store", not(feature = "core")))]
impl OnRecord {
    /// Whether it stood once what was recorded at `at` was, as [`standing_starts`] has it: no start had ended it by
    /// then, and its clone is there today.
    pub(crate) fn stood_at(&self, at: Position) -> bool {
        !self.is_gone && self.followed.is_none_or(|by| by > at)
    }
}

/// EVERY RUN ON RECORD, by its starts among `events`, in the order of its first, a clone `gone` asked by its path
/// and host. A start that does not decode ends a run as any does and begins none here.
#[cfg(any(feature = "store", not(feature = "core")))]
pub(crate) fn runs_on_record(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Vec<OnRecord> {
    let mut runs: Vec<OnRecord> = Vec::new();
    for start in events.iter().filter(|e| e.type_ == TYPE_RUN_STARTED) {
        let started = start.decode::<RunStarted>();
        let mut is_again = false;
        for run in &mut runs {
            if started.as_ref().is_some_and(|it| it.run == run.started.run) {
                (run.followed, is_again) = (None, true);
            } else if run.followed.is_none() && ends(start, &run.start) {
                run.followed = Some(start.position);
            }
        }
        if let Some(started) = started.filter(|_| !is_again) {
            runs.push(OnRecord {
                started,
                start: start.clone(),
                followed: None,
                is_gone: clone_of(start).is_some_and(|(path, host)| gone(path, host)),
            });
        }
    }
    runs
}

/// The starts no later start ends ([`ends`]), in log order.
fn last_starts(events: &[Event]) -> Vec<&Event> {
    let mut last: Vec<&Event> = Vec::new();
    for start in events.iter().filter(|e| e.type_ == TYPE_RUN_STARTED) {
        last.retain(|one| !ends(start, one));
        last.push(start);
    }
    last
}

/// Whether `start` ends the run that `one`, a start before it, began: one of its own clone, or one that names no
/// clone, as the newest run on the record always has.
fn ends(start: &Event, one: &Event) -> bool {
    clone_of(one).is_none_or(|clone| clone_of(start) == Some(clone))
}

/// The id of the run `start` starts, `None` for a start that does not decode.
pub(super) fn started_run(start: &Event) -> Option<String> {
    Some(start.decode::<RunStarted>()?.run)
}

/// Whether `run`, the records of one run, prove it done: one no fold applies proves nothing.
pub fn is_done<'e>(run: impl IntoIterator<Item = &'e Event>) -> bool {
    let mut state = RunState::new();
    run.into_iter().all(|e| state.apply(e).is_ok()) && state.done()
}

#[cfg(test)]
mod tests {
    use super::super::stamp::{META_CLONE, META_HOST, META_ORCHESTRATOR};
    use super::*;
    use crate::run::{RunStarted, META_RUN_ID};
    use crate::test_support::{ev, run_started};

    /// The clones the logs here are of, by path: two on one machine.
    const A: &str = "/work/a";
    const B: &str = "/work/b";

    /// The stamp of the clone at `clone` on this suite's one machine.
    fn at(clone: &str) -> Stamp {
        Stamp::of_clone(clone, "host", None)
    }

    /// `event` saying the clone at `clone` made it, on `host`.
    fn from(event: Event, clone: &str, host: &str) -> Event {
        event
            .with_meta(META_CLONE, clone)
            .with_meta(META_HOST, host)
    }

    /// The start of `run` from the clone at `clone`.
    fn start(run: &str, clone: &str) -> Event {
        from(run_started(run, &[]), clone, "host")
    }

    /// The start of `run` as a rigger from before the stamps recorded it.
    fn old_start(run: &str) -> Event {
        ev("RunStarted", &format!(r#"{{"run":"{run}"}}"#))
    }

    /// A `type_` record of the unit `u1`, which every run here has.
    fn u1(type_: &str) -> Event {
        ev(type_, r#"{"id":"u1"}"#)
    }

    /// `event` as `run` of the clone at `clone` appended it.
    fn of(run: &str, clone: &str, event: Event) -> Event {
        from(event.with_meta(META_RUN_ID, run), clone, "host")
    }

    /// The ids of the runs `starts` start.
    fn ids<'e>(starts: impl IntoIterator<Item = &'e Event>) -> Vec<String> {
        let started = |e: &Event| e.decode::<RunStarted>().unwrap().run;
        starts.into_iter().map(started).collect()
    }

    /// THE RUN OF EACH RECORD: given a log from before the stamps that two clones' interleaved runs
    /// follow, then a record is of the run it names, wherever it stands; one that names its clone
    /// alone is of none; and one that says neither, or names an empty run, is of the run it stands
    /// in, a start no reader can decode opening none.
    #[test]
    fn a_record_is_of_the_run_it_names_else_of_the_one_it_stands_in() {
        // (the record, the run it is of)
        let log: [(Event, Option<&str>); 12] = [
            (u1("Any"), None),
            (old_start("old"), Some("old")),
            (u1("Any"), Some("old")),
            (start("a-1", A), Some("a-1")),
            (start("b-1", B), Some("b-1")),
            (of("a-1", A, u1("Any")), Some("a-1")),
            (of("b-1", B, u1("Any")), Some("b-1")),
            (from(u1("Any"), A, "host"), None),
            (u1("Any"), Some("b-1")),
            (u1("Any").with_meta(META_RUN_ID, "old"), Some("old")),
            (u1("Any").with_meta(META_RUN_ID, ""), Some("b-1")),
            (ev("RunStarted", "not a start"), Some("b-1")),
        ];
        let (events, runs): (Vec<Event>, Vec<Option<&str>>) = log.into_iter().unzip();
        let of_each: Vec<Option<String>> = run_of_each(&events).collect();
        let of_each: Vec<Option<&str>> = of_each.iter().map(Option::as_deref).collect();
        assert_eq!(of_each, runs);
    }

    /// A row of the table below: the case, the log, the run that is the clone at [`A`]'s own, the one
    /// that is [`B`]'s, and the live runs in the order they started.
    type Row<'a> = (
        &'a str,
        Vec<Event>,
        Option<&'a str>,
        Option<&'a str>,
        &'a [&'a str],
    );

    /// WHOSE RUN IS WHOSE, AND WHICH ARE LIVE: a clone's own run is the newest it started, live or
    /// not. A run is live from its start until its own units are done or its clone starts another;
    /// one that names no clone is every clone's own until any start follows it, which ends it.
    #[test]
    fn a_clones_own_run_is_its_newest_and_a_run_is_live_until_done_or_followed() {
        let rows: [Row; 13] = [
            ("no run", vec![u1("Any")], None, None, &[]),
            (
                "one from before the stamps",
                vec![old_start("old"), u1("UnitStarted")],
                Some("old"),
                Some("old"),
                &["old"],
            ),
            (
                "one from before the stamps, done",
                vec![old_start("old"), u1("UnitStarted"), u1("UnitIntegrated")],
                Some("old"),
                Some("old"),
                &[],
            ),
            (
                "two from before the stamps",
                vec![old_start("old"), old_start("newer")],
                Some("newer"),
                Some("newer"),
                &["newer"],
            ),
            (
                "a stamped one after one from before the stamps",
                vec![old_start("old"), start("a-1", A)],
                Some("a-1"),
                None,
                &["a-1"],
            ),
            (
                "one from before the stamps after a stamped one",
                vec![start("a-1", A), old_start("old")],
                Some("old"),
                Some("old"),
                &["a-1", "old"],
            ),
            (
                "one of each clone",
                vec![
                    start("a-1", A),
                    start("b-1", B),
                    of("a-1", A, u1("UnitStarted")),
                    of("b-1", B, u1("UnitStarted")),
                ],
                Some("a-1"),
                Some("b-1"),
                &["a-1", "b-1"],
            ),
            (
                "one of each clone, the older done",
                vec![
                    start("a-1", A),
                    start("b-1", B),
                    of("a-1", A, u1("UnitStarted")),
                    of("b-1", B, u1("UnitStarted")),
                    of("a-1", A, u1("UnitIntegrated")),
                ],
                Some("a-1"),
                Some("b-1"),
                &["b-1"],
            ),
            (
                "one of each clone, the newer done",
                vec![
                    start("a-1", A),
                    start("b-1", B),
                    of("a-1", A, u1("UnitStarted")),
                    of("b-1", B, u1("UnitStarted")),
                    of("b-1", B, u1("UnitIntegrated")),
                ],
                Some("a-1"),
                Some("b-1"),
                &["a-1"],
            ),
            (
                "a clone's next, another's between",
                vec![start("a-1", A), start("b-1", B), start("a-2", A)],
                Some("a-2"),
                Some("b-1"),
                &["b-1", "a-2"],
            ),
            (
                "a clone's next done, the one before never finished",
                vec![
                    start("a-1", A),
                    start("a-2", A),
                    of("a-2", A, u1("UnitStarted")),
                    of("a-2", A, u1("UnitIntegrated")),
                ],
                Some("a-2"),
                None,
                &[],
            ),
            (
                "a clone of the same path on another machine",
                vec![from(run_started("c-1", &[]), A, "elsewhere")],
                None,
                None,
                &["c-1"],
            ),
            (
                "one with a record no fold reads",
                vec![
                    start("a-1", A),
                    of("a-1", A, u1("UnitStarted")),
                    of("a-1", A, u1("UnitIntegrated")),
                    of("a-1", A, ev("UnitStarted", "not a unit")),
                ],
                Some("a-1"),
                None,
                &["a-1"],
            ),
        ];
        for (case, log, a, b, live) in rows {
            let own = |clone| ids(own_run(&log, &at(clone))).pop();
            assert_eq!(
                (own(A).as_deref(), own(B).as_deref()),
                (a, b),
                "{case}: own"
            );
            assert_eq!(ids(live_runs(&log, |_, _| false)), live, "{case}: live");
        }
    }

    /// A STAMP THAT NAMES A RUN HAS THAT ONE FOR ITS OWN: the driver of a run and the agents it hands
    /// its stamp have that run, whichever clone started another after it, its own included, and none
    /// where its start is not on the record.
    #[test]
    fn a_stamp_that_names_a_run_has_that_run_for_its_own() {
        let log = [
            old_start("old"),
            start("a-1", A),
            start("b-1", B),
            start("a-2", A),
        ];
        // (the run the stamp names, the runs that are its own)
        let rows: [(&str, &[&str]); 5] = [
            ("old", &["old"]),
            ("a-1", &["a-1"]),
            ("b-1", &["b-1"]),
            ("a-2", &["a-2"]),
            ("gone", &[]),
        ];
        for (run, own) in rows {
            let stamp = at(A).of_run(run, &[]);
            assert_eq!(ids(own_run(&log, &stamp)), own, "{run}");
        }
    }

    /// A RUN WHOSE CLONE IS GONE IS NOT LIVE: the caller says of each start's clone, by its path and
    /// host, whether it is gone, and is asked nothing of a start that names none.
    #[test]
    fn a_run_whose_clone_is_gone_is_not_live() {
        let log = [
            start("a-1", A),
            from(run_started("c-1", &[]), A, "elsewhere"),
            start("b-1", B),
            old_start("old"),
        ];
        let live = |gone: &dyn Fn(&str, &str) -> bool| ids(live_runs(&log, gone));
        assert_eq!(
            live(&|clone, host| (clone, host) == (A, "host")),
            ["c-1", "b-1", "old"]
        );
        assert_eq!(live(&|_, _| true), ["old"]);
    }

    /// THE FILES A RUN IS AT WORK ON (spec 216): given one run's records, then its files are those the
    /// latest radius of each unit started and not landed names, each once and in path order; a unit not
    /// started, one landed and one the run plans in name none, one escalated still does, none is a file a unit only
    /// might touch, and a record no fold reads hides nothing.
    #[test]
    fn a_run_is_at_work_on_the_files_its_started_and_unlanded_units_name() {
        let did = |type_: &str, unit: &str| ev(type_, &format!(r#"{{"id":"{unit}"}}"#));
        let names = |unit: &str, named: &[&str]| {
            let radius = serde_json::json!({"id": unit, "precise": named, "safe": ["wide.rs"]});
            ev("BlastRadiusComputed", &radius.to_string())
        };
        let begins = |unit: &str| did("UnitStarted", unit);
        let plans = r#"{"units":["plan","u1"],"planning":["plan"]}"#;
        // (the case, the run's records, its files)
        let rows: [(&str, Vec<Event>, &[&str]); 10] = [
            ("nothing recorded", vec![], &[]),
            ("a unit with none recorded", vec![begins("u1")], &[]),
            ("a unit not started", vec![names("u1", &["a.rs"])], &[]),
            (
                "one recorded before its unit started",
                vec![names("u1", &["b.rs", "a.rs"]), begins("u1")],
                &["a.rs", "b.rs"],
            ),
            (
                "one unit's recorded twice",
                vec![begins("u1"), names("u1", &["a.rs"]), names("u1", &["b.rs"])],
                &["b.rs"],
            ),
            (
                "two units that share a file",
                vec![
                    begins("u1"),
                    begins("u2"),
                    names("u1", &["c.rs", "b.rs"]),
                    names("u2", &["b.rs", "a.rs"]),
                ],
                &["a.rs", "b.rs", "c.rs"],
            ),
            (
                "one landed beside one at work",
                vec![
                    begins("u1"),
                    begins("u2"),
                    names("u1", &["a.rs"]),
                    names("u2", &["b.rs"]),
                    did("UnitIntegrated", "u1"),
                ],
                &["b.rs"],
            ),
            (
                "one escalated",
                vec![
                    begins("u1"),
                    names("u1", &["a.rs"]),
                    did("UnitEscalated", "u1"),
                ],
                &["a.rs"],
            ),
            (
                "one the run plans in",
                vec![
                    ev("DagRecorded", plans),
                    begins("plan"),
                    names("plan", &["a.rs"]),
                    begins("u1"),
                    names("u1", &["b.rs"]),
                ],
                &["b.rs"],
            ),
            (
                "a record no fold reads",
                vec![
                    ev("UnitStarted", "not a unit"),
                    begins("u1"),
                    names("u1", &["a.rs"]),
                ],
                &["a.rs"],
            ),
        ];
        for (case, records, files) in rows {
            assert_eq!(files_at_work(&records), files, "{case}");
        }
    }

    /// THE PIECE AN AGENT WORKS ON (spec 225): the unit its spawn was started for, once the run started it,
    /// landed or not, whoever works there; none for a unit the run plans in, one it has not started and a
    /// spawn of no unit; and a record no fold reads hides nothing.
    #[test]
    fn an_agent_works_on_the_unit_it_was_started_for_unless_the_run_plans_in_it() {
        let did = |type_: &str, unit: &str| ev(type_, &format!(r#"{{"id":"{unit}"}}"#));
        let records = [
            ev("UnitStarted", "not a unit"),
            ev(
                "DagRecorded",
                r#"{"units":["plan","u1","u2","u3"],"planning":["plan"]}"#,
            ),
            did("UnitStarted", "plan"),
            did("UnitStarted", "u1"),
            did("UnitStarted", "u2"),
            did("UnitIntegrated", "u2"),
        ];
        for (spawn, piece) in [
            ("u1/implementer#0", Some("u1")),
            ("u1/lens:sdet#1~retry2", Some("u1")),
            ("u2/implementer#0", Some("u2")),
            ("plan/planner#0", None),
            ("u3/implementer#0", None),
            ("u1", None),
        ] {
            assert_eq!(piece_of(&records, spawn), piece, "{spawn}");
        }
        assert_eq!(piece_of(&[], "u1/implementer#0"), None, "nothing recorded");
    }

    /// WHAT AN AGENT LISTENS TO (spec 225): the files its own piece's criteria name by the latest recorded,
    /// landed or not, whoever works there; nothing where that piece was started for no criterion, is not
    /// started, is planned in or has none recorded, nor for a spawn of no unit; and the records of the types it
    /// reads say the same as all of the run's.
    #[test]
    fn an_agent_listens_to_the_files_its_own_piece_names_and_to_nothing_else() {
        let starts = |unit: &str, criterion: &str| {
            let data = serde_json::json!({"id": unit, "spec_criterion": criterion});
            ev("UnitStarted", &data.to_string())
        };
        let names = |unit: &str, named: &[&str]| {
            let radius = serde_json::json!({"id": unit, "precise": named, "safe": ["wide.rs"]});
            ev("BlastRadiusComputed", &radius.to_string())
        };
        let records = [
            run_started("r", &[]),
            ev(
                "DagRecorded",
                r#"{"units":["plan","u1","u2","u3","free","bare"],"planning":["plan"]}"#,
            ),
            starts("plan", "it works"),
            names("plan", &["a.rs"]),
            starts("u1", "it works"),
            names("u1", &["old.rs"]),
            names("u1", &["b.rs", "a.rs"]),
            starts("u2", "it works"),
            names("u2", &["c.rs"]),
            ev("UnitIntegrated", r#"{"id":"u2"}"#),
            names("u3", &["a.rs"]),
            starts("free", ""),
            names("free", &["a.rs"]),
            starts("bare", "it works"),
        ];
        let read: Vec<Event> = (records.iter())
            .filter(|record| PIECE_TYPES.contains(&record.type_.as_str()))
            .cloned()
            .collect();
        assert_eq!(read.len(), records.len() - 1, "all but the landing");
        for (spawn, files) in [
            ("u1/implementer#0", &["file:a.rs", "file:b.rs"][..]),
            ("u1/lens:sdet#1~retry2", &["file:a.rs", "file:b.rs"]),
            ("u2/implementer#0", &["file:c.rs"]),
            ("plan/planner#0", &[]),
            ("u3/implementer#0", &[]),
            ("free/implementer#0", &[]),
            ("bare/implementer#0", &[]),
            ("u1", &[]),
        ] {
            let files: BTreeSet<Label> = files.iter().map(|file| file.parse().unwrap()).collect();
            assert_eq!(heard_by(&records, spawn), files, "{spawn}");
            assert_eq!(heard_by(&read, spawn), files, "{spawn}, by its types");
        }
    }

    /// WHERE TWO LIVE RUNS MEET (specs 222 and 245): given run `a-1` of the clone at [`A`] and `b-1` of that at
    /// [`B`], then they have one meeting, of each file that the criteria of a piece of either name by the latest
    /// recorded, whichever pieces and however many, started and landed or not; a piece that names files of the
    /// wider set alone or none, was started for no criterion or is planned in adds none; and either clone finds
    /// the same. A file a glob of the reader's list matches is none of a meeting's, and runs left with none have
    /// no meeting (spec 314).
    #[test]
    fn two_live_runs_meet_once_in_every_file_the_criteria_of_a_piece_of_each_name() {
        let run = |clone: &str| if clone == A { "a-1" } else { "b-1" };
        let begins = |clone: &str, unit: &str| {
            let data = serde_json::json!({"id": unit, "spec_criterion": "it works"});
            of(run(clone), clone, ev("UnitStarted", &data.to_string()))
        };
        let names = |clone: &str, unit: &str, named: &[&str]| {
            let radius = serde_json::json!({"id": unit, "precise": named, "safe": ["wide.rs"]});
            let radius = ev("BlastRadiusComputed", &radius.to_string());
            of(run(clone), clone, radius)
        };
        let lands = |clone: &str, unit: &str| {
            let data = serde_json::json!({ "id": unit });
            of(run(clone), clone, ev("UnitIntegrated", &data.to_string()))
        };
        let owes = |clone: &str, units: &[&str], planning: &[&str]| {
            let data = serde_json::json!({"units": units, "planning": planning});
            of(run(clone), clone, ev("DagRecorded", &data.to_string()))
        };
        let both = |ours: &[&str], theirs: &[&str]| {
            vec![
                begins(A, "u1"),
                names(A, "u1", ours),
                begins(B, "u1"),
                names(B, "u1", theirs),
            ]
        };
        let one = &["a-1 b-1: a.rs"][..];
        // (the case, what the two runs record, each meeting)
        let rows: [(&str, Vec<Event>, &[&str]); 18] = [
            ("nothing recorded", vec![], &[]),
            ("both name one file", both(&["a.rs"], &["a.rs"]), one),
            (
                "both name two of three",
                both(&["c.rs", "a.rs", "b.rs"], &["c.rs", "d.rs", "a.rs"]),
                &["a-1 b-1: a.rs c.rs"],
            ),
            ("each names its own", both(&["a.rs"], &["b.rs"]), &[]),
            (
                "one names what the other might touch",
                both(&["wide.rs"], &["b.rs"]),
                &[],
            ),
            ("one names none", both(&["a.rs"], &[]), &[]),
            ("neither names one", both(&[], &[]), &[]),
            (
                "one not started",
                vec![
                    begins(A, "u1"),
                    names(A, "u1", &["a.rs"]),
                    names(B, "u1", &["a.rs"]),
                ],
                &[],
            ),
            (
                "each recorded before its piece started",
                vec![
                    names(A, "u1", &["a.rs"]),
                    names(B, "u1", &["a.rs"]),
                    begins(A, "u1"),
                    begins(B, "u1"),
                ],
                one,
            ),
            (
                "a later one that shares the file first",
                [both(&["b.rs"], &["a.rs"]), vec![names(A, "u1", &["a.rs"])]].concat(),
                one,
            ),
            (
                "a later one that no longer shares it",
                [both(&["a.rs"], &["a.rs"]), vec![names(A, "u1", &["b.rs"])]].concat(),
                &[],
            ),
            (
                "both landed, their runs at work on another",
                [
                    vec![owes(A, &["u1", "u2"], &[]), owes(B, &["u1", "u2"], &[])],
                    both(&["a.rs"], &["a.rs"]),
                    vec![lands(A, "u1"), lands(B, "u1")],
                ]
                .concat(),
                one,
            ),
            (
                "one run done",
                [both(&["a.rs"], &["a.rs"]), vec![lands(B, "u1")]].concat(),
                &[],
            ),
            (
                "one planned in",
                [
                    vec![owes(B, &["u1", "u2"], &["u1"])],
                    both(&["a.rs"], &["a.rs"]),
                ]
                .concat(),
                &[],
            ),
            (
                "one started for no criterion",
                vec![
                    begins(A, "u1"),
                    names(A, "u1", &["a.rs"]),
                    of("b-1", B, u1("UnitStarted")),
                    names(B, "u1", &["a.rs"]),
                ],
                &[],
            ),
            (
                "two of one run share a file",
                vec![
                    begins(A, "u1"),
                    names(A, "u1", &["a.rs"]),
                    begins(A, "u2"),
                    names(A, "u2", &["a.rs"]),
                ],
                &[],
            ),
            (
                "two of each",
                vec![
                    begins(A, "u1"),
                    names(A, "u1", &["a.rs"]),
                    begins(A, "u2"),
                    names(A, "u2", &["a.rs", "b.rs"]),
                    begins(B, "u1"),
                    names(B, "u1", &["b.rs"]),
                    begins(B, "u2"),
                    names(B, "u2", &["b.rs", "a.rs"]),
                ],
                &["a-1 b-1: a.rs b.rs"],
            ),
            (
                "a record no fold reads",
                [
                    vec![of("b-1", B, ev("BlastRadiusComputed", "not a radius"))],
                    both(&["a.rs"], &["a.rs"]),
                ]
                .concat(),
                one,
            ),
        ];
        for (case, records, met) in rows {
            let log = [vec![start("a-1", A), start("b-1", B)], records].concat();
            for clone in [A, B] {
                let whose = at(clone).of_run(run(clone), &[]);
                assert_eq!(
                    met_by(&log, &whose, &[], |_, _| false),
                    met,
                    "{case}: {clone}"
                );
            }
        }

        // A file a glob of the reader's list matches is no file of a meeting (spec 314).
        // (the case, the list, the files each piece names, those of the meeting, if any)
        type Listed<'a> = (&'a str, &'a [&'a str], &'a [&'a str], Option<&'a str>);
        let rows: [Listed; 5] = [
            ("no list", &[], &["a.rs", "b.rs"], Some("a.rs b.rs")),
            (
                "one listed beside another",
                &["a.rs"],
                &["a.rs", "b.rs"],
                Some("b.rs"),
            ),
            (
                "listed files alone",
                &["a.rs", "b.rs"],
                &["a.rs", "b.rs"],
                None,
            ),
            (
                "a glob across directories",
                &["**/docs.rs"],
                &["crates/x/src/docs.rs", "src/cli.rs"],
                Some("src/cli.rs"),
            ),
            (
                "a glob of one part matches no nested file",
                &["*.rs"],
                &["src/a.rs"],
                Some("src/a.rs"),
            ),
        ];
        for (case, list, files, met) in rows {
            let log = [vec![start("a-1", A), start("b-1", B)], both(files, files)].concat();
            let list: Vec<String> = list.iter().map(|glob| glob.to_string()).collect();
            let whose = at(A).of_run(run(A), &[]);
            let met: Vec<String> = met
                .map(|files| format!("a-1 b-1: {files}"))
                .into_iter()
                .collect();
            assert_eq!(met_by(&log, &whose, &list, |_, _| false), met, "{case}");
        }
    }

    /// Each meeting `whose` has by `log`, as `run run: file file`, in order.
    fn met_by(
        log: &[Event],
        whose: &Stamp,
        list_files: &[String],
        gone: impl Fn(&str, &str) -> bool,
    ) -> Vec<String> {
        let told = |Meeting { runs, files }: Meeting| {
            let [one, other] = runs.map(|one| one.run);
            let files: Vec<String> = files.into_iter().collect();
            format!("{one} {other}: {}", files.join(" "))
        };
        let met = meetings(log, whose, list_files, gone).into_iter();
        let mut met: Vec<String> = met.map(told).collect();
        met.sort();
        met
    }

    /// WHOSE RUNS MEET (spec 222): a run is told of its own meetings alone, with each other clone's live
    /// run; one that names no clone, one another of its clone's followed, one of a clone that is gone and
    /// one asked for by a clone with no run meet none; and each run is beside its orchestrator.
    #[test]
    fn a_run_meets_only_the_live_runs_of_other_clones() {
        const C: &str = "/work/c";
        let at_work = |start: Event, run: &str, clone: Option<&str>| {
            let records = [
                ev("UnitStarted", r#"{"id":"u1","spec_criterion":"it works"}"#),
                ev("BlastRadiusComputed", r#"{"id":"u1","precise":["a.rs"]}"#),
            ];
            let by = |event: Event| match clone {
                Some(clone) => of(run, clone, event),
                None => event.with_meta(META_RUN_ID, run),
            };
            [vec![start], records.map(by).into()].concat()
        };
        let live = |run: &str, clone: &str| at_work(start(run, clone), run, Some(clone));
        let three = [live("a-1", A), live("b-1", B), live("c-1", C)].concat();
        let old = at_work(old_start("old"), "old", None);
        let (a, b) = (at(A).of_run("a-1", &[]), at(B).of_run("b-1", &[]));
        // (the case, the log, whose meetings, the clone that is gone, each meeting)
        type Row<'a> = (&'a str, Vec<Event>, &'a Stamp, &'a str, &'a [&'a str]);
        let rows: [Row; 8] = [
            (
                "three runs, by the first",
                three.clone(),
                &a,
                "",
                &["a-1 b-1: a.rs", "a-1 c-1: a.rs"],
            ),
            (
                "three runs, by the second",
                three.clone(),
                &b,
                "",
                &["a-1 b-1: a.rs", "b-1 c-1: a.rs"],
            ),
            (
                "another's clone gone",
                three.clone(),
                &a,
                B,
                &["a-1 c-1: a.rs"],
            ),
            ("its own clone gone", three.clone(), &a, A, &[]),
            ("a clone with no run", three, &at("/work/d"), "", &[]),
            (
                "its own run followed by its next",
                [live("a-1", A), live("b-1", B), vec![start("a-2", A)]].concat(),
                &a,
                "",
                &[],
            ),
            (
                "another's run followed by its next",
                [live("b-1", B), live("a-1", A), vec![start("b-2", B)]].concat(),
                &a,
                "",
                &[],
            ),
            (
                "one from before the stamps",
                [live("a-1", A), old].concat(),
                &a,
                "",
                &[],
            ),
        ];
        for (case, log, whose, gone, met) in rows {
            let met_so = met_by(&log, whose, &[], |clone, _| clone == gone);
            assert_eq!(met_so, met, "{case}");
        }

        let named = |run: &str, clone: &str, name: &str| {
            let start = start(run, clone).with_meta(META_ORCHESTRATOR, name);
            at_work(start, run, Some(clone))
        };
        let log = [named("b-1", B, "docs"), named("a-1", A, "engine")].concat();
        let live = |run: &str, orchestrator: &str| LiveRun {
            run: run.to_string(),
            orchestrator: orchestrator.to_string(),
        };
        let meeting = Meeting {
            runs: [live("a-1", "engine"), live("b-1", "docs")],
            files: ["a.rs".to_string()].into(),
        };
        assert_eq!(meetings(&log, &b, &[], |_, _| false), [meeting]);
    }

    /// WHAT A RUN MAKES ITS CLONE LISTEN TO (spec 223): the run, its spec by its number and the files the
    /// criteria of each started and unlanded piece name, by the latest recorded, and none the piece only
    /// might touch; and no spec for a run of none.
    #[test]
    fn a_run_makes_its_clone_listen_to_itself_its_spec_and_the_files_its_criteria_name() {
        let did = |type_: &str, unit: &str| ev(type_, &format!(r#"{{"id":"{unit}"}}"#));
        let names = |unit: &str, file: &str| {
            let radius = serde_json::json!({"id": unit, "precise": [file], "safe": ["wide.rs"]});
            ev("BlastRadiusComputed", &radius.to_string())
        };
        let records = [
            did("UnitStarted", "u1"),
            names("u1", "first.rs"),
            names("u1", "a.rs"),
            did("UnitStarted", "u2"),
            names("u2", "landed.rs"),
            did("UnitIntegrated", "u2"),
            names("u3", "not-started.rs"),
        ];
        for (spec, listened) in [
            (
                "specs/042-page.md",
                &["file:a.rs", "spec:42", "run:r-1"][..],
            ),
            ("", &["file:a.rs", "run:r-1"]),
        ] {
            let labels = listened_to("r-1", spec, &records);
            let labels: Vec<_> = labels.into_iter().map(String::from).collect();
            assert_eq!(labels, listened, "{spec:?}");
        }
    }

    /// THE RECORDS OF A CLONE'S OWN RUN: its run's among another's interleaved with them, without the
    /// project's own; none for a clone that started no run on a record others did; and with no run
    /// started, the whole record.
    #[test]
    fn a_clones_own_records_are_its_own_runs_alone() {
        let ours = [
            start("a-2", A),
            of("a-2", A, u1("UnitStarted")),
            of("a-2", A, u1("UnitIntegrated")),
        ];
        let [begun, at_work, landed] = ours.clone();
        let log = [
            start("a-1", A),
            of("a-1", A, u1("UnitStarted")),
            begun,
            start("b-1", B),
            at_work,
            of("b-1", B, u1("UnitStarted")),
            from(u1("DecisionMade"), A, "host"),
            landed,
        ];
        assert_eq!(own_records(&log, &at(A)), ours);
        assert_eq!(records_of(&log, "a-2"), ours);
        assert_eq!(records_of(&log, "c-1"), []);
        let (old, note) = (old_start("old"), u1("Any"));
        let unread = [old.clone(), ev("RunStarted", "not a start"), note.clone()];
        assert_eq!(records_of(&unread, "old"), [old.clone(), note.clone()]);
        let of_old = at(A).of_run("old", &[]);
        assert_eq!(own_records(&unread, &of_old), [old, note]);
        assert_eq!(own_records(&log, &at("/work/c")), []);
        let before_any = [u1("UnitStarted"), u1("UnitIntegrated")];
        assert_eq!(own_records(&before_any, &at(A)), before_any);
    }

    /// A row of the table below: the case, the log, the clone gone from this machine, and the places,
    /// from 1, of the rows a reset moves, none where it has nothing to judge.
    type Moved<'a> = (&'a str, Vec<Event>, &'a str, Option<&'a [Position]>);

    /// WHAT A RESET MOVES (spec 215): given a log in which each clone started its runs, when the rows
    /// a reset moves are chosen, then they are the rows of every run but each clone's newest, live or
    /// done, wherever they stand below the newest start; a record of no run goes once every run kept
    /// started after it; a clone gone from this machine keeps none; and a log from before the stamps
    /// gives up what stands before its newest start.
    #[test]
    fn a_reset_moves_the_rows_of_ended_runs_alone_wherever_they_stand() {
        let any = || u1("Any");
        let rows: [Moved; 14] = [
            ("no run", vec![any(), of("a-1", A, any())], "", None),
            (
                "one from before the stamps",
                vec![any(), old_start("old"), any()],
                "",
                Some(&[1]),
            ),
            (
                "two from before the stamps",
                vec![any(), old_start("old"), any(), old_start("newer"), any()],
                "",
                Some(&[1, 2, 3]),
            ),
            (
                "one from before the stamps started twice",
                vec![
                    old_start("old"),
                    old_start("newer"),
                    any(),
                    old_start("newer"),
                    any(),
                ],
                "",
                Some(&[1]),
            ),
            (
                "one of each clone, both at work",
                vec![
                    start("a-1", A),
                    start("b-1", B),
                    of("a-1", A, any()),
                    of("b-1", B, any()),
                ],
                "",
                Some(&[]),
            ),
            (
                "a clone's next, another's interleaved with the one before",
                vec![
                    start("a-1", A),
                    start("b-1", B),
                    of("a-1", A, any()),
                    of("b-1", B, any()),
                    start("a-2", A),
                    of("b-1", B, any()),
                    of("a-2", A, any()),
                    of("a-1", A, any()),
                ],
                "",
                Some(&[1, 3]),
            ),
            (
                "another clone's run done",
                vec![
                    start("a-1", A),
                    of("a-1", A, u1("UnitStarted")),
                    of("a-1", A, u1("UnitIntegrated")),
                    start("b-1", B),
                ],
                "",
                Some(&[]),
            ),
            (
                "the project's own records about two kept runs",
                vec![
                    from(any(), B, "host"),
                    start("a-1", A),
                    from(any(), B, "host"),
                    start("b-1", B),
                    from(any(), A, "host"),
                ],
                "",
                Some(&[1]),
            ),
            (
                "the project's own record before the one kept run",
                vec![start("a-1", A), from(any(), A, "host"), start("a-2", A)],
                "",
                Some(&[1, 2]),
            ),
            (
                "a stamped run after one from before the stamps",
                vec![old_start("old"), any(), start("a-1", A), any()],
                "",
                Some(&[1, 2]),
            ),
            (
                "one from before the stamps after a stamped run",
                vec![
                    start("a-1", A),
                    old_start("old"),
                    of("a-1", A, any()),
                    any(),
                    of("a-1", A, any()),
                ],
                "",
                Some(&[]),
            ),
            (
                "a clone that is gone",
                vec![
                    start("a-1", A),
                    of("a-1", A, any()),
                    start("b-1", B),
                    of("b-1", B, any()),
                ],
                A,
                Some(&[1, 2]),
            ),
            (
                "the one clone gone, no run kept",
                vec![from(any(), B, "host"), start("a-1", A), any()],
                A,
                Some(&[1]),
            ),
            (
                "the newest run's clone gone",
                vec![
                    start("b-1", B),
                    start("a-1", A),
                    of("b-1", B, any()),
                    of("a-1", A, any()),
                ],
                A,
                Some(&[]),
            ),
        ];
        for (case, mut log, gone, moved) in rows {
            for (event, place) in log.iter_mut().zip(1..) {
                event.position = place;
            }
            assert_eq!(
                ended_rows(&log, |clone, host| (clone, host) == (gone, "host")).as_deref(),
                moved,
                "{case}"
            );
        }
    }

    /// EVERY RUN ON RECORD, and where it was followed (spec 239): by the next start of its own clone, or, where it
    /// names none, by any, one that does not decode among them; not by its own second start, nor by another
    /// clone's. It stood at each place before that one and not there, and at none where its clone is gone today.
    #[cfg(any(feature = "store", not(feature = "core")))]
    #[test]
    fn every_run_is_on_record_with_where_it_was_followed() {
        let events = vec![
            old_start("old"),                                 // 1
            start("a-1", A),                                  // 2
            start("b-1", B),                                  // 3
            start("a-1", A),                                  // 4, started again
            u1("UnitStarted"),                                // 5
            start("a-2", A),                                  // 6
            from(ev("RunStarted", "not a start"), A, "host"), // 7
            start("gone-1", "/work/gone"),                    // 8
        ];
        let events = crate::test_support::positioned(events);
        let gone = |path: &str, host: &str| (path, host) == ("/work/gone", "host");
        let runs = runs_on_record(&events, gone);
        let told = runs.iter().map(|run| {
            let (id, began) = (&*run.started.run, run.start.position);
            let stood = (1..=8).filter(|at| run.stood_at(*at)).max();
            (id, began, run.followed, stood)
        });
        let expected = [
            ("old", 1, Some(2), Some(1)),
            ("a-1", 2, Some(6), Some(5)),
            ("b-1", 3, None, Some(8)),
            ("a-2", 6, Some(7), Some(6)),
            ("gone-1", 8, None, None),
        ];
        assert_eq!(told.collect::<Vec<_>>(), expected);
        let standing = runs.iter().filter(|run| run.stood_at(Position::MAX));
        let standing: Vec<String> = standing.map(|run| run.started.run.clone()).collect();
        let kept = standing_starts(&events, gone).into_iter();
        let kept: Vec<String> = kept.filter_map(started_run).collect();
        assert_eq!(standing, kept, "those a reset keeps");
    }
}
