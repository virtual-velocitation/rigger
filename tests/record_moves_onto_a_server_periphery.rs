//! Periphery for spec 217 (THE MOVE): `rigger reset --onto <connection string>` copies a project's
//! whole record, the archive beside it included, from its local file onto a server and leaves the
//! clone recording there, through the real compiled binary against a throwaway server.
//!
//! The problem: pointing a clone at a server started an empty record there, so what the project had
//! decided, learned and owed stayed behind in the file; and a plain copy would have given every
//! record the time of the copy. So each test asks the four reads a person has (`rigger owed`,
//! `rigger peers`, `rigger stats` and the console's list of runs) before a move and after it, from
//! the clone that moved and from another one, and compares the record itself on both sides, every
//! time among them.
//!
//! Beside it: a move that stopped partway is finished by running it again, wherever it stopped; and
//! a move is refused, changing nothing on either side, while a driver is alive on the record, where
//! the server already holds another history of this project, wherever the clone does not record
//! on a local file it could move, and beside an episode archive that is not the log's (spec 315)
//! or cannot be opened.
//!
//! Once a record moved, its old file takes no more: from any clone still on it, each command that would
//! record there is refused and each that reads it answers as it did, both saying the record moved and
//! where; and nothing is recorded there during the move that the server does not get.
//!
//! NOT OWNED HERE: the order the store selection reads its sources in (`tests/store_precedence.rs`);
//! and the walk that compares and copies, row by row, and the mark a moved file carries, whose own
//! tests stand beside them in the persistence crate.

use crate::common;
use crate::console_page::{dash_over, json_at};

use common::cli::{
    clone_at, driver_record, emit_decision, failure_line, hold_step_lock, moved_away,
    one_registration_reason, pin_identity, progress_events, recorded_on, refusal_line, rigger_db,
    rigger_file, run_reading, run_rigger, run_rigger_envs, run_rigger_ok, seed_a_supervisor_beat,
    seed_derived_duplicates, seed_on_the_run, seed_turn, setup_ok, temp_rigger_project,
    temp_store_project, this_host, with_run_store, with_store_file, write_spec_project,
    write_store_conn, DriverTraces, SeatTurn, SPAWN,
};
use common::episodes::{archived, unseal};
use common::fixtures::{
    archive_not_the_logs, asking_about, commit_definitions, ev, ev_value, git_out, init_repo,
    lens_finding, obligation, of_u1, stamped, started, with_kurrentdb, NOTHING, NOT_A_DATABASE,
    NOT_A_DATABASE_BYTES, OF_B,
};
use common::mcp::McpSession;

use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::{
    endpoint_label, kurrentdb, sqlite, utc, Direction, Event, EventStore, ExpectedRevision, Filter,
};
use rigger::lockfile::HeldLock;
use rigger::retention::{class_of, Class, EPISODE_ARCHIVE};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// The id of the project moved, and one another project's opens with: a prefix of the names of the
/// one's streams is a prefix of the other's too.
const PROJECT: &str = "moves";
const NEIGHBOUR: &str = "moves-b";

/// The route the console asks for the list of runs.
const RUNS: &str = "/api/console/runs";

/// What `rigger stats` says in a clone that has started no run.
const NO_RUN_OF_ITS_OWN: &str =
    "# Rigger: this clone has started no run yet (run `rigger run` to start one, then `rigger \
     stats`; `rigger stats --all` reports every run on the record).\n";

/// A server nothing answers at, its credential a word no message may hold.
const NOWHERE: &str = "kurrentdb://mover:hunter2@127.0.0.1:1?tls=false&maxDiscoverAttempts=1\
                       &discoveryInterval=10&gossipTimeout=200&defaultDeadline=2000";

/// A clone of the project `id`, on no record yet, whose workflow calls an obligation overdue after
/// an hour.
fn a_clone_of(id: &str) -> tempfile::TempDir {
    let dir = temp_rigger_project();
    pin_identity(dir.path(), id);
    let workflow = "defaults:\n  obligation_age_bound: 3600\n";
    std::fs::write(rigger_file(dir.path(), "workflow.yml"), workflow).unwrap();
    dir
}

/// Record `rows` on the record of the clone at `root`, in order, each as its own run `run`'s.
fn record(root: &Path, run: &str, rows: &[(&str, Value)]) {
    let (clone, host) = (clone_at(root).0, this_host());
    for (type_, body) in rows {
        let event = stamped(
            ev_value(type_, body.clone()),
            [run, &clone, &host, "engine"],
        );
        seed_on_the_run(root, event);
    }
}

/// A run of the clone at `root` that landed its one unit: `r1`, whose worker was asked with a prompt
/// of `prompt` bytes, and which decided, learned and asked something.
fn record_the_first_run(root: &Path, prompt: usize) {
    let request = json!({
        "id": SPAWN, "unit": "a", "stage": "implement", "prompt": "p".repeat(prompt),
    });
    let rows = [
        (
            "RunStarted",
            json!({"run": "r1", "spec": "specs/1-a.md", "criteria": ["a"]}),
        ),
        ("DagRecorded", json!({"units": ["plan", "a"]})),
        ("UnitStarted", json!({"id": "a", "agent": "worker"})),
        ("SpawnRequested", request),
        ("SpawnResult", json!({"id": SPAWN, "output": "done"})),
        (
            "GateVerdict",
            json!({"gate": "the-gate", "unit": "a", "pass": true}),
        ),
        ("UnitIntegrated", json!({"id": "a", "commit": "aaa"})),
        (
            "DecisionMade",
            json!({"id": "d-1", "summary": "chose", "governs": ["src/a.rs"]}),
        ),
        ("LessonLearned", json!({"id": "l-1", "summary": "learned"})),
        ("DecisionMade", asking_about("q-1", "specs/1-a.md")),
    ];
    record(root, "r1", &rows);
}

