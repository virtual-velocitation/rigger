//! Periphery for spec 215, criterion 3 (COUNTED OR CLEARED BY RUN): what `rigger reset` moves, drops
//! and refuses on a record two clones share, through the real compiled binary from EACH of them.
//!
//! The problem: a run is not the stretch of the record from its start to the next one once two clones
//! append to it, so a reset that cuts the record at a place moves the mechanics of a run another
//! clone has at work, and drops its decisions from the graph. `rigger reset --runs` takes the rows of
//! the runs that ended alone, by the run each names; a graph `rigger setup` rebuilds keeps the same
//! decisions; `rigger reset --derived` refuses while any
//! run on the record is live, its driver alive or dead.
//!
//! The two clones here are two git projects of one identity whose `.rigger/events.db` is one file,
//! which the second reaches by a link.
//!
//! NOT OWNED HERE: the move's own report and files on a record from before the stamps
//! (`tests/episodes_archived_periphery.rs`), the three signals a running driver gives
//! (`tests/reset_derived_live_writer_guard_periphery.rs`), and the unit a reset closes
//! (`tests/reset_runs_closes_landed_run_periphery.rs`).

use crate::common;

use common::cli::{
    clone_at, lose_graph, menus_runs_prune, pin_identity, provenance_nodes, read_run_events,
    refusal_line, rigger_file, run_rigger_envs, run_stream_identity, runs_prunable,
    seed_on_the_run, seed_rigger_dir, setup_ok, temp_project, temp_store_project, this_host,
    DriverTraces, LOG_LEFT_AS_IT_STANDS_LINE, NOTHING_TO_DELETE_LINE, SPAWN,
};
use common::episodes::moved;
use common::fixtures::{ev, folds, owned_ids, run_started, stamped};
use rigger::contextgraph::sqlite::Projector;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore, Position};
use rigger::retention::EPISODE_ARCHIVE;

/// Two clones of one project on one record.
struct Clones {
    a: tempfile::TempDir,
    b: tempfile::TempDir,
}

/// Where a run's records say they were made.
#[derive(Clone, Copy)]
enum At {
    /// The first clone.
    A,
    /// The second clone.
    B,
    /// A path of this machine at which nothing stands.
    Gone,
    /// That path on another machine.
    Elsewhere,
}

impl Clones {
    /// The two, their record holding `events`, one append each.
    fn sharing(events: impl FnOnce(&Self) -> Vec<Event>) -> Self {
        let clones = Self {
            a: temp_store_project(),
            b: temp_project(),
        };
        let [a, b] = clones.roots();
        seed_rigger_dir(b);
        std::os::unix::fs::symlink(rigger_file(a, "events.db"), rigger_file(b, "events.db"))
            .unwrap();
        for root in [a, b] {
            pin_identity(root, "one-project");
        }
        for event in events(&clones) {
            seed_on_the_run(a, event);
        }
        clones
    }

    fn roots(&self) -> [&std::path::Path; 2] {
        [self.a.path(), self.b.path()]
    }

    /// The path and the host a record made `at` names.
    fn whose(&self, at: At) -> (String, String) {
        let gone = || {
            let gone = std::path::Path::new(&clone_at(self.a.path()).0).join("gone");
            gone.to_str().unwrap().to_string()
        };
        match at {
            At::A => (clone_at(self.a.path()).0, this_host()),
            At::B => (clone_at(self.b.path()).0, this_host()),
            At::Gone => (gone(), this_host()),
            At::Elsewhere => (gone(), format!("not-{}", this_host())),
        }
    }

    /// `event` as `run` started `at` appended it, or as the project's own where `run` is empty.
    fn of(&self, run: &str, at: At, event: Event) -> Event {
        let (clone, host) = self.whose(at);
        stamped(event, [run, &clone, &host, "orchestrator"])
    }

    /// The start of `run`, made `at`.
    fn start(&self, run: &str, at: At) -> Event {
        self.of(run, at, run_started(run, &[]))
    }

    /// The records of one round of `run` on the one spawn every run here has: its request and its
    /// unit's gate verdict, which are a run's mechanics, and the decision `d-<run>` it recorded.
    fn round(&self, run: &str, at: At) -> [Event; 3] {
        round(run).map(|event| self.of(run, at, event))
    }
}

