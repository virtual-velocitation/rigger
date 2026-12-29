//! Periphery tests for spec 301, the short account of an open run. The built binary's dash is asked
//! for the account of a project's runs by id, before and after `rigger reset --runs` moved the
//! earlier runs' plans to the episode archive, with that archive gone or unreadable, and for the
//! account of a run it drove itself, as its piece is started, handed back, resumed or landed; the route is
//! proven to read that run alone; and the served page's own script is run under node, over the
//! stand-in browser of `console_page`, from an address alone, for what a person reads of an account,
//! when the page asks for it, and that it stands or fails apart from the run's heading.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    escalate_solo_unit, read_run_events, rigger_file, run_on_arms, run_rigger, run_rigger_envs,
    seed_run_events, temp_project, with_run_store, write_workflow_fixture,
    REVIEWLESS_GIT_UNIT_WORKFLOW,
};
use common::fixtures::{
    at, commit_definitions, temp_git_project_with_commit, unreadable_archive, NOT_A_DATABASE,
    NOT_A_DATABASE_BYTES,
};
use common::served::{get_raw_reading_run, split_response};
use rigger::conductor::STREAM;
use rigger::console::unix_seconds;
use rigger::dash::AccountView;
use rigger::eventstore::ExpectedRevision;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::Archive;
use rigger::run::opened::OpenedRun;
use rigger::run::RunStarted;
use serde_json::{json, Value};
use std::path::Path;

/// The route the page asks for the account of a run, the run named by `id`.
const ACCOUNT: &str = "/api/console/run/account";