/// What came after the first run: another clone's run, which gave its unit up, beside this clone's
/// next one, `r2`, left unfinished, which says what is owed; the critique of a spec; a canary's
/// score; and the derived rows a rigger from before the ledger left.
fn record_the_rest(root: &Path) {
    for event in [
        started(OF_B),
        of_u1("UnitStarted", OF_B),
        of_u1("UnitEscalated", OF_B),
        stamped(lens_finding("f-b"), OF_B),
    ] {
        seed_on_the_run(root, event);
    }
    let rows = [
        (
            "RunStarted",
            json!({"run": "r2", "criteria": ["b", "c"], "spec": "specs/2-b.md"}),
        ),
        ("DagRecorded", json!({"units": ["plan", "b"]})),
        ("UnitStarted", json!({"id": "b", "agent": "worker"})),
        (
            "GateVerdict",
            json!({"gate": "the-gate", "unit": "b", "pass": false}),
        ),
        (
            "DecisionMade",
            json!({"id": "d-2", "summary": "chose again", "supersedes": "d-1"}),
        ),
        ("DecisionMade", obligation("o-1", "the last mile")),
    ];
    record(root, "r2", &rows);
    let turn = SeatTurn {
        spec: "specs/x.md",
        hash: "0123456789abcdef",
        seats: &["critic"],
        seat: "critic",
        attempt: 1,
    };
    seed_turn(root, turn, NOTHING);
    let scored = r#"{"id":"a","status":"canary","defect_class":"off-by-one","planted":true,"expected_reject":true,"expected_tier":"lens","caught_by":["lens"],"verdict_approved":false,"verdict_correct":true,"stable":true}"#;
    with_run_store(root, |store| {
        let canary = [ev("UnitStatus", scored)];
        let appended = store.append(rigger::canary::STREAM, ExpectedRevision::Any, &canary);
        appended.expect("the canary's score lands");
    });
    seed_derived_duplicates(root);
}

/// Date the record in the clone at `root` ten days back, its rows a minute apart, and what each says
/// became true a day before it was recorded: no two times on it are one, and none is now.
fn date_the_record(root: &Path) {
    let (days, minute) = (86_400 * 1_000_000_000_i64, 60 * 1_000_000_000_i64);
    let dated = "UPDATE events SET recorded_at = recorded_at - ?1 + position * ?2,
                 valid_from = recorded_at - ?1 - ?3 + position * ?2";
    rigger_db(root, "events.db")
        .execute(dated, [10 * days, minute, days])
        .unwrap();
}

/// A record as either side holds it: its stream, type, meta, valid-from time and recorded time, and
/// its payload by its length and hash, so a failure prints no payload.
type Held = (
    String,
    String,
    BTreeMap<String, String>,
    SystemTime,
    SystemTime,
    (usize, u64),
);

/// `event` as [`Held`].
fn held(event: &Event) -> Held {
    let mut hash = DefaultHasher::new();
    event.data.hash(&mut hash);
    (
        event.stream.clone(),
        event.type_.clone(),
        event.meta.clone(),
        event.valid_from,
        event.recorded_at,
        (event.data.len(), hash.finish()),
    )
}

/// Every row of `.rigger/<file>` in the clone at `root`, by position, with its revision and id; none
/// where the file does not stand.
fn rows(root: &Path, file: &str) -> BTreeMap<u64, (i64, String, Held)> {
    let path = rigger_file(root, file);
    if !path.exists() {
        return BTreeMap::new();
    }
    let all = match file {
        EPISODE_ARCHIVE => archived(root),
        _ => {
            let store = sqlite::Store::open(path.to_str().unwrap()).unwrap();
            let all = store.read_all(0, Direction::Forward, &Filter::default());
            all.unwrap()
        }
    };
    let row = |e: Event| (e.position, (e.revision, e.id.clone(), held(&e)));
    all.into_iter().map(row).collect()
}

/// The whole record of the project `id` in the clone at `root`, its log and archive read as one, but
/// for its derived rows: what a server holds of it once it moved.
fn local_record(root: &Path, id: &str) -> Vec<Held> {
    let mut all = rows(root, EPISODE_ARCHIVE);
    for (_, _, held) in all.values_mut() {
        held.0 = Namespaced::scoped_name(id, &held.0);
    }
    all.extend(rows(root, "events.db"));
    let all = all.into_values().map(|(_, _, held)| held);
    all.filter(|held| class_of(&held.1) != Class::Derived)
        .collect()
}

/// Everything the server at `conn` holds of the project `id`, oldest first.
fn events_on(conn: &str, id: &str) -> Vec<Event> {
    let store = kurrentdb::Store::open(conn).unwrap();
    let streams = ["run", "canary", "critique-run"].map(|of| Namespaced::scoped_name(id, of));
    let all = store.read_all(0, Direction::Forward, &Filter::default());
    let mut all = all.unwrap();
    all.retain(|event| streams.contains(&event.stream));
    all
}

/// [`events_on`], each record as [`Held`].
fn on_the_server(conn: &str, id: &str) -> Vec<Held> {
    events_on(conn, id).iter().map(held).collect()
}

/// What a person reads in the clone at `root`: what is owed, the age each line of it opens with taken
/// out and answered beside it; what the peers recorded; the stats of the clone's own run, of every
/// run and of the canary; and the console's list of runs.
fn answers(root: &Path) -> (Vec<u64>, [String; 6]) {
    let mut ages = Vec::new();
    let mut owed = String::new();
    for line in run_rigger_ok(root, &["owed"]).lines() {
        let age = line.split_once("s ").and_then(|(age, _)| age.parse().ok());
        ages.extend(age);
        let ageless = age.map_or(line, |age: u64| &line[age.to_string().len()..]);
        owed.push_str(ageless);
        owed.push('\n');
    }
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let said = [
        owed,
        run_rigger_ok(root, &["peers"]),
        run_rigger_ok(root, &["stats"]),
        run_rigger_ok(root, &["stats", "--all"]),
        run_rigger_ok(root, &["stats", "--canary"]),
        json_at(&served, RUNS).to_string(),
    ];
    (ages, said)
}

/// Assert that `now`, asked at least once after `before` and within `since` of it, tells the same:
/// each thing owed is as much older as the clock says, and every other word is the same.
fn assert_answers_as_before(
    case: &str,
    before: &(Vec<u64>, [String; 6]),
    now: &(Vec<u64>, [String; 6]),
    since: SystemTime,
) {
    let elapsed = since.elapsed().unwrap().as_secs() + 1;
    assert_eq!(before.0.len(), now.0.len(), "{case}: what is owed");
    for (was, is) in before.0.iter().zip(&now.0) {
        assert!(
            (*was..=was + elapsed).contains(is),
            "{case}: a record {was}s old is said to be {is}s old {elapsed}s later"
        );
    }
    assert_eq!(before.1, now.1, "{case}");
}

/// `rigger reset --onto <conn>` in the clone at `root`: its stdout, or the line it refused with.
fn onto(root: &Path, conn: &str, envs: &[(&str, &str)]) -> Result<String, String> {
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--onto", conn], envs);
    failure_line(ok, &err).map_or(Ok(out), Err)
}

/// What a move that copied `copied` records onto `conn`, `there` of them there already, says.
fn moved(conn: &str, copied: usize, there: usize) -> String {
    let server = endpoint_label(conn);
    format!(
        "reset --onto: copied {copied} record(s) onto {server}, which held {there} of them already\n\
         reset --onto: this clone now records on {server}, which .rigger/store.conn names; its local \
         file stands as it was and takes no more records. Run `rigger setup` to rebuild graph.db from \
         there\n"
    )
}

