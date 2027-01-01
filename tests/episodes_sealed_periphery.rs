//! `rigger reset --runs` seals the ended runs' mechanics into compressed blocks (spec 237), and every
//! reader of them answers as before.
//!
//! The problem: `.rigger/episodes.db` held a row for each record it took from the log, so an agent's
//! start, which repeats most of an earlier one, was held whole each time and the file grew with every
//! run. These drive the COMPILED binary over a git project whose runs are landed on `main`, one run
//! at a time and a reset after each ([`Ran`]), and ask it what it says of the ended runs before and
//! after; then they stop a reset at each place it can stop, damage the blocks, and stand an archive
//! from before the blocks, and one from a rigger to come, beside the log.
//!
//! NOT OWNED HERE: the lines a reset prints and the rows it picks (`tests/episodes_archived_periphery.rs`);
//! an archive that is not the log's (`tests/archive_not_the_logs_periphery.rs`); the move onto a server
//! (`tests/record_moves_onto_a_server_periphery.rs`); and the blocks by themselves, whose tests stand
//! beside them in the persistence crate.

use crate::common;
use crate::console_page::{dash_over, json_at};

use common::cli::{
    clone_at, failure_line, hold_step_lock, read_run_events, real_result_body, refusal_line,
    rigger_command, rigger_db, rigger_file, run_rigger_envs, this_host, with_run_store,
    write_scaffold, WorkflowFixture, REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::episodes::{archived, move_the_archive_aside, moved, unseal, LIVE};
use common::fixtures::{
    commit_definitions, ev, ev_value, git_ok_with_identity, git_out, positions_of, prose, stamped,
    temp_git_project_with_commit, unreadable_archive, wait_until_for, write_file, OwnedChild,
};
use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
use rigger::eventstore::blocks::{blocks, seal, Block};
use rigger::eventstore::{Event, ExpectedRevision, Position};
use rigger::ledger::{TYPE_DAG_RECORDED, TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED};
use rigger::retention::{EPISODE_ARCHIVE, EPISODIC_TYPES};
use rigger::run::{RunStarted, STREAM};
use rigger::spawn::{TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rusqlite::types::Value as Cell;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The run whose plan holds a piece that never landed, so it is not done: only its plan says so, and
/// a reset moves that.
const UNDONE: &str = "r02";

/// The id of the run `n`, from 1 on.
fn run_id(n: u64) -> String {
    format!("r{n:02}")
}

/// How many records a move takes of each run [`records_of`] makes.
const DUE_OF_A_RUN: usize = 5;

/// What the agent of attempt `attempt` of the run `n` is started with: 76 KB that the same attempt of
/// every run is given, and 4 KB that no other start holds.
fn prompt(n: u64, attempt: u64) -> String {
    let shared = (1000 * attempt..).take(76);
    let own = (10_000 + 100 * n + 10 * attempt..).take(4);
    shared.chain(own).map(prose).collect()
}

/// The records of the run `n` on `main`, which was at `start` when it began: its one piece was tried
/// twice, the gate refusing the first, and landed `work`. Each is as the clone at `root` recorded it.
fn records_of(n: u64, root: &Path, start: &str, work: &str) -> Vec<Event> {
    let run = run_id(n);
    let started = RunStarted {
        run: run.clone(),
        spec: format!("specs/{run}.md"),
        base: "main".to_string(),
        base_tip: start.to_string(),
        ..Default::default()
    };
    let planned = match run == UNDONE {
        true => json!(["solo", "late"]),
        false => json!(["solo"]),
    };
    let mut events = vec![
        started.to_event().unwrap(),
        ev_value(TYPE_DAG_RECORDED, json!({"units": planned})),
        ev_value(TYPE_UNIT_STARTED, json!({"id": "solo", "agent": "worker"})),
    ];
    for attempt in [0, 1] {
        let id = format!("{run}/solo/worker#{attempt}");
        let asked = json!({
            "id": id, "unit": "solo", "stage": "solo", "agent": "worker",
            "prompt": prompt(n, attempt), "max_wall_clock": 300,
        });
        let verdict = json!({"gate": "ok", "unit": "solo", "pass": attempt == 1});
        events.extend([
            ev_value(TYPE_SPAWN_REQUESTED, asked),
            ev(TYPE_SPAWN_RESULT, &real_result_body(&id)),
            ev_value(TYPE_GATE_VERDICT, verdict),
        ]);
    }
    let landed = json!({"id": "solo", "commit": work});
    events.push(ev_value(TYPE_UNIT_INTEGRATED, landed));
    events.into_iter().map(|e| by(root, &run, e)).collect()
}

/// `event` as the clone at `root` recorded it in the run `run`.
fn by(root: &Path, run: &str, event: Event) -> Event {
    stamped(event, [run, &clone_at(root).0, &this_host(), "engine"])
}

/// Append `events` to `root`'s run stream.
fn append(root: &Path, events: &[Event]) {
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, events).unwrap();
    });
}

