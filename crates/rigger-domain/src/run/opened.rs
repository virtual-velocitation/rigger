//! ONE RUN OF THE PROJECT, OPENED BY ITS ID (spec 301): where its records lie in the log, the read
//! of them alone, and the run they make. The archive an earlier run's checks, holds and plan are
//! moved to keeps each record's position, so [`RunPlace::read`] reads both files the same way.
#![cfg(any(feature = "store", not(feature = "core")))]

use crate::eventstore::{Error, Event, EventStore, Filter, Position, TypeSelection};
use crate::retention::{EPISODIC_TYPES, PERCEPTION_TYPES};

use super::list::Archive;
use super::live::{said_run, standing_starts, started_run};
use super::stamp::clone_of;
use super::{RunStarted, META_RUN_ID, TYPE_RUN_STARTED};

pub mod account;
pub mod feed;
pub mod story;

/// The most events one page of a run's read holds.
const PAGE: usize = 1024;

/// Where the records of one run lie in the log, as far as the log went when the run was looked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunPlace {
    id: String,
    spans: Vec<Span>,
    /// Whether no start ended it and its clone stands, so that `rigger reset --runs` moves none of its
    /// records now: it is the newest run of its clone.
    pub latest: bool,
}

/// A start of a run and where the records after it that are of the run lie.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Span {
    start: Event,
    /// The next start of any run, before which stand the records that say nothing of whose they are.
    next: Position,
    /// The position every record of the run after that start ends before.
    end: Position,
}

/// One run of the project: what it recorded, in log order from its start, but for perception
/// ([`PERCEPTION_TYPES`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenedRun {
    pub events: Vec<Event>,
    /// What stands of the archive its records were read from beside the log, as far as that may hold more of
    /// it: [`Archive::Read`] where the log holds every one ([`RunPlace::is_whole`]).
    pub archive: Archive,
    /// Whether it is its clone's latest run ([`RunPlace::latest`]).
    pub latest: bool,
}

/// Where the run `id` lies on `stream`, `None` when no start on it carries that id; a clone is `gone`
/// asked by its path and host. A run started more than once is one run, a later start that does not
/// decode naming it by its stamp, as the list reads it ([`runs_of`](super::list::runs_of)); an id that
/// is only stamped opens nothing.
///
/// Any number of runs are live at once (spec 215), and a record names its run wherever it stands, so a
/// run's records are looked for as far as the log goes. Only between two starts that name no clone,
/// from before the stamps, does the second end where the first one's lie.
pub fn find_run(
    store: &dyn EventStore,
    stream: &str,
    id: &str,
    gone: impl Fn(&str, &str) -> bool,
) -> Result<Option<RunPlace>, Error> {
    // The head is read first, so every start up to it is among those read next.
    let end = store.log_head()?.map_or(0, |head| head + 1);
    let mut starts =
        store.read_stream_typed(stream, 0, TypeSelection::Only(&[TYPE_RUN_STARTED]))?;
    starts.retain(|start| start.position < end);
    let named = |start: &Event| start.decode::<RunStarted>().map(|started| started.run);
    if id.is_empty()
        || !starts
            .iter()
            .any(|start| named(start).as_deref() == Some(id))
    {
        return Ok(None);
    }
    let is_own = |start: &Event| {
        let named = named(start).or_else(|| start.meta.get(META_RUN_ID).cloned());
        named.as_deref() == Some(id)
    };
    let position = |start: Option<&Event>| start.map_or(end, |start| start.position);
    let names_no_clone = |start: &Event| clone_of(start).is_none();
    let spans = (starts.iter().enumerate())
        .filter(|(_, start)| is_own(start))
        .map(|(at, start)| {
            let after = &starts[at + 1..];
            let next = after.first();
            let ends_there = names_no_clone(start) && next.is_some_and(names_no_clone);
            Span {
                start: start.clone(),
                next: position(next),
                end: match ends_there {
                    true => position(next),
                    false => position(after.iter().find(|start| is_own(start))),
                },
            }
        });
    Ok(Some(RunPlace {
        id: id.to_string(),
        spans: spans.collect(),
        latest: standing_starts(&starts, gone).into_iter().any(is_own),
    }))
}

