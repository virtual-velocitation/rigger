//! The move of a project's record from its local file onto a server (spec 217): the read of the whole
//! record, its log and the episode archive beside it as one ([`record_of`]), and the one walk that
//! checks what a server already holds against it and copies the rest ([`finish`]).
//!
//! A move is only ever finished, never started over: a server holds the start of the record after a
//! move that stopped, nothing before the first and all of it after the last, and each run appends what
//! is missing. Anything else a server holds of the project is another history, which is refused before
//! a record is appended.

use std::collections::BTreeMap;
use std::iter::Peekable;

use rigger_domain::{canary, run};

use crate::eventstore::namespace::Namespaced;
use crate::eventstore::{
    is_derived, Appended, Error, Event, EventStore, ExpectedRevision, Filter, Position, Revision,
    NO_STREAM,
};

/// How many events one read of a log hands over.
const PAGE: usize = 500;

/// The most events, and the most bytes of payload, one append holds: well inside what a server takes
/// in one append, whatever it is set to. A record larger than the bytes alone goes alone.
const BATCH_EVENTS: usize = 500;
const BATCH_BYTES: usize = 512 * 1024;

/// The whole names of the streams `project`'s record is: its runs, its canaries' scores and its
/// critiques. They are named and not found by their prefix, which opens the names of the streams of a
/// project whose id opens with this one's too. A stream added to the project's record is added here:
/// `tests/boundary_audit.rs` fails on a stream name declared that it does not know of.
fn streams_of(project: &str) -> [String; 3] {
    let critiques = Namespaced::critiques_of(project);
    [
        Namespaced::scoped_name(project, run::STREAM),
        Namespaced::scoped_name(project, canary::STREAM),
        Namespaced::scoped_name(&critiques, run::STREAM),
    ]
}

/// `project`'s whole record in `log`, with what a reset moved from it to `archive`, as one: each event
/// once, in the order they were made, the log's copy where both hold a position, as
/// [`merged_by_position`](run::read::merged_by_position) reads the two whole, each named by the stream
/// it has in the log. No event of a derived type is among them: the tree derives those again,
/// and no store takes one. A page of each is held at a time, and of a sealed archive (spec 237) the
/// blocks whose places overlap, never the record.
pub fn record_of<'a>(
    project: &str,
    log: &'a dyn EventStore,
    archive: Option<&'a dyn EventStore>,
) -> impl Iterator<Item = Result<Event, Error>> + 'a {
    let streams = streams_of(project);
    let of_the_project = Filter {
        stream_prefix: Some(Namespaced::prefix_for(project)),
    };
    let mut log = in_order(log, of_the_project).peekable();
    // The archive is this record's alone and names its streams bare.
    let mut archive = (archive.into_iter())
        .flat_map(|archive| in_order(archive, Filter::default()))
        .peekable();
    let project = project.to_string();
    let whole = std::iter::from_fn(move || {
        let (logged, archived) = (place(log.peek()), place(archive.peek()));
        if logged == archived && matches!(logged, Some(Some(_))) {
            archive.next();
        }
        match (logged, archived) {
            (Some(logged), Some(archived)) if logged <= archived => log.next(),
            (Some(_), None) => log.next(),
            _ => archive.next().map(|event| {
                event.map(|mut event| {
                    event.stream = Namespaced::scoped_name(&project, &event.stream);
                    event
                })
            }),
        }
    });
    whole.filter(move |event| {
        event.as_ref().map_or(true, |event| {
            streams.contains(&event.stream) && !is_derived(event)
        })
    })
}

/// Where the next event of a log lies, a failed read ahead of every event; `None` at the log's end.
fn place(next: Option<&Result<Event, Error>>) -> Option<Option<Position>> {
    next.map(|event| event.as_ref().ok().map(|event| event.position))
}