/// A git project on `main` that recorded runs, each ended by the next one's start, whose log is taken
/// back and goes on a run at a time ([`Ran::begins_again`], [`Ran::goes_on_to`]).
struct Ran {
    project: tempfile::TempDir,
    /// The `XDG_STATE_HOME` the commands run under, which no driver is registered in.
    state: tempfile::TempDir,
    /// Every record of its log, all runs recorded.
    whole: Vec<Event>,
}

impl Ran {
    /// A project that recorded the runs 1 to `runs`.
    fn of(runs: u64) -> Self {
        let project = temp_git_project_with_commit();
        let root = project.path();
        let WorkflowFixture { worker, body } = REVIEWLESS_GIT_UNIT_WORKFLOW;
        write_scaffold(root, &[("worker", worker)], body);
        commit_definitions(root);
        git_ok_with_identity(root, &["branch", "-M", "main"]);
        let start = git_out(root, &["rev-parse", "HEAD"]);
        write_file(&root.join("work"), b"work");
        git_ok_with_identity(root, &["add", "work"]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "work"]);
        let work = git_out(root, &["rev-parse", "HEAD"]);
        let events = (1..=runs).flat_map(|n| records_of(n, root, &start, &work));
        append(root, &events.collect::<Vec<_>>());
        let whole = read_run_events(root);
        let state = tempfile::tempdir().unwrap();
        Ran {
            project,
            state,
            whole,
        }
    }

    fn root(&self) -> &Path {
        self.project.path()
    }

    fn archive(&self) -> PathBuf {
        rigger_file(self.root(), EPISODE_ARCHIVE)
    }

    /// Take every record off the log, each kept beside it for [`Ran::goes_on_to`].
    fn begins_again(&self) {
        let back = "CREATE TABLE later AS SELECT * FROM events; DELETE FROM events;";
        (rigger_db(self.root(), "events.db").execute_batch(back)).unwrap();
    }

    /// Put the records of the run `n` on the log, in the places they had.
    fn goes_on_to(&self, n: u64) {
        let its = self.whole.iter().filter(|e| e.meta["run_id"] == run_id(n));
        let its = positions_of(&its.cloned().collect::<Vec<_>>());
        let (first, last) = (its[0] as i64, its[its.len() - 1] as i64);
        let sql = "INSERT INTO events SELECT * FROM later WHERE position BETWEEN ?1 AND ?2";
        let log = rigger_db(self.root(), "events.db");
        assert_eq!(log.execute(sql, [first, last]).unwrap(), its.len());
    }

    /// `rigger <args>` in the project: its stdout, or the line it failed with.
    fn rigger(&self, args: &[&str]) -> Result<String, String> {
        let envs = [("XDG_STATE_HOME", self.state.path().to_str().unwrap())];
        let (out, err, ok) = run_rigger_envs(self.root(), args, &envs);
        failure_line(ok, &err).map_or(Ok(out), Err)
    }

    /// The first line `rigger reset --runs` prints, or the line it failed with.
    fn reset(&self) -> Result<String, String> {
        let said = self.rigger(&["reset", "--runs"])?;
        Ok(said.lines().next().unwrap_or_default().to_string())
    }

    /// Run a reset, which moves `due` rows, all there are.
    fn reset_moves(&self, due: usize) {
        assert_eq!(self.reset(), Ok(moved(due, due)));
    }

    /// What the dash answers each request of `targets` with, and what it says there of the archive.
    fn dash_at(&self, targets: &[&str]) -> Vec<(Value, Value)> {
        let (_dash, served) = dash_over(self.root(), self.state.path());
        let answer = |target: &&str| {
            let mut answer = json_at(&served, target);
            let archive = answer.as_object_mut().unwrap().remove("archive");
            (answer, archive.expect("the state of the archive"))
        };
        targets.iter().map(answer).collect()
    }

    /// The console's list of runs, and what it says there of the archive.
    fn list(&self) -> (Value, Value) {
        self.dash_at(&["/api/console/runs"]).remove(0)
    }

    /// The account of the run `run` opened from that list, and what it says there of the archive.
    fn opened(&self, run: &str) -> (Value, Value) {
        let account = format!("/api/console/run/account?id={run}");
        self.dash_at(&[&account]).remove(0)
    }

    /// What a person reads of the ended runs: the stats of every run, the replay of the run `run`, the
    /// console's list of runs and that run opened from it, its account, story and feed. The console says
    /// the archive is `archive`.
    fn answers(&self, run: &str, archive: &str) -> Vec<Value> {
        let stats = self.rigger(&["stats", "--all"]).unwrap();
        let replay = self.rigger(&["replay", run, "--against", "HEAD"]).unwrap();
        let of_the_run = |part| format!("/api/console/run{part}?id={run}");
        let opened = ["", "/account", "/story", "/feed"].map(of_the_run);
        let mut targets = vec!["/api/console/runs"];
        targets.extend(opened.iter().map(String::as_str));
        let mut answers = vec![json!(stats), json!(replay)];
        for (target, (answer, state)) in targets.iter().zip(self.dash_at(&targets)) {
            assert_eq!(state, json!({"state": archive}), "{target}");
            answers.push(answer);
        }
        answers
    }

    /// The runs whose landing a look of `rigger watch` records, its records then taken back.
    fn landings(&self) -> Vec<String> {
        self.rigger(&["watch", "--once"]).unwrap();
        let mut events = read_run_events(self.root());
        events.retain(|e| e.type_ == TYPE_DECISION_MADE);
        let taken_back = "DELETE FROM events WHERE type = ?1";
        (rigger_db(self.root(), "events.db").execute(taken_back, [TYPE_DECISION_MADE])).unwrap();
        let run = |e: &Event| {
            let said: Value = e.decode().unwrap();
            said["landed"]["run"].as_str().unwrap().to_string()
        };
        events.iter().map(run).collect()
    }

    /// The entries of the archive's blocks of starts, and of its others.
    fn blocks(&self) -> (Vec<Block>, Vec<Block>) {
        let all = blocks(&rigger_db(self.root(), EPISODE_ARCHIVE)).unwrap();
        let of_starts = |block: &Block| block.types.contains(TYPE_SPAWN_REQUESTED);
        all.into_iter().partition(of_starts)
    }

    /// Every block and every sealed place as the archive's file holds them.
    fn as_stored(&self) -> Vec<Vec<Cell>> {
        let archive = rigger_db(self.root(), EPISODE_ARCHIVE);
        let rows = |table: &str| -> Vec<Vec<Cell>> {
            let sql = format!("SELECT * FROM {table} ORDER BY 1");
            let mut stmt = archive.prepare(&sql).unwrap();
            let columns = stmt.column_count();
            let rows = stmt.query_map([], |r| (0..columns).map(|c| r.get(c)).collect());
            rows.unwrap().collect::<Result<_, _>>().unwrap()
        };
        [rows("blocks"), rows("sealed")].concat()
    }

    /// The places of the log's records, and those of the archive's.
    fn places(&self) -> (Vec<Position>, Vec<Position>) {
        let logged = positions_of(&read_run_events(self.root()));
        (logged, positions_of(&archived(self.root())))
    }

    /// The places of the records of the runs 1 to `recorded`: of those a reset keeps on the log once the
    /// runs 1 to `ended` ended, and of those it moves.
    fn split(&self, ended: u64, recorded: u64) -> (Vec<Position>, Vec<Position>) {
        let mut whole = self.whole.clone();
        whole.retain(|e| e.meta["run_id"] <= run_id(recorded));
        let (moved, kept): (Vec<Event>, Vec<Event>) = whole.into_iter().partition(|e| {
            e.meta["run_id"] <= run_id(ended) && EPISODIC_TYPES.contains(&e.type_.as_str())
        });
        (positions_of(&kept), positions_of(&moved))
    }

    /// Overwrite what the block `block` holds, its size kept.
    fn damage(&self, block: &Block) {
        let damage = "UPDATE blocks SET frame = zeroblob(length(frame)) WHERE id = ?1";
        let archive = rigger_db(self.root(), EPISODE_ARCHIVE);
        assert_eq!(archive.execute(damage, [block.id]).unwrap(), 1);
    }

    /// Refuse every delete from `table` of `.rigger/<file>`, or take that back.
    fn refuse_deletes(&self, file: &str, table: &str, refused: bool) {
        let sql = match refused {
            true => format!(
                "CREATE TRIGGER stop BEFORE DELETE ON {table} \
                 BEGIN SELECT RAISE(ABORT, 'stopped here'); END"
            ),
            false => "DROP TRIGGER stop".to_string(),
        };
        rigger_db(self.root(), file).execute_batch(&sql).unwrap();
    }
}