/// Take the clone at `root` back to its local file: a move that stopped before its last step.
fn stopped_before_the_switch(root: &Path) {
    std::fs::remove_file(rigger_file(root, "store.conn")).unwrap();
}

/// Take the clone at `root` back to its local file, and that file back to one that takes records: a
/// move that stopped as soon as the server held what the file did.
fn stopped_before_the_mark(root: &Path) {
    stopped_before_the_switch(root);
    let lift = "DROP TRIGGER moved_takes_no_record; DROP TABLE moved";
    rigger_db(root, "events.db").execute_batch(lift).unwrap();
}

/// The text of `root`'s `.rigger/store.conn`, `None` where there is none.
fn conn_file(root: &Path) -> Option<String> {
    std::fs::read_to_string(rigger_file(root, "store.conn")).ok()
}

/// THE MOVE: given a project whose record holds an ended run, its mechanics in the archive and one of
/// them larger than any other message a server is sent, another clone's run, an unfinished one, what
/// is owed and asked, a critique, a canary and derived rows, all days old, and a server that holds a
/// neighbour whose id opens with this one's, when it moves there, then the server holds every record
/// of it but the derived ones, once, in the order they were made and with every time they had; the
/// local file, its archive and the neighbour stand as they were; the clone's progress starts afresh;
/// and the clone reads what it read before, as does another clone pointed at that server. What is
/// recorded from then on is on the server alone, at the server's time.
#[test]
fn a_moved_record_reads_as_it_did_from_the_clone_that_moved_it_and_from_another() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 5 << 20);
        record_the_rest(root);
        date_the_record(root);
        let unsealed = local_record(root, PROJECT);
        run_rigger_ok(root, &["reset", "--runs"]);
        assert_eq!(rows(root, EPISODE_ARCHIVE).len(), 3, "the archived rows");
        seed_a_supervisor_beat(root);
        let neighbour = a_clone_of(NEIGHBOUR);
        write_store_conn(neighbour.path(), conn);
        emit_decision(
            neighbour.path(),
            &json!({"id": "d-theirs", "summary": "theirs"}),
        );

        let files = || ["events.db", EPISODE_ARCHIVE].map(|file| rows(root, file));
        let (local, record) = (files(), local_record(root, PROJECT));
        assert!(record == unsealed, "the record as it was before sealing");
        let theirs = on_the_server(conn, NEIGHBOUR);
        let (asked, before) = (SystemTime::now(), answers(root));

        assert_eq!(
            onto(root, conn, &[]),
            Ok(moved(conn, record.len(), 0)),
            "the move"
        );

        assert_eq!(on_the_server(conn, PROJECT), record, "the record, moved");
        assert_eq!(files(), local, "the local file and its archive");
        assert_eq!(on_the_server(conn, NEIGHBOUR), theirs, "the neighbour's");
        assert_eq!(theirs.len(), 1);
        assert_eq!(conn_file(root), Some(format!("{conn}\n")));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let secret = std::fs::metadata(rigger_file(root, "store.conn")).unwrap();
            assert_eq!(secret.permissions().mode() & 0o777, 0o600);
        }
        assert!(!rigger_file(root, "progress.db").exists(), "the progress");
        assert_answers_as_before("the clone that moved it", &before, &answers(root), asked);
        stopped_before_the_switch(root);
        assert_answers_as_before("a clone on the old file", &before, &answers(root), asked);
        write_store_conn(root, conn);

        let other = a_clone_of(PROJECT);
        write_store_conn(other.path(), conn);
        setup_ok(other.path(), &[]);
        let mut there = before.clone();
        there.1[2] = NO_RUN_OF_ITS_OWN.to_string();
        assert_answers_as_before("another clone", &there, &answers(other.path()), asked);

        setup_ok(root, &[]);
        assert_answers_as_before("its graph rebuilt", &before, &answers(root), asked);

        let made = SystemTime::now();
        emit_decision(root, &json!({"id": "d-3", "summary": "on the server"}));
        let after = events_on(conn, PROJECT);
        assert_eq!(after.len(), record.len() + 1);
        let recorded = after.last().unwrap().recorded_at;
        let apart = Duration::from_secs(120);
        assert!(
            (made - apart..made + apart).contains(&recorded),
            "a record made at {made:?} was recorded at {recorded:?}"
        );
        assert_eq!(files(), local, "nothing more is recorded on the local file");
    });
}

/// A MOVE THAT STOPPED IS FINISHED: given a move that stopped once the server held some of the
/// record, all of it, or all of it and what another clone recorded there since, when it is run again,
/// each time after more was recorded locally or none was, then it copies what the server lacks and no
/// more, no record is there twice, and the clone records there. Run once more it says so and does
/// nothing.
#[test]
fn a_move_run_again_copies_only_what_the_server_lacks() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        let first = local_record(root, PROJECT);
        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, first.len(), 0)));
        assert_eq!(on_the_server(conn, PROJECT), first);
        stopped_before_the_mark(root);

        // The rows the server holds are in the archive now, and the log goes on past them.
        record_the_rest(root);
        run_rigger_ok(root, &["reset", "--runs"]);
        assert_eq!(rows(root, EPISODE_ARCHIVE).len(), 3, "the archived rows");
        let whole = local_record(root, PROJECT);
        assert_eq!(whole[..first.len()], first);
        let left = whole.len() - first.len();
        for copied in [left, 0] {
            assert_eq!(
                onto(root, conn, &[]),
                Ok(moved(conn, copied, whole.len() - copied))
            );
            assert_eq!(on_the_server(conn, PROJECT), whole, "{copied} copied");
            assert_eq!(conn_file(root), Some(format!("{conn}\n")));
            stopped_before_the_switch(root);
        }

        let other = a_clone_of(PROJECT);
        write_store_conn(other.path(), conn);
        emit_decision(
            other.path(),
            &json!({"id": "d-other", "summary": "recorded meanwhile"}),
        );
        let grown = on_the_server(conn, PROJECT);
        assert_eq!(grown.len(), whole.len() + 1);
        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, 0, whole.len())));
        assert_eq!(on_the_server(conn, PROJECT), grown);

        let done = format!(
            "reset --onto: this clone already records on {}, so nothing was copied. A local record is \
             moved from a clone that still records on it\n",
            endpoint_label(conn)
        );
        assert_eq!(onto(root, conn, &[]), Ok(done));
        assert_eq!(on_the_server(conn, PROJECT), grown);
    });
}

