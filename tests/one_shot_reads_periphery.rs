//! Periphery (contract / API / integration) tests for spec 101 criterion 2: ONE-SHOT COMMANDS READ
//! FROM THE BOUNDARY. `rigger status`, `rigger watch`, the first read of the dash's state, the side-car behind
//! `rigger peers`, the MCP tools, the worker couriers (`result`, `hook stop-failure`,
//! `resume-unit`) and `rigger run` read the run's own events from its boundary,
//! with the perception types excluded, the carried-over knowledge (decisions, lessons, findings)
//! read by type only where a read folds what earlier runs carry over (spec 190), their questions
//! alone for `rigger status` and the dash's state (spec 206), every run's start for the readable
//! `rigger status` alone, which names the runs other clones have live (spec 216), and the run's
//! progress from its own stream. These run OUTSIDE the crate and guard what the inside-out tests are structurally blind to:
//!
//!  - the in-crate tests count the read over a bare `:memory:` store; nothing drives the product's
//!    own composition - a project namespace over a file-backed `events.db` another project shares -
//!    and pins that the namespace forwards each typed read to the backend as ONE typed read of its
//!    own scoped stream, so the store (not the caller) refuses what the selection refuses;
//!  - the MCP tools used to hold a side-car subscription; nothing outside the crate pins that each
//!    call now reads afresh (a decision recorded between two calls is seen by the second, at the
//!    cost of exactly one more read), nor that the spawn-bound `rigger_progress` stamps the run the
//!    boundary read names;
//!  - no counting double reaches into the compiled binary, so the binary tests make any read past
//!    the slice observable instead: each perception event and every superseded run's own event in a
//!    real 200,000-event log is made undecodable, so a command that materialized even one of them
//!    would fail - and a control proves the poison does fail a command that reads it.

use crate::common;

use std::io::Cursor;
use std::path::Path;
use std::process::Stdio;

use common::cli::{
    poison, rewrite_run_stream, rigger_file, run_rigger, run_stream_identity, temp_store_project,
};
use common::fixtures::{
    answering, asking_about, ev, generation_ingested, numbered_decision, numbered_decision_line,
    plain_records, positions_of, run_started, seed_one_shot_fixture, seed_one_shot_progress,
    stand_in_launches, types_of, CountedRead, HandBuiltLog, OneShotFixture, PreLedgerStore,
    ReadCountingStore, ONE_SHOT_PERCEPTION_TYPES, RECORD_EACH_LAUNCH,
};
use rigger::conductor::STREAM;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, Event, EventStore, ExpectedRevision, Filter, TypeSelection};
use rigger::mcpserver::Server;
use serde_json::{json, Value};

/// The carried-over types, spelled out: a run read hands back every one of them from every run.
const CARRY_OVER: [&str; 3] = ["DecisionMade", "LessonLearned", "ReviewFinding"];