/// Every event `filter` admits of `store`, oldest first, read a page at a time from the last event in
/// hand; a read that fails is the last thing handed.
fn in_order(
    store: &dyn EventStore,
    filter: Filter,
) -> impl Iterator<Item = Result<Event, Error>> + '_ {
    let mut last: Option<Position> = None;
    let mut ended = false;
    let pages = std::iter::from_fn(move || {
        if ended {
            return None;
        }
        let page = store.read_all_page(last.unwrap_or(0), &filter, PAGE);
        let page = page.map(|mut page| {
            // A server's log may open at position 0, and a page from 0 opens with what is there.
            page.retain(|event| last.is_none_or(|last| event.position > last));
            page
        });
        match &page {
            Ok(page) => match page.last() {
                Some(event) => last = Some(event.position),
                None => ended = true,
            },
            Err(_) => ended = true,
        }
        Some(page)
    });
    pages.flat_map(|page| match page {
        Ok(page) => page.into_iter().map(Ok).collect(),
        Err(e) => vec![Err(e)],
    })
}

/// What a finished move did: the records the server held already, and those it copied there.
#[derive(Debug, PartialEq, Eq)]
pub struct Moved {
    pub there: usize,
    pub copied: usize,
}

/// Why a move was not finished.
#[derive(Debug, PartialEq, Eq)]
pub enum Unmoved {
    /// The server holds another history of the project, and nothing was copied: its record number
    /// `at`, counted from 1, is `there`, where the local record holds `here`, whose first difference
    /// from it is in what the second names ([`differs_in`]), or nothing.
    Another {
        at: usize,
        there: Box<Event>,
        here: Option<(Box<Event>, &'static str)>,
    },
    /// A read or an append failed, for this reason. What was copied before it stays, and running the
    /// move again goes on from there.
    Fault(String),
}

impl From<Error> for Unmoved {
    fn from(e: Error) -> Self {
        Unmoved::Fault(e.to_string())
    }
}

/// Finish the move of the record `local` onto the server that holds `held` of it: check that what is
/// there is the start of `local`, then append the rest through `copy`, in order, each append of one
/// stream's events and pinned to the revision that stream ends at there, so that a record another
/// writer put there meanwhile stops the move. A server that holds the whole of `local` and more after
/// it holds a finished copy that was recorded on since; one that holds anything beside an empty
/// `local` holds another history.
pub fn finish(
    local: impl Iterator<Item = Result<Event, Error>>,
    held: impl Iterator<Item = Result<Event, Error>>,
    mut copy: impl FnMut(&str, ExpectedRevision, &[Event]) -> Result<Appended, Error>,
) -> Result<Moved, Unmoved> {
    let mut local = local.peekable();
    let mut ends: BTreeMap<String, Revision> = BTreeMap::new();
    let mut done = Moved {
        there: 0,
        copied: 0,
    };
    for there in held {
        let there = there?;
        let another = match local.next().transpose()? {
            Some(here) => differs_in(&here, &there).map(|what| Some((Box::new(here), what))),
            None if done.there > 0 => break,
            None => Some(None),
        };
        if let Some(here) = another {
            return Err(Unmoved::Another {
                at: done.there + 1,
                there: Box::new(there),
                here,
            });
        }
        ends.insert(there.stream, there.revision);
        done.there += 1;
    }
    loop {
        let batch = next_append(&mut local)?;
        let Some(first) = batch.first() else {
            return Ok(done);
        };
        let end = ends.entry(first.stream.clone()).or_insert(NO_STREAM);
        copy(&first.stream, ExpectedRevision::after(*end), &batch)?;
        *end += batch.len() as Revision;
        done.copied += batch.len();
    }
}

/// The first thing a record keeps through a move that `here` and `there` differ in; `None` where
/// `there` is `here`, copied. Its id is not among them, since a server takes no id that is not a UUID.
fn differs_in(here: &Event, there: &Event) -> Option<&'static str> {
    let same = [
        ("stream", here.stream == there.stream),
        ("type", here.type_ == there.type_),
        ("data", here.data == there.data),
        ("metadata", here.meta == there.meta),
        ("valid-from time", here.valid_from == there.valid_from),
        ("recorded time", here.recorded_at == there.recorded_at),
    ];
    let differs = same.into_iter().find(|(_, same)| !same);
    differs.map(|(what, _)| what)
}