/// Whether `rigger reset --runs` may have moved records of the run that first began at `start` out of
/// `stream` of `store`, while its clone was gone. A reset records nothing of what it moves, but each record it
/// takes leaves a hole in the stream's revisions, and of a run it takes every episodic one
/// ([`EPISODIC_TYPES`]) there is: so a hole stands before the first that is there, or before the head where
/// none is. One there may be another run's, which nothing on the log tells. A record no reset moves any of,
/// as a server's is, is never asked: its caller knows which it is.
pub(crate) fn may_have_moved(
    store: &dyn EventStore,
    stream: &str,
    start: &Event,
) -> Result<bool, Error> {
    let filter = Filter {
        stream_prefix: Some(stream.to_string()),
    };
    let run = started_run(start);
    let (mut past, mut last, mut max) = (start.position, start.revision, 1);
    loop {
        let page = store.read_all_page(past, &filter, max)?;
        let Some(end) = page.last() else {
            return Ok(false);
        };
        (past, max) = (end.position, PAGE.min(max * 2));
        for e in page.iter().filter(|e| e.stream == stream) {
            if e.revision != last + 1 {
                return Ok(true);
            }
            last = e.revision;
            let is_own = said_run(e).is_none_or(|said| said == run.as_deref());
            if is_own && EPISODIC_TYPES.contains(&e.type_.as_str()) {
                return Ok(false);
            }
        }
    }
}

impl RunPlace {
    /// Whether `stream` of `store`, the log it was found in, holds every record of it: it is the latest, and
    /// none was moved while its clone was gone ([`may_have_moved`]).
    pub fn is_whole(&self, store: &dyn EventStore, stream: &str) -> Result<bool, Error> {
        Ok(self.latest && !may_have_moved(store, stream, &self.spans[0].start)?)
    }

    /// The run's starts, each with the records after it that are of the run on `stream` of `store`, the
    /// log it was found in or the archive beside it, a page at a time and no page past the one that
    /// reaches its end. Every page is read from the position of a record already in hand, since a store
    /// may refuse a position that no record holds.
    pub fn read(&self, store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
        let filter = Filter {
            stream_prefix: Some(stream.to_string()),
        };
        let mut events = Vec::new();
        for span in &self.spans {
            events.push(span.start.clone());
            let mut past = span.start.position;
            while past + 1 < span.end {
                let page = store.read_all_page(past, &filter, PAGE)?;
                let Some(last) = page.last() else { break };
                past = last.position;
                events.extend(page.into_iter().filter(|e| {
                    e.stream == stream
                        && !PERCEPTION_TYPES.contains(&e.type_.as_str())
                        && self.holds(span, e)
                }));
            }
        }
        Ok(events)
    }

    /// Whether `e`, read past the start of `span`, is of this run: a record that says whose it is by the
    /// run it names, and one that does not by its place.
    fn holds(&self, span: &Span, e: &Event) -> bool {
        e.type_ != TYPE_RUN_STARTED
            && match said_run(e) {
                Some(said) => e.position < span.end && said == Some(self.id.as_str()),
                None => e.position < span.next,
            }
    }
}

#[cfg(test)]
mod tests {
    use super::super::list::runs_of;
    use super::*;
    use crate::test_support::{
        ev, ev_at, of_run, positions_of, run_started, CountedRead, HandBuiltLog, ReadCountingStore,
    };
    use serde_json::json;

    const STREAM: &str = "run";

    /// No clone is gone.
    fn stands(_: &str, _: &str) -> bool {
        false
    }

    /// A start whose body does not decode, stamped with the run `id`.
    fn unread_start(id: &str) -> Event {
        ev(TYPE_RUN_STARTED, "{").with_meta(META_RUN_ID, id)
    }