/// A MOVE CUT SHORT LEAVES A START TO GO ON FROM: given a clone whose record holds a row the move cannot
/// read once it has copied some of what comes before it, and whose `store.conn` cannot be written, when
/// the move is run, then run again once each cause is gone, then the server holds first the start of the
/// record, then all of it, and never a record twice; each stop says so and leaves the clone recording on
/// its local file, whose log and archive stand as they were; and the last run finishes the move.
#[test]
fn a_move_cut_short_says_so_leaves_the_clone_on_its_file_and_is_finished_by_running_it_again() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        let whose = ["r1", &clone_at(root).0, &this_host(), "engine"];
        let verdicts: Vec<Event> = (0..1_200)
            .map(|n| json!({"gate": format!("gate-{n}"), "unit": "a", "pass": true}))
            .map(|body| stamped(ev_value("GateVerdict", body), whose))
            .collect();
        with_run_store(root, |store| {
            let appended = store.append("run", ExpectedRevision::Any, &verdicts);
            appended.expect("the verdicts land");
        });
        record_the_rest(root);
        run_rigger_ok(root, &["reset", "--runs"]);
        // With a row for each record, one of them can be made unreadable by itself.
        unseal(root);
        let files = || ["events.db", EPISODE_ARCHIVE].map(|file| rows(root, file));
        let (local, whole) = (files(), local_record(root, PROJECT));
        assert_eq!(local[1].len(), 3 + verdicts.len(), "the archived rows");
        let server = endpoint_label(conn);

        // Only the move reads the archive's last row, long after it copied the first ones.
        let last = "(SELECT MAX(position) FROM events)";
        let archive = rigger_db(root, EPISODE_ARCHIVE);
        let time = |to: &dyn rusqlite::ToSql| {
            let set = format!("UPDATE events SET recorded_at = ?1 WHERE position = {last}");
            assert_eq!(archive.execute(&set, [to]).unwrap(), 1);
        };
        let kept: i64 = archive
            .query_row(
                &format!("SELECT recorded_at FROM events WHERE position = {last}"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        time(&"no time");
        let said = onto(root, conn, &[]).expect_err("a row that cannot be read");
        time(&kept);
        let opens =
            format!("rigger: reset --onto: the move onto {server} stopped before its end: ");
        assert!(said.starts_with(&opens), "{said}");
        let ends = ". This clone still records on its local file; run this again to copy what the \
                    server lacks";
        assert!(said.ends_with(ends), "{said}");
        let start = on_the_server(conn, PROJECT);
        let copied = start.len();
        assert!((1..whole.len()).contains(&copied), "{copied} copied");
        assert_eq!(start, whole[..copied], "the start of the record");
        assert_eq!((conn_file(root), files()), (None, local.clone()));

        let scratch = rigger_file(root, "tmp");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::write(&scratch, "").unwrap();
        let said = onto(root, conn, &[]).expect_err("nowhere to write store.conn");
        std::fs::remove_file(&scratch).unwrap();
        let opens = format!(
            "rigger: reset --onto: the whole record is on {server}, but setting this clone to \
             record there failed: "
        );
        assert!(said.starts_with(&opens), "{said}");
        assert!(
            said.ends_with(". Run this again to finish the move"),
            "{said}"
        );
        assert_eq!(
            on_the_server(conn, PROJECT),
            whole,
            "the whole record, once"
        );
        assert_eq!((conn_file(root), files()), (None, local.clone()));

        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, 0, whole.len())));
        assert_eq!(on_the_server(conn, PROJECT), whole);
        assert_eq!(
            (conn_file(root), files()),
            (Some(format!("{conn}\n")), local)
        );
    });
}

/// THE RECORD MOVED IS THE ONE THE CLONE IS ON: given a clone whose `store.conn` names another
/// directory's local file, and a log of its own it does not record on, when it moves its record, then
/// the server holds the named file's record and the archive beside that file, nothing of the clone's
/// own log, both files stand as they were, and the clone reads there what it read before.
#[test]
fn a_clone_on_a_local_record_its_store_conn_names_moves_that_record_and_its_archive() {
    with_kurrentdb(|conn| {
        let shared = a_clone_of(PROJECT);
        record_the_first_run(shared.path(), 10);
        record_the_rest(shared.path());
        date_the_record(shared.path());
        run_rigger_ok(shared.path(), &["reset", "--runs"]);
        let whole = local_record(shared.path(), PROJECT);
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record(root, "r9", &[("DecisionMade", json!({"id": "d-aside"}))]);
        let named = rigger_file(&shared.path().canonicalize().unwrap(), "events.db");
        write_store_conn(root, &format!("sqlite:{}", named.display()));
        let files = || {
            [
                rows(shared.path(), "events.db"),
                rows(shared.path(), EPISODE_ARCHIVE),
                rows(root, "events.db"),
            ]
        };
        let local = files();
        assert_eq!(local.each_ref().map(|file| file.is_empty()), [false; 3]);
        let (asked, before) = (SystemTime::now(), answers(root));

        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, whole.len(), 0)));

        assert_eq!(on_the_server(conn, PROJECT), whole);
        assert_eq!(files(), local);
        assert_eq!(conn_file(root), Some(format!("{conn}\n")));
        assert_answers_as_before(
            "the clone on a named record",
            &before,
            &answers(root),
            asked,
        );
    });
}

/// A CLONE KNOWS ITS OWN RUN THROUGH A MOVE: given a clone whose machine was renamed since it started
/// its run, when its record moves, then `rigger stats` still reports that run as its own.
#[test]
fn a_clone_on_a_renamed_machine_still_reads_its_own_run_once_moved() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        let (clone, host) = (clone_at(root).0, this_host());
        with_store_file(root, "progress.db", |store| {
            let beat = stamped(ev("SupervisorBeat", "{}"), ["r1", &clone, &host, "engine"]);
            let appended = store.append("progress/r1", ExpectedRevision::Any, &[beat]);
            appended.expect("the beat lands");
        });
        recorded_on(root, "once");
        let before = run_rigger_ok(root, &["stats"]);
        assert_ne!(before, NO_RUN_OF_ITS_OWN);

        assert!(onto(root, conn, &[]).is_ok());

        assert_eq!(run_rigger_ok(root, &["stats"]), before);
        let kept = progress_events(root);
        let whose: Vec<_> = kept.iter().map(|e| e.meta.get("run_id")).collect();
        assert_eq!(whose, [None], "no record of the run is kept");
    });
}

/// What a refused move may not have touched: every row of the clone's log and progress, its archive's
/// bytes, everything its log's file is made of, its `store.conn`, and what the server holds of the
/// project, where there is a server.
fn standing(root: &Path, conn: Option<&str>) -> impl PartialEq + std::fmt::Debug {
    let files = ["events.db", "progress.db"].map(|file| rows(root, file));
    let archive = std::fs::read(rigger_file(root, EPISODE_ARCHIVE)).ok();
    let log = rigger_db(root, "events.db");
    let mut made_of = log.prepare("SELECT name FROM sqlite_master").unwrap();
    let made_of = made_of.query_map([], |row| row.get(0)).unwrap();
    let made_of: Vec<String> = made_of.map(Result::unwrap).collect();
    let there = conn.map(|conn| on_the_server(conn, PROJECT));
    (files, archive, made_of, conn_file(root), there)
}