/// The line a reset ends with whose move stopped for `why`.
fn stopped(why: &str) -> String {
    refusal_line(&format!(
        "reset --runs: the episode move stopped: event store: {why}. Each due row is in the log, in \
         .rigger/episodes.db or in both, and rerunning the reset once the fault named above is \
         cleared completes the move"
    ))
}

/// What rigger says of a block [`Ran::damage`] overwrote.
fn does_not_open(block: &Block) -> String {
    format!("block {} does not open: Unknown frame descriptor", block.id)
}

/// THIRTY RUNS IN ONE BLOCK: given thirty ended runs of two starts of 80 KB, each sharing all but 4 KB
/// with the other runs' and little with its own run's other, when a reset runs after each run, then
/// the archive is under a tenth of the bytes it took and holds one block of starts; the stats of every
/// run, a replay, the console's list and a run opened from it, and the landing of each done run read
/// as they did before any reset; a reset with nothing ended makes no file, and one run again changes
/// nothing.
#[test]
fn thirty_ended_runs_are_sealed_into_one_block_of_starts_and_read_as_before() {
    let ran = Ran::of(31);
    let before = ran.answers("r05", "absent");
    let count = |n: usize| before[2]["runs"][31 - n]["count"].clone();
    let counted = |planned| json!({"kind": "counted", "landed": 1, "planned": planned});
    assert_eq!((count(2), count(5)), (counted(2), counted(1)));
    let mut done: Vec<String> = (1..=31).map(run_id).collect();
    done.retain(|run| run != UNDONE);
    assert_eq!(ran.landings(), done);

    ran.begins_again();
    ran.goes_on_to(1);
    ran.reset_moves(0);
    assert!(!ran.archive().exists(), "nothing ended makes no file");
    for n in 2..=31 {
        ran.goes_on_to(n);
        ran.reset_moves(DUE_OF_A_RUN);
    }

    let (kept, mut taken) = (ran.split(30, 31).0, ran.whole.clone());
    taken.retain(|e| !kept.contains(&e.position));
    assert_eq!(taken.len(), 30 * DUE_OF_A_RUN);
    for event in &mut taken {
        event.stream = STREAM.to_string();
    }
    assert_eq!(positions_of(&read_run_events(ran.root())), kept);
    assert!(archived(ran.root()) == taken, "a record is not as it was");
    let bytes: usize = taken.iter().map(|e| e.data.len()).sum();
    assert!(bytes > 60 * 80_000, "{bytes} bytes moved");
    let on_disk = std::fs::metadata(ran.archive()).unwrap().len() as usize;
    assert!(on_disk * 10 < bytes, "{on_disk} bytes of {bytes}");
    let (of_starts, others) = ran.blocks();
    let records = |blocks: &[Block]| blocks.iter().map(|b| b.records).collect::<Vec<_>>();
    assert_eq!(
        (records(&of_starts), records(&others)),
        (vec![60], vec![90])
    );

    assert_eq!(ran.answers("r05", "read"), before);
    assert_eq!(ran.landings(), done);
    let file = std::fs::read(ran.archive()).unwrap();
    ran.reset_moves(0);
    assert!(std::fs::read(ran.archive()).unwrap() == file, "run again");
}