/// Three runs: one that planned a piece it never started, handed one back and landed one beside a
/// step of its own, one planned by its proposals alone, and the latest.
const SEED: [(&str, &str); 16] = [
    ("RunStarted", r#"{"run":"r1","spec":"specs/1-a.md"}"#),
    (
        "DagRecorded",
        r#"{"units":["plan","u1","u2","u3"],"planning":["plan"]}"#,
    ),
    ("UnitStarted", r#"{"id":"plan"}"#),
    ("UnitIntegrated", r#"{"id":"plan"}"#),
    ("UnitStarted", r#"{"id":"u1"}"#),
    ("UnitStarted", r#"{"id":"u2"}"#),
    ("UnitIntegrated", r#"{"id":"u1"}"#),
    ("UnitFailed", r#"{"id":"u2","attempts":1}"#),
    ("UnitEscalated", r#"{"id":"u2"}"#),
    ("RunStarted", r#"{"run":"proposed","criteria":["d","e"]}"#),
    ("UnitProposed", r#"{"id":"p1","criterion":"d"}"#),
    ("UnitProposed", r#"{"id":"p2","criterion":"e"}"#),
    ("UnitIntegrated", r#"{"id":"p1"}"#),
    ("RunStarted", r#"{"run":"r2","criteria":["b","c"]}"#),
    ("DagRecorded", r#"{"units":["u4"]}"#),
    ("UnitStarted", r#"{"id":"u4"}"#),
];

/// GIVEN a project of three runs, WHEN its dash is asked for the account of each before `rigger reset
/// --runs`, after it, with the archive it wrote gone, and with that file no database, THEN an
/// earlier run's account holds the planned piece it never started for as long as its plan, or the
/// proposals standing in for one, can be read, says what stands of the plan once it cannot, and the
/// latest run's never changes.
#[test]
fn the_built_dash_answers_the_account_of_a_run_by_its_id() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    seed_run_events(root, &SEED);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    // A piece as an answer holds it, whether it has a time standing in for that time.
    let piece = |id: &str, own_step: bool, stood: &str| {
        json!([id, own_step, stood, stood != "not-started"])
    };
    let started = || {
        vec![
            piece("u1", false, "landed"),
            piece("u2", false, "handed-back"),
        ]
    };
    let told = |state_of: &Value, plan: &str, pieces: Vec<Value>, when: &str| {
        let (_dash, served) = dash_over(root, state.path());
        let latest = json!({"latest": true, "archive": state_of, "plan": "recorded", "unread": 0,
            "asked": {"kind": "criteria", "criteria": ["b", "c"]},
            "pieces": [piece("u4", false, "under-way")]});
        let earlier = json!({"latest": false, "archive": state_of, "plan": plan, "unread": 0,
            "asked": {"kind": "spec", "spec": "specs/1-a.md"}, "pieces": pieces});
        let mut by_proposals = vec![piece("p1", false, "landed")];
        if plan == "recorded" {
            by_proposals.push(piece("p2", false, "not-started"));
        }
        let proposed = json!({"latest": false, "archive": state_of, "plan": plan, "unread": 0,
            "asked": {"kind": "criteria", "criteria": ["d", "e"]}, "pieces": by_proposals});
        for (id, account) in [("r1", earlier), ("proposed", proposed), ("r2", latest)] {
            let mut answer = json_at(&served, &format!("{ACCOUNT}?id={id}"));
            for piece in answer["pieces"].as_array_mut().unwrap() {
                *piece = json!([
                    piece["id"],
                    piece["own_step"],
                    piece["stood"],
                    piece["at"].is_u64()
                ]);
            }
            assert_eq!(answer, account, "{when}: {id}");
        }
    };
    let whole = || {
        let planned = [piece("plan", true, "landed")].into_iter().chain(started());
        planned
            .chain([piece("u3", false, "not-started")])
            .collect::<Vec<Value>>()
    };
    let without = || {
        let own = [piece("plan", false, "landed")].into_iter();
        own.chain(started()).collect::<Vec<Value>>()
    };

    let absent = json!({"state": "absent"});
    told(&absent, "recorded", whole(), "before the move");
    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok && archive.is_file(), "the reset moves: {out}\n{err}");
    told(
        &json!({"state": "read"}),
        "recorded",
        whole(),
        "after the move",
    );

    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
    }
    told(&absent, "not-recorded", without(), "gone");
    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();
    let reason = unreadable_archive(archive.canonicalize().unwrap().display(), NOT_A_DATABASE);
    let unreadable = json!({"state": "unreadable", "reason": reason});
    told(&unreadable, "unreadable", without(), "unreadable");
}

/// Fails unless the built dash's account of the one run of the project at `root` holds just its piece
/// `solo`, which `stood` there since the last record of `type_` on the run's log.
fn solo_stood(root: &Path, stood: &str, type_: &str) {
    let events = read_run_events(root);
    let run = (events.iter())
        .find_map(|e| {
            e.decode::<RunStarted>()
                .filter(|start| !start.run.is_empty())
        })
        .expect("the run's start is on its log")
        .run;
    let record = (events.iter()).rfind(|e| e.type_ == type_);
    let since = unix_seconds(record.expect(type_).valid_from);
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let account = json!({"latest": true, "archive": {"state": "absent"}, "plan": "recorded",
        "unread": 0, "asked": {"kind": "not-recorded"},
        "pieces": [{"id": "solo", "own_step": false, "stood": stood, "at": since}]});
    let answer = json_at(&served, &format!("{ACCOUNT}?id={run}"));
    assert_eq!(answer, account, "{type_}");
}

/// THE ACCOUNT READS WHAT A RUN ITSELF RECORDS: GIVEN runs the built binary drove over a git
/// project, WHEN one hands its piece back and is granted more attempts, and another lands its piece,
/// its log read whole and as it stood when that piece had just started, THEN the account says so of the piece, dated by the record that moved it.
#[test]
fn the_account_of_a_run_rigger_drove_says_where_its_piece_stood_last() {
    let escalated = temp_git_project_with_commit();
    let root = escalated.path();
    escalate_solo_unit(root);
    solo_stood(root, "handed-back", "UnitEscalated");
    let (out, err, ok) = run_rigger(root, &["resume-unit", "solo"]);
    assert!(ok, "the piece is granted an attempt: {out}\n{err}");
    solo_stood(root, "resumed", "UnitResumed");

    let landed = temp_git_project_with_commit();
    let root = landed.path();
    write_workflow_fixture(root, &REVIEWLESS_GIT_UNIT_WORKFLOW);
    commit_definitions(root);
    let arm = "  *\"Do the unit.\"*)\n    echo \"pub fn work() {}\" >> work.rs\n    ;;\n";
    let scratch = common::default_scratch_root(root);
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], &scratch, arm);
    assert!(ok, "the run lands its piece: {out}\n{err}");
    solo_stood(root, "landed", "UnitIntegrated");

    let mut events = read_run_events(root);
    let start = events.iter().rposition(|e| e.type_ == "UnitStarted");
    events.truncate(start.expect("the piece's start is on the log") + 1);
    let under_way = temp_project();
    let root = under_way.path();
    std::fs::create_dir_all(root.join(".rigger")).unwrap();
    with_run_store(root, |store| {
        store.append(STREAM, ExpectedRevision::Any, &events)
    })
    .unwrap();
    solo_stood(root, "under-way", "UnitStarted");
}

/// THE ACCOUNT IS ASKED FOR BY ITSELF: its route answers from the opened run's provider, handed the
/// decoded id, with every other provider refusing to be asked. No run is a 404 and a read that fails
/// a 500 carrying its reason.
#[test]
fn the_account_route_reads_that_run_alone() {
    let answered = |read: Result<Option<OpenedRun>, String>| {
        let raw = get_raw_reading_run(&format!("{ACCOUNT}?id=r%201"), move |id| {
            assert_eq!(id, "r 1");
            read.clone()
        });
        let (headers, body) = split_response(&raw);
        let status = headers.lines().next().unwrap().to_string();
        (status, String::from_utf8(body.to_vec()).unwrap())
    };
    let (status, body) = answered(Ok(Some(a_run(&RECORDS, Archive::Read, false))));
    assert_eq!(status, "HTTP/1.1 200 OK");
    let told = json!({
        "latest": false,
        "archive": {"state": "read"},
        "asked": {"kind": "spec", "spec": "specs/<b>1</b>.md"},
        "plan": "recorded",
        "unread": 0,
        "pieces": [
            {"id": "<i>a</i>", "own_step": false, "stood": "landed", "at": STARTED + 3},
            {"id": "b", "own_step": false, "stood": "not-started", "at": null},
            {"id": "plan", "own_step": true, "stood": "landed", "at": STARTED + 2},
        ],
    });
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), told);
    // (what the read answers, the status line, the body)
    let cases = [
        (
            Ok(None),
            "HTTP/1.1 404 Not Found",
            "dash: no run of this project has that id",
        ),
        (
            Err("the log is no log".to_string()),
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: the log is no log",
        ),
    ];
    for (read, status, said) in cases {
        assert_eq!(answered(read), (status.to_string(), said.to_string()));
    }
}

/// The start of [`a_run`], in Unix seconds: 23:30 on 1 January 2026 UTC, the next day in Tokyo.
const STARTED: u64 = 1_767_310_200;

/// The records of a run started from a spec, with a step of its own and one of its two pieces
/// landed, its words carrying markup the page shows as the text it is.
const RECORDS: [(&str, &str); 4] = [
    ("RunStarted", r#"{"run":"r1","spec":"specs/<b>1</b>.md"}"#),
    (
        "DagRecorded",
        r#"{"units":["plan","<i>a</i>","b"],"planning":["plan"]}"#,
    ),
    ("UnitIntegrated", r#"{"id":"plan"}"#),
    ("UnitIntegrated", r#"{"id":"<i>a</i>"}"#),
];

/// The run `records` make, one second apart from [`STARTED`] on.
fn a_run(records: &[(&str, &str)], archive: Archive, latest: bool) -> OpenedRun {
    let dated = |(second, (type_, body)): (usize, &(&str, &str))| {
        let mut event = common::fixtures::ev(type_, body);
        event.valid_from = at(STARTED + second as u64);
        event
    };
    OpenedRun {
        events: records.iter().enumerate().map(dated).collect(),
        archive,
        latest,
    }
}

/// The answer the page is handed for the run `records` make.
fn answer_of(records: &[(&str, &str)], archive: Archive, latest: bool) -> Value {
    json!(AccountView::of(&a_run(records, archive, latest)))
}

/// `drive` with what these tests read of the page: `accounts`, the requests for a run's account;
/// `answer`, which answers the last of them; `at`, a time `n` seconds past [`STARTED`] in the
/// reader's own zone; `ONE`, the answer for [`RECORDS`], and `ONE_SAYS`, its words; and `says`, which
/// fails unless the account's place holds just `words`.
fn over_an_account(drive: &str) -> String {
    let one = answer_of(&RECORDS, Archive::Read, true);
    format!(
        r#"
        const accounts = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{ACCOUNT}"; }}); }};
        const answer = async function(ok, body, status){{ const a = accounts(); a[a.length - 1](ok, body, status); await settle(); }};
        const at = function(n){{ return new Date(({STARTED} + n) * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const NO_CLOSING = "From the facts on record: no closing account was written.";
        const HEAD = ["Piece", "Where it stood last", "When"], OWN = "the run's own step, not a piece of the work";
        const says = function(words, what){{ same(el("openAccount").kids.flatMap(texts), words, what); }};
        const ONE = {one}, ONE_SAYS = [NO_CLOSING, "What was asked", "specs/<b>1</b>.md", "What came of it"].concat(HEAD,
          ["<i>a</i>", "landed", at(3), "b", "not started", "", "plan", OWN, "landed", at(2)]);
        {drive}
        "#
    )
}

/// WHAT A PERSON READS OF AN ACCOUNT, opened from its address alone: what was asked, each piece with
/// where it stood last and when in the reader's own zone, the run's own steps named as such, that no
/// closing account was written, and what of the plan or the records is not there to read.
#[test]
fn an_open_run_shows_its_short_account() {
    let start = RECORDS[0];
    let criteria = (
        "RunStarted",
        r#"{"run":"r1","criteria":["the <i>first</i>","the second"]}"#,
    );
    let unreadable = || Archive::Unreadable {
        reason: "why <b>not</b>".to_string(),
    };
    let kept = "The archive of earlier runs' checks, holds and plans ";
    let gone = format!(
        "{kept}(.rigger/{EPISODE_ARCHIVE}) is not there, so this shows what the log holds."
    );
    let broken = format!("{kept}could not be read: why <b>not</b>");
    let not_recorded = "The plan is not recorded";
    let unread = "The plan could not be read";
    let listed = ": these are the pieces the rest of the record names.";
    let none = ", and the rest of the record names no piece.";
    let landed = ("UnitIntegrated", r#"{"id":"a"}"#);
    let asked_spec = json!(["specs/<b>1</b>.md"]);
    let asked_criteria = json!(["spec not recorded", "the <i>first</i>", "the second"]);
    let a_landed = r#"HEAD.concat(["a", "landed", at(1)])"#;
    // (the records, the archive, whether the run is the latest, what is said of the archive, what was
    // asked, what is said over the pieces, the words of the pieces as the page's script spells them)
    let cases = [
        (
            vec![start, landed],
            Archive::Read,
            false,
            json!([]),
            asked_spec.clone(),
            json!([format!("{not_recorded}{listed}")]),
            a_landed,
        ),
        (
            vec![criteria, landed],
            Archive::Absent,
            false,
            json!([gone]),
            asked_criteria,
            json!([format!("{not_recorded}{listed}")]),
            a_landed,
        ),
        (
            vec![start, landed],
            unreadable(),
            false,
            json!([broken]),
            asked_spec.clone(),
            json!([format!("{unread}{listed}")]),
            a_landed,
        ),
        (
            vec![start],
            Archive::Absent,
            true,
            json!([]),
            asked_spec.clone(),
            json!([format!("{not_recorded}{none}")]),
            "[]",
        ),
        (
            vec![("RunStarted", r#"{"run":"r1"}"#), ("DagRecorded", "{")],
            Archive::Read,
            true,
            json!([]),
            json!(["not recorded"]),
            json!([
                format!("{unread}{none}"),
                "Records of this run that could not be read, and are left out: 1."
            ]),
            "[]",
        ),
        (
            vec![start, ("DagRecorded", r#"{"units":[]}"#)],
            Archive::Read,
            true,
            json!([]),
            asked_spec,
            json!(["The plan names no piece."]),
            "[]",
        ),
    ];
    for (records, archive, latest, archived, asked, said, pieces) in cases {
        let claim = format!("latest {latest}, archive {archive:?}, records {records:?}");
        let drive = over_an_account(&format!(
            r#"await settle(); await answer(true, {answer});
            says([NO_CLOSING].concat({archived}, ["What was asked"], {asked}, ["What came of it"], {said}, {pieces}), "the account");"#,
            answer = answer_of(&records, archive, latest),
        ));
        drive_page("#/brief/r1", "UTC", true, &drive, &claim);
    }
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let drive = over_an_account(&format!(
            r##"await settle(); says([], "before the answer");
            same(accounts().map(function(a){{ return a.url; }}), ["{ACCOUNT}?id=r1"], "asked for by the run's id");
            await answer(true, ONE); says(ONE_SAYS, "the account");"##
        ));
        let claim = format!("the account is read in {tz}");
        drive_page("#/brief/r1", tz, true, &drive, &claim);
    }
}

/// EACH PLACE A PIECE CAN HAVE STOOD LAST has its own words.
#[test]
fn the_account_words_each_place_a_piece_stood_last() {
    let status = |status: &str| format!(r#"{{"id":"a","status":"{status}"}}"#);
    let id = r#"{"id":"a"}"#.to_string();
    let resumed = r#"{"unit":"a","attempts_granted":1}"#.to_string();
    // (the piece's last record, what is said of it)
    let cases = [
        ("UnitStarted", id.clone(), "under way"),
        ("UnitStatus", status("green"), "built"),
        ("UnitStatus", status("verified"), "its checks passed"),
        (
            "UnitStatus",
            status("reviewed"),
            "approved in review, not landed",
        ),
        ("UnitIntegrated", id.clone(), "landed"),
        ("UnitFailed", id.clone(), "an attempt failed"),
        ("UnitEscalated", id, "handed back without landing"),
        ("UnitResumed", resumed, "given more attempts"),
    ];
    let drives: Vec<String> = (cases.iter())
        .map(|(type_, body, says)| {
            let plan = ("DagRecorded", r#"{"units":["a"]}"#);
            let records = [RECORDS[0], plan, (*type_, body.as_str())];
            let answer = answer_of(&records, Archive::Read, true);
            format!(
                r#"await answer(true, {answer}); push("UnitStatus"); await settle();
                same(el("openAccount").kids.flatMap(texts).slice(-3), ["a", "{says}", at(2)], "{type_}");"#
            )
        })
        .collect();
    let drive = over_an_account(&format!("await settle(); {}", drives.join("\n")));
    let claim = "each place a piece stood last is told in words";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// THE ACCOUNT STANDS OR FAILS BY ITSELF: one that could not be read says why in its own place while
/// the heading shows, one that could be stands beside a heading that could not, and an id no run has
/// is said once, in the heading's. The answer for a run no longer open is dropped.
#[test]
fn an_account_that_cannot_be_read_says_so_in_its_own_place() {
    let drive = over_an_account(
        r##"
        const WHY = "dash: reading the store failed: <b>why</b>";
        const heading = function(){ return el("openHeading").kids.flatMap(texts); };
        const headed = async function(ok, body, status){
          askedRun.filter(function(a){ return a.url.split("?")[0] === "/api/console/run"; }).pop()(ok, body, status); await settle(); };
        const HEADING = { latest: true, archive: { state: "read" }, runs: [{ id: "r1", set_out: { kind: "not-recorded" },
          started: 0, count: { kind: "plan-not-recorded", landed: 0 } }] };
        await settle(); await headed(true, HEADING); await answer(false, WHY);
        says(["The account could not be read: " + WHY], "why, in the account's place");
        same(heading()[0], "not recorded", "and the heading shows");

        push("UnitStarted"); await settle(); await headed(false, WHY); await answer(true, ONE);
        same(heading(), ["The run could not be read: " + WHY], "why, in the heading's place");
        says(ONE_SAYS, "and the account shows");

        push("UnitStarted"); await settle(); await answer(false, "no run", 404);
        says([], "that no run has the id is not said here");

        push("UnitStarted"); await settle(); await answer(true, ONE);
        push("UnitStarted"); location.hash = "#/brief/r2"; await settle();
        says([], "nothing of one run stands under another's address");
        await answer(true, ONE); says([], "and its late answer is dropped");
        same(accounts().pop().url.split("?")[1], "id=r2", "the other run is asked for");
        "##,
    );
    let claim = "the account stands or fails by itself";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS FOR THE ACCOUNT: as the run is opened, once the stream is open, and on each
/// event that can change it and no other; never with no run open or behind another view; and the
/// account stands while it is asked for again.
#[test]
fn the_account_is_asked_for_again_as_records_that_can_change_it_arrive() {
    let drive = over_an_account(
        r##"
        same(accounts().length, 1, "asked for before the stream is open");
        await settle(); await answer(true, ONE);
        same(accounts().length, 2, "and once more when it is"); await answer(true, ONE);
        const FOLDS = ["RunStarted", "UnitStarted", "UnitIntegrated", "UnitFailed", "DagRecorded", "UnitProposed",
          "UnitStatus", "UnitEscalated", "UnitResumed"];
        let n = 2;
        for (const type of FOLDS) {
          push(type); await settle(); n += 1;
          same(accounts().length, n, type + " can change it"); says(ONE_SAYS, "it stands meanwhile");
          await answer(true, ONE);
        }
        ["GateVerdict", "DecisionMade", "SpawnResult"].forEach(push); await settle();
        same(accounts().length, n, "no other event asks");
        tab("plan"); FOLDS.forEach(push); await settle();
        same(accounts().length, n, "nor any behind another view");
        tab("brief"); await settle(); FOLDS.forEach(push); await settle();
        same(accounts().length, n, "nor any with no run open"); says([], "of which nothing is left");
        "##,
    );
    let claim = "the account follows the record";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}