/// The refusal of a move onto `conn` whose server holds, as its record number `at` of this project,
/// `theirs`, where the local record holds the first of `ours`, which differs from it in the second, or
/// ends.
fn another_history(conn: &str, at: usize, theirs: &Event, ours: Option<(&Event, &str)>) -> String {
    let said = |e: &Event| format!("a {} recorded at {}", e.type_, utc(e.recorded_at));
    let ours = ours.map_or("there is none".to_string(), |(ours, differs)| {
        format!("{}: the two differ in their {differs}", said(ours))
    });
    let theirs = said(theirs);
    unmoved(&format!(
        "refusing to copy this clone's record onto {}: the records of this project that server \
         holds are not the start of it. Record {at} there is {theirs}, and here {ours}",
        endpoint_label(conn)
    ))
}

/// ANOTHER HISTORY IS NEVER JOINED: given a server that holds records of this project the local record
/// does not open with - another history, one that parts from it after a start they share, or any at
/// all where the local record is empty - when a move is asked for, then it is refused naming the first
/// record the two differ in and what of it differs, and nothing changes on either side.
#[test]
fn a_move_onto_another_history_of_the_project_is_refused_naming_where_they_part() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        let other = a_clone_of(PROJECT);
        record(root, "r1", &[("DecisionMade", json!({"id": "d-1"}))]);
        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, 1, 0)));
        stopped_before_the_mark(root);
        write_store_conn(other.path(), conn);
        emit_decision(other.path(), &json!({"id": "d-2", "summary": "there"}));
        record(root, "r1", &[("LessonLearned", json!({"id": "l-2"}))]);
        let elsewhere = a_clone_of(PROJECT);
        record(
            elsewhere.path(),
            "r1",
            &[("DecisionMade", json!({"id": "d-1"}))],
        );
        let empty = temp_store_project();
        pin_identity(empty.path(), PROJECT);

        let there = events_on(conn, PROJECT);
        assert_eq!(there.len(), 2);
        for (case, root, at, differs) in [
            ("parted after a start they share", root, 2, "type"),
            (
                "the same words of another clone",
                elsewhere.path(),
                1,
                "metadata",
            ),
            ("an empty local record", empty.path(), 1, ""),
        ] {
            let local = with_run_store(root, |store| {
                store.read_stream("run", 0, Direction::Forward)
            });
            let local = local.unwrap();
            let before = standing(root, Some(conn));
            let refused = onto(root, conn, &[]);
            let ours = local.get(at - 1).map(|ours| (ours, differs));
            let expected = another_history(conn, at, &there[at - 1], ours);
            assert_eq!(refused, Err(expected), "{case}");
            assert_eq!(standing(root, Some(conn)), before, "{case}");
        }
    });
}

/// The refusal of a move for `cause`.
fn unmoved(cause: &str) -> String {
    refusal_line(&format!("reset --onto: {cause}. Nothing was changed"))
}

/// The refusal of a move while a driver is alive on the record, for `reason`.
fn driver_alive(reason: &str) -> String {
    unmoved(&format!(
        "refusing to move the record while a driver is alive on it - {reason}. Stop it, then run \
         this again"
    ))
}

/// A CLONE THAT CANNOT MOVE CHANGES NOTHING: given a clone whose record a driver is alive on, that
/// records on a server already, whose project has no id or whose log is still filed under its
/// directory's name, whose episode archive is not the log's or cannot be opened, or a process of a
/// gate, which has a store of its own, when a move is asked for, then it is refused naming the cause,
/// before any server is reached, and the log, the archive, the progress and `store.conn` stand as
/// they were.
#[test]
fn a_clone_that_cannot_move_its_record_is_refused_with_the_cause_and_changes_nothing() {
    const ON: &str = "kurrentdb://10.0.0.9:2113?tls=false";
    const SETUP_FIRST: &str = "Run `rigger setup` here first, commit .rigger/project.id, then run \
                               this again";
    /// What makes a clone one that cannot move, kept until the move was refused.
    type Prepare = fn(&Path) -> Option<HeldLock>;
    /// What the environment of the command sets.
    type Envs = &'static [(&'static str, &'static str)];
    let driver_alive_here = "a `rigger run` is running right now (it holds .rigger/step.lock)";
    let cases: [(&str, Prepare, Envs, String); 10] = [
        (
            "a run at work here",
            |root| Some(hold_step_lock(root)),
            &[],
            driver_alive(driver_alive_here),
        ),
        (
            "a server the environment names",
            |_| None,
            &[("KURRENTDB_CONN", ON)],
            unmoved(
                "this clone does not record on its local file while KURRENTDB_CONN is set, which \
                 names kurrentdb://10.0.0.9:2113: unset it, then run this again",
            ),
        ),
        (
            "another server store.conn names",
            |root| {
                write_store_conn(root, ON);
                None
            },
            &[],
            unmoved(
                "this clone records on kurrentdb://10.0.0.9:2113, not on a local file, and only a \
                 local record is moved",
            ),
        ),
        (
            "a gate's process",
            |_| None,
            &[(rigger::gate::STORE_FENCE_ENV, "/nowhere")],
            unmoved("a gate's process has a store of its own in place of this clone's record"),
        ),
        (
            "no project id",
            |root| {
                std::fs::remove_file(rigger_file(root, "project.id")).unwrap();
                None
            },
            &[],
            unmoved(&format!(
                "this project has no .rigger/project.id, the name every clone finds its record by \
                 on a server. {SETUP_FIRST}"
            )),
        ),
        (
            "a log filed under the directory's name",
            |root| {
                let name = Namespaced::scoped_name(&clone_at(root).1, "run");
                rigger_db(root, "events.db")
                    .execute("UPDATE events SET stream = ?1", [name])
                    .unwrap();
                None
            },
            &[],
            unmoved(&format!(
                "this project's record is still filed under its directory's name, from before it \
                 had a .rigger/project.id. {SETUP_FIRST}"
            )),
        ),
        (
            "an archive holding another event at the log's first position",
            |root| {
                with_store_file(root, EPISODE_ARCHIVE, |store| {
                    let other = [ev("DecisionMade", "{}")];
                    let appended = store.append("run", ExpectedRevision::Any, &other);
                    appended.expect("the other event lands");
                });
                None
            },
            &[],
            unmoved(&archive_not_the_logs("{archive}")),
        ),
        (
            "a log put back, one row behind the archive that holds all of its own",
            |root| {
                let log = rigger_file(root, "events.db");
                std::fs::copy(log, rigger_file(root, EPISODE_ARCHIVE)).unwrap();
                with_store_file(root, EPISODE_ARCHIVE, |store| {
                    let later = [ev("DecisionMade", "{}")];
                    let appended = store.append("run", ExpectedRevision::Any, &later);
                    appended.expect("the later event lands");
                });
                None
            },
            &[],
            unmoved(&archive_not_the_logs("{archive}")),
        ),
        (
            "a new log, with no row, beside the archive of an old one",
            |root| {
                let log = rigger_file(root, "events.db");
                std::fs::rename(log, rigger_file(root, EPISODE_ARCHIVE)).unwrap();
                with_store_file(root, "events.db", |_| ());
                None
            },
            &[],
            unmoved(&archive_not_the_logs("{archive}")),
        ),
        (
            "an archive that is no database",
            |root| {
                let archive = rigger_file(root, EPISODE_ARCHIVE);
                std::fs::write(archive, NOT_A_DATABASE_BYTES).unwrap();
                None
            },
            &[],
            unmoved(&format!("event store: {NOT_A_DATABASE}")),
        ),
    ];
    for (case, prepare, envs, refused) in cases {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        seed_a_supervisor_beat(root);
        let _held = prepare(root);
        let before = standing(root, None);
        let archive = rigger_file(root, EPISODE_ARCHIVE);
        let refused = refused.replace("{archive}", &archive.display().to_string());
        assert_eq!(onto(root, NOWHERE, envs), Err(refused), "{case}");
        assert_eq!(standing(root, None), before, "{case}");
    }
}