    /// A record of `type_` naming the unit `id`.
    pub(in crate::run::opened) fn of(type_: &str, id: &str) -> Event {
        ev_at(0, type_, json!({ "id": id }))
    }

    /// Runs `r1`, `r2` and `r3` with every way a run's records can lie, at positions 1, 2, ...
    fn a_log_of_runs() -> Vec<Event> {
        vec![
            of("UnitStarted", "before any run"),                   // 1
            run_started("r1", &["a"]),                             // 2
            ev_at(0, "DagRecorded", json!({"units": ["u", "v"]})), // 3
            ev(PERCEPTION_TYPES[0], "{}"),                         // 4
            of("UnitIntegrated", "u"),                             // 5
            run_started("r2", &[]),                                // 6
            of("UnitIntegrated", "w"),                             // 7
            ev(TYPE_RUN_STARTED, "{"),                             // 8, a run no id names
            of("UnitIntegrated", "x"),                             // 9
            run_started("r1", &["a"]),                             // 10, started again
            ev("DecisionMade", "{"),                               // 11, which does not decode
            unread_start("r2"),                                    // 12
            of("UnitIntegrated", "y"),                             // 13
            unread_start("only stamped"),                          // 14
            run_started("r3", &[]),                                // 15
            of("UnitStarted", "z"),                                // 16
        ]
    }

    /// THE RUN `id` NAMES is every record from each start of it to the next start of any run, in
    /// order, perception left out, and is the latest when the last start is its own. An id that no
    /// start carries in its body names none, the empty one and one that is only stamped included.
    #[test]
    fn a_run_is_its_records_from_each_of_its_starts_to_the_next_start() {
        // (the id, the positions of its records and whether it is the latest)
        let cases = [
            ("r1", Some((vec![2, 3, 5, 10, 11], false))),
            ("r2", Some((vec![6, 7, 12, 13], false))),
            ("r3", Some((vec![15, 16], true))),
            ("r", None),
            ("", None),
            ("only stamped", None),
        ];
        let log = HandBuiltLog::new(STREAM, a_log_of_runs());
        for (id, run) in cases {
            let found = find_run(&log, STREAM, id, stands).unwrap();
            let read = found.map(|place| {
                let events = place.read(&log, STREAM).unwrap();
                (positions_of(&events), place.latest)
            });
            assert_eq!(read, run, "{id:?}");
        }
        let empty = HandBuiltLog::new(STREAM, vec![]);
        assert_eq!(
            find_run(&empty, STREAM, "r1", stands).unwrap(),
            None,
            "an empty log"
        );
    }

