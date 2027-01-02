//! Periphery tests for spec 301: an open run shows its story. The built binary's dash is asked for
//! the story of a run by its id over a real project, before and after `rigger reset --runs` moved
//! the earlier runs' checks, holds and plans to the episode archive, with that archive gone or
//! unreadable, and for an id no run has, and of a run it drove itself; and the served page's own
//! script is run under node, over the stand-in browser of `console_page`, opened from a run's
//! address alone, for the words a person reads of each step, what is said beside them, and when the
//! page asks.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};

use common::cli::{
    current_run_id_of, rigger_file, run_on_arms, run_rigger_envs, run_rigger_ok, seed_run_events,
    temp_project, write_scaffold, ISOLATED_WORKER,
};
use common::fixtures::{
    a_question, at, commit_definitions, ev, ev_value, raising, run_started,
    temp_git_project_with_commit, unreadable_archive, NOT_A_DATABASE, NOT_A_DATABASE_BYTES,
};
use common::served::{body_of, get_raw_reading_run, http_probe, split_response};
use rigger::eventstore::{Event, META_REPLAY_KEY};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::Archive;
use rigger::run::opened::story::STORY_TYPES;
use rigger::run::opened::OpenedRun;
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::META_SPAWN;
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// The route the page asks for the story of a run, the run named by `id`.
const STORY: &str = "/api/console/run/story";

