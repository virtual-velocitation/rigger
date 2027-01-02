//! PERIPHERY (API / integration) test for spec 143, criterion 1 - THE MOVE LOSES NO ROW - driven
//! from OUTSIDE the persistence crate, through the surface a caller of `rigger::eventstore` is handed:
//! `Store::archive_episodes` and the `Archived` it answers with.
//!
//! The store's own table compares each file's raw rows with the connection in hand. This file
//! covers the seam that view does not cross: the rows are written the way every writer writes
//! them, through a project's `Namespaced` view of the log, and read back the way the episode
//! archive's readers read them - the archive opened as they open it and read through
//! `EventStore::read_stream` under the bare stream name, each project's log through its own
//! `Namespaced` view. So the event interface reads the archive, and its events are the
//! very events the owner's view of the log read before the move, every field of each.

use crate::common;

use common::fixtures::seed_episode_rows;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::{open_archive, Archived, Store};
use rigger::eventstore::{Direction, Event, EventStore, Position};

/// The run stream's bare name, which the archive carries and each project's view reads.
const STREAM: &str = "run";

/// The log as the move finds it: each project's view of its run stream, the owner's events
/// seeded due, and the cuts the table hands the move.
struct Seeded {
    /// The owner's (`alpha`) run stream read through its view before any move.
    alpha: Vec<Event>,
    /// The other project's (`beta`) run stream read through its view before any move.
    beta: Vec<Event>,
    /// The owner's episodic events below the cut the table names, in position order.
    due: Vec<Event>,
    /// The position of the owner's episodic event seeded first AT the cut, one above a due one.
    cut: Position,
    /// The position of the first due event: below it the owner holds only a kept event.
    first_due: Position,
}

impl Seeded {
    /// The owner's view less the due events: what its log read answers once they moved.
    fn alpha_kept(&self) -> Vec<Event> {
        (self.alpha.iter())
            .filter(|e| !self.due.contains(e))
            .cloned()
            .collect()
    }
}

/// One step of a row: what the move answers, and whether the files then hold the move
/// (the due events in the archive, the rest in the log) or the log as seeded and no archive.
type Step = (fn(&Seeded) -> Archived, bool);

/// One row of the table: the case, the cut below which the move is handed every position, and the
/// steps in order.
type Case = (&'static str, fn(&Seeded) -> Position, Vec<Step>);

/// Given a log shared by two projects, when the owner's episodes at every position below a cut are
/// moved, then the archive store reads back exactly the owner's due events under the bare stream name, the
/// owner's view reads the rest and the other project's view reads what it read before; a rerun
/// moves nothing, and a cut at the first due event finds nothing due and makes no file.
#[test]
fn an_archived_episode_reads_back_through_the_event_interface_as_the_owners_view_read_it() {
    let all: fn(&Seeded) -> Archived = |s| Archived {
        moved: s.due.len(),
        due: s.due.len(),
        compaction_error: None,
    };
    let zero: fn(&Seeded) -> Archived = |_| Archived::default();
    let cases: [Case; 3] = [
        ("a fresh move", |s| s.cut, vec![(all, true)]),
        (
            "a rerun moves nothing",
            |s| s.cut,
            vec![(all, true), (zero, true)],
        ),
        (
            "a cut at the first due event",
            |s| s.first_due,
            vec![(zero, false)],
        ),
    ];

    for (case, cut, steps) in cases {
        let dir = tempfile::tempdir().unwrap();
        let log = Store::open(dir.path().join("events.db").to_str().unwrap()).unwrap();
        let archive = dir.path().join("episodes.db");
        let view = |project| Namespaced::new(&log, project);
        let read = |store: &dyn EventStore| store.read_stream(STREAM, 0, Direction::Forward);

        let (due_at, seeded_cut) = seed_episode_rows(&log, STREAM);
        let alpha = read(&view("alpha")).unwrap();
        let due: Vec<Event> = (due_at.iter())
            .map(|p| alpha.iter().find(|e| e.position == *p).unwrap().clone())
            .collect();
        let s = Seeded {
            beta: read(&view("beta")).unwrap(),
            cut: seeded_cut,
            first_due: due_at[0],
            alpha,
            due,
        };
        assert_eq!(
            (s.alpha.len(), s.beta.len()),
            (7, 3),
            "{case}: seven owner events and three of the other project's"
        );

        let handed: Vec<Position> = (0..cut(&s)).collect();
        for (i, (answer, moved)) in steps.into_iter().enumerate() {
            let answered =
                log.archive_episodes(archive.to_str().unwrap(), "alpha", STREAM, &handed);
            let archived = (archive.is_file())
                .then(|| read(&*open_archive(archive.to_str().unwrap(), None).unwrap()).unwrap());
            assert_eq!(
                (
                    answered.map_err(|e| e.to_string()),
                    archived,
                    read(&view("alpha")).unwrap(),
                    read(&view("beta")).unwrap(),
                ),
                (
                    Ok(answer(&s)),
                    moved.then(|| s.due.clone()),
                    if moved {
                        s.alpha_kept()
                    } else {
                        s.alpha.clone()
                    },
                    s.beta.clone(),
                ),
                "{case}, step {i}: the answer, the archive read under the bare name, the owner's \
                 view and the other project's view"
            );
        }
    }
}