/// The next events of `local` one append holds, none at its end: events of one stream in a row, as
/// many as [`BATCH_EVENTS`] and [`BATCH_BYTES`] allow and at least one.
fn next_append(
    local: &mut Peekable<impl Iterator<Item = Result<Event, Error>>>,
) -> Result<Vec<Event>, Error> {
    let mut batch: Vec<Event> = Vec::new();
    let mut bytes = 0;
    while let Some(next) = local.next_if(|next| {
        let (Some(first), Ok(next)) = (batch.first(), next) else {
            return true;
        };
        next.stream == first.stream
            && batch.len() < BATCH_EVENTS
            && bytes + next.data.len() <= BATCH_BYTES
    }) {
        let next = next?;
        bytes += next.data.len();
        batch.push(next);
    }
    Ok(batch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstore::{kurrentdb, sqlite, Position};
    use crate::test_support::{at, drop_the_log, with_kurrentdb, HandBuiltLog};
    use rigger_domain::contextgraph::TYPE_CODE_ENTITY_EXTRACTED;

    /// The project whose record is read and moved.
    const PROJECT: &str = "p";

    /// The names its three streams have in a log.
    const RUN: &str = "proj-p-run";
    const CANARY: &str = "proj-p-canary";
    const CRITIQUE: &str = "proj-p-critique-run";

    /// A `type_` event of `stream` at `position`, which became true a second before it was recorded.
    fn placed(position: Position, stream: &str, type_: &str) -> Event {
        let mut event = Event::new(type_, format!("{{\"at\":{position}}}").into_bytes())
            .with_meta("run_id", "r-1")
            .with_valid_from(at(1_000 + position))
            .appended_at(stream, position);
        event.recorded_at = at(1_001 + position);
        event
    }

    /// `events` as a whole record is compared: each by its place, its stream and its type.
    fn told(events: impl Iterator<Item = Result<Event, Error>>) -> Vec<(Position, String, String)> {
        let told = |e: Event| (e.position, e.stream, e.type_);
        events.map(|e| told(e.unwrap())).collect()
    }

    /// THE WHOLE RECORD, READ AS ONE: given a log and the archive beside it, when the project's record
    /// is read, then it is each event of the project's own three streams in either, once, in the order
    /// they were made, the archive's under the names the log has for them; and no event of another
    /// project, one whose id opens with this one's included, nor of a derived type. Read a page at a
    /// time, it is what [`run::read::merged_by_position`] makes of the same rows whole.
    #[test]
    fn a_record_is_its_log_and_its_archive_read_as_one_in_the_order_it_was_made() {
        type Rows<'a> = &'a [(Position, &'a str, &'a str)];
        let cases: [(&str, Rows, Option<Rows>, Rows); 6] = [
            ("nothing", &[], None, &[]),
            (
                "a log whose first event is at position 0",
                &[(0, RUN, "A")],
                None,
                &[(0, RUN, "A")],
            ),
            (
                "each stream of the project's, and no other's",
                &[
                    (1, RUN, "A"),
                    (2, "proj-p-b-run", "B"),
                    (3, CANARY, "C"),
                    (4, "proj-p-run-of-another", "D"),
                    (5, CRITIQUE, "E"),
                    (6, "proj-q-run", "F"),
                    (7, "run", "G"),
                ],
                None,
                &[(1, RUN, "A"), (3, CANARY, "C"), (5, CRITIQUE, "E")],
            ),
            (
                "an archive's rows between the log's, before its first and past its last",
                &[(3, RUN, "C"), (4, CANARY, "D"), (7, RUN, "G")],
                Some(&[
                    (1, "run", "A"),
                    (2, "run", "B"),
                    (5, "run", "E"),
                    (9, "run", "I"),
                ]),
                &[
                    (1, RUN, "A"),
                    (2, RUN, "B"),
                    (3, RUN, "C"),
                    (4, CANARY, "D"),
                    (5, RUN, "E"),
                    (7, RUN, "G"),
                    (9, RUN, "I"),
                ],
            ),
            (
                "a row both hold is the log's",
                &[(1, RUN, "log"), (2, RUN, "log")],
                Some(&[(1, "run", "archive"), (2, "run", "archive")]),
                &[(1, RUN, "log"), (2, RUN, "log")],
            ),
            (
                "derived rows of either are left out",
                &[(1, RUN, TYPE_CODE_ENTITY_EXTRACTED), (3, RUN, "C")],
                Some(&[(2, "run", TYPE_CODE_ENTITY_EXTRACTED), (4, "run", "D")]),
                &[(3, RUN, "C"), (4, RUN, "D")],
            ),
        ];
        let pages = |rows: Rows| {
            HandBuiltLog::placed(rows.iter().map(|&(p, s, t)| placed(p, s, t)).collect())
        };
        for (case, log, archive, record) in cases {
            let named = |rows: Rows, name: fn(&str) -> String| -> Vec<Event> {
                let of = |&(p, s, t): &(Position, &str, &str)| placed(p, &name(s), t);
                rows.iter().map(of).collect()
            };
            let mut merged = run::read::merged_by_position(
                named(log, str::to_string),
                named(archive.unwrap_or_default(), |s| {
                    Namespaced::scoped_name(PROJECT, s)
                }),
            );
            merged.retain(|e| [RUN, CANARY, CRITIQUE].contains(&&*e.stream) && !is_derived(e));
            let (log, archive) = (pages(log), archive.map(pages));
            let archive = archive.as_ref().map(|archive| archive as &dyn EventStore);
            let read = told(record_of(PROJECT, &log, archive));
            let whole: Vec<_> = (record.iter())
                .map(|&(p, s, t)| (p, s.to_string(), t.to_string()))
                .collect();
            assert_eq!(read, whole, "{case}");
            assert_eq!(
                read,
                told(merged.into_iter().map(Ok)),
                "{case}, merged whole"
            );
        }
    }

    /// A READ THAT FAILS IS TOLD: given a log or an archive a read of which fails, when the record is
    /// read, then the failure is handed over, wherever the other log stands, and never a shorter record.
    #[test]
    fn a_read_of_the_log_or_the_archive_that_fails_is_handed_over() {
        let log = HandBuiltLog::placed(vec![placed(1, RUN, "A"), placed(2, RUN, "B")]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let fails = sqlite::Store::open(path.to_str().unwrap()).unwrap();
        drop_the_log(&path);
        let cases: [(&str, &dyn EventStore, Option<&dyn EventStore>); 3] = [
            ("the log", &fails, None),
            ("the log, beside an archive", &fails, Some(&log)),
            ("the archive", &log, Some(&fails)),
        ];
        for (case, log, archive) in cases {
            let failed = record_of(PROJECT, log, archive).find_map(Result::err);
            let why = failed.map(|e| e.to_string()).unwrap_or_default();
            assert!(why.contains("no such table: events"), "{case}: {why:?}");
        }
    }

    /// A RECORD LONGER THAN A PAGE: one event short of two pages, two whole pages and one past them
    /// are each read whole, each event once.
    #[test]
    fn a_record_of_many_pages_is_read_whole_and_each_event_once() {
        for length in [2 * PAGE as u64 - 1, 2 * PAGE as u64, 2 * PAGE as u64 + 1] {
            let log = HandBuiltLog::placed((0..length).map(|p| placed(p, RUN, "A")).collect());
            let read: Vec<Position> = record_of(PROJECT, &log, None)
                .map(|event| event.unwrap().position)
                .collect();
            assert_eq!(read, (0..length).collect::<Vec<_>>(), "{length} events");
        }
    }

    /// What a move handed the server, each append as its stream, what it expected and its events'
    /// types.
    type Appends = Vec<(String, ExpectedRevision, Vec<String>)>;

    /// An event a read hands over, or why it failed.
    type Read = Result<Event, &'static str>;

    /// Finish the move of `local` onto a server holding `held`, the append after `fails_at` of them
    /// failing: what came of it, and what was appended.
    fn finished(
        local: &[Read],
        held: &[Read],
        fails_at: Option<usize>,
    ) -> (Result<Moved, Unmoved>, Appends) {
        let events = |of: &[Read]| {
            let read = |e: &Read| e.clone().map_err(|e| Error::Backend(e.into()));
            of.iter().map(read).collect::<Vec<_>>().into_iter()
        };
        let mut appends = Appends::new();
        let done = finish(events(local), events(held), |stream, expected, batch| {
            if fails_at == Some(appends.len()) {
                return Err(Error::Backend("the append failed".into()));
            }
            let types = batch.iter().map(|e| e.type_.clone()).collect();
            appends.push((stream.to_string(), expected, types));
            Ok(Appended::default())
        });
        (done, appends)
    }

    /// `events` as the server that holds them hands them back, each at a place and under an id of its
    /// own, the revisions of each stream from 0.
    fn as_held(events: &[Event]) -> Vec<Read> {
        let mut revisions: BTreeMap<String, Revision> = BTreeMap::new();
        let on_the_server = |event: &Event| {
            let next = revisions.entry(event.stream.clone()).or_insert(0);
            let mut held = event.clone();
            (held.revision, held.position) = (*next, event.position * 100);
            held.id = format!("there-{}", event.position);
            *next += 1;
            Ok(held)
        };
        events.iter().map(on_the_server).collect()
    }

    /// A MOVE COPIES WHAT IS MISSING, AND THE REST IS THERE: given a server that holds none of the
    /// record, its start, or all of it with or without newer records, when the move is finished, then
    /// what is missing alone is appended, in order, each append one stream's and pinned to where that
    /// stream ends there.
    #[test]
    fn a_move_appends_what_the_server_lacks_each_pinned_to_where_its_stream_ends() {
        use ExpectedRevision::{Exact, NoStream};
        let record: Vec<Event> = [RUN, RUN, CANARY, RUN, CANARY, CRITIQUE]
            .iter()
            .zip(1..)
            .map(|(stream, at)| placed(at, stream, &format!("T{at}")))
            .collect();
        let newer = placed(7, RUN, "newer");
        type Appended<'a> = &'a [(&'a str, ExpectedRevision, &'a [&'a str])];
        let cases: [(usize, Appended); 5] = [
            (
                0,
                &[
                    (RUN, NoStream, &["T1", "T2"]),
                    (CANARY, NoStream, &["T3"]),
                    (RUN, Exact(1), &["T4"]),
                    (CANARY, Exact(0), &["T5"]),
                    (CRITIQUE, NoStream, &["T6"]),
                ],
            ),
            (
                1,
                &[
                    (RUN, Exact(0), &["T2"]),
                    (CANARY, NoStream, &["T3"]),
                    (RUN, Exact(1), &["T4"]),
                    (CANARY, Exact(0), &["T5"]),
                    (CRITIQUE, NoStream, &["T6"]),
                ],
            ),
            (
                4,
                &[(CANARY, Exact(0), &["T5"]), (CRITIQUE, NoStream, &["T6"])],
            ),
            (6, &[]),
            (7, &[]),
        ];
        let local: Vec<_> = record.iter().cloned().map(Ok).collect();
        let grown: Vec<Event> = record.iter().cloned().chain([newer]).collect();
        for (held, expected) in cases {
            let (done, appends) = finished(&local, &as_held(&grown[..held]), None);
            let there = held.min(record.len());
            let copied = record.len() - there;
            assert_eq!(done, Ok(Moved { there, copied }), "{held} held");
            let expected: Appends = (expected.iter())
                .map(|(stream, at, types)| {
                    let types = types.iter().map(|t| t.to_string()).collect();
                    (stream.to_string(), *at, types)
                })
                .collect();
            assert_eq!(appends, expected, "{held} held");
        }
        assert_eq!(
            finished(&[], &[], None),
            (
                Ok(Moved {
                    there: 0,
                    copied: 0
                }),
                vec![]
            ),
            "an empty record"
        );
    }

    /// ANOTHER HISTORY IS TOLD FROM THE START OF THIS ONE: given a server whose records differ from the
    /// local record's start in any one thing a record keeps, or that holds any where the local record
    /// is empty, when the move is asked for, then it names the first record they differ in and that
    /// thing, and appends nothing.
    #[test]
    fn a_record_that_differs_in_anything_it_keeps_is_another_history() {
        let (first, second) = (placed(1, RUN, "T1"), placed(2, RUN, "T2"));
        type Change = fn(&mut Event);
        let changes: [(&str, Change); 6] = [
            ("stream", |e| e.stream = CANARY.into()),
            ("type", |e| e.type_ = "other".into()),
            ("data", |e| e.data.push(b' ')),
            ("metadata", |e| {
                e.meta.insert("host".into(), "h".into());
            }),
            ("valid-from time", |e| {
                e.valid_from += std::time::Duration::from_nanos(1)
            }),
            ("recorded time", |e| {
                e.recorded_at += std::time::Duration::from_nanos(1)
            }),
        ];
        let local = [
            Ok(first.clone()),
            Ok(second.clone()),
            Ok(placed(3, RUN, "T3")),
        ];
        for (what, change) in changes {
            let mut other = second.clone();
            change(&mut other);
            let held = as_held(&[first.clone(), other]);
            let another = Unmoved::Another {
                at: 2,
                there: Box::new(held[1].clone().unwrap()),
                here: Some((Box::new(second.clone()), what)),
            };
            assert_eq!(
                finished(&local, &held, None),
                (Err(another), vec![]),
                "{what}"
            );
        }
        let held = as_held(&[first]);
        let another = Unmoved::Another {
            at: 1,
            there: Box::new(held[0].clone().unwrap()),
            here: None,
        };
        assert_eq!(
            finished(&[], &held, None),
            (Err(another), vec![]),
            "an empty record"
        );
    }

    /// A FAULT ENDS THE MOVE WHERE IT STANDS: a read of the server that fails, before anything is
    /// appended; a read of the local record or an append that fails, with nothing after it appended.
    #[test]
    fn a_fault_of_either_side_ends_the_move_with_nothing_appended_after_it() {
        const GONE: &str = "the read failed";
        const REFUSED: &str = "the append failed";
        /// The local record, what the server holds, the appends before the one that fails, why the
        /// move ended and how many appends it had made.
        type Fault<'a> = (&'a [Read], &'a [Read], Option<usize>, &'a str, usize);
        let events = [placed(1, RUN, "T1"), placed(2, CANARY, "T2")];
        let (whole, first) = (events.clone().map(Ok), [Ok(events[0].clone()), Err(GONE)]);
        let held = as_held(&events[..1]);
        let cases: [(&str, Fault); 5] = [
            ("the server's read", (&whole, &[Err(GONE)], None, GONE, 0)),
            (
                "the local read, compared",
                (&[Err(GONE)], &held, None, GONE, 0),
            ),
            ("the local read, copied", (&first, &[], None, GONE, 0)),
            ("the first append", (&whole, &[], Some(0), REFUSED, 0)),
            ("the second append", (&whole, &[], Some(1), REFUSED, 1)),
        ];
        for (case, (local, held, fails_at, why, appended)) in cases {
            let (done, appends) = finished(local, held, fails_at);
            let fault = Unmoved::Fault(format!("event store: {why}"));
            assert_eq!((done, appends.len()), (Err(fault), appended), "{case}");
        }
    }

    /// AN APPEND THE SERVER TAKES: a run of one stream's records is cut where the next would make it
    /// more than [`BATCH_EVENTS`] of them or their payloads more than [`BATCH_BYTES`] together, and a
    /// record larger than that alone goes alone.
    #[test]
    fn an_append_holds_no_more_records_and_no_more_bytes_than_its_bounds() {
        let sized = |bytes: usize| {
            let mut event = placed(1, RUN, "A");
            event.data = vec![b' '; bytes];
            Ok(event)
        };
        let (half, whole) = (BATCH_BYTES / 2, BATCH_BYTES);
        let cases: [(&str, Vec<usize>, &[usize]); 6] = [
            ("as many as fit", vec![1; BATCH_EVENTS], &[BATCH_EVENTS]),
            ("one more", vec![1; BATCH_EVENTS + 1], &[BATCH_EVENTS, 1]),
            ("as large as fits", vec![half, half], &[2]),
            ("a byte more", vec![half, half + 1], &[1, 1]),
            ("one as large as fits", vec![1, whole, 1], &[1, 1, 1]),
            ("one larger", vec![1, whole + 1, 1, 1], &[1, 1, 2]),
        ];
        for (case, sizes, appends) in cases {
            let local: Vec<_> = sizes.into_iter().map(sized).collect();
            let (_, appended) = finished(&local, &[], None);
            let lengths: Vec<usize> = appended.iter().map(|(_, _, types)| types.len()).collect();
            assert_eq!(lengths, appends, "{case}");
        }
    }

    /// STOPPED PARTWAY, ON A SERVER: given a record of more than two pages, one of its events larger
    /// than any message a client takes by default, when its move to a server stops at two of its
    /// appends and is run again after each, then the server holds the record whole, each event once and
    /// as it was, and every run of it is told how much was there.
    #[test]
    fn a_move_a_server_saw_stop_twice_ends_with_the_whole_record_once() {
        let length = 2 * PAGE + 1;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.db");
        let log = sqlite::Store::open(path.to_str().unwrap()).unwrap();
        for n in 0..length {
            let stream = if n % 400 == 399 { CANARY } else { RUN };
            let mut event = placed(n as Position, stream, "A");
            if n == 700 {
                event.data = vec![b'x'; 5 << 20];
            }
            log.append(stream, ExpectedRevision::Any, &[event]).unwrap();
        }
        let kept = |record: &mut dyn Iterator<Item = Result<Event, Error>>| -> Vec<_> {
            let kept = |e: Event| {
                (
                    e.stream,
                    e.type_,
                    e.data,
                    e.meta,
                    e.valid_from,
                    e.recorded_at,
                )
            };
            record.map(|e| kept(e.unwrap())).collect()
        };
        let whole = kept(&mut record_of(PROJECT, &log, None));
        with_kurrentdb(|conn| {
            let server = kurrentdb::Store::open(conn).unwrap();
            let mut there = 0;
            for stops_after in [Some(1), Some(2), None] {
                let mut appends = 0;
                let done = finish(
                    record_of(PROJECT, &log, None),
                    record_of(PROJECT, &server, None),
                    |stream, expected, batch| {
                        if Some(appends) == stops_after {
                            return Err(Error::Backend("stopped".into()));
                        }
                        appends += 1;
                        server.append_as_recorded(stream, expected, batch)
                    },
                );
                let held = kept(&mut record_of(PROJECT, &server, None));
                assert!(
                    held[..] == whole[..held.len()],
                    "{stops_after:?}: in order, as it was"
                );
                let ended = match stops_after {
                    Some(_) => Err(Unmoved::Fault("event store: stopped".into())),
                    None => Ok(Moved {
                        there,
                        copied: length - there,
                    }),
                };
                assert_eq!(done, ended, "{stops_after:?}");
                assert_eq!(appends > 0, held.len() > there, "{stops_after:?}");
                there = held.len();
            }
            assert_eq!(there, length);
        });
    }
}