/// A SERVER THAT DOES NOT ANSWER: given a server nothing answers at, when a move onto it is asked for,
/// then the failure names it, never the credential, and nothing changes.
#[test]
fn a_move_onto_a_server_that_does_not_answer_fails_naming_it_and_changes_nothing() {
    let dir = a_clone_of(PROJECT);
    let root = dir.path();
    record_the_first_run(root, 10);
    seed_a_supervisor_beat(root);
    let before = standing(root, None);
    let (out, err, ok) = run_rigger(root, &["reset", "--onto", NOWHERE]);
    let said = failure_line(ok, &err).expect("no server, no move");
    let opens = "rigger: reset --onto: event store: kurrentdb: connect to \
                 kurrentdb://<redacted>@127.0.0.1:1?";
    assert!(said.starts_with(opens), "{said}");
    assert!(said.ends_with(". Nothing was changed"), "{said}");
    assert!(!format!("{out}{err}").contains("hunter2"), "{out}{err}");
    assert_eq!(standing(root, None), before);
}

/// A CREDENTIAL IS NOT REPEATED: given a connection string that names no scheme, when a move onto it is
/// asked for, then it is refused saying so, no word of it is printed, and nothing changes.
#[test]
fn a_move_onto_a_connection_string_with_no_scheme_is_refused_and_repeats_none_of_it() {
    let dir = a_clone_of(PROJECT);
    let root = dir.path();
    record_the_first_run(root, 10);
    let before = standing(root, None);
    let (out, err, ok) = run_rigger(root, &["reset", "--onto", "mover:hunter2@127.0.0.1:1"]);
    let refused = unmoved(
        "event store: kurrentdb: the connection string names no scheme, as \
         kurrentdb://<host>:<port> does",
    );
    assert_eq!(failure_line(ok, &err), Some(refused));
    for word in ["mover", "hunter2"] {
        assert!(!format!("{out}{err}").contains(word), "{out}{err}");
    }
    assert_eq!(standing(root, None), before);
}

/// ANOTHER CLONE'S DRIVER HOLDS THE RECORD TOO: given two clones on one local record and a driver of
/// one of them alive on it, when the other asks for the move, then it is refused naming that driver.
#[test]
fn a_move_is_refused_while_another_clones_driver_is_alive_on_the_shared_record() {
    let shared = a_clone_of(PROJECT);
    record_the_first_run(shared.path(), 10);
    let traces = DriverTraces::left(shared.path(), &[], Some(1_000));
    let dir = a_clone_of(PROJECT);
    let root = dir.path();
    let record = rigger_file(&shared.path().canonicalize().unwrap(), "events.db");
    let named = format!("sqlite:{}", record.display());
    write_store_conn(root, &named);
    let before = rows(shared.path(), "events.db");

    let refused = onto(root, NOWHERE, &traces.envs(&[]));

    assert_eq!(refused, Err(driver_alive(&one_registration_reason())));
    assert_eq!(conn_file(root), Some(named));
    assert_eq!(rows(shared.path(), "events.db"), before);
}

/// The spec a clone that could run something holds, and what its workflow declares: a critic, and a
/// stage of one unit.
const SPEC: &str = "specs/3-c.md";
const WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    adversary: critic\n    \
                        adjudicator: critic\nstages:\n  a:\n    agent: worker\n    on_pass: none\n";

/// A clone of the project with all a run and a critique of [`SPEC`] ask for, committed.
fn a_clone_that_could_run() -> tempfile::TempDir {
    let dir = a_clone_of(PROJECT);
    init_repo(dir.path());
    let agent = |id: &str| format!("---\nid: {id}\nmodel: sonnet\ntools: [Read]\n---\nDo it.\n");
    let agents = [("worker", &*agent("worker")), ("critic", &*agent("critic"))];
    let spec = "# c\n\n## Done when\n\n- [ ] c works\n";
    write_spec_project(dir.path(), &agents, WORKFLOW, SPEC, spec);
    commit_definitions(dir.path());
    dir
}

/// THE OLD FILE TAKES NO MORE: given a record that moved, and three clones still on its old file - the
/// one whose own file it is, one that names it by its whole path and one that names it through a
/// symbolic link - when any command that would record there is run in any of them, then it is refused
/// saying the record moved and where, and nothing is recorded, pruned, branched or locked.
#[cfg(unix)]
#[test]
fn no_command_of_any_clone_records_on_the_old_file_of_a_record_that_moved() {
    with_kurrentdb(|conn| {
        let clones = [(); 3].map(|()| a_clone_that_could_run());
        let [own, by_path, by_link] = clones.each_ref().map(tempfile::TempDir::path);
        record_the_first_run(own, 10);
        record_the_rest(own);
        assert!(onto(own, conn, &[]).is_ok());
        stopped_before_the_switch(own);
        let dir = own.canonicalize().unwrap().join(".rigger");
        write_store_conn(by_path, &format!("sqlite:{}/events.db", dir.display()));
        let links = tempfile::tempdir().unwrap();
        let link = links.path().canonicalize().unwrap().join("link");
        std::os::unix::fs::symlink(&dir, &link).unwrap();
        write_store_conn(by_link, &format!("sqlite:{}/events.db", link.display()));

        let refused = Some(refusal_line(&moved_away(conn)));
        let decision = r#"{"id":"d-late","summary":"too late"}"#;
        let recording: [&[&str]; 12] = [
            &["emit", "DecisionMade", decision],
            &["result", SPAWN, "done"],
            &["hold", "--reason", "wait"],
            &["release"],
            &["resume-unit", "a"],
            &["run", SPEC, "--base", "HEAD"],
            &["critique", SPEC],
            &["canary"],
            &["reset", "--runs"],
            &["reset", "--derived"],
            &["reset", "--derived", "--force-live"],
            &["reset", "--build-cache", "--runs"],
        ];
        for root in [own, by_path, by_link] {
            let standing = || {
                let files = ["events.db", EPISODE_ARCHIVE].map(|file| rows(own, file));
                let git = [["branch", "--all"], ["worktree", "list"]].map(|of| git_out(root, &of));
                let locked = rigger_file(root, "step.lock").exists();
                (files, git, locked)
            };
            let before = standing();
            for args in recording {
                let (_, err, ok) = run_rigger(root, args);
                assert_eq!(failure_line(ok, &err), refused, "{args:?} in {root:?}");
                assert!(
                    standing() == before,
                    "{args:?} in {root:?} changed something"
                );
            }
        }
    });
}