/// A DAMAGED BLOCK STOPS WHAT READS IT ALONE: given a damaged block of starts, when the console is
/// asked for the list of runs, which holds no start, then it answers as it did; and `rigger stats
/// --all`, which reads the starts, fails naming the archive.
#[test]
fn with_a_damaged_block_of_starts_the_list_answers_and_the_stats_of_every_run_name_the_archive() {
    let ran = Ran::of(3);
    ran.reset_moves(2 * DUE_OF_A_RUN);
    let list = ran.list();
    assert_eq!(list.1, json!({"state": "read"}));
    assert!(ran.rigger(&["stats", "--all"]).is_ok());

    let (of_starts, _) = ran.blocks();
    ran.damage(&of_starts[0]);

    assert_eq!(ran.list(), list);
    let why = unreadable_archive(ran.archive().display(), &does_not_open(&of_starts[0]));
    let refused = ran.rigger(&["stats", "--all"]);
    assert_eq!(refused, Err(refusal_line(&why)));
}

/// A RUN IS OPENED FROM ITS OWN BLOCKS: given an archive whose blocks hold one record each, one of them
/// damaged, when the run it is of and another are opened from the console, then the other reads as it
/// did, and the one says why it does not.
#[test]
fn a_run_opened_from_the_console_reads_the_blocks_that_may_hold_its_records_alone() {
    let ran = Ran::of(3);
    ran.reset_moves(2 * DUE_OF_A_RUN);
    let [first, second] = ["r01", "r02"].map(|run| ran.opened(run));
    let records = archived(ran.root());
    drop(move_the_archive_aside(ran.root()));
    let mut archive = rigger_db(ran.root(), EPISODE_ARCHIVE);
    let tx = archive.transaction().unwrap();
    seal(&tx, records.into_iter().map(Ok), 1).unwrap();
    tx.commit().unwrap();
    drop(archive);
    assert_eq!(ran.opened("r02"), second);

    let (of_starts, _) = ran.blocks();
    let its = |block: &&Block| block.runs.contains("r02");
    let damaged = of_starts.iter().find(its).unwrap();
    ran.damage(damaged);

    assert_eq!(ran.opened("r01"), first);
    let archive = ran.archive().canonicalize().unwrap();
    let why = unreadable_archive(archive.display(), &does_not_open(damaged));
    let state = json!({"state": "unreadable", "reason": why});
    assert_eq!(ran.opened("r02").1, state);
}