/// [`Clones::round`] as a rigger from before the stamps recorded it.
fn round(run: &str) -> [Event; 3] {
    let decision = format!(r#"{{"id":"d-{run}","summary":"s","governs":["src/a.rs"]}}"#);
    [
        ev(
            "SpawnRequested",
            &format!(r#"{{"id":"{SPAWN}","unit":"a","stage":"implement","prompt":"go"}}"#),
        ),
        ev("GateVerdict", r#"{"gate":"test","unit":"a","pass":true}"#),
        ev("DecisionMade", &decision),
    ]
}

/// The start of `run` as a rigger from before the stamps recorded it.
fn old_start(run: &str) -> Event {
    ev("RunStarted", &format!(r#"{{"run":"{run}"}}"#))
}

/// The positions of `events`, in log order.
fn positions(events: Vec<Event>) -> Vec<Position> {
    let mut at: Vec<Position> = events.into_iter().map(|e| e.position).collect();
    at.sort();
    at
}

/// WHAT A RESET TAKES: given a record two clones share, when `rigger reset --runs` runs in either of
/// them, then the log gives up the mechanics of the runs that ended, wherever they stand, and of no
/// other; they are in the archive; and the graph drops the decisions of the runs a later run of their
/// own clone followed, keeping every clone's newest run's.
#[test]
fn a_reset_in_either_clone_takes_the_ended_runs_alone() {
    /// A row: the case, the record, the positions that leave the log, and the decisions the graph keeps.
    type Row = (
        &'static str,
        fn(&Clones) -> Vec<Event>,
        &'static [Position],
        &'static [&'static str],
    );
    let rows: [Row; 4] = [
        (
            "both at work, one on its clone's next run",
            |two| {
                let [asked, judged, decided] = two.round("a-1", At::A);
                let [theirs_asked, theirs_judged, theirs_decided] = two.round("b-1", At::B);
                let mut events = vec![
                    two.start("a-1", At::A),
                    two.start("b-1", At::B),
                    asked,
                    theirs_asked,
                    judged,
                    decided,
                    two.start("a-2", At::A),
                    theirs_judged,
                    theirs_decided,
                ];
                events.extend(two.round("a-2", At::A));
                events
            },
            &[3, 5],
            &["d-a-2", "d-b-1"],
        ),
        (
            "a record from before the stamps",
            |_| {
                let mut events = vec![old_start("old")];
                events.extend(round("old"));
                events.push(old_start("newer"));
                events.extend(round("newer"));
                events
            },
            &[2, 3],
            &["d-newer"],
        ),
        (
            "both at work after a run from before the stamps",
            |two| {
                let mut events = vec![old_start("old")];
                events.extend(round("old"));
                events.push(two.start("a-1", At::A));
                events.extend(two.round("a-1", At::A));
                events.push(two.start("b-1", At::B));
                events.extend(two.round("b-1", At::B));
                events
            },
            &[2, 3],
            &["d-a-1", "d-b-1"],
        ),
        (
            "a run whose clone is gone from this machine, and one whose clone is on another",
            |two| {
                let mut events = vec![two.start("gone", At::Gone)];
                events.extend(two.round("gone", At::Gone));
                events.push(two.start("far", At::Elsewhere));
                events.extend(two.round("far", At::Elsewhere));
                events.push(two.start("a-1", At::A));
                events
            },
            &[2, 3],
            &["d-far", "d-gone"],
        ),
    ];
    for (case, events, left, kept) in rows {
        for from in [0, 1] {
            let clones = Clones::sharing(events);
            let root = clones.roots()[from];
            let case = format!("{case}, from clone {from}");
            let log = read_run_events(root);
            let graph = rigger_file(root, "graph.db");
            folds(
                &Projector::open(graph.to_str().unwrap(), &run_stream_identity(root)).unwrap(),
                &log,
            );

            let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &[]);

            assert!(ok, "{case}: the reset succeeds; stderr: {err}");
            let archive =
                Store::open(rigger_file(root, EPISODE_ARCHIVE).to_str().unwrap()).unwrap();
            let archived = archive.read_stream("run", 0, Direction::Forward).unwrap();
            let mut stays = positions(log);
            stays.retain(|at| !left.contains(at));
            assert_eq!(
                (
                    out.lines().next(),
                    positions(archived),
                    positions(read_run_events(root)),
                    provenance_nodes(root),
                ),
                (
                    Some(moved(left.len(), left.len()).as_str()),
                    left.to_vec(),
                    stays,
                    owned_ids(kept),
                ),
                "{case}: the moved line, the archive's rows, the log's and the graph's decisions"
            );
        }
    }
}

/// THE RUNS ARE JUDGED IN THE ORDER THE LOG RECORDED THEM: given a log on which a writer reissued low
/// revisions, so that by revision a clone's newest start stands before the one it followed, when
/// `rigger reset --runs` runs, then it moves the followed run's mechanics and none of the newest's.
#[test]
fn a_reset_judges_a_log_whose_revisions_were_reissued_by_position() {
    let clones = Clones::sharing(|two| {
        let [asked, judged, _] = two.round("a-1", At::A);
        let [asked_next, judged_next, _] = two.round("a-2", At::A);
        let (first, next) = (two.start("a-1", At::A), two.start("a-2", At::A));
        vec![first, asked, judged, next, asked_next, judged_next]
    });
    let root = clones.roots()[0];
    let log = rusqlite::Connection::open(rigger_file(root, "events.db")).unwrap();
    let reissued = "UPDATE events SET revision = -revision;
                    UPDATE events SET revision =
                      (SELECT max(-revision) + min(-revision) FROM events) + revision;";
    log.execute_batch(reissued).unwrap();
    drop(log);

    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &[]);

    assert!(ok, "the reset succeeds; stderr: {err}");
    assert_eq!(out.lines().next(), Some(&*moved(2, 2)));
    assert_eq!(positions(read_run_events(root)), [1, 4, 5, 6]);
}

/// A REBUILD KEEPS WHAT A RESET KEEPS: given a record two clones share, one clone's run followed by its
/// next while the other's records go on after that start, and no reset run, when either clone's graph
/// is lost and `rigger setup` rebuilds it from the record, then it holds the decisions of each
/// clone's newest run and none of the run that was followed, so the reset menu, which counted that
/// run's one decision before, counts nothing after.
#[test]
fn a_graph_rebuilt_in_either_clone_drops_the_followed_runs_decisions_alone() {
    for from in [0, 1] {
        let clones = Clones::sharing(|two| {
            let [.., decided] = two.round("a-1", At::A);
            let [.., theirs_decided] = two.round("b-1", At::B);
            let [.., decided_next] = two.round("a-2", At::A);
            vec![
                two.start("a-1", At::A),
                two.start("b-1", At::B),
                two.start("a-2", At::A),
                theirs_decided,
                decided,
                decided_next,
            ]
        });
        let root = clones.roots()[from];
        let graph = rigger_file(root, "graph.db");
        folds(
            &Projector::open(graph.to_str().unwrap(), &run_stream_identity(root)).unwrap(),
            &read_run_events(root),
        );
        let before = (provenance_nodes(root), menus_runs_prune(root));

        lose_graph(root);
        let out = setup_ok(root, &[]);

        assert_eq!(
            [before, (provenance_nodes(root), menus_runs_prune(root))],
            [
                (owned_ids(&["d-a-1", "d-a-2", "d-b-1"]), runs_prunable(1, 0)),
                (owned_ids(&["d-a-2", "d-b-1"]), runs_prunable(0, 0)),
            ],
            "from clone {from}: the graph and the menu, before and after the rebuild; stdout: {out}"
        );
    }
}

/// WHOSE DRIVER HOLDS A RESET BACK: given a spawn of one clone's run at work, its marker fresh, and a
/// newer run of the other clone, when `rigger reset --runs` runs in the first, then it moves nothing
/// and names the spawn, though another run is the newest on the record; in the other clone, whose own
/// run has no spawn, it moves what is due, which is nothing.
#[test]
fn a_reset_in_a_clone_reads_its_own_runs_spawns() {
    let live = "reset --runs: moved no episode row, since a run is live: 1 in-flight spawn(s) in \
                the current run touched their liveness marker within their wall-clock bound: ";
    for (from, first_line) in [
        (0, format!("{live}{SPAWN} (marker touched ")),
        (1, moved(0, 0)),
    ] {
        let clones = Clones::sharing(|two| {
            let [asked, ..] = two.round("a-1", At::A);
            vec![two.start("a-1", At::A), asked, two.start("b-1", At::B)]
        });
        let root = clones.roots()[from];
        let traces = DriverTraces::left(root, &[("a-1", 0)], None);
        let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &traces.envs(&[]));
        assert!(ok, "from clone {from}: the reset succeeds; stderr: {err}");
        assert!(
            out.starts_with(&first_line),
            "from clone {from}: the first line opens with {first_line:?}; stdout: {out}"
        );
    }
}

/// THE DERIVED RESET REFUSES A LIVE RUN: given a record two clones share, no driver alive, when `rigger
/// reset --derived` runs in either of them, then it refuses while any run on the record that names
/// its clone is live - not done, no later run of its clone started, and its clone not gone - naming
/// each with its clone and host, and touches no row; otherwise, and under `--force-live` always, it
/// goes on. A run from before the stamps is judged by the driver it has, which here is none.
#[test]
fn a_derived_reset_in_either_clone_refuses_while_any_run_is_live() {
    /// A row: the case, the record, and the live runs it names.
    type Row = (
        &'static str,
        fn(&Clones) -> Vec<Event>,
        &'static [(&'static str, At)],
    );
    /// The unit every run here has, started.
    fn begun() -> Event {
        ev("UnitStarted", r#"{"id":"u1","agent":"worker"}"#)
    }
    /// That unit, landed.
    fn landed() -> Event {
        ev("UnitIntegrated", r#"{"id":"u1","commit":"abc"}"#)
    }
    let rows: [Row; 8] = [
        ("no run", |_| vec![], &[]),
        (
            "one of each clone at work",
            |two| {
                vec![
                    two.start("a-1", At::A),
                    two.start("b-1", At::B),
                    two.of("a-1", At::A, begun()),
                    two.of("b-1", At::B, begun()),
                ]
            },
            &[("a-1", At::A), ("b-1", At::B)],
        ),
        (
            "one done, the other's unit of the same name not",
            |two| {
                vec![
                    two.start("a-1", At::A),
                    two.start("b-1", At::B),
                    two.of("a-1", At::A, begun()),
                    two.of("b-1", At::B, begun()),
                    two.of("a-1", At::A, landed()),
                ]
            },
            &[("b-1", At::B)],
        ),
        (
            "both done, one after its clone gave up another",
            |two| {
                vec![
                    two.start("a-1", At::A),
                    two.of("a-1", At::A, begun()),
                    two.start("b-1", At::B),
                    two.start("a-2", At::A),
                    two.of("b-1", At::B, begun()),
                    two.of("a-2", At::A, begun()),
                    two.of("a-2", At::A, landed()),
                    two.of("b-1", At::B, landed()),
                ]
            },
            &[],
        ),
        (
            "one whose clone is gone from this machine",
            |two| vec![two.start("gone", At::Gone)],
            &[],
        ),
        (
            "one whose clone is on another machine",
            |two| vec![two.start("far", At::Elsewhere)],
            &[("far", At::Elsewhere)],
        ),
        (
            "one from before the stamps, not done",
            |_| vec![old_start("old"), begun()],
            &[],
        ),
        (
            "a stamped one after it",
            |two| vec![old_start("old"), begun(), two.start("a-1", At::A)],
            &[("a-1", At::A)],
        ),
    ];
    let compacted = format!("{NOTHING_TO_DELETE_LINE}{LOG_LEFT_AS_IT_STANDS_LINE}");
    for (case, events, live) in rows {
        for from in [0, 1] {
            let clones = Clones::sharing(events);
            let root = clones.roots()[from];
            let case = format!("{case}, from clone {from}");
            let log = positions(read_run_events(root));
            let named: Vec<String> = (live.iter())
                .map(|(run, at)| {
                    let (clone, host) = clones.whose(*at);
                    format!("{run} of the clone {clone} on {host}")
                })
                .collect();
            let refused = (!live.is_empty()).then(|| {
                refusal_line(&format!(
                    "reset --derived: refusing to delete the event log's derived events while the \
                     run is live - {} run(s) on the record are live, each until it is done or its \
                     clone starts another, its driver alive or dead: {}. The delete leaves ",
                    live.len(),
                    named.join(", ")
                ))
            });

            let (out, err, ok) = run_rigger_envs(root, &["reset", "--derived"], &[]);

            let last = err.lines().last().unwrap_or_default();
            let opens = |said: &String| last.starts_with(said.as_str());
            assert_eq!(
                (ok, out.as_str(), refused.as_ref().is_none_or(opens)),
                match &refused {
                    Some(_) => (false, "", true),
                    None => (true, compacted.as_str(), true),
                },
                "{case}: expected {refused:?}; stderr: {err}"
            );
            assert_eq!(positions(read_run_events(root)), log, "{case}: the log");
            let (out, err, ok) =
                run_rigger_envs(root, &["reset", "--derived", "--force-live"], &[]);
            assert_eq!(
                (ok, out),
                (true, compacted.clone()),
                "{case}: forced; {err}"
            );
        }
    }
}
