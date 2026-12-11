//! PERIPHERY (API / integration) test for spec 143, criterion 1 - THE MOVE LOSES NO ROW - driven
//! from OUTSIDE the store crate, through the surface a caller of `rigger::eventstore` is handed:
//! `Store::archive_episodes` and the `Archived` it answers with.
//!
//! The store's own table compares each file's raw rows with the connection in hand. This file
//! covers the seam that view does not cross: the rows are written the way every writer writes
//! them, through a project's `Namespaced` view of the log, and read back the way the episode
//! archive's readers read them - the archive opened as a store of its own and read through
//! `EventStore::read_stream` under the bare stream name, each project's log through its own
//! `Namespaced` view. So the archive is a store the event interface reads, and its events are the
//! very events the owner's view of the log read before the move, every field of each.

use crate::common;

use common::fixtures::{ev, placed_positions};
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::{Archived, Store};
use rigger::eventstore::{Direction, Event, EventStore, ExpectedRevision, Position};

/// The run stream's bare name, which the archive carries and each project's view reads.
const STREAM: &str = "run";

/// The log as the move finds it: each project's view of its run stream, the owner's events
/// seeded due, and the cuts the table hands the move.
struct Seeded {
    /// The owner's (`alpha`) run stream read through its view before any move.
    alpha: Vec<Event>,
    /// The other project's (`beta`) run stream read through its view before any move.
    beta: Vec<Event>,
    /// The owner's episodic events below the cut, in position order.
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

/// One row of the table: the case, the cut the move is handed and the steps in order.
type Case = (&'static str, fn(&Seeded) -> Position, Vec<Step>);

/// Given a log shared by two projects, when the owner's episodes below a cut are moved, then the
/// archive store reads back exactly the owner's due events under the bare stream name, the
/// owner's view reads the rest and the other project's view reads what it read before; a rerun
/// moves nothing, and a cut at the first due event finds nothing due and makes no file.
#[test]
fn an_archived_episode_reads_back_through_the_event_interface_as_the_owners_view_read_it() {
    use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
    use rigger::progress::TYPE_AGENT_PROGRESS;
    use rigger::run::TYPE_RUN_STARTED;
    use rigger::spawn::TYPE_SPAWN_REQUESTED;

    // (project, type, due) in log order; the cut is the position of SEEDS[CUT_AT].
    const SEEDS: [(&str, &str, bool); 10] = [
        ("alpha", TYPE_RUN_STARTED, false),
        ("alpha", TYPE_SPAWN_REQUESTED, true),
        ("beta", TYPE_SPAWN_REQUESTED, false),
        ("alpha", TYPE_DECISION_MADE, false),
        ("alpha", TYPE_AGENT_PROGRESS, true),
        ("beta", TYPE_GATE_VERDICT, false),
        ("alpha", TYPE_GATE_VERDICT, true),
        ("alpha", TYPE_SPAWN_REQUESTED, false),
        ("alpha", TYPE_AGENT_PROGRESS, false),
        ("beta", TYPE_SPAWN_REQUESTED, false),
    ];
    const CUT_AT: usize = 7;

    let all: fn(&Seeded) -> Archived = |s| Archived {
        moved: s.due.len(),
        due: s.due.len(),
    };
    let zero: fn(&Seeded) -> Archived = |_| Archived { moved: 0, due: 0 };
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

        let mut positions = Vec::new();
        for (i, (project, type_, _)) in SEEDS.iter().enumerate() {
            let appended = (view(project))
                .append(
                    STREAM,
                    ExpectedRevision::Any,
                    &[ev(type_, &format!("{{\"seed\":{i}}}"))],
                )
                .unwrap();
            positions.extend(placed_positions(&appended));
        }
        let alpha = read(&view("alpha")).unwrap();
        let due: Vec<Event> = (SEEDS.iter().zip(&positions))
            .filter(|((_, _, due), _)| *due)
            .map(|(_, p)| alpha.iter().find(|e| e.position == *p).unwrap().clone())
            .collect();
        let s = Seeded {
            beta: read(&view("beta")).unwrap(),
            cut: positions[CUT_AT],
            first_due: due[0].position,
            alpha,
            due,
        };
        assert_eq!(
            (
                s.alpha.len(),
                s.beta.len(),
                s.due.len(),
                s.due[2].position + 1
            ),
            (7, 3, 3, s.cut),
            "{case}: seven owner events, three of them due, the last directly below the cut"
        );

        for (i, (answer, moved)) in steps.into_iter().enumerate() {
            let answered =
                log.archive_episodes(archive.to_str().unwrap(), "alpha", STREAM, cut(&s));
            let archived = (archive.is_file())
                .then(|| read(&Store::open(archive.to_str().unwrap()).unwrap()).unwrap());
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