/// STOPPED BEFORE THE DELETE: given a reset that stopped once the block was written and before the log
/// let its rows go, then each record reads once; the next reset deletes the originals and seals none
/// again; and a record recorded late for a sealed run is sealed by a later one.
#[test]
fn a_reset_stopped_before_the_delete_is_finished_by_the_next_which_seals_nothing_again() {
    let ran = Ran::of(3);
    let before = ran.answers("r01", "absent");
    let (kept, sealed) = ran.split(2, 3);

    ran.refuse_deletes("events.db", "events", true);
    assert_eq!(ran.reset(), Err(stopped("stopped here")));
    assert_eq!(ran.places(), (positions_of(&ran.whole), sealed.clone()));
    assert_eq!(ran.answers("r01", "read"), before);
    let stored = ran.as_stored();

    ran.refuse_deletes("events.db", "events", false);
    ran.reset_moves(sealed.len());
    assert_eq!(ran.places(), (kept.clone(), sealed.clone()));
    assert!(ran.as_stored() == stored, "a record was sealed again");
    assert_eq!(ran.answers("r01", "read"), before);

    // A record is due once a run has started after it, which ends the third run here.
    let late = json!({"gate": "late", "unit": "solo", "pass": true});
    let late = by(ran.root(), "r01", ev_value(TYPE_GATE_VERDICT, late));
    let next = RunStarted {
        run: run_id(4),
        ..Default::default()
    };
    let next = by(ran.root(), "r04", next.to_event().unwrap());
    append(ran.root(), &[late, next]);
    let logged = positions_of(&read_run_events(ran.root()));
    let [.., late, next] = logged[..] else {
        panic!("the log holds both: {logged:?}");
    };
    ran.reset_moves(DUE_OF_A_RUN + 1);
    let (mut kept, mut sealed) = ran.split(3, 3);
    kept.push(next);
    sealed.push(late);
    assert_eq!(ran.places(), (kept, sealed));
    let stats = ran.rigger(&["stats", "--all"]).unwrap();
    assert!(stats.contains("late"), "{stats}");
}