/// THE OLD FILE STILL ANSWERS, AND SAYS SO: given a record that moved and a clone still on its old file,
/// when a command that only reads the record is run there, then it succeeds and says once, beside its
/// answer, that the record moved and where; and the file's rows stand as they were.
#[test]
fn each_command_that_reads_the_old_file_of_a_record_that_moved_says_it_moved() {
    with_kurrentdb(|conn| {
        let dir = a_clone_that_could_run();
        let root = dir.path();
        record_the_first_run(root, 10);
        record_the_rest(root);
        run_rigger_ok(root, &["reset", "--runs"]);
        setup_ok(root, &[]);
        // Derived rows, which a setup deletes from a log that has not moved.
        seed_derived_duplicates(root);
        assert!(onto(root, conn, &[]).is_ok());
        stopped_before_the_switch(root);
        let files = || ["events.db", EPISODE_ARCHIVE].map(|file| rows(root, file));
        let before = files();

        let note = format!("note: {}", moved_away(conn));
        let reading: [&[&str]; 20] = [
            &["owed"],
            &["peers"],
            &["stats"],
            &["stats", "--all"],
            &["stats", "--canary"],
            &["status"],
            &["status", "--line"],
            &["status", "--json"],
            &["watch", "--once"],
            &["prime"],
            &["graph", "--show", "d-1"],
            &["graph", "--around", "d-1"],
            &["graph", "--lookup", "d-1"],
            &["validate"],
            &["replay", "r1", "--against", "HEAD"],
            &["dash"],
            &["reset"],
            &["graph", "build"],
            &["playbooks", "--rebuild"],
            &["setup"],
        ];
        for args in reading {
            let (out, err, ok) = run_reading(root, args);
            assert!(ok, "{args:?}: {out}{err}");
            let said = err.lines().filter(|line| *line == note).count();
            assert_eq!(said, 1, "{args:?}: {err}");
            assert_eq!(files(), before, "{args:?}");
        }
    });
}

/// A RUN IS NOT BROUGHT BACK ON THE OLD FILE: given a record that moved and a clone still on its old file
/// whose driver died, when a person asks for its status there, then rigger says it relaunched nothing
/// and that the record moved, and the dead driver's record stands as it was.
#[test]
fn a_run_whose_driver_died_is_not_relaunched_on_the_old_file_of_a_record_that_moved() {
    with_kurrentdb(|conn| {
        let dir = a_clone_that_could_run();
        let root = dir.path();
        record_the_first_run(root, 10);
        assert!(onto(root, conn, &[]).is_ok());
        stopped_before_the_switch(root);
        let kept = json!({
            "dir": root.canonicalize().unwrap().join(".rigger"),
            "cwd": root, "args": ["run", "--adopt", "r1"], "run": "r1",
        })
        .to_string();
        std::fs::write(rigger_file(root, "step.lock"), &kept).unwrap();

        let (out, err, ok) = run_rigger(root, &["status"]);

        assert!(ok, "{out}{err}");
        let line = format!(
            "rigger: no driver is alive for run r1, and rigger relaunched nothing: {}",
            moved_away(conn)
        );
        let said = format!("{out}{err}");
        assert_eq!(
            said.lines().filter(|said| *said == line).count(),
            1,
            "{said}"
        );
        assert_eq!(driver_record(root), kept);
        assert!(!rigger_file(root, "driver.out").exists());
    });
}

/// A STOP ON EITHER SIDE OF THE MARK IS FINISHED: given a move that stops at a record it cannot read,
/// then one that stops as it sets its clone to the server, when each is run again, then after the first
/// the old file still records, and what it recorded reaches the server; after the second it takes no
/// record, not from a command nor through a store opened before the move, says where the record went, and
/// is moved nowhere else; and the move is finished from the clone that began it and from another on that
/// file.
#[test]
fn a_move_stopped_before_or_after_the_old_file_was_marked_is_finished_with_no_record_lost() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        record_the_rest(root);
        let server = endpoint_label(conn);
        let refused = Some(refusal_line(&moved_away(conn)));
        let decides = |root: &Path, id: &str| {
            let decision = json!({"id": id, "summary": "made between two moves"}).to_string();
            let (_, err, ok) = run_rigger(root, &["emit", "DecisionMade", &decision]);
            failure_line(ok, &err)
        };

        // Only the move reads the canary's stream among all it does.
        let log = rigger_db(root, "events.db");
        let canary = "WHERE stream LIKE '%-canary'";
        let kept: i64 = log
            .query_row(
                &format!("SELECT recorded_at FROM events {canary}"),
                [],
                |row| row.get(0),
            )
            .unwrap();
        let set = format!("UPDATE events SET recorded_at = ?1 {canary}");
        assert_eq!(log.execute(&set, ["no time"]).unwrap(), 1);
        let said = onto(root, conn, &[]).expect_err("a row that cannot be read");
        assert_eq!(log.execute(&set, [kept]).unwrap(), 1);
        drop(log);
        let opens =
            format!("rigger: reset --onto: the move onto {server} stopped before its end: ");
        assert!(said.starts_with(&opens), "{said}");
        assert_eq!(decides(root, "d-between"), None, "the file still records");

        let events_db = rigger_file(root, "events.db");
        let opened_before = sqlite::Store::open(events_db.to_str().unwrap()).unwrap();
        let scratch = rigger_file(root, "tmp");
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::write(&scratch, "").unwrap();
        let said = onto(root, conn, &[]).expect_err("nowhere to write store.conn");
        std::fs::remove_file(&scratch).unwrap();
        let opens = format!("rigger: reset --onto: the whole record is on {server}, but ");
        assert!(said.starts_with(&opens), "{said}");
        let whole = local_record(root, PROJECT);
        assert_eq!(on_the_server(conn, PROJECT), whole);
        assert!(events_on(conn, PROJECT)
            .iter()
            .any(|event| event.data.windows(9).any(|at| at == b"d-between")));

        assert_eq!(decides(root, "d-late"), refused);
        let late = [ev("LessonLearned", r#"{"id":"l-late"}"#)];
        let stream = Namespaced::scoped_name(PROJECT, "run");
        let appended = opened_before.append(&stream, ExpectedRevision::Any, &late);
        assert_eq!(
            appended.map_err(|e| e.to_string()).unwrap_err(),
            format!("event store: {}", moved_away(conn))
        );
        assert_eq!(local_record(root, PROJECT), whole);
        assert_eq!(onto(root, NOWHERE, &[]), Err(unmoved(&moved_away(conn))));

        let other = a_clone_of(PROJECT);
        let named = events_db.canonicalize().unwrap();
        write_store_conn(other.path(), &format!("sqlite:{}", named.display()));
        assert_eq!(decides(other.path(), "d-late"), refused);
        for root in [other.path(), root] {
            assert_eq!(onto(root, conn, &[]), Ok(moved(conn, 0, whole.len())));
            assert_eq!(on_the_server(conn, PROJECT), whole);
            assert_eq!(conn_file(root), Some(format!("{conn}\n")));
        }
        assert_eq!(decides(root, "d-there"), None);
        assert_eq!(on_the_server(conn, PROJECT).len(), whole.len() + 1);
        assert_eq!(local_record(root, PROJECT), whole);
    });
}