    /// AN OPENED RUN IS THE RECORDS IT APPENDED (spec 215), wherever they stand: given two clones' runs
    /// live at once after one from before the stamps, their records interleaved, then each run is its
    /// own records alone, one landing after its clone's next start included, and none of the project's
    /// own; it reads as its row of the list; and each clone's newest is the latest, but one whose clone
    /// is gone.
    #[test]
    fn an_opened_run_is_the_records_it_appended_among_another_live_runs() {
        let of_a = |run: &str, event: Event| of_run(event, run, "/work/a");
        let of_b = |event: Event| of_run(event, "b-1", "/work/b");
        let landed = |id: &str| of("UnitIntegrated", id);
        let log = vec![
            run_started("old", &[]),                   // 1
            landed("u"),                               // 2
            of_a("a-1", run_started("a-1", &[])),      // 3
            of_a("a-1", landed("u")),                  // 4
            landed("u").with_meta(META_RUN_ID, "old"), // 5, of a run the binary was changed under
            of_b(run_started("b-1", &[])),             // 6
            of_a("a-1", landed("v")),                  // 7
            of_b(landed("u")),                         // 8
            of_a("", landed("w")),                     // 9, the project's own
            of_a("a-2", run_started("a-2", &[])),      // 10
            of_b(landed("v")),                         // 11
            of_a("a-1", landed("x")),                  // 12
            of_a("a-2", landed("u")),                  // 13
        ];
        let log = HandBuiltLog::new(STREAM, log);
        let whole = log.read_stream_typed(STREAM, 0, TypeSelection::Except(&[]));
        let rows = runs_of(&whole.unwrap(), &Archive::Read);
        // (the id, the positions of its records, whether it is the latest, and once /work/b is gone)
        let cases: [(&str, &[u64], [bool; 2]); 4] = [
            ("a-2", &[10, 13], [true, true]),
            ("b-1", &[6, 8, 11], [true, false]),
            ("a-1", &[3, 4, 7, 12], [false, false]),
            ("old", &[1, 2, 5], [false, false]),
        ];
        for ((id, positions, latest), row) in cases.into_iter().zip(rows) {
            let find = |gone: &dyn Fn(&str, &str) -> bool| find_run(&log, STREAM, id, gone);
            let places = [
                find(&stands).unwrap().unwrap(),
                find(&|clone, _| clone == "/work/b").unwrap().unwrap(),
            ];
            assert_eq!(places.each_ref().map(|place| place.latest), latest, "{id}");
            let run = places[0].read(&log, STREAM).unwrap();
            assert_eq!(positions_of(&run), positions, "{id}");
            assert_eq!(runs_of(&run, &Archive::Read), [row], "{id}");
        }
    }

    /// THE LOG HOLDS ALL OF a clone's latest run unless a reset moved a record of it while the clone was gone,
    /// which a hole in the log before the first episodic record of it tells, wherever that run then stands and
    /// whether or not any agent of it ended. One after that is another run's, and so the log lacks nothing.
    #[test]
    fn the_log_holds_all_of_the_latest_run_but_where_a_reset_may_have_moved_some() {
        let moved = || of("Moved", "");
        let a = |event: Event| of_run(event, "a-1", "/work/a");
        let b = || of_run(run_started("b-1", &[]), "b-1", "/work/b");
        let again = || of_run(run_started("a-2", &[]), "a-2", "/work/a");
        let (begun, asked) = (
            || a(of("UnitStarted", "u")),
            || a(of("SpawnRequested", "s")),
        );
        // (the case, what follows the run's start, whether the log holds all of it)
        let rows = [
            ("begun last", vec![begun()], true),
            ("with nothing episodic yet", vec![begun(), b()], true),
            ("followed in another clone", vec![asked(), b()], true),
            (
                "moved, and nothing said",
                vec![begun(), moved(), b()],
                false,
            ),
            ("moved, and gone on", vec![moved(), b(), asked()], false),
            ("another's moved", vec![asked(), moved(), b()], true),
            ("no longer the latest", vec![asked(), again()], false),
        ];
        for (case, after, whole) in rows {
            let log = [vec![a(run_started("a-1", &[]))], after].concat();
            let log = HandBuiltLog::new(STREAM, log);
            let place = find_run(&log, STREAM, "a-1", stands).unwrap().unwrap();
            assert_eq!(place.is_whole(&log, STREAM).unwrap(), whole, "{case}");
        }
    }

    /// THE LATEST RUN IS THE LAST STARTED, whatever its start says: a start that names no run ends
    /// the one before it.
    #[test]
    fn a_run_is_not_the_latest_once_a_start_that_names_none_follows_it() {
        for (last, latest) in [(of("UnitStarted", "u"), true), (unread_start(""), false)] {
            let log = HandBuiltLog::new(STREAM, vec![run_started("r1", &[]), last.clone()]);
            let place = find_run(&log, STREAM, "r1", stands).unwrap().unwrap();
            assert_eq!(place.latest, latest, "{last:?}");
        }
    }

