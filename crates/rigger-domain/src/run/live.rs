//! ANY NUMBER OF RUNS ON ONE RECORD (spec 215): the run a record belongs to, the run that is a clone's
//! own, the runs that are live, the files one is at work on (spec 216), what one makes its clone listen
//! to (spec 223) and the runs that ended, each a
//! pure fold of the run stream and each answered here alone.
//! A start says which clone it was made from ([`super::stamp`]). One from before the stamps names
//! none and is read as it always was: the newest run on the record is every clone's own, until a
//! stamped start follows it.

use std::collections::{BTreeMap, BTreeSet};

use super::stamp::{clone_of, is_from, Stamp, META_CLONE};
use super::{windows, RunStarted, META_RUN_ID, TYPE_RUN_STARTED};
use crate::eventstore::{Event, Position};
use crate::labels::{Kind, Label};
use crate::ledger::RunState;
use crate::metrics::{named_files, recorded_radius};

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
    live.retain(|start| started_run(start).is_some_and(|run| !is_done(events, &run)));
    live
}

/// The files the pieces at work might touch, by `records`, one run's own ([`records_of`]), each once and
/// in path order: those the latest radius recorded of each unit started and not landed names
/// ([`recorded_radius`]). A unit the run plans in is no piece of its work. Empty while no such unit has
/// one recorded.
pub fn files_at_work(records: &[Event]) -> Vec<String> {
    files_of_work(records, recorded_radius)
        .into_iter()
        .collect()
}

/// WHAT A LIVE RUN MAKES ITS CLONE LISTEN TO (spec 223), by `records`, its own ([`records_of`]): the run
/// `run`, the spec at `spec`, none for a run of none, and each file the criteria of its pieces at work
/// name ([`named_files`]), never one they only might touch. None is recorded where the project's grounder
/// keeps no index.
pub fn listened_to(run: &str, spec: &str, records: &[Event]) -> BTreeSet<Label> {
    let files = files_of_work(records, named_files);
    let files = files.iter().map(|file| Label::new(Kind::File, file));
    let run = [Label::new(Kind::Run, run)];
    run.into_iter()
        .chain(Label::of_spec(spec))
        .chain(files)
        .collect()
}

/// The files `view` reads of the latest radius recorded of each piece at work, by `records`.
fn files_of_work(
    records: &[Event],
    view: impl Fn(&Event) -> Option<(String, Vec<String>)>,
) -> BTreeSet<String> {
    let mut state = RunState::new();
    let mut named = BTreeMap::new();
    for record in records {
        // A record no fold applies says nothing of the other pieces.
        let _ = state.apply(record);
        named.extend(view(record));
    }
    named.retain(|unit, _| {
        let started = state.units.contains_key(unit) && !state.planning.contains(unit);
        started && !state.landed(unit)
    });
    named.into_values().flatten().collect()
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

/// The starts no later start ends, in log order: a start ends the run before it of its own clone, and
/// one that names no clone, as the newest run on the record always has.
fn last_starts(events: &[Event]) -> Vec<&Event> {
    let mut last: Vec<&Event> = Vec::new();
    for start in events.iter().filter(|e| e.type_ == TYPE_RUN_STARTED) {
        last.retain(|one| clone_of(one).is_some_and(|clone| clone_of(start) != Some(clone)));
        last.push(start);
    }
    last
}

/// The id of the run `start` starts, `None` for a start that does not decode.
pub(super) fn started_run(start: &Event) -> Option<String> {
    Some(start.decode::<RunStarted>()?.run)
}

/// Whether the records of `run` among `events` prove it done: one no fold applies proves nothing.
fn is_done(events: &[Event], run: &str) -> bool {
    let mut state = RunState::new();
    let mut of_each = events.iter().zip(run_of_each(events));
    of_each.all(|(e, of)| of.as_deref() != Some(run) || state.apply(e).is_ok()) && state.done()
}

#[cfg(test)]
mod tests {
    use super::super::stamp::{META_CLONE, META_HOST};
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
    /// started, one landed and one the run plans in name none, one escalated still does, and a record no
    /// fold reads hides nothing.
    #[test]
    fn a_run_is_at_work_on_the_files_its_started_and_unlanded_units_name() {
        let did = |type_: &str, unit: &str| ev(type_, &format!(r#"{{"id":"{unit}"}}"#));
        let names = |unit: &str, safe: &[&str]| {
            let radius = serde_json::json!({"id": unit, "precise": ["p.rs"], "safe": safe});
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
}