/// AN AGENT'S OWN SERVER TAKES NO MORE EITHER: given an agent's MCP server at work on the local file and
/// one started there once the record moved, when each is asked to record a decision, then the one at work
/// records it before the move and not after, both answer with the refusal saying the record moved and
/// where, and the file and the server hold what they held when the move ended.
#[test]
fn an_agents_mcp_server_records_nothing_on_the_old_file_of_a_record_that_moved() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        let serve = || McpSession::start_with(root, &["mcp", "--spawn", SPAWN]);
        let decide = |agent: &mut McpSession, id: &str| {
            let decision = json!({"id": id, "summary": "an agent's"});
            let asked = json!({"type": "DecisionMade", "data": decision});
            agent.tool_call("rigger_emit", asked)
        };
        let mut at_work = serve();
        let taken = decide(&mut at_work, "d-before");
        assert_eq!(taken.get("error"), None, "{taken}");
        let whole = local_record(root, PROJECT);
        assert_eq!(whole.len(), 11);

        assert_eq!(onto(root, conn, &[]), Ok(moved(conn, whole.len(), 0)));
        stopped_before_the_switch(root);

        for (case, mut agent) in [("at work", at_work), ("started since", serve())] {
            let answer = decide(&mut agent, "d-late");
            assert_eq!(answer.get("result"), None, "{case}: {answer}");
            let said = answer["error"]["message"].as_str().unwrap_or_default();
            assert_eq!(said, format!("event store: {}", moved_away(conn)), "{case}");
            agent.finish_cleanly();
        }
        assert_eq!(local_record(root, PROJECT), whole);
        assert_eq!(on_the_server(conn, PROJECT), whole);
    });
}

/// NOTHING SLIPS BETWEEN: given a writer that goes on recording on the old file while its record moves,
/// when the move is over, then every record the file took is on the server, in the order it took them.
#[test]
fn every_record_the_old_file_took_while_it_moved_is_on_the_server() {
    with_kurrentdb(|conn| {
        let dir = a_clone_of(PROJECT);
        let root = dir.path();
        record_the_first_run(root, 10);
        let over = AtomicBool::new(false);
        let (recorded, heard) = std::sync::mpsc::channel();
        let moving = std::thread::scope(|scope| {
            scope.spawn(|| {
                with_run_store(root, |store| loop {
                    // One more is asked for once the move is over, so a file that takes it is caught.
                    let last = over.load(Ordering::SeqCst);
                    let lesson = [ev("LessonLearned", r#"{"id":"l"}"#)];
                    let taken = store.append("run", ExpectedRevision::Any, &lesson);
                    recorded.send(taken.is_ok()).unwrap();
                    if last {
                        break;
                    }
                    // The file is free between two records, so the move is never starved of it.
                    std::thread::sleep(Duration::from_millis(20));
                })
            });
            // The writer is at work before the move begins.
            let next = || heard.recv_timeout(Duration::from_secs(60)).unwrap();
            assert_eq!([next(), next()], [true; 2]);
            let moved = onto(root, conn, &[]);
            over.store(true, Ordering::SeqCst);
            moved
        });
        let whole = local_record(root, PROJECT);
        assert_eq!(moving, Ok(moved(conn, whole.len(), 0)));
        assert!(whole.len() > 11, "{} recorded meanwhile", whole.len());
        assert!(on_the_server(conn, PROJECT) == whole, "{}", whole.len());
    });
}

/// THE FLAG STANDS ALONE: given `--onto` with no connection string after it, or beside any other of
/// the command's flags or itself, when the reset is asked for, then it is refused saying how it is
/// given, in words that hold no part of the connection string, and no prune beside it runs.
#[test]
fn the_flag_is_refused_without_its_connection_string_and_beside_any_other() {
    let dir = a_clone_of(PROJECT);
    let root = dir.path();
    record_the_first_run(root, 10);
    let before = standing(root, None);
    let usage = "rigger reset --onto <connection string>";
    let unnamed =
        format!("reset --onto: name the server to move this clone's record onto: {usage}");
    let beside =
        format!("reset --onto: a move is asked for by itself, with no other flag: {usage}");
    let joined = format!("--onto={NOWHERE}");
    let cases: [(&[&str], &str); 8] = [
        (&["--onto"], &unnamed),
        (&[&joined], &unnamed),
        (&["--onto", ""], &unnamed),
        (&["--onto", "--runs"], &unnamed),
        (&["--onto", NOWHERE, "--runs"], &beside),
        (&["--runs", "--onto", NOWHERE], &beside),
        (&["--onto", NOWHERE, "--onto", NOWHERE], &beside),
        (&["--onto", NOWHERE, "--force-live"], &beside),
    ];
    for (flags, refused) in cases {
        let args: Vec<&str> = ["reset"].iter().chain(flags).copied().collect();
        let (out, err, ok) = run_rigger(root, &args);
        assert_eq!(out, "", "{flags:?}");
        assert_eq!(
            failure_line(ok, &err),
            Some(refusal_line(refused)),
            "{flags:?}"
        );
        assert_eq!(standing(root, None), before, "{flags:?}");
    }
}