/// KILLED BEFORE THE DELETE: given a reset killed once its blocks were committed and before its delete
/// from the log was, so that it folded neither file's write-ahead log back, then the ended runs read as
/// before, each record once; and the next reset deletes the originals and seals none again.
#[test]
fn a_reset_killed_before_the_delete_leaves_blocks_every_reader_reads_and_the_next_finishes() {
    let ran = Ran::of(3);
    let before = ran.answers("r01", "absent");
    let (kept, sealed) = ran.split(2, 3);

    // Counting every pairing of the log's rows eight deep outlasts the test.
    let stalls = "CREATE TRIGGER stop BEFORE DELETE ON events BEGIN SELECT COUNT(*) FROM \
                  events a, events b, events c, events d, events e, events f, events g, events h; END";
    (rigger_db(ran.root(), "events.db").execute_batch(stalls)).unwrap();
    let mut reset = rigger_command(ran.root(), &["reset", "--runs"], &[], ran.state.path());
    let mut reset = OwnedChild::new(reset.spawn().unwrap());
    let committed = || {
        let count = "SELECT COUNT(*) FROM sealed";
        ran.archive().exists()
            && rigger_db(ran.root(), EPISODE_ARCHIVE)
                .query_row(count, [], |r| r.get::<_, i64>(0))
                .is_ok_and(|held| held as usize == sealed.len())
    };
    assert!(wait_until_for(1200, committed), "the blocks are committed");
    reset.child().kill().unwrap();
    let ended = reset.child().wait().unwrap();
    assert_eq!(ended.code(), None, "it was killed as it deleted: {ended}");
    let unfolded = rigger_file(ran.root(), &format!("{EPISODE_ARCHIVE}-wal"));
    let unfolded = std::fs::metadata(unfolded).unwrap().len();
    assert!(unfolded > 0, "the blocks are in the write-ahead log");

    assert_eq!(ran.answers("r01", "read"), before);
    assert_eq!(ran.places(), (positions_of(&ran.whole), sealed.clone()));
    let stored = ran.as_stored();
    ran.refuse_deletes("events.db", "events", false);
    ran.reset_moves(sealed.len());
    assert_eq!(ran.places(), (kept, sealed));
    assert!(ran.as_stored() == stored, "a record was sealed again");
    assert_eq!(ran.answers("r01", "read"), before);
}