/// The `id` field of each event's JSON payload, in order (empty when it has none).
fn payload_ids(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .map(|e| {
            let body: Value = serde_json::from_slice(&e.data).unwrap_or(Value::Null);
            body["id"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

/// `beta`'s history in a shared `events.db`: a run started as `run`, a decision, a lesson, a
/// derived edge and a note - a neighbor whose records no read of another project's run may hold.
/// The edge is a row of a store recorded before the ledger, so `beta` records through a
/// [`PreLedgerStore`].
fn seed_beta_history(beta: &dyn EventStore, run: &str, decision: &str) {
    beta.append(
        STREAM,
        ExpectedRevision::Any,
        &[
            Event::new("RunStarted", format!(r#"{{"run":"{run}"}}"#).into_bytes())
                .with_meta("run_id", run),
            ev("DecisionMade", &format!(r#"{{"id":"{decision}"}}"#)),
            ev("LessonLearned", r#"{"id":"l-beta"}"#),
            ev("EdgeInferred", r#"{"from":"a","rel":"CALLS","to":"b"}"#),
            ev("RunNote", "{}"),
        ],
    )
    .unwrap();
}

/// Given one `events.db` file two projects share - `alpha` holding two superseded runs and 200,000
/// derived events before its current run's boundary, `beta` holding runs, decisions and derived
/// events of its own on both sides of alpha's history - when alpha's run is read through the
/// product's composition (a project namespace over the file-backed store), then:
///  - counted ABOVE the namespace, the read is exactly the boundary lookup, the carried-over
///    knowledge by type and the run slice from the boundary, materializing the run's own events
///    plus the carry-over and nothing of beta;
///  - counted BELOW the namespace, the backend is asked the same three questions of alpha's
///    scoped stream with the same selections - the typed read reaches the store as a typed read,
///    so the store refuses the perception types, never the caller after materializing them.
#[test]
fn a_project_namespace_over_a_shared_events_file_reads_its_run_as_one_typed_read_per_selection() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let pre_ledger = PreLedgerStore {
        db: &db,
        inner: &backend,
    };
    let alpha = Namespaced::new(&backend, "alpha");
    let beta = Namespaced::new(&pre_ledger, "beta");
    seed_beta_history(&beta, "beta-1", "d-beta-1");
    let fixture = seed_one_shot_fixture(&alpha, STREAM, &["the current campaign"]);
    seed_beta_history(&beta, "beta-2", "d-beta-2");

    let above = ReadCountingStore::new(&alpha);
    let events = rigger::run::read::read_run(&above, STREAM).unwrap();
    assert_eq!(above.reads(), fixture.read(STREAM));
    assert_eq!(above.materialized(), fixture.cost());
    assert_eq!(
        types_of(&events),
        [
            "DecisionMade",
            "LessonLearned",
            "ReviewFinding",
            "RunStarted",
            "RunNote",
            "DecisionMade",
            "ReviewFinding",
            "RunNote",
        ]
    );
    assert_eq!(
        payload_ids(&events),
        ["d-a", "l-a", "f-b", "", "", "d-c", "f-c", ""],
        "every run's carry-over and the current run, never beta's"
    );
    assert!(
        events.iter().all(|e| e.stream == STREAM),
        "the namespace hands the stream back unprefixed"
    );
    assert_eq!(events[3].revision, fixture.boundary);

    let counted_backend = ReadCountingStore::new(&backend);
    let below = Namespaced::new(&counted_backend, "alpha");
    let again = rigger::run::read::read_run(&below, STREAM).unwrap();
    let scoped = format!("{}{STREAM}", Namespaced::prefix_for("alpha"));
    assert_eq!(counted_backend.reads(), fixture.read(&scoped));
    assert_eq!(counted_backend.materialized(), fixture.cost());
    assert_eq!(
        payload_ids(&again),
        payload_ids(&events),
        "the same run whichever side of the namespace counts it"
    );
}

/// THE ROWS ONE STATUS AND ONE STATE REQUEST READ (spec 206), counted over the product's own
/// composition. Given an `events.db` file two projects share, where `alpha`'s earlier run holds a
/// question, its answer and a growing number of decisions, lessons and findings that are not
/// questions, and `beta` a question of its own, when alpha's run is read as status and the dash read
/// it, with the store's question index and without it, as a log from before it is, then each
/// call hands back the same number of rows however many of those records there are, counted above the
/// namespace and below it, where the backend is asked for the records of questions of alpha's scoped
/// stream alone. The read of all that earlier runs carry over hands back three more for each.
#[test]
fn a_read_with_questions_hands_back_as_many_rows_however_many_other_records_earlier_runs_left() {
    let decided = |payload: Value| ev("DecisionMade", &payload.to_string());
    for (plain, indexed) in [(0, true), (1, true), (7, true), (0, false), (7, false)] {
        let case = format!("{plain} of each other record, indexed: {indexed}");
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("events.db");
        let backend = Store::open(db.to_str().unwrap()).unwrap();
        if !indexed {
            (rusqlite::Connection::open(&db).unwrap())
                .execute_batch("DROP INDEX idx_events_question")
                .unwrap();
        }
        assert_eq!(backend.has_question_index().unwrap(), indexed, "{case}");
        let alpha = Namespaced::new(&backend, "alpha");
        let beta = Namespaced::new(&backend, "beta");
        let events = [
            vec![
                run_started("r1", &[]),
                decided(asking_about("q-1", "specs/x.md")),
            ],
            plain_records(plain),
            vec![
                decided(answering("a-1", "q-1", "wait")),
                run_started("r2", &[]),
                decided(json!({"id": "d-run"})),
                ev("RunNote", "{}"),
            ],
        ]
        .concat();
        let of_beta = [decided(asking_about("q-beta", "specs/x.md"))];
        for (store, events) in [(&beta, &of_beta[..]), (&alpha, &events)] {
            store
                .append(STREAM, ExpectedRevision::NoStream, events)
                .unwrap();
        }
        let cost = OneShotFixture {
            boundary: 3 + 3 * plain as i64,
            run_events: 3,
            carry_over: 3 + 3 * plain,
        };

        let above = ReadCountingStore::new(&alpha);
        let read = rigger::run::read::read_run_with_questions(&above, STREAM).unwrap();
        assert_eq!(above.reads(), cost.read_with_questions(STREAM, 2), "{case}");
        assert_eq!(
            payload_ids(&read),
            ["q-1", "a-1", "", "d-run", ""],
            "{case}"
        );
        assert!(read.iter().all(|e| e.stream == STREAM), "{case}");

        let counted_backend = ReadCountingStore::new(&backend);
        let below = Namespaced::new(&counted_backend, "alpha");
        let again = rigger::run::read::read_run_with_questions(&below, STREAM).unwrap();
        let scoped = format!("{}{STREAM}", Namespaced::prefix_for("alpha"));
        assert_eq!(
            counted_backend.reads(),
            cost.read_with_questions(&scoped, 2),
            "{case}"
        );
        assert_eq!(again, read, "{case}");

        let whole = ReadCountingStore::new(&alpha);
        rigger::run::read::read_run(&whole, STREAM).unwrap();
        assert_eq!(whole.reads(), cost.read(STREAM), "{case}");
    }
}

/// One JSON-RPC `tools/call` of `name` with `args` against `server`, answered in full.
fn call_tool(server: &Server, name: &str, args: Value) -> Value {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": name, "arguments": args},
    });
    let mut out = Vec::new();
    server
        .run(Cursor::new(format!("{request}\n")), &mut out)
        .unwrap();
    serde_json::from_slice(&out).unwrap_or_else(|e| {
        panic!(
            "{name} answers one JSON reply ({e}): {}",
            String::from_utf8_lossy(&out)
        )
    })
}

/// The record lines a `rigger_peers` reply holds, best first.
fn records(reply: &Value) -> Vec<String> {
    reply["result"]["structuredContent"]["records"]
        .as_array()
        .unwrap_or_else(|| panic!("a records array: {reply}"))
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

/// Given a spawn-bound MCP server over the 200,000-note log, when an agent calls
/// `rigger_peers` scoped to a file, a peer then records a decision about that file, and the agent
/// calls `rigger_peers` again and reports progress, then every call is exactly one read of the
/// run from its boundary - a peers call with the typed carry-over, a progress call the run's start alone -
/// the second peers call sees the new decision
/// LIVE at the cost of one more carried-over event, and `rigger_progress` stamps its report with
/// the run the boundary read names.
#[test]
fn every_mcp_peers_and_progress_call_reads_the_run_afresh_from_its_boundary() {
    let inner = Store::open(":memory:").unwrap();
    let fixture = seed_one_shot_fixture(&inner, STREAM, &["the current campaign"]);
    let store = ReadCountingStore::new(&inner);
    let progress_inner = Store::open(":memory:").unwrap();
    seed_one_shot_progress(&progress_inner, 1);
    let progress = ReadCountingStore::new(&progress_inner);
    let scratch = tempfile::tempdir().unwrap();
    let server = Server::new(&store, STREAM)
        .with_progress(&progress, scratch.path().to_str().unwrap())
        .with_spawn("u/implementer#0");

    let first = call_tool(&server, "rigger_peers", json!({"files": ["c.rs"]}));
    assert_eq!(
        records(&first),
        [
            "finding f-c | LIVE | by lens | found c",
            "decision d-c | LIVE | chose d-c"
        ]
    );
    assert_eq!(store.reads(), fixture.read(STREAM));

    inner
        .append(
            STREAM,
            ExpectedRevision::Any,
            &[ev(
                "DecisionMade",
                r#"{"id":"d-new","summary":"chose new","governs":["c.rs"]}"#,
            )],
        )
        .unwrap();
    let after = OneShotFixture {
        run_events: fixture.run_events + 1,
        carry_over: fixture.carry_over + 1,
        ..fixture
    };

    let second = call_tool(&server, "rigger_peers", json!({"files": ["c.rs"]}));
    assert_eq!(
        records(&second),
        [
            "decision d-new | LIVE | chose new",
            "finding f-c | LIVE | by lens | found c",
            "decision d-c | LIVE | chose d-c"
        ],
        "a decision recorded between two calls is seen by the second"
    );
    assert_eq!(
        store.reads(),
        [fixture.read(STREAM), after.read(STREAM)].concat()
    );

    let reported = call_tool(&server, "rigger_progress", json!({"activity": "probing"}));
    assert_eq!(reported["result"]["structuredContent"], json!({}));
    assert_eq!(
        store.reads(),
        [
            fixture.read(STREAM),
            after.read(STREAM),
            after.read_id(STREAM)
        ]
        .concat()
    );
    assert_eq!(store.materialized(), fixture.cost() + after.cost() + 1);
    assert_eq!(progress.reads(), [], "recording progress reads nothing");

    let recorded = rigger::progress::read_run(&progress_inner, "run-c").unwrap();
    assert_eq!(
        recorded
            .iter()
            .map(|e| e.meta.get("run_id").map(String::as_str))
            .collect::<Vec<_>>(),
        [Some("run-c"), Some("run-c")],
        "the report is stamped with the run the boundary read names, on that run's stream"
    );
}

/// `rigger <args>` in `root`, which must succeed; its stdout.
fn rigger_ok(root: &Path, args: &[&str]) -> String {
    let (out, err, ok) = run_rigger(root, args);
    assert!(ok, "rigger {args:?} must succeed; stderr:\n{err}");
    out
}

/// `rigger run <args>` in `root` with the stand-in host answering every `Do the unit.` spawn
/// `done`, which must succeed; the spawn of each launch, in launch order. The launches are read
/// from the stand-in's own record, never from the store, so the poisoned log is read only by the
/// run under test.
fn run_ok(root: &Path, args: &[&str]) -> Vec<String> {
    let (_out, err, ok, launched) = run_doing_the_unit(root, args);
    assert!(ok, "rigger run {args:?} must succeed; stderr:\n{err}");
    launched
}

/// `rigger run <args>` in `root` with the stand-in host answering every `Do the unit.` spawn
/// `done`: its stdout, its stderr, whether it succeeded and the spawn of each launch.
fn run_doing_the_unit(root: &Path, args: &[&str]) -> (String, String, bool, Vec<String>) {
    let scratch = tempfile::tempdir().unwrap();
    let args: Vec<&str> = std::iter::once("run").chain(args.iter().copied()).collect();
    let (out, err, ok, fake) = common::cli::run_on_arms(
        root,
        &args,
        scratch.path(),
        &format!("  *\"Do the unit.\"*)\n{RECORD_EACH_LAUNCH}    echo done ;;\n"),
    );
    let launches = fake.path().join("bin/launches");
    let launched = if launches.exists() {
        stand_in_launches(&launches)
            .into_iter()
            .map(|launch| launch.spawn)
            .collect()
    } else {
        Vec::new()
    };
    (out, err, ok, launched)
}

/// `rigger mcp` in `root`, answering one `rigger_peers` call on stdin; the reply's structured
/// content. The child is reaped through its own handle.
fn mcp_peers(root: &Path) -> Value {
    use std::io::Write;
    let mut child = common::rigger_courier()
        .arg("mcp")
        .current_dir(root)
        .env("RIGGER_NO_DASH", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn `rigger mcp`");
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "rigger_peers", "arguments": {}},
    });
    child
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{request}\n").as_bytes())
        .unwrap();
    let out = child.wait_with_output().expect("`rigger mcp` exits at EOF");
    assert!(
        out.status.success(),
        "rigger mcp: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let reply: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON reply ({e}): {}",
            String::from_utf8_lossy(&out.stdout)
        )
    });
    reply["result"]["structuredContent"].clone()
}

/// Seed `root`'s `events.db` with the one-shot fixture under the project's namespace, then
/// `current` (the current run's further events, appended through the same namespace), and make
/// each perception event and every superseded run's event outside the `read` types undecodable -
/// so a command that materializes even one of them fails. Returns how many superseded events it
/// poisoned.
fn seed_poisoned_project(
    root: &Path,
    criteria: &[&str],
    read: &[&str],
    current: impl FnOnce(&dyn EventStore),
) -> usize {
    let pre_ledger_rows = rigger::ingest::DERIVED_INDEX_TYPES.map(|t| ev(t, "{}"));
    let fixture = {
        let db = rigger_file(root, "events.db");
        let backend = Store::open(db.to_str().unwrap()).unwrap();
        let store = Namespaced::new(&backend, &run_stream_identity(root));
        let fixture = seed_one_shot_fixture(&store, STREAM, criteria);
        // The current run's slice also holds one row of each derived type, as a store recorded
        // them before the ledger.
        Namespaced::new(
            &PreLedgerStore {
                db: &db,
                inner: &backend,
            },
            &run_stream_identity(root),
        )
        .append(STREAM, ExpectedRevision::Any, &pre_ledger_rows)
        .unwrap();
        current(&store);
        fixture
    };
    let quoted = |types: &[&str]| {
        types
            .iter()
            .map(|t| format!("'{t}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let perception = quoted(&ONE_SHOT_PERCEPTION_TYPES);
    let poisoned = poison(root, &format!("type IN ({perception})"));
    assert_eq!(
        poisoned,
        pre_ledger_rows.len(),
        "every pre-ledger derived row is poisoned"
    );
    poison(
        root,
        &format!(
            "revision < {} AND type NOT IN ({}, {perception})",
            fixture.boundary,
            quoted(read),
        ),
    )
}

/// The run each report on `run-c`'s progress stream in `root` is stamped with, in log order.
fn report_stamps(root: &Path) -> Vec<Option<String>> {
    let progress_db = Store::open(rigger_file(root, "progress.db").to_str().unwrap()).unwrap();
    rigger::progress::read_run(
        &Namespaced::new(&progress_db, &run_stream_identity(root)),
        "run-c",
    )
    .unwrap()
    .iter()
    .map(|e| e.meta.get("run_id").cloned())
    .collect()
}

/// Given a project whose `events.db` holds two superseded runs and 200,000 notes before
/// the current run's boundary, with each perception event and every superseded run's own event made
/// undecodable, when the operator runs the one-shot commands, then each answers from the current
/// run and every run's carried-over knowledge - a command that read past its slice would have
/// materialized a poisoned event and failed. The readable `rigger status` alone reads the superseded
/// runs' starts, to tell which are another clone's and live (spec 216), so it answers before those are
/// poisoned too, and its machine shape and one line after. A control then poisons a carried-over event and the
/// run's own events, and the commands that read them fail: the poison is live, not inert.
#[test]
fn the_one_shot_commands_answer_from_the_run_without_materializing_a_derived_or_superseded_event() {
    let dir = temp_store_project();
    let root = dir.path();
    let read_by_status = [&CARRY_OVER[..], &["RunStarted"]].concat();
    assert_eq!(
        seed_poisoned_project(root, &["the current campaign"], &read_by_status, |_| {}),
        200_004,
        "both superseded runs' UnitStarted and notes are poisoned"
    );

    // `rigger status`: the current run, by its id.
    let status = rigger_ok(root, &["status"]);
    assert_eq!(
        status.lines().take(2).collect::<Vec<_>>(),
        ["run run-c", "- . 0/0 units . healthy"]
    );
    let superseded_starts = r#"type = 'RunStarted' AND meta NOT LIKE '%"run-c"%'"#;
    assert_eq!(poison(root, superseded_starts), 2);

    // `rigger peers`: every run's decisions, lessons and findings, newest first. `f-b` is an
    // earlier run's finding, so it reads HISTORICAL and ranks last; every other record reads LIVE
    // whichever run recorded it, as no record supersedes another.
    let every = [
        "finding f-c | LIVE | by lens | found c",
        "decision d-c | LIVE | chose d-c",
        "lesson l-a | LIVE | learned a",
        "decision d-a | LIVE | chose d-a",
        "finding f-b | HISTORICAL: recorded before this run | by lens | found b",
    ];
    assert_eq!(
        rigger_ok(root, &["peers"]),
        format!("{}\n", every.join("\n"))
    );
    assert_eq!(
        rigger_ok(root, &["peers", "c.rs"]),
        "finding f-c | LIVE | by lens | found c\n\
         decision d-c | LIVE | chose d-c\n"
    );

    // `rigger mcp`'s `rigger_peers`: the same records, answered on the first call.
    assert_eq!(mcp_peers(root), json!({"records": every}));

    // `rigger prime`: every run's decisions by type, newest first, from its decisions header on.
    assert_eq!(
        rigger_ok(root, &["prime"])
            .lines()
            .skip_while(|line| *line != "# Rigger: recent decisions")
            .collect::<Vec<_>>(),
        [
            "# Rigger: recent decisions",
            "- d-c: chose d-c",
            "- d-a: chose d-a"
        ]
    );

    // `rigger status`'s machine shape and one line, which name no other run.
    assert_eq!(rigger_ok(root, &["status", "--json"]), "[]\n");
    assert_eq!(
        rigger_ok(root, &["status", "--line"]),
        "- . 0/0 units . healthy\n"
    );

    // `rigger watch --once`: a healthy run reports nothing.
    assert_eq!(rigger_ok(root, &["watch", "--once"]), "");

    // The dash's state and its events: the current run alone. The second request goes on by the stream to
    // the perception events, which it cannot read, and is answered by a first read, which never does.
    let (served, err, ok) = common::cli::dash_answers(root, ["/api/state", "/api/events"]);
    assert!(ok, "rigger dash must succeed; stderr:\n{err}");
    let served = served.map(|view| view.to_string()).concat();
    assert!(
        served.contains("run-c") && served.contains("the current campaign"),
        "the dash shows the current run: {served}"
    );
    assert!(
        !served.contains("run-a")
            && !served.contains("run-b")
            && !served.contains("prior campaign"),
        "the dash shows no superseded run: {served}"
    );

    // `rigger progress`: the report is stamped with the run the boundary read names.
    rigger_ok(root, &["progress", "u/implementer#0", "probing"]);
    assert_eq!(report_stamps(root), [Some("run-c".to_string())]);

    // Control: a poisoned carried-over event is read, so `rigger peers` fails on it ...
    assert_eq!(poison(root, "type = 'LessonLearned'"), 1);
    let (_out, _err, ok) = run_rigger(root, &["peers"]);
    assert!(!ok, "a command that materializes a poisoned event fails");
    // ... and poisoned events of the run's own fail `rigger status --line`, which answered above.
    assert_eq!(poison(root, "type = 'RunNote' AND meta != X'ff'"), 2);
    let (_out, _err, ok) = run_rigger(root, &["status", "--line"]);
    assert!(
        !ok,
        "a command that materializes a poisoned run event fails"
    );
}

/// Given the same poisoned project with an earlier run's lesson undecodable too, when an agent
/// runs `rigger progress` and `rigger result`, which fold the current run alone (spec 190), then
/// each records: a command that read what earlier runs carry over would have materialized the
/// lesson and failed. The control is `rigger peers`, which folds the carry-over and fails on that
/// lesson.
#[test]
fn the_commands_that_fold_the_current_run_alone_never_materialize_an_earlier_runs_lesson() {
    let dir = temp_store_project();
    let root = dir.path();
    let spawn = "u/implementer#0";
    seed_poisoned_project(root, &["the current campaign"], &CARRY_OVER, |_| {});
    assert_eq!(poison(root, "type = 'LessonLearned'"), 1);

    let (_out, _err, ok) = run_rigger(root, &["peers"]);
    assert!(!ok, "a command that folds the carry-over reads the lesson");

    rigger_ok(root, &["progress", spawn, "probing"]);
    assert_eq!(report_stamps(root), [Some("run-c".to_string())]);

    let recorded = rigger_ok(root, &["result", spawn, "done"]);
    assert!(
        recorded.starts_with("recorded result for u/implementer#0 (position "),
        "{recorded}"
    );
}

/// Given the same poisoned project with a spawn parked and a unit escalated in the current run,
/// when a worker's couriers run - `rigger hook stop-failure` and `rigger result` (then
/// `--supersede` over the standing result) - and the operator runs `rigger resume-unit`, then each
/// answers from the current run: a courier that read past the run's slice would have materialized
/// a poisoned event and failed.
#[test]
fn the_worker_couriers_answer_from_the_run_without_materializing_a_derived_or_superseded_event() {
    let dir = temp_store_project();
    let root = dir.path();
    let spawn = "u/implementer#0";
    seed_poisoned_project(root, &["the current campaign"], &CARRY_OVER, |store| {
        rigger::spawn_store::park_in_run(
            store,
            &rigger::spawn::SpawnRequest {
                id: spawn.to_string(),
                unit: "u".to_string(),
                stage: "u".to_string(),
                prompt: "probe the run".to_string(),
                ..Default::default()
            },
            "run-c",
            "",
        )
        .unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[
                    ev("UnitStarted", r#"{"id":"uc"}"#).with_meta("run_id", "run-c"),
                    ev("UnitEscalated", r#"{"id":"uc"}"#).with_meta("run_id", "run-c"),
                ],
            )
            .unwrap();
    });

    let (_, hooked, ok) = run_rigger(
        root,
        &[
            "hook",
            "stop-failure",
            "--spawn",
            spawn,
            "--class",
            "rate_limit",
        ],
    );
    assert!(
        ok && hooked.starts_with("stop-failure recorded for u/implementer#0"),
        "{hooked}"
    );
    let recorded = rigger_ok(root, &["result", spawn, "done"]);
    assert!(
        recorded.starts_with("recorded result for u/implementer#0"),
        "{recorded}"
    );
    let rerecorded = rigger_ok(root, &["result", spawn, "--supersede", "done again"]);
    assert!(
        rerecorded.starts_with("recorded result for u/implementer#0"),
        "{rerecorded}"
    );
    let resumed = rigger_ok(root, &["resume-unit", "uc"]);
    assert!(resumed.starts_with("resumed unit \"uc\""), "{resumed}");
}

/// Given a project that is NOT a git repo (so the run walks no tree and ingests nothing) whose
/// `events.db` holds two superseded runs and 200,000 notes before the current run's
/// boundary, with each perception event and every superseded run's own event made undecodable, when
/// the operator runs `rigger run`, then the run adopts the current run, requests the stage's spawn
/// in it and finishes on its answer - a run that read past the run's slice, or took the ingest
/// seed's derived read without ingesting, would have materialized a poisoned event and failed.
#[test]
fn a_run_that_does_not_ingest_advances_the_run_without_materializing_a_derived_or_superseded_event()
{
    let dir = common::cli::temp_repoless_project();
    let root = dir.path();
    common::cli::seed_store(root);
    common::cli::write_workflow(root, "");
    // Started over no criteria, as a run given no spec starts one, so the run adopts it.
    seed_poisoned_project(root, &[], &CARRY_OVER, |_| {});

    assert_eq!(
        run_ok(root, &[]),
        ["a/implementer#0"],
        "the run launches the stage's spawn"
    );
    let newest = common::cli::with_run_store(root, |store| {
        rigger::run::read::read_current_run_id(store, STREAM).unwrap()
    });
    let line = rigger_ok(root, &["status", "--line"]);
    assert_eq!(
        (newest.as_deref(), &*line),
        (Some("run-c"), "a . 0/1 units . working\n"),
        "the run advanced the run it adopted - no new run was minted (the stage's `on_pass: none` \
         lands nothing, so its unit is not counted integrated)"
    );

    // Control: the run does materialize the run's own events, so poisoning one fails it - the
    // poison is live for the run, not inert.
    assert_eq!(poison(root, "type = 'RunNote' AND meta != X'ff'"), 2);
    let (_out, err, ok, _launched) = run_doing_the_unit(root, &[]);
    assert!(
        !ok,
        "a run that materializes a poisoned run event fails: {err}"
    );
}

/// Given a live run whose earlier progress reports a binary predating the per-run progress
/// streams wrote to the one shared `progress` stream, when the binary is refreshed and the run
/// reads its progress, then those earlier reports are not read (the run's own stream holds none
/// of them) while the next report is.
#[test]
fn a_refresh_to_per_run_progress_streams_drops_a_live_runs_earlier_reports() {
    let store = Store::open(":memory:").unwrap();
    let body = json!({"id": "u/implementer#0", "activity": "before the refresh"});
    store
        .append(
            "progress",
            ExpectedRevision::Any,
            &[
                Event::new("AgentProgress", serde_json::to_vec(&body).unwrap())
                    .with_meta("run_id", "run-c"),
            ],
        )
        .unwrap();
    assert_eq!(
        rigger::progress::read_run(&store, "run-c").unwrap().len(),
        0
    );

    rigger::progress_store::record(&store, "run-c", "u/implementer#0", "after the refresh")
        .unwrap();
    let reports = rigger::progress::read_run(&store, "run-c").unwrap();
    assert_eq!(
        reports
            .iter()
            .map(|e| serde_json::from_slice::<Value>(&e.data).unwrap()["activity"].clone())
            .collect::<Vec<_>>(),
        [json!("after the refresh")]
    );
}

/// The splitter the step tests count a command's reads with: a call sequence is some number of
/// reads of the run with the carry-over and some number of reads of the current run alone, in any
/// order and whatever they materialized, or it holds a call that fits neither.
#[test]
fn a_call_sequence_splits_into_reads_of_the_run_or_fits_none() {
    let fixture = OneShotFixture {
        boundary: 7,
        run_events: 5,
        carry_over: 3,
    };
    // The same calls with other counts, which the split does not read.
    let other = OneShotFixture {
        run_events: 1,
        carry_over: 1,
        ..fixture
    };
    let whole = fixture.read(STREAM);
    let current = fixture.read_current(STREAM);
    let moved = OneShotFixture {
        boundary: 8,
        ..fixture
    };
    for (row, calls, expected) in [
        ("no call", vec![], Some((0, 0))),
        ("one read", whole.clone(), Some((1, 0))),
        ("one current-run read", current.clone(), Some((0, 1))),
        (
            "both, in any order, with other counts",
            [
                current.clone(),
                other.read(STREAM),
                other.read_current(STREAM),
            ]
            .concat(),
            Some((1, 2)),
        ),
        ("a read cut short", whole[..2].to_vec(), None),
        ("a lookup alone", current[..1].to_vec(), None),
        (
            "a slice from another boundary",
            moved.read_current(STREAM),
            None,
        ),
        ("another stream's read", fixture.read("other"), None),
        (
            "a call of no read after one",
            [current.clone(), vec![CountedRead::LogHead]].concat(),
            None,
        ),
    ] {
        assert_eq!(fixture.reads_of_the_run(STREAM, &calls), expected, "{row}");
    }
}

/// Given one `events.db` two projects share, where `beta` has started a run and `alpha` has not,
/// when `alpha`'s current run is read through the product's composition (a project namespace over
/// the file-backed store), then alpha names NO run (beta's `RunStarted` is never alpha's boundary)
/// and its whole stream but the perception types is its run, in one boundary lookup and one typed
/// read. Once alpha holds the one-shot fixture, the same read names alpha's run and hands back its
/// slice alone, costing exactly the run's own events (spec 190).
#[test]
fn a_current_run_read_through_a_shared_events_file_names_only_its_own_projects_run() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let pre_ledger = PreLedgerStore {
        db: &db,
        inner: &backend,
    };
    let alpha = Namespaced::new(&backend, "alpha");
    let beta = Namespaced::new(&pre_ledger, "beta");
    seed_beta_history(&beta, "beta-1", "d-beta-1");
    Namespaced::new(&pre_ledger, "alpha")
        .append(
            STREAM,
            ExpectedRevision::Any,
            &[
                ev("UnitStarted", r#"{"id":"u0"}"#),
                ev("EdgeInferred", r#"{"from":"a","rel":"CALLS","to":"b"}"#),
                ev("DecisionMade", r#"{"id":"d-0"}"#),
            ],
        )
        .unwrap();
    seed_beta_history(&beta, "beta-2", "d-beta-2");

    let counted = ReadCountingStore::new(&alpha);
    let (events, run_id) = rigger::run::read::read_current_run(&counted, STREAM).unwrap();
    assert_eq!(
        run_id, "",
        "no run started names no run, never a neighbor's"
    );
    assert_eq!(types_of(&events), ["UnitStarted", "DecisionMade"]);
    assert_eq!(payload_ids(&events), ["u0", "d-0"]);
    assert_eq!(
        counted.reads(),
        [
            CountedRead::LastPosition {
                stream: STREAM.to_string(),
                event_type: "RunStarted".to_string(),
            },
            CountedRead::Typed {
                stream: STREAM.to_string(),
                from: 0,
                only: false,
                types: ONE_SHOT_PERCEPTION_TYPES.map(String::from).to_vec(),
                materialized: 2,
            },
        ]
    );

    let gamma = Namespaced::new(&backend, "gamma");
    let fixture = seed_one_shot_fixture(&gamma, STREAM, &["the current campaign"]);
    seed_beta_history(&beta, "beta-3", "d-beta-3");
    let counted = ReadCountingStore::new(&gamma);
    let (events, run_id) = rigger::run::read::read_current_run(&counted, STREAM).unwrap();
    assert_eq!(run_id, "run-c");
    assert_eq!(
        types_of(&events),
        [
            "RunStarted",
            "RunNote",
            "DecisionMade",
            "ReviewFinding",
            "RunNote"
        ]
    );
    assert_eq!(payload_ids(&events), ["", "", "d-c", "f-c", ""]);
    assert_eq!(events[0].revision, fixture.boundary);
    assert_eq!(counted.reads(), fixture.read_current(STREAM));
    assert_eq!(counted.materialized(), fixture.run_events);
}

/// Given the one-shot fixture under `alpha` in a shared `events.db`, when a concurrent writer
/// appends to the backend BELOW the project namespace at each point of one read of alpha's run,
/// then the read is a log prefix of alpha's run whatever lands: alpha's own write (a decision,
/// then a spawn result) before either typed read, or between them, is read whole and once, in log
/// order; one after the last read is not read at all; and a neighbor's write at the same point is
/// never read and costs alpha nothing.
#[test]
fn a_run_read_through_the_namespace_is_a_log_prefix_whatever_a_concurrent_writer_appends() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let fixture = seed_one_shot_fixture(
        &Namespaced::new(&backend, "alpha"),
        STREAM,
        &["the current campaign"],
    );
    let alpha_run = format!("{}{STREAM}", Namespaced::prefix_for("alpha"));
    let beta_run = format!("{}{STREAM}", Namespaced::prefix_for("beta"));
    let late = |tag: &str| {
        vec![
            ev("DecisionMade", &format!(r#"{{"id":"d-{tag}"}}"#)),
            ev("SpawnResult", &format!(r#"{{"id":"s-{tag}"}}"#)),
        ]
    };
    let before = ["d-a", "l-a", "f-b", "", "", "d-c", "f-c", ""];
    let read_with_writer = |after: usize, stream: &str, tag: &str| -> (Vec<String>, usize) {
        let counted = ReadCountingStore::new(&backend).interleaving(after, stream, late(tag));
        let events =
            rigger::run::read::read_run(&Namespaced::new(&counted, "alpha"), STREAM).unwrap();
        let positions: Vec<u64> = crate::common::fixtures::positions_of(&events);
        let mut ordered = positions.clone();
        ordered.sort_unstable();
        ordered.dedup();
        assert_eq!(positions, ordered, "each event once, in log order");
        (payload_ids(&events), counted.materialized())
    };

    assert_eq!(
        read_with_writer(0, &alpha_run, "w0"),
        (
            common::fixtures::owned_ids(&[&before[..], &["d-w0", "s-w0"]].concat()),
            fixture.cost() + 3
        ),
        "a write before the carry-over read: its decision is read by both typed reads, held once"
    );
    assert_eq!(
        read_with_writer(1, &alpha_run, "w1"),
        (
            common::fixtures::owned_ids(&[&before[..], &["d-w0", "s-w0", "d-w1", "s-w1"]].concat()),
            fixture.cost() + 2 + 1 + 2
        ),
        "a write between the typed reads is in the slice: read whole, never a decision missing \
         beside a later result"
    );
    assert_eq!(
        read_with_writer(2, &alpha_run, "w2").0,
        [&before[..], &["d-w0", "s-w0", "d-w1", "s-w1"]].concat(),
        "a write after the last read is not read"
    );
    let (ids, cost) = read_with_writer(1, &beta_run, "beta");
    assert_eq!(
        ids,
        [
            &before[..],
            &["d-w0", "s-w0", "d-w1", "s-w1", "d-w2", "s-w2"]
        ]
        .concat(),
        "a neighbor's write is never read"
    );
    assert_eq!(
        cost,
        fixture.cost() + 3 + 3 + 3,
        "a neighbor's write costs alpha nothing"
    );
}

/// Given one `events.db` holding eleven decisions of this project (and one whose payload is not a
/// decision) and a neighbor project's decisions recorded after them, when a session starts and
/// runs `rigger prime`, then it prints exactly this project's ten newest decisions, newest first -
/// the neighbor's are never read into it, and the unreadable payload is skipped without taking a
/// slot.
#[test]
fn prime_prints_this_projects_ten_newest_decisions_never_a_neighbors() {
    let dir = temp_store_project();
    let root = dir.path();
    {
        let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
        let own = Namespaced::new(&backend, &run_stream_identity(root));
        let decisions: Vec<Event> = (1..=11)
            .map(|i| ev("DecisionMade", &numbered_decision(i).to_string()))
            .chain([ev("DecisionMade", r#"{"note":"not a decision"}"#)])
            .collect();
        own.append(STREAM, ExpectedRevision::Any, &decisions)
            .unwrap();
        let beta = Namespaced::new(&backend, "beta");
        beta.append(
            STREAM,
            ExpectedRevision::Any,
            &[ev(
                "DecisionMade",
                r#"{"id":"d-beta","summary":"a neighbor's","governs":["x.rs"]}"#,
            )],
        )
        .unwrap();
    }

    let expected: Vec<String> = std::iter::once("# Rigger: recent decisions".to_string())
        .chain((2..=11).rev().map(numbered_decision_line))
        .collect();
    assert_eq!(
        rigger_ok(root, &["prime"])
            .lines()
            .skip_while(|line| *line != "# Rigger: recent decisions")
            .collect::<Vec<_>>(),
        expected
    );
}

/// Given a project whose run stream holds a disorder a stale writer left in a run BEFORE the
/// current run's boundary, when the operator polls `rigger watch --once`, then the poll reports
/// nothing - it reads the current run, never the project's history - while `rigger validate`, the
/// whole-store order-signature detector, still reports that disorder. Store integrity is judged
/// over the run a poll reads; the history is `rigger validate`'s.
#[test]
fn watch_leaves_a_disorder_before_the_run_boundary_to_validate() {
    let dir = common::cli::temp_project();
    let root = dir.path();
    let (_out, err, ok) = run_rigger(root, &["init"]);
    assert!(ok, "rigger init scaffolds the project: {err}");
    {
        let backend = Store::open(rigger_file(root, "events.db").to_str().unwrap()).unwrap();
        Namespaced::new(&backend, &run_stream_identity(root))
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[
                    ev("RunNote", r#"{"id":"stale-0"}"#),
                    ev("RunNote", r#"{"id":"stale-1"}"#),
                    ev("RunNote", r#"{"id":"stale-2"}"#),
                    Event::new("RunStarted", br#"{"run":"run-c","criteria":[]}"#.to_vec())
                        .with_meta("run_id", "run-c"),
                    ev("RunNote", "{}"),
                ],
            )
            .unwrap();
    }
    // A stale writer swapped the first two history rows' revisions: the log's second row now
    // carries a revision below the first's, before the run's boundary.
    assert_eq!(
        rewrite_run_stream(root, "revision = 100", "revision = 0"),
        1
    );
    assert_eq!(rewrite_run_stream(root, "revision = 0", "revision = 1"), 1);
    assert_eq!(
        rewrite_run_stream(root, "revision = 1", "revision = 100"),
        1
    );

    assert_eq!(
        rigger_ok(root, &["watch", "--once"]),
        "",
        "a disorder before the boundary is not the poll's to report"
    );
    let (_out, err, ok) = run_rigger(root, &["validate"]);
    assert!(ok, "validate reports and exits 0: {err}");
    assert!(
        err.contains("stream run has 1 row(s)"),
        "validate still reports the disorder in the history: {err}"
    );

    // Control: a disorder INSIDE the run is the poll's to report - the poll judges the run it
    // reads, so its silence above is the boundary, not a blind poll.
    assert_eq!(
        rewrite_run_stream(root, "revision = 50", "type = 'RunStarted'"),
        1
    );
    let polled = rigger_ok(root, &["watch", "--once"]);
    assert!(
        polled.contains("store integrity") && polled.contains("1 row(s)"),
        "a disorder inside the run is reported: {polled}"
    );
}

/// A real ledger entry of `gc/src/a.rs` at `generation`, as the log carries one: its payload, its
/// identity as the group and its replay key.
fn ledger_entry(generation: &str) -> Event {
    generation_ingested("gc", "src/a.rs", generation, "b1", false).event(2)
}

/// A run stream holding perception on both sides of its boundary: a decision and a ledger entry,
/// then - when `run` names one - that run's `RunStarted`, then a note, a second ledger entry, a
/// derived edge and a second decision.
fn stream_with_ledger_entries(run: Option<&str>) -> Vec<Event> {
    let mut events = vec![
        ev(
            "DecisionMade",
            r#"{"id":"d-0","summary":"chose d-0","governs":["a.rs"]}"#,
        ),
        ledger_entry("h0"),
    ];
    events.extend(run.map(|run| run_started(run, &[])));
    events.extend([
        ev("RunNote", "{}"),
        ledger_entry("h1"),
        ev("EdgeInferred", r#"{"from":"a","rel":"CALLS","to":"b"}"#),
        ev(
            "DecisionMade",
            r#"{"id":"d-1","summary":"chose d-1","governs":["b.rs"]}"#,
        ),
    ]);
    events
}

/// Each event as the interface hands it back: its type, its payload, its revision in its stream and
/// its position in the log.
fn answered(events: &[Event]) -> Vec<(&str, &str, i64, u64)> {
    events
        .iter()
        .map(|e| {
            (
                e.type_.as_str(),
                std::str::from_utf8(&e.data).unwrap(),
                e.revision,
                e.position,
            )
        })
        .collect()
}

/// Given one event list - a run with ledger entries and a derived edge on both sides of its
/// boundary - held by the sqlite store and by the hand-built log the domain's own tests read
/// through, when each is asked what a read of a run asks (the boundary lookup, the typed read, the
/// group lookup and read, the log's head and a page of the log), then the hand-built log answers
/// exactly as the store does: the same boundary, head and newest of a group, and the same events at the
/// same revisions for the carried-over read from the start, the perception-refusing read from the
/// boundary, from the start and from one past the boundary, each group and each page, and nothing of a
/// stream it does not hold.
#[test]
fn the_hand_built_log_answers_the_reads_of_a_run_as_the_store_does() {
    let events = stream_with_ledger_entries(Some("run-p"));
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let store = Store::open(db.to_str().unwrap()).unwrap();
    PreLedgerStore {
        db: &db,
        inner: &store,
    }
    .append(STREAM, ExpectedRevision::Any, &events)
    .unwrap();
    let log = HandBuiltLog::new(STREAM, events);

    assert_eq!(store.last_position(STREAM, "RunStarted").unwrap(), Some(2));
    assert_eq!(log.last_position(STREAM, "RunStarted").unwrap(), Some(2));
    assert_eq!(
        store.last_position(STREAM, "DecisionMade").unwrap(),
        Some(6)
    );
    assert_eq!(log.last_position(STREAM, "DecisionMade").unwrap(), Some(6));
    assert_eq!(store.last_position(STREAM, "UnitStarted").unwrap(), None);
    assert_eq!(log.last_position(STREAM, "UnitStarted").unwrap(), None);
    assert_eq!(log.last_position("another", "RunStarted").unwrap(), None);

    let both = |stream: &str, from: i64, selection: TypeSelection| {
        let stored = store.read_stream_typed(stream, from, selection).unwrap();
        let built = log.read_stream_typed(stream, from, selection).unwrap();
        assert_eq!(answered(&built), answered(&stored));
        answered(&stored)
            .into_iter()
            .map(|(type_, _, revision, _)| (type_.to_string(), revision))
            .collect::<Vec<_>>()
    };
    let pairs = |v: &[(&str, i64)]| -> Vec<(String, i64)> {
        v.iter().map(|(t, r)| (t.to_string(), *r)).collect()
    };
    assert_eq!(
        both(STREAM, 0, TypeSelection::Only(&CARRY_OVER)),
        pairs(&[("DecisionMade", 0), ("DecisionMade", 6)])
    );
    assert_eq!(
        both(STREAM, 2, TypeSelection::Except(&ONE_SHOT_PERCEPTION_TYPES)),
        pairs(&[("RunStarted", 2), ("RunNote", 3), ("DecisionMade", 6)])
    );
    assert_eq!(
        both(STREAM, 3, TypeSelection::Except(&ONE_SHOT_PERCEPTION_TYPES)),
        pairs(&[("RunNote", 3), ("DecisionMade", 6)])
    );
    assert_eq!(
        both(STREAM, 0, TypeSelection::Except(&ONE_SHOT_PERCEPTION_TYPES)),
        pairs(&[
            ("DecisionMade", 0),
            ("RunStarted", 2),
            ("RunNote", 3),
            ("DecisionMade", 6)
        ])
    );
    assert_eq!(
        both(STREAM, 0, TypeSelection::Only(&["GenerationIngested"])),
        pairs(&[("GenerationIngested", 1), ("GenerationIngested", 4)])
    );

    // (the stream, the group, past what position, the positions handed back)
    let groups: [(&str, &str, u64, &[u64]); 5] = [
        (STREAM, "gc/src/a.rs", 0, &[2, 5]),
        (STREAM, "gc/src/a.rs", 2, &[5]),
        (STREAM, "gc/src/a.rs", 5, &[]),
        (STREAM, "gc/src/b.rs", 0, &[]),
        ("another", "gc/src/a.rs", 0, &[]),
    ];
    for (stream, group, after, positions) in groups {
        let stored = store.read_group(stream, group, after).unwrap();
        let built = log.read_group(stream, group, after).unwrap();
        assert_eq!(answered(&built), answered(&stored));
        assert_eq!(positions_of(&built), positions, "{stream} {group} {after}");
        assert_eq!(
            log.latest_in_group(stream, group).unwrap(),
            store.latest_in_group(stream, group).unwrap()
        );
    }

    assert_eq!(log.log_head().unwrap(), store.log_head().unwrap());
    // (the prefix of a stream's name, past what position, the most events, the positions handed back)
    let pages: [(&str, u64, usize, &[u64]); 5] = [
        (STREAM, 0, 2, &[1, 2]),
        (STREAM, 2, 3, &[3, 4, 5]),
        (STREAM, 5, 9, &[6, 7]),
        (STREAM, 0, 0, &[]),
        ("another", 0, 9, &[]),
    ];
    for (prefix, from, max, positions) in pages {
        let filter = Filter {
            stream_prefix: Some(prefix.to_string()),
        };
        let stored = store.read_all_page(from, &filter, max).unwrap();
        let built = log.read_all_page(from, &filter, max).unwrap();
        assert_eq!(answered(&built), answered(&stored));
        assert_eq!(positions_of(&built), positions, "{prefix} past {from}");
    }
    assert_eq!(
        both("another", 0, TypeSelection::Except(&[])),
        pairs(&[]),
        "a stream neither holds"
    );
}

/// Given one `events.db` file two projects share, each holding real ledger entries (payload, group
/// and replay key) and a derived edge in its run stream - `started` with a `RunStarted` between
/// its two entries, `unstarted` with none - when each project's current run is read through the
/// product's composition (a project namespace over the file-backed store), then no ledger entry
/// and no derived event is in either slice: the store is asked to refuse the five perception types
/// from the boundary (or from the start, where no run started) and materializes only what the run
/// read keeps, though the stream itself holds both entries.
#[test]
fn a_ledger_entry_in_the_run_stream_is_absent_from_the_current_run_read_through_the_namespace() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let started = Namespaced::new(&backend, "started");
    let unstarted = Namespaced::new(&backend, "unstarted");
    let pre_ledger = PreLedgerStore {
        db: &db,
        inner: &backend,
    };
    for (project, run) in [("started", Some("run-p")), ("unstarted", None)] {
        Namespaced::new(&pre_ledger, project)
            .append(
                STREAM,
                ExpectedRevision::Any,
                &stream_with_ledger_entries(run),
            )
            .unwrap();
    }
    let perception = ONE_SHOT_PERCEPTION_TYPES.map(String::from).to_vec();
    let boundary_lookup = CountedRead::LastPosition {
        stream: STREAM.to_string(),
        event_type: "RunStarted".to_string(),
    };

    let counted = ReadCountingStore::new(&started);
    let (events, run_id) = rigger::run::read::read_current_run(&counted, STREAM).unwrap();
    assert_eq!(run_id, "run-p");
    assert_eq!(
        answered(&events)
            .iter()
            .map(|(t, _, r, _)| (*t, *r))
            .collect::<Vec<_>>(),
        [("RunStarted", 2), ("RunNote", 3), ("DecisionMade", 6)]
    );
    assert_eq!(payload_ids(&events), ["", "", "d-1"]);
    assert_eq!(
        counted.reads(),
        [
            boundary_lookup.clone(),
            CountedRead::Typed {
                stream: STREAM.to_string(),
                from: 2,
                only: false,
                types: perception.clone(),
                materialized: 3,
            },
        ]
    );
    let whole = rigger::run::read::read_run(&started, STREAM).unwrap();
    assert_eq!(
        types_of(&whole),
        ["DecisionMade", "RunStarted", "RunNote", "DecisionMade"]
    );
    assert_eq!(payload_ids(&whole), ["d-0", "", "", "d-1"]);

    let counted = ReadCountingStore::new(&unstarted);
    let (events, run_id) = rigger::run::read::read_current_run(&counted, STREAM).unwrap();
    assert_eq!(run_id, "");
    assert_eq!(
        answered(&events)
            .iter()
            .map(|(t, _, r, _)| (*t, *r))
            .collect::<Vec<_>>(),
        [("DecisionMade", 0), ("RunNote", 2), ("DecisionMade", 5)]
    );
    assert_eq!(payload_ids(&events), ["d-0", "", "d-1"]);
    assert_eq!(
        counted.reads(),
        [
            boundary_lookup,
            CountedRead::Typed {
                stream: STREAM.to_string(),
                from: 0,
                only: false,
                types: perception,
                materialized: 3,
            },
        ]
    );

    // The entries are in each stream, group and replay key intact: the read refused them.
    for (project, revisions) in [(&started, [1, 4]), (&unstarted, [1, 3])] {
        let entries: Vec<(i64, Option<String>)> = project
            .read_stream(STREAM, 0, Direction::Forward)
            .unwrap()
            .into_iter()
            .filter(|e| e.type_ == "GenerationIngested")
            .map(|e| (e.revision, e.meta.get("replay_key").cloned()))
            .collect();
        assert_eq!(
            entries,
            [
                (revisions[0], Some("gc/src/a.rs@h0#2".to_string())),
                (revisions[1], Some("gc/src/a.rs@h1#2".to_string())),
            ]
        );
    }
}

/// Seed the repoless project at `root` with [`stream_with_ledger_entries`] under its own
/// namespace and make both ledger entries undecodable, so a command that materializes one fails -
/// as a whole-stream read of the seeded log now does.
fn seed_undecodable_ledger_entries(root: &Path, run: Option<&str>) {
    common::cli::seed_store(root);
    common::cli::write_workflow(root, "");
    let db = rigger_file(root, "events.db");
    let backend = Store::open(db.to_str().unwrap()).unwrap();
    let store = Namespaced::new(&backend, &run_stream_identity(root));
    Namespaced::new(
        &PreLedgerStore {
            db: &db,
            inner: &backend,
        },
        &run_stream_identity(root),
    )
    .append(
        STREAM,
        ExpectedRevision::Any,
        &stream_with_ledger_entries(run),
    )
    .unwrap();
    assert_eq!(poison(root, "type = 'GenerationIngested'"), 2);
    assert_eq!(
        store
            .read_stream(STREAM, 0, Direction::Forward)
            .map(|events| events.len())
            .ok(),
        None,
        "the poison is live: a read that materializes a ledger entry fails"
    );
}

/// Given a project whose run stream holds a ledger entry on each side of the run's `RunStarted`,
/// both made undecodable, when the operator runs the one-shot commands and then drives the run
/// with `rigger run`, then each answers from the run and its carried-over decisions - a reader
/// that materialized a ledger entry would have failed on it.
#[test]
fn the_binary_answers_from_a_started_run_without_materializing_a_ledger_entry() {
    let dir = common::cli::temp_repoless_project();
    let root = dir.path();
    seed_undecodable_ledger_entries(root, Some("run-p"));

    assert_eq!(
        rigger_ok(root, &["peers"]),
        "decision d-1 | LIVE | chose d-1\n\
         decision d-0 | LIVE | chose d-0\n",
        "nothing supersedes either decision, so the one before the run's boundary reads LIVE too"
    );
    assert_eq!(
        mcp_peers(root),
        json!({"records": ["decision d-1 | LIVE | chose d-1", "decision d-0 | LIVE | chose d-0"]})
    );
    assert_eq!(
        rigger_ok(root, &["prime"])
            .lines()
            .skip_while(|line| *line != "# Rigger: recent decisions")
            .collect::<Vec<_>>(),
        [
            "# Rigger: recent decisions",
            "- d-1: chose d-1",
            "- d-0: chose d-0"
        ]
    );
    assert_eq!(
        rigger_ok(root, &["status"])
            .lines()
            .take(2)
            .collect::<Vec<_>>(),
        ["run run-p", "- . 0/0 units . healthy"]
    );
    assert_eq!(rigger_ok(root, &["watch", "--once"]), "");

    assert_eq!(
        run_ok(root, &[]),
        ["a/implementer#0"],
        "the run adopts the run and launches the stage's spawn"
    );
    assert_eq!(
        rigger_ok(root, &["status"])
            .lines()
            .take(2)
            .collect::<Vec<_>>(),
        ["run run-p", "a . 0/1 units . working"]
    );
}

/// Given a project whose run stream holds two undecodable ledger entries and NO `RunStarted`, so
/// the whole stream is the run, when the operator runs the one-shot commands and then `rigger
/// run`, then each answers from the stream's other events and the run starts a run over them - a
/// reader that materialized a ledger entry would have failed on it.
#[test]
fn the_binary_answers_from_an_unstarted_stream_without_materializing_a_ledger_entry() {
    let dir = common::cli::temp_repoless_project();
    let root = dir.path();
    seed_undecodable_ledger_entries(root, None);

    assert_eq!(
        rigger_ok(root, &["peers"]),
        "decision d-1 | LIVE | chose d-1\n\
         decision d-0 | LIVE | chose d-0\n",
        "nothing supersedes either decision, so both read LIVE"
    );
    assert_eq!(
        rigger_ok(root, &["status"]).lines().next(),
        Some("- . 0/0 units . healthy"),
        "no run is named"
    );
    assert_eq!(rigger_ok(root, &["watch", "--once"]), "");

    assert_eq!(
        run_ok(root, &[]),
        ["a/implementer#0"],
        "the run starts a run over the stream and launches the stage's spawn"
    );
    assert_eq!(
        rigger_ok(root, &["status"]).lines().nth(1),
        Some("a . 0/1 units . working")
    );
    assert_eq!(
        rigger_ok(root, &["peers"]),
        "decision d-1 | LIVE | chose d-1\n\
         decision d-0 | LIVE | chose d-0\n",
        "a run started after both decisions supersedes neither, so both still read LIVE"
    );
}

/// A CLONE'S OWN RUN IS FOUND ON A SERVER WITHOUT A PASS OVER ITS LOG (spec 242): given a server that
/// holds 5,000 records from before the runs two clones began, the other clone's the newest, when the
/// clone's hold, its current run and its run's id are read 50 times, each through a store opened for
/// it, then each answers the clone's own, and all of them together have the server read fewer records
/// than one pass would. It needs a container runtime, and is skipped with a notice where there is none.
#[test]
fn a_clones_own_run_is_read_from_a_server_without_a_pass_over_its_log() {
    use common::fixtures::{records_the_server_read, with_kurrentdb};
    use rigger::eventstore::kurrentdb::Store as Server;
    use rigger::run::read::{read_current_hold, read_current_run, read_current_run_id};
    use rigger::run::stamp::Stamp;
    use rigger::run_store::{hold_by_operator, start_fresh};
    const BEFORE: u64 = 5_000;
    with_kurrentdb(|conn| {
        let of = |clone: &str| Some(Stamp::of_clone(clone, "host", None));
        let (ours, held) = {
            let server = Server::open(conn).unwrap();
            let notes = vec![ev("RunNote", "{}"); BEFORE as usize];
            Namespaced::new(&server, "p")
                .append(STREAM, ExpectedRevision::Any, &notes)
                .unwrap();
            let begin = |clone: &str| {
                let store = Namespaced::new(&server, "p").stamped(of(clone));
                start_fresh(&store, &[], "", "", "", "").unwrap()
            };
            let ours = begin("/work/a");
            let store = Namespaced::new(&server, "p").at_a_terminal(of("/work/a").unwrap());
            let held = hold_by_operator(&store, "pausing").unwrap();
            begin("/work/b");
            (ours, held)
        };
        assert_eq!(held, Ok(ours.clone()));

        let before = records_the_server_read(conn);
        for read in 0..50 {
            let server = Server::open(conn).unwrap();
            let store = Namespaced::new(&server, "p").stamped(of("/work/a"));
            match read % 3 {
                0 => {
                    let hold = read_current_hold(&store, STREAM).unwrap();
                    assert_eq!(hold.unwrap().revision, BEFORE as i64 + 1);
                }
                1 => {
                    let (run, id) = read_current_run(&store, STREAM).unwrap();
                    assert_eq!(types_of(&run), ["RunStarted", "RunHeld"]);
                    assert_eq!(id, ours);
                }
                _ => {
                    let id = read_current_run_id(&store, STREAM).unwrap();
                    assert_eq!(id, Some(ours.clone()));
                }
            }
        }
        let read = records_the_server_read(conn) - before;
        assert!(read < BEFORE, "50 reads had the server read {read} records");
    });
}

/// A PROJECT'S READ OF EVERY TYPE EXCEPT SOME ON A SERVER ANSWERS AS ITS STREAM READ DOES (spec
/// 243): given a server two projects share, when one reads every type but the refused ones from a
/// revision, then it is handed its own stream's other events from there, each whole as the stream
/// read hands it, a start stored compressed among them; and a record that does not open fails the
/// read that would hand it over, as a typed read and naming it, and no read that refuses its type or
/// starts past it. It needs a container runtime, and is skipped with a notice where there is none.
#[test]
fn a_projects_read_of_every_type_except_some_on_a_server_answers_as_its_stream_read_does() {
    use common::fixtures::{a_stored_start, put_on_a_server, test_request, with_kurrentdb};
    use rigger::eventstore::kurrentdb::Store as Server;
    use rigger::eventstore::{Error, META_GROUP};
    use rigger::spawn::{SpawnEvent, TYPE_SPAWN_REQUESTED};
    const STARTS: &str = TYPE_SPAWN_REQUESTED;
    with_kurrentdb(|conn| {
        let server = Server::open(conn).unwrap();
        let (ours, theirs) = (Namespaced::new(&server, "p"), Namespaced::new(&server, "q"));
        let request = test_request("u1", "implement", "implementer", 0, "build it");
        let appended = [
            ev("RunNote", "{}").with_meta("k", "v"),
            request.to_event().unwrap(),
            ev("DecisionMade", r#"{"id":"d-p"}"#).with_meta(META_GROUP, "g"),
            ev("RunNote", r#"{"n":3}"#),
        ];
        for event in &appended {
            for store in [&ours, &theirs] {
                let one = std::slice::from_ref(event);
                store.append(STREAM, ExpectedRevision::Any, one).unwrap();
            }
        }
        let stream_from = |from| ours.read_stream(STREAM, from, Direction::Forward);
        let typed = |from, refused: &[&str]| {
            ours.read_stream_typed(STREAM, from, TypeSelection::Except(refused))
        };
        let whole = stream_from(0).unwrap();
        let as_appended = whole.iter().map(|e| (&e.type_, &e.data, &e.meta));
        assert!(as_appended.eq(appended.iter().map(|e| (&e.type_, &e.data, &e.meta))));

        // (from, the types refused, the revisions handed over)
        type Row<'a> = (i64, &'a [&'a str], &'a [usize]);
        let rows: [Row; 8] = [
            (-1, &[], &[0, 1, 2, 3]),
            (0, &[], &[0, 1, 2, 3]),
            (1, &[], &[1, 2, 3]),
            (3, &[], &[3]),
            (4, &[], &[]),
            (0, &[STARTS], &[0, 2, 3]),
            (1, &["RunNote", "DecisionMade"], &[1]),
            (0, &["RunNote", "DecisionMade", STARTS], &[]),
        ];
        for (from, refused, revisions) in rows {
            let expected: Vec<Event> = revisions.iter().map(|&r| whole[r].clone()).collect();
            let read = typed(from, refused).unwrap();
            assert_eq!(read, expected, "from {from} but {refused:?}");
        }

        // A start whose stored bytes are no frame, though its envelope says they are.
        let id = uuid::Uuid::new_v4();
        let damaged = a_stored_start(id, b"{}".to_vec(), br#"{"zstd":true}"#.to_vec());
        put_on_a_server(conn, Namespaced::scoped_name("p", STREAM), vec![damaged]);
        let after = [ev("RunNote", r#"{"n":5}"#)];
        ours.append(STREAM, ExpectedRevision::Any, &after).unwrap();
        let after = stream_from(5).unwrap();
        assert_eq!(after.len(), 1);

        let Err(Error::Backend(said)) = stream_from(4) else {
            panic!("the stream read must fail on the damaged start")
        };
        assert!(said.contains(&id.to_string()), "{said}");
        let as_typed = said.replacen("kurrentdb: read stream: ", "kurrentdb: read typed: ", 1);
        assert_ne!(as_typed, said, "the stream read names its own step");
        for from in [0, 4] {
            let Err(Error::Backend(typed_said)) = typed(from, &[]) else {
                panic!("the read from {from} must fail on the damaged start")
            };
            assert_eq!(typed_said, as_typed, "from {from}");
        }
        assert_eq!(typed(5, &[]).unwrap(), after);
        let mut others: Vec<Event> = [0, 2, 3].map(|r| whole[r].clone()).to_vec();
        others.extend(after);
        assert_eq!(typed(0, &[STARTS]).unwrap(), others);
    });
}

/// A PROJECT'S READS OF NAMED TYPES ON A SERVER ANSWER AS ITS STREAM READ DOES, AND COST NO PASS OVER IT
/// (spec 243): given a server two projects share, whose logs grow by 150 records at a time as an older
/// rigger writes them, when two stores read one project's records by type at once after each growth, then
/// they and every later read by type, by record id and of the questions are handed that project's own
/// records, whole and once; a read after them passes over fewer than 100 records; and nothing but records
/// is read off the log, whose next append lands on the stream's own end. It needs a container runtime,
/// and is skipped with a notice where there is none.
#[test]
fn a_projects_reads_of_named_types_on_a_server_answer_as_its_stream_read_does_at_no_pass_over_it() {
    use common::fixtures::{records_the_server_read, with_kurrentdb};
    use rigger::eventstore::kurrentdb::Store as Server;
    const GROWN: usize = 150;
    with_kurrentdb(|conn| {
        let (server, beside) = (Server::open(conn).unwrap(), Server::open(conn).unwrap());
        let ours = Namespaced::new(&server, "p");
        let theirs = Namespaced::new(&server, "q");
        let question = asking_about("twice", "specs/x.md");
        let grown: Vec<Event> = (0..GROWN)
            .map(|n| match n % 30 {
                3 => ev("DecisionMade", &question.to_string()),
                13 => ev("DecisionMade", &numbered_decision(n).to_string()),
                23 => ev("LessonLearned", r#"{"id":"twice"}"#),
                _ => ev("RunNote", &format!(r#"{{"id":"twice","n":{n}}}"#)),
            })
            .collect();
        let typed = |store: &Server, from, types: &[&str]| {
            let store = Namespaced::new(store, "p");
            let read = store.read_stream_typed(STREAM, from, TypeSelection::Only(types));
            read.unwrap()
        };

        for growth in 0..3 {
            let end = (growth * GROWN) as i64;
            for store in [&ours, &theirs] {
                let at_its_end = match growth {
                    0 => ExpectedRevision::NoStream,
                    _ => ExpectedRevision::Exact(end - 1),
                };
                store.append(STREAM, at_its_end, &grown).unwrap();
            }
            let whole = ours.read_stream(STREAM, 0, Direction::Forward).unwrap();
            assert_eq!(whole.len(), (growth + 1) * GROWN, "growth {growth}");
            let cut = |from: i64, types: &[&str]| -> Vec<Event> {
                let asked = |e: &&Event| e.revision >= from && types.contains(&&e.type_[..]);
                whole.iter().filter(asked).cloned().collect()
            };

            // Both pass over more than 100 records that no link names yet.
            let later = end + 20;
            let (first, second) = std::thread::scope(|scope| {
                let second = scope.spawn(|| typed(&beside, later, &["LessonLearned"]));
                let first = typed(&server, 0, &["DecisionMade"]);
                (first, second.join().unwrap())
            });
            assert_eq!(first, cut(0, &["DecisionMade"]), "growth {growth}");
            assert_eq!(second, cut(later, &["LessonLearned"]), "growth {growth}");

            let last = whole.len() as i64 - 1;
            for types in [&["DecisionMade"][..], &["LessonLearned", "DecisionMade"]] {
                for from in [0, 3, 4, end - 1, end, end + 1, later, last, last + 1] {
                    let read = typed(&server, from, types);
                    assert_eq!(read, cut(from, types), "growth {growth}: {types:?}, {from}");
                }
            }
            let carried = ["DecisionMade", "LessonLearned"];
            let held = ours.read_by_record_id(STREAM, &carried, "twice").unwrap();
            let mut of_id = cut(0, &carried);
            of_id.retain(|e| payload_ids(std::slice::from_ref(e)) == ["twice"]);
            assert_eq!(of_id.len(), (growth + 1) * 10, "premise");
            assert_eq!(held, of_id, "growth {growth}: by record id");
            of_id.retain(|e| e.type_ == "DecisionMade");
            let questions = ours.read_question_records(STREAM).unwrap();
            assert_eq!(questions, of_id, "growth {growth}: the questions");

            let before = records_the_server_read(conn);
            assert_eq!(typed(&beside, 0, &["NeverRecorded"]), []);
            let passed = records_the_server_read(conn) - before;
            assert!(
                passed < 100,
                "growth {growth}: {passed} records read for none"
            );

            let forward = Direction::Forward;
            let log = ours.read_all(0, forward, &Filter::default()).unwrap();
            assert_eq!(log, whole, "growth {growth}: the project's log");
            let all = server.read_all(0, forward, &Filter::default()).unwrap();
            assert_eq!(all.len(), 2 * whole.len(), "growth {growth}: the log");
        }
    });
}

/// A PROJECT'S LOOKUP OF A TYPE'S NEWEST RECORD ON A SERVER LINKS FOR EVERY READER AFTER IT (spec 243):
/// given a server two projects share, each with 150 records as an older rigger writes them, when one
/// looks up a type it never recorded and then another store asks, then each lookup answers that project's
/// own newest record and none of another's, before what the first one linked and after it, the lookups
/// that follow together pass over fewer than 100 records, and a read by type is answered from those
/// links. It needs a container runtime, and is skipped with a notice where there is none.
#[test]
fn a_projects_lookup_of_a_types_newest_record_on_a_server_links_for_every_reader_after_it() {
    use common::fixtures::{records_the_server_read, with_kurrentdb};
    use rigger::eventstore::kurrentdb::Store as Server;
    with_kurrentdb(|conn| {
        let (server, after) = (Server::open(conn).unwrap(), Server::open(conn).unwrap());
        let (ours, theirs) = (Namespaced::new(&server, "p"), Namespaced::new(&server, "q"));
        let grown = |named: [(usize, &str); 2]| -> Vec<Event> {
            let mut records = vec![ev("RunNote", "{}"); 150];
            for (at, type_) in named {
                records[at] = ev(type_, "{}");
            }
            records
        };
        for (store, named) in [
            (&ours, [(0, "Rare"), (50, "LessonLearned")]),
            (&theirs, [(100, "Rare"), (120, "OnlyTheirs")]),
        ] {
            let records = grown(named);
            store
                .append(STREAM, ExpectedRevision::NoStream, &records)
                .unwrap();
        }

        assert_eq!(ours.last_position(STREAM, "NeverRecorded").unwrap(), None);

        let later = Namespaced::new(&after, "p");
        let before = records_the_server_read(conn);
        for (type_, newest) in [
            ("Rare", Some(0)),
            ("LessonLearned", Some(50)),
            ("RunNote", Some(149)),
            ("OnlyTheirs", None),
            ("NeverRecorded", None),
        ] {
            assert_eq!(
                later.last_position(STREAM, type_).unwrap(),
                newest,
                "{type_}"
            );
        }
        let passed = records_the_server_read(conn) - before;
        assert!(passed < 100, "5 lookups passed over {passed} records");

        let named = TypeSelection::Only(&["Rare", "LessonLearned"]);
        let read = later.read_stream_typed(STREAM, 0, named).unwrap();
        let revisions: Vec<i64> = read.iter().map(|e| e.revision).collect();
        assert_eq!(revisions, [0, 50]);

        let past = [ev("LessonLearned", "{}"), ev("RunNote", "{}")];
        ours.append(STREAM, ExpectedRevision::Exact(149), &past)
            .unwrap();
        for (store, type_, newest) in [
            (&ours, "LessonLearned", Some(150)),
            (&ours, "Rare", Some(0)),
            (&theirs, "Rare", Some(100)),
            (&theirs, "OnlyTheirs", Some(120)),
            (&theirs, "LessonLearned", None),
        ] {
            assert_eq!(
                store.last_position(STREAM, type_).unwrap(),
                newest,
                "{type_}"
            );
        }
        assert_eq!(ours.last_position("never-written", "Rare").unwrap(), None);
    });
}
