//! ANY NUMBER OF RUNS ON ONE RECORD (spec 215): the run a record belongs to, the run that is a clone's
//! own, and the runs that are live, each a pure fold of the run stream and each answered here alone.
//! A start says which clone it was made from ([`super::stamp`]). One from before the stamps names
//! none and is read as it always was: the newest run on the record is every clone's own, until a
//! stamped start follows it.

use super::stamp::{clone_of, is_from, Stamp, META_CLONE};
use super::{windows, RunStarted, META_RUN_ID, TYPE_RUN_STARTED};
use crate::eventstore::Event;
use crate::ledger::RunState;

/// The run each of `events` belongs to, in their order: the one it names; none for a record that
/// names its clone and no run, which is the project's; and for a record that says neither, from
/// before the stamps, the run it stands in ([`windows`]).
pub fn run_of_each(events: &[Event]) -> impl Iterator<Item = Option<String>> + '_ {
    windows(events).map(|(e, window)| said_run(e).map_or(window, |run| run.map(str::to_string)))
}

/// The run `record` says it is of: `Some(None)` for one that names its clone and no run, and `None`
/// for one that says neither.
pub(super) fn said_run(record: &Event) -> Option<Option<&str>> {
    match record.meta.get(META_RUN_ID) {
        Some(run) if !run.is_empty() => Some(Some(run)),
        _ => record.meta.contains_key(META_CLONE).then_some(None),
    }
}

/// The start of the own run of the clone `clone` names, live or not: the newest start on the record
/// where that names no clone, else the newest this clone made; `None` for a clone that started none.
pub fn own_run<'e>(events: &'e [Event], clone: &Stamp) -> Option<&'e Event> {
    let own = |start: &&Event| is_from(start, clone.clone_id());
    last_starts(events).into_iter().rfind(own)
}

/// The records of the run `run` among `events` ([`run_of_each`]), in their order, wherever another
/// run's stand between them. A start that does not decode is left out: it says nothing of the run it
/// stands in, and a reader of that run's start would find it in place of the run's own.
pub fn records_of(events: &[Event], run: &str) -> Vec<Event> {
    let of_each = events.iter().zip(run_of_each(events));
    let its = of_each.filter(|(e, of)| {
        of.as_deref() == Some(run) && (e.type_ != TYPE_RUN_STARTED || started_run(e).is_some())
    });
    its.map(|(e, _)| e.clone()).collect()
}

/// The records of the own run ([`own_run`]) of the clone `clone` names, or every one of `events` where
/// no run has started.
pub fn own_records(events: &[Event], clone: &Stamp) -> Vec<Event> {
    match own_run(events, clone).and_then(started_run) {
        Some(run) => records_of(events, &run),
        None if events.iter().any(|e| e.type_ == TYPE_RUN_STARTED) => Vec::new(),
        None => events.to_vec(),
    }
}

/// The starts of the live runs, in log order: each the last of its clone, its run not proved done and
/// its clone not `gone`, asked by the clone's path and host. A start that names no clone is live only
/// while no start follows it, and is never asked about.
pub fn live_runs(events: &[Event], gone: impl Fn(&str, &str) -> bool) -> Vec<&Event> {
    let mut live = last_starts(events);
    live.retain(|start| {
        let stands = !clone_of(start).is_some_and(|(path, host)| gone(path, host));
        stands && started_run(start).is_some_and(|run| !is_done(events, &run))
    });
    live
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
fn started_run(start: &Event) -> Option<String> {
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
        assert_eq!(records_of(&unread, "old"), [old, note]);
        assert_eq!(own_records(&log, &at("/work/c")), []);
        let before_any = [u1("UnitStarted"), u1("UnitIntegrated")];
        assert_eq!(own_records(&before_any, &at(A)), before_any);
    }
}