/// THE LOG KEEPS WHAT A BLOCK DAMAGED SINCE HOLDS: given a reset that stopped once its blocks were
/// written and before the log let their rows go, and one of those blocks damaged since, when the next
/// reset runs, then it stops, naming the archive and the block that does not open; the log, the blocks
/// and the sealed places are as they were; and once that archive is moved aside, the next reset seals
/// every row anew and the ended runs read as before.
#[test]
fn a_reset_run_again_beside_a_block_damaged_since_deletes_no_row_from_the_log() {
    for of_starts in [true, false] {
        let ran = Ran::of(3);
        let before = ran.answers("r01", "absent");
        let (kept, due) = ran.split(2, 3);
        ran.refuse_deletes("events.db", "events", true);
        assert_eq!(ran.reset(), Err(stopped("stopped here")));
        ran.refuse_deletes("events.db", "events", false);
        let (starts, others) = ran.blocks();
        let damaged = if of_starts { &starts[0] } else { &others[0] };
        ran.damage(damaged);
        let standing = || (ran.as_stored(), read_run_events(ran.root()));
        let stood = standing();
        assert!(stood.1 == ran.whole, "the log holds every record");

        assert_eq!(ran.reset(), Err(stopped(&does_not_open(damaged))));

        assert!(standing() == stood, "{damaged:?}: it left a change");
        drop(move_the_archive_aside(ran.root()));
        ran.reset_moves(due.len());
        assert_eq!(ran.places(), (kept, due));
        assert_eq!(ran.answers("r01", "read"), before);
    }
}

/// THE NEWEST BLOCK IS NEVER LOST: given an archive a reset wrote and a run ended since, when the next
/// reset stops while it rewrites the newest block, or finds that block damaged, then it stops, naming
/// the archive; the blocks and the due rows are as they were, each record held once; and where nothing
/// was damaged, the ended runs read as before and the next reset finishes.
#[test]
fn a_reset_that_cannot_rewrite_the_newest_block_leaves_it_and_the_due_rows_as_they_were() {
    for damaged in [false, true] {
        let ran = Ran::of(3);
        let before = ran.answers("r01", "absent");
        ran.begins_again();
        ran.goes_on_to(1);
        ran.goes_on_to(2);
        ran.reset_moves(DUE_OF_A_RUN);
        ran.goes_on_to(3);
        let (of_starts, _) = ran.blocks();
        let why = match damaged {
            true => {
                ran.damage(&of_starts[0]);
                does_not_open(&of_starts[0])
            }
            false => {
                ran.refuse_deletes(EPISODE_ARCHIVE, "blocks", true);
                "stopped here".to_string()
            }
        };
        let standing = || (ran.as_stored(), read_run_events(ran.root()));
        let stood = standing();

        assert_eq!(ran.reset(), Err(stopped(&why)), "damaged: {damaged}");

        assert!(standing() == stood, "damaged: {damaged}: it left a change");
        if damaged {
            continue;
        }
        assert_eq!(ran.places(), ran.split(1, 3));
        assert_eq!(ran.answers("r01", "read"), before);
        ran.refuse_deletes(EPISODE_ARCHIVE, "blocks", false);
        ran.reset_moves(DUE_OF_A_RUN);
        assert_eq!(ran.places(), ran.split(2, 3));
        assert_eq!(ran.answers("r01", "read"), before);
    }
}