/// Two runs, oldest first: the first with a record of each kind `rigger reset --runs` moves among
/// those its story is told from, its plan with a step the run plans in, which is no piece of it, and
/// with some it leaves.
const SEED: [(&str, &str); 10] = [
    (TYPE_RUN_STARTED, r#"{"run":"r1","spec":"specs/1-a.md"}"#),
    (
        "DagRecorded",
        r#"{"units":["plan","u1"],"planning":["plan"]}"#,
    ),
    ("UnitStarted", r#"{"id":"u1"}"#),
    ("GateVerdict", r#"{"gate":"test","pass":false}"#),
    ("RunHeld", r#"{"by":"operator","cause":"operator"}"#),
    ("RunReleased", r#"{"by":"operator"}"#),
    ("UnitIntegrated", r#"{"id":"u1"}"#),
    (TYPE_RUN_STARTED, r#"{"run":"r2","spec":"specs/2-b.md"}"#),
    ("UnitStarted", r#"{"id":"u2"}"#),
    ("DecisionMade", r#"{"id":"d","summary":"routine"}"#),
];

/// `rigger`'s answer about the story of `id`, each line's time, which `since` is no later than,
/// taken out.
fn story_at(served: &str, id: &str, since: u64) -> Value {
    let mut story = json_at(served, &format!("{STORY}?id={id}"));
    for line in story["lines"].as_array_mut().expect("the story's lines") {
        let at = line.as_object_mut().unwrap().remove("at").unwrap();
        let now = now();
        assert!(
            (since..=now).contains(&at.as_u64().unwrap()),
            "{since}, {at}, {now}"
        );
    }
    story
}

/// Now, in whole Unix seconds.
fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap().as_secs()
}

/// GIVEN a project of two runs, WHEN its dash is asked for the story of each before `rigger reset
/// --runs`, after it, with the archive it wrote gone, and with that file no database, THEN the
/// earlier run's is whole while the archive can be read and is what the log holds else, with the
/// state of the archive; the latest's never changes; and an id no run has is a 404.
#[test]
fn the_built_dash_tells_a_runs_story_from_the_log_and_its_archive() {
    let project = temp_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let since = now();
    seed_run_events(root, &SEED);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    let started = |piece: &str| json!({"kind": "started", "piece": piece});
    let landed = json!({"kind": "landed", "piece": "u1"});
    let whole = json!([
        {"kind": "planned", "pieces": ["u1"]},
        started("u1"),
        {"kind": "check-failed", "check": "test", "piece": null, "at_end": false},
        {"kind": "held", "by": "operator", "reason": null},
        {"kind": "released", "by": "operator"},
        landed,
    ]);
    let without = json!([started("u1"), landed]);
    let told = |state_of: Value, earlier: &Value, planned: bool, when: &str| {
        let (_dash, served) = dash_over(root, state.path());
        let story = |latest: bool, state_of: &Value, planned: bool, lines: &Value| json!({"latest": latest, "archive": state_of, "plan_recorded": planned, "unread": 0, "lines": lines});
        let of_r1 = story(false, &state_of, planned, earlier);
        assert_eq!(story_at(&served, "r1", since), of_r1, "{when}: r1");
        let of_r2 = story(
            true,
            &json!({"state": "read"}),
            false,
            &json!([started("u2")]),
        );
        assert_eq!(story_at(&served, "r2", since), of_r2, "{when}: r2");
        let none = http_probe(&served, &format!("{STORY}?id=r3")).expect("the dash answers");
        assert_eq!(
            (none.lines().next(), body_of(&none)),
            (
                Some("HTTP/1.1 404 Not Found"),
                "dash: no run of this project has that id"
            ),
            "{when}: no such run"
        );
    };

    let absent = json!({"state": "absent"});
    told(absent.clone(), &whole, true, "before the move");

    let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(ok && archive.is_file(), "the reset moves: {out}\n{err}");
    told(json!({"state": "read"}), &whole, true, "after the move");

    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(rigger_file(root, &format!("{EPISODE_ARCHIVE}{suffix}")));
    }
    told(absent, &without, false, "gone");

    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();
    let reason = unreadable_archive(archive.canonicalize().unwrap().display(), NOT_A_DATABASE);
    let unreadable = json!({"state": "unreadable", "reason": reason});
    told(unreadable, &without, false, "unreadable");
}

/// One piece whose check `lines` fails until its work holds two lines, whose review `judge` rules,
/// with three attempts, and whose check `late` fails once no piece is left to work on.
const THRICE_FAILING_WORKFLOW: &str = r#"defaults:
  grounder: nop
  max_retries: 3
gates:
  lines: { run: 'test "$(wc -l < work.rs)" -ge 2', kind: core }
  late: { run: "false", kind: deferred }
stages:
  solo:
    agent: worker
    gates: [lines, late]
    on_pass: merge
    review:
      adjudicator: judge
"#;

/// THE STORY READS WHAT A RUN ITSELF RECORDS: GIVEN a run the built binary drove over a git
/// project, its piece failing a check and then two reviews, WHEN an operator resumes the piece, holds
/// the run with a reason and with none, releases it, and drives it on until the piece lands and the
/// run's own last check, which waited for that, fails, THEN the built dash tells each of those steps
/// once, in order, and none of the progress between them. The second review and the last each reject for nothing they
/// require and are asked again: the second then rejects, which is told once, and the last then
/// rejects for a finding that is only the operator's to read, which lets the piece land and is not
/// told.
#[test]
fn the_story_of_a_run_rigger_drove_tells_each_step_it_recorded() {
    const UNFOUNDED: &str = r#"{"verdict":"reject"}"#;
    const REJECTS: &str =
        r#"{"verdict":"reject","required":[{"finding":"f","path":"work.rs","correctness":true}]}"#;
    const LETS_LAND: &str =
        r#"{"verdict":"reject","required":[{"finding":"g","path":"other.rs"}]}"#;
    let project = temp_git_project_with_commit();
    let root = project.path();
    let judge = "---\nid: judge\nmodel: sonnet\ntools: [Read]\n---\nAdjudicate it.\n";
    let agents = [("worker", ISOLATED_WORKER), ("judge", judge)];
    write_scaffold(root, &agents, THRICE_FAILING_WORKFLOW);
    commit_definitions(root);
    let since = now();
    // Drives the run, its judge answering `rulings` in turn, each of which it is asked for.
    let drive = |rulings: &[&str]| {
        let judge = tempfile::tempdir().unwrap();
        for (nth, ruling) in (1..).zip(rulings) {
            std::fs::write(judge.path().join(format!("{nth}")), ruling).unwrap();
        }
        let arms = format!(
            "  *\"Do the unit.\"*)\n    echo \"pub fn work() {{}}\" >> work.rs\n    ;;\n  \
             *\"Adjudicate it.\"*)\n    echo asked >> '{0}/asked'\n    \
             cat '{0}'/$(wc -l < '{0}/asked')\n    ;;\n",
            judge.path().display()
        );
        let scratch = common::default_scratch_root(root);
        let (out, err, ok, _fake) = run_on_arms(root, &["run"], &scratch, &arms);
        let asked = std::fs::read_to_string(judge.path().join("asked")).unwrap();
        let said = format!("{out}\n{err}");
        assert_eq!(asked.lines().count(), rulings.len(), "asked: {said}");
        (ok, said)
    };
    let (ok, said) = drive(&[REJECTS, UNFOUNDED, REJECTS]);
    assert!(ok, "the run ends with its piece handed over: {said}");
    run_rigger_ok(root, &["resume-unit", "solo", "--attempts", "1"]);
    run_rigger_ok(root, &["hold", "--reason", "lunch"]);
    run_rigger_ok(root, &["hold", "--reason", ""]);
    run_rigger_ok(root, &["release"]);
    // What this drive exits with is the failed check's to say, and not the story's.
    let (_, said) = drive(&[UNFOUNDED, LETS_LAND]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let run = current_run_id_of(root).expect("the run has an id");
    let failed = |attempt: u32, last: bool| json!({"kind": "failed", "piece": "solo", "attempt": attempt, "of": 3, "last": last, "answered": false});
    let rejected = json!({"kind": "rejected", "piece": "solo", "fault": false});
    let held = |reason: Value| json!({"kind": "held", "by": "operator", "reason": reason});
    let story = json!({
        "latest": true, "archive": {"state": "read"}, "plan_recorded": true, "unread": 0,
        "lines": [
            {"kind": "planned", "pieces": ["solo"]},
            {"kind": "started", "piece": "solo"},
            {"kind": "check-failed", "check": "lines", "piece": "solo", "at_end": false},
            failed(1, false),
            rejected,
            failed(2, false),
            rejected,
            failed(3, true),
            {"kind": "handed-over", "piece": "solo", "reason": null},
            {"kind": "resumed", "piece": "solo", "by": "operator", "attempts": 1},
            held(json!("lunch")),
            held(Value::Null),
            {"kind": "released", "by": "operator"},
            {"kind": "landed", "piece": "solo"},
            {"kind": "check-failed", "check": "late", "piece": null, "at_end": true},
        ],
    });
    assert_eq!(story_at(&served, &run, since), story, "{said}");
}

/// The story's route, answered for the run `r`, `run` being what its read answers: the status line
/// and the body.
fn route_over(run: Result<Option<OpenedRun>, String>) -> (String, String) {
    let raw = get_raw_reading_run(&format!("{STORY}?id=r"), move |id| {
        assert_eq!(id, "r");
        run.clone()
    });
    let (headers, body) = split_response(&raw);
    let status = headers.lines().next().unwrap_or_default().to_string();
    (status, String::from_utf8(body.to_vec()).unwrap())
}

/// The first second the records of [`a_run`] are dated at: 23:30 on 1 January 2026 UTC.
const FROM: u64 = 1_767_310_200;

/// A run of `events` past its start, a minute between each two.
fn a_run(events: Vec<Event>, archive: Archive, latest: bool) -> OpenedRun {
    let mut run = vec![run_started("r", &[])];
    run.extend(events);
    for (minute, e) in (0..).zip(&mut run) {
        e.valid_from = at(FROM + 60 * minute);
    }
    OpenedRun {
        events: run,
        archive,
        latest,
    }
}

/// The answer the page is handed for the story of [`a_run`].
fn answer_of(events: Vec<Event>, archive: Archive, latest: bool) -> Value {
    let (status, body) = route_over(Ok(Some(a_run(events, archive, latest))));
    assert_eq!(status, "HTTP/1.1 200 OK", "{body}");
    serde_json::from_str(&body).unwrap()
}

fn plan(units: &[&str]) -> Event {
    ev_value("DagRecorded", json!({ "units": units }))
}

fn started(piece: &str) -> Event {
    ev_value("UnitStarted", json!({ "id": piece }))
}

/// `drive` with what these tests read of the page: `ONE` and `TWO`, the stories of two runs, and
/// what a person reads of each; `stories`, the requests for a story; `answer`, which answers the
/// last of them; `at`, how the page writes the time `minute` minutes past [`FROM`]; and `shows`,
/// which fails unless just `texts` stand in the story's place.
fn over_a_story(drive: &str) -> String {
    let story = |piece| answer_of(vec![plan(&[piece]), started(piece)], Archive::Read, true);
    format!(
        r#"
        const at = function(minute){{ return new Date(({FROM} + 60 * minute) * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const ONE = {one}, ONE_SAYS = ["The story", at(1), "The plan: a", at(2), "a started"];
        const TWO = {two}, TWO_SAYS = ["The story", at(1), "The plan: b", at(2), "b started"];
        const stories = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{STORY}"; }}); }};
        const answer = async function(ok, body, status){{ const a = stories(); a[a.length - 1](ok, body, status); await settle(); }};
        const shows = function(texts_, what){{ same(el("openStory").kids.flatMap(texts), texts_, what); }};
        {drive}
        "#,
        one = story("a"),
        two = story("b"),
    )
}

/// WHAT A PERSON READS OF EACH STEP, in order and in words, each with its time in the reader's own
/// zone, opened from the run's address alone: a name or a reason from the record shown as the text
/// it is, and no routine progress.
#[test]
fn each_step_of_an_open_run_is_told_in_words_with_its_time() {
    let of = |type_: &str, body: Value| ev_value(type_, body);
    let failed = |attempt: u32, attempts: u32, max: u32| {
        let body = json!({"id": "a", "attempt": attempt, "attempts": attempts, "max_retries": max});
        of("UnitFailed", body)
    };
    let resumed = |attempts: u32| {
        let body = json!({"unit": "a", "attempts_granted": attempts, "by": "operator"});
        of("UnitResumed", body)
    };
    let verdict = |key: &str, check: &str| {
        of("GateVerdict", json!({"gate": check, "pass": false})).with_meta(META_REPLAY_KEY, key)
    };
    let ruling = |output: &str| {
        let body = json!({"id": "a/adjudicator#0", "output": output});
        of("SpawnResult", body)
    };
    let held = |by: &str, action: &str| {
        of(
            "RunHeld",
            json!({"by": by, "cause": "operator", "action": action}),
        )
    };
    let ground = json!({"question": "q<1>", "ground": "harm", "harm": "lost data"});
    let claim = of(
        "DecisionMade",
        json!({"id": "c", "summary": "s", "claim": ground}),
    );
    let says = json!({"question": "q<1>", "says": "go on"});
    let answered = of(
        "DecisionMade",
        json!({"id": "a1", "summary": "s", "answer": says}),
    );
    let went_on = json!({"id": "a", "status": "answered", "attempt": 5});
    // (a record of the run, what is read of it, `None` where nothing is)
    let steps: Vec<(Event, Option<&str>)> = vec![
        (plan(&["<b>b</b>", "a"]), Some("The plan: <b>b</b>, a")),
        (
            plan(&["a", "c", "d"]),
            Some("The plan changed: added c, d; dropped <b>b</b>"),
        ),
        (
            plan(&["a", "c", "d", "e"]),
            Some("The plan changed: added e"),
        ),
        (plan(&["a"]), Some("The plan changed: dropped c, d, e")),
        (started("a"), Some("a started")),
        (
            of("UnitStatus", json!({"id": "a", "status": "green"})),
            None,
        ),
        (
            verdict("a/gate:test#0", "test"),
            Some("a: the check test failed"),
        ),
        (failed(0, 1, 3), Some("a: attempt 1 of 3 failed")),
        (
            ruling(r#"{"verdict":"reject"}"#),
            Some("The review of a rejected it"),
        ),
        (failed(1, 2, 0), Some("a: attempt 2 failed")),
        (
            ruling(r#"{"verdict":"reject","cause":"infra-fault"}"#),
            Some("The review of a rejected it, blaming a fault outside its work"),
        ),
        (
            failed(2, 3, 3),
            Some("a: attempt 3 of 3 failed, the last it had"),
        ),
        (
            of("UnitEscalated", json!({"id": "a"})),
            Some("a was handed to a person"),
        ),
        (
            resumed(1),
            Some("a was resumed by operator, with 1 more attempt"),
        ),
        (
            resumed(2),
            Some("a was resumed by operator, with 2 more attempts"),
        ),
        (
            of(
                "UnitEscalated",
                json!({"id": "a", "reason": "a <i>gap</i>"}),
            ),
            Some("a was handed to a person: a <i>gap</i>"),
        ),
        (
            of("ManualReview", json!({"id": "a"})),
            Some("a waits for a person to review it"),
        ),
        (
            of("DecisionMade", raising("q<1>", "wait?", &a_question())),
            None,
        ),
        (claim.with_meta(META_SPAWN, "a/implementer#3"), None),
        (
            of("UnitEscalated", json!({"id": "a"})),
            Some("a waits for an answer to q<1>"),
        ),
        (answered, None),
        (
            of("UnitEscalated", json!({"id": "a"})),
            Some("a waits to go on, its questions answered"),
        ),
        (of("UnitStatus", went_on), Some("a went on once answered")),
        (
            failed(5, 3, 4),
            Some("a: the attempt its answer gave it failed"),
        ),
        (
            of("UnitFailed", json!({"id": "f"})),
            Some("f: an attempt failed"),
        ),
        (
            held("operator", "<i>lunch</i>"),
            Some("The run was held by operator: <i>lunch</i>"),
        ),
        (
            held("operator", ""),
            Some("The run was held by operator: no reason given"),
        ),
        (
            of("RunHeld", json!({})),
            Some("The run was held, by whom is not recorded: no reason given"),
        ),
        (
            of("RunReleased", json!({"by": "probe"})),
            Some("The run was released by probe"),
        ),
        (
            of("RunReleased", json!({})),
            Some("The run was released, by whom is not recorded"),
        ),
        (
            of("GateVerdict", json!({"gate": "old", "pass": false})),
            Some("The check old failed"),
        ),
        (of("UnitIntegrated", json!({"id": "a"})), Some("a landed")),
        (
            verdict("deferred/gate:scan", "scan"),
            Some("The check scan failed at the run's end"),
        ),
    ];
    let read: Vec<String> = (1..)
        .zip(&steps)
        .filter_map(|(minute, (_, says))| Some(format!("at({minute}), {}", json!((*says)?))))
        .collect();
    let answer = answer_of(
        steps.into_iter().map(|(e, _)| e).collect(),
        Archive::Read,
        true,
    );
    let drive = over_a_story(&format!(
        r##"
        await settle();
        same(stories().map(function(a){{ return a.url; }}), ["{STORY}?id=r%2F1"], "asked for by the run's id");
        shows([], "nothing before the answer");
        await answer(true, {answer});
        shows(["The story", {}], "the story");
        "##,
        read.join(", ")
    ));
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let claim = format!("the story is told as {tz} reads its times");
        drive_page("#/brief/r/1", tz, true, &drive, &claim);
    }
}

/// WHAT IS SAID BESIDE THE STORY, once each: what stands of an archive that may hold more;
/// that the plan is not recorded, unless an archive that could not be read may hold it; how many of
/// its records could not be read; and, in the place of its lines, that there is none.
#[test]
fn what_a_story_lacks_is_said_beside_it() {
    const NO_PLAN: &str = "The run's plan is not recorded.";
    let gone = format!(
        "The archive of earlier runs' checks, holds and plans ({EPISODE_ARCHIVE}, beside the event log) is not there, so this shows what the log holds."
    );
    let broken =
        "The archive of earlier runs' checks, holds and plans could not be read: why <b>not</b>";
    let unreadable = || Archive::Unreadable {
        reason: "why <b>not</b>".to_string(),
    };
    let garbled = |n: usize| [vec![started("a")], vec![ev("UnitStarted", "{"); n]].concat();
    let planned = || vec![plan(&["a"])];
    // (the run's records, the archive, whether it is the latest run, what stands past the title and
    // before the lines, the words of its lines)
    let cases = [
        (
            vec![plan(&[])],
            Archive::Read,
            true,
            json!([]),
            Some("The plan names no piece"),
        ),
        (
            planned(),
            Archive::Read,
            false,
            json!([]),
            Some("The plan: a"),
        ),
        (
            planned(),
            Archive::Absent,
            false,
            json!([gone]),
            Some("The plan: a"),
        ),
        (
            planned(),
            unreadable(),
            false,
            json!([broken]),
            Some("The plan: a"),
        ),
        (
            planned(),
            unreadable(),
            true,
            json!([broken]),
            Some("The plan: a"),
        ),
        (
            garbled(0),
            Archive::Read,
            false,
            json!([NO_PLAN]),
            Some("a started"),
        ),
        (
            garbled(0),
            Archive::Absent,
            false,
            json!([gone, NO_PLAN]),
            Some("a started"),
        ),
        (
            garbled(0),
            unreadable(),
            false,
            json!([broken]),
            Some("a started"),
        ),
        (
            garbled(0),
            Archive::Read,
            true,
            json!([NO_PLAN]),
            Some("a started"),
        ),
        (
            garbled(1),
            Archive::Read,
            true,
            json!([
                NO_PLAN,
                "1 record the story is told from could not be read."
            ]),
            Some("a started"),
        ),
        (
            garbled(2),
            Archive::Read,
            true,
            json!([
                NO_PLAN,
                "2 records the story is told from could not be read."
            ]),
            Some("a started"),
        ),
        (
            vec![],
            Archive::Read,
            true,
            json!([NO_PLAN, "Nothing of the story is on record."]),
            None,
        ),
    ];
    for (events, archive, latest, beside, line) in cases {
        let claim = format!("{} records, {archive:?}, latest {latest}", events.len());
        let line = line.map_or(String::new(), |says| format!("at(1), {}", json!(says)));
        let drive = over_a_story(&format!(
            r#"await settle(); await answer(true, {}); shows(["The story"].concat({beside}, [{line}]), "the story's place");"#,
            answer_of(events, archive, latest)
        ));
        drive_page("#/brief/r", "UTC", true, &drive, &claim);
    }
}

/// THE STORY STANDS OR FAILS BY ITSELF: a read that fails says so with why in the story's place while
/// the heading shows, and the next answer takes its place; a run the project does not have shows
/// nothing there; and the story shows while the heading fails.
#[test]
fn a_story_that_cannot_be_read_says_so_in_its_own_place() {
    let (status, body) = route_over(Err("<b>why</b>".to_string()));
    assert_eq!(
        (&*status, &*body),
        (
            "HTTP/1.1 500 Internal Server Error",
            "dash: reading the store failed: <b>why</b>"
        )
    );
    let drive = over_a_story(&format!(
        r##"
        await settle();
        const heading = askedRun.find(function(a){{ return a.url === "/api/console/run?id=r"; }});
        heading(false, "down"); await settle();
        const HEADING = ["The run could not be read: down"];
        // (the answer, what stands in the story's place)
        const steps = [
          [[false, {why}], ["The story could not be read: " + {why}]],
          [[true, ONE], ONE_SAYS],
          [[false, "no run", 404], []],
          [[true, TWO], TWO_SAYS],
        ];
        for (const [given, says] of steps) {{
          await answer.apply(null, given); shows(says, "answered " + JSON.stringify(given));
          same(el("openHeading").kids.flatMap(texts), HEADING, "the heading's place is its own");
          push("UnitStatus"); await settle();
        }}
        same(failures("brief"), [], "and the view itself did not fail");
        "##,
        why = json!(body),
    ));
    let claim = "the story's place says why it shows none";
    drive_page("#/brief/r", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS FOR THE STORY: as a run is opened, once the stream is open, on each event that
/// can change it and on no other, and never with no run open. The story stands while it is asked for
/// again, gives way at once to another run's, and an answer about a run no longer open is dropped.
#[test]
fn the_story_follows_the_record_and_the_run_that_is_open() {
    let drive = over_a_story(&format!(
        r##"
        await settle(); same(stories().length, 1, "asked for as the run is opened");
        await answer(true, ONE); same(stories().length, 2, "and once more when the stream is open");
        await answer(true, ONE);
        let n = 2;
        for (const type of {types}) {{
          push(type); await settle(); n += 1;
          same(stories().length, n, type + " can change it"); shows(ONE_SAYS, "it stands meanwhile");
          await answer(true, ONE);
        }}
        ["DecisionMade", "ReviewFinding"].forEach(push); await settle();
        same(stories().length, n, "no other event asks");

        push("UnitStarted"); location.hash = "#/brief/r2"; await settle();
        shows([], "nothing of the first run stands under the second's address");
        await answer(true, ONE); shows([], "nor a late answer about it");
        same(stories().slice(-1)[0].url, "{STORY}?id=r2", "the second run's is asked for");
        await answer(true, TWO); shows(TWO_SAYS, "and stands");

        n = stories().length;
        el("openBack").click(); await settle(); shows([], "back at the lists there is none");
        push("UnitStarted"); await settle();
        same(stories().length, n, "and none is asked for");
        "##,
        types = json!(STORY_TYPES),
    ));
    let claim = "the story follows the record";
    drive_page("#/brief/r1", "UTC", true, &drive, claim);
}