    /// AN OPENED RUN READS AS ITS ROW OF THE LIST DOES: the list folded over the run's own records
    /// is that one row of the list folded over the whole log.
    #[test]
    fn the_list_over_an_opened_run_is_its_row_of_the_whole_list() {
        let log = HandBuiltLog::new(STREAM, a_log_of_runs());
        let whole = log.read_stream_typed(
            STREAM,
            0,
            crate::eventstore::TypeSelection::Except(&PERCEPTION_TYPES),
        );
        let rows = runs_of(&whole.unwrap(), &Archive::Read);
        // (the id, where its row stands in the list, latest first)
        for (id, at) in [("r3", 0), ("r2", 3), ("r1", 4)] {
            let place = find_run(&log, STREAM, id, stands).unwrap().unwrap();
            let run = place.read(&log, STREAM).unwrap();
            assert_eq!(runs_of(&run, &Archive::Read), rows[at..=at], "{id}");
        }
        assert_eq!(rows.len(), 5);
    }

    /// THE COST OF OPENING A RUN is every run's start and the pages the records after its own start
    /// fill: the page that reaches its end is the last, so the runs after it are not read, and a run
    /// of its start alone reads none. Each page is read from the position of a record handed back
    /// already, the first from the start's, since a store may refuse one that no record holds. A run
    /// is read to the same end whichever side of a page's bound its last record falls.
    #[test]
    fn a_run_is_read_in_pages_that_end_where_it_does() {
        // (how many records follow its start, how many events each page read of it hands back)
        let cases = [
            (0, vec![]),
            (1, vec![PAGE]),
            (PAGE - 1, vec![PAGE]),
            (PAGE, vec![PAGE]),
            (PAGE + 1, vec![PAGE, PAGE]),
        ];
        for (records, pages) in cases {
            let mut events = vec![of("UnitStarted", "before"), run_started("r1", &[])];
            events.extend((0..records).map(|_| of("UnitStarted", "u")));
            events.push(run_started("r2", &[]));
            events.extend((0..3 * PAGE).map(|_| of("UnitStarted", "v")));
            let log = HandBuiltLog::new(STREAM, events);
            let store = ReadCountingStore::new(&log);
            let place = find_run(&store, STREAM, "r1", stands).unwrap().unwrap();
            let read = place.read(&store, STREAM).unwrap();
            let own: Vec<u64> = (2..=2 + records as u64).collect();
            assert_eq!(positions_of(&read), own, "{records}");
            let mut reads = vec![
                CountedRead::LogHead,
                CountedRead::Typed {
                    stream: STREAM.to_string(),
                    from: 0,
                    only: true,
                    types: vec![TYPE_RUN_STARTED.to_string()],
                    materialized: 2,
                },
            ];
            reads.extend(pages.iter().enumerate().map(|(page, materialized)| {
                CountedRead::AllPage {
                    from: 2 + (page * PAGE) as u64,
                    max: PAGE,
                    materialized: *materialized,
                }
            }));
            assert_eq!(store.reads(), reads, "{records}");
        }
    }

    /// A RUN IS READ AS FAR AS THE LOG WENT when it was looked for, so the next run, started before
    /// its records are read, is no part of it; and a stream whose name only begins as the run
    /// stream's does adds nothing to the start it was found by.
    #[test]
    fn a_run_holds_nothing_recorded_after_it_was_looked_for_nor_of_another_stream() {
        let mut events = vec![run_started("r1", &[]), of("UnitStarted", "u")];
        let place = find_run(
            &HandBuiltLog::new(STREAM, events.clone()),
            STREAM,
            "r1",
            stands,
        );
        let place = place.unwrap().unwrap();
        events.extend([run_started("r2", &[]), of("UnitStarted", "v")]);
        // (the stream the log holds, the positions read of the run)
        for (stream, read) in [(STREAM, vec![1, 2]), ("run-notes", vec![1])] {
            let log = HandBuiltLog::new(stream, events.clone());
            let run = place.read(&log, STREAM).unwrap();
            assert_eq!(positions_of(&run), read, "{stream}");
        }
    }
}