/// AN ARCHIVE FROM BEFORE THE BLOCKS: given one that holds a row for each record, when the ended runs
/// are read, before the next reset and after it, then they read the same; that reset, with no row due,
/// seals it; and a rigger from before the blocks, which reads the archive's newest place first, then
/// fails on it, told that a newer rigger sealed it.
#[test]
fn an_archive_with_a_row_for_each_record_reads_the_same_and_is_sealed_by_the_next_reset() {
    let ran = Ran::of(3);
    let newest = || {
        rigger_db(ran.root(), EPISODE_ARCHIVE)
            .query_row("SELECT MAX(position) FROM events", [], |r| {
                r.get::<_, i64>(0)
            })
            .map_err(|e| e.to_string())
    };
    let before = ran.answers("r01", "absent");
    ran.reset_moves(2 * DUE_OF_A_RUN);
    let sealed = ran.as_stored();
    unseal(ran.root());
    let places = ran.split(2, 3);
    let last = *places.1.last().unwrap() as i64;
    assert_eq!(ran.places(), places);
    assert_eq!(ran.answers("r01", "read"), before);
    assert_eq!(newest(), Ok(last), "no read seals it");

    ran.reset_moves(0);

    assert!(
        ran.as_stored() == sealed,
        "sealed as its rows were at first"
    );
    assert_eq!(ran.places(), places);
    assert_eq!(ran.answers("r01", "read"), before);
    let refused = newest().expect_err("an older rigger reads no sealed archive");
    assert!(refused.contains("a newer rigger sealed"), "{refused}");
}

/// NOT UNDER A LIVE RUN: given an archive that holds a row for each record, when a reset runs while a
/// driver is alive, then it seals none of it; and the next one, with no driver alive, seals it all.
#[test]
fn an_archive_with_a_row_for_each_record_is_not_sealed_while_a_run_is_live() {
    let ran = Ran::of(3);
    ran.reset_moves(2 * DUE_OF_A_RUN);
    let sealed = ran.blocks();
    unseal(ran.root());
    let places = ran.places();

    let driver = hold_step_lock(ran.root());
    assert_eq!(ran.reset(), Ok(LIVE.to_string()));
    assert_eq!(ran.blocks(), (vec![], vec![]), "sealed under a live run");
    assert_eq!(ran.places(), places);

    drop(driver);
    ran.reset_moves(0);
    assert_eq!(ran.blocks(), sealed);
    assert_eq!(ran.places(), places);
}

/// A BLOCK FROM A RIGGER TO COME: given a block of a format this rigger does not know, when the ended
/// runs are read or a reset runs, then each refuses, naming the archive and saying that a newer rigger
/// sealed it, and neither the log nor the archive changes.
#[test]
fn a_block_of_an_unknown_format_is_refused_saying_a_newer_rigger_sealed_it() {
    let ran = Ran::of(3);
    ran.reset_moves(2 * DUE_OF_A_RUN);
    let newer = "UPDATE blocks SET format = 2 WHERE id = 1";
    (rigger_db(ran.root(), EPISODE_ARCHIVE).execute(newer, [])).unwrap();
    let why = "a newer rigger sealed block 1: its format is 2, and this rigger reads format 1";
    let refused = |archive: &Path| unreadable_archive(archive.display(), why);
    let standing = || (ran.as_stored(), read_run_events(ran.root()));
    let stood = standing();

    let archive = refused(&ran.archive());
    let stats = ran.rigger(&["stats", "--all"]);
    assert_eq!(stats, Err(refusal_line(&archive)));
    let moves_nothing = format!("reset --runs: moves no episode row: {archive}");
    assert_eq!(ran.reset(), Err(refusal_line(&moves_nothing)));
    let reason = refused(&ran.archive().canonicalize().unwrap());
    let state = json!({"state": "unreadable", "reason": reason});
    assert_eq!(ran.list().1, state);
    assert!(standing() == stood, "a refused archive changed something");
}
