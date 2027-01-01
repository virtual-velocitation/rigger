//! Periphery tests for spec 302's second criterion: on every view the console says that nothing
//! needs its reader, or lists what does, as `rigger status` lists it under "needs you". The served
//! page's own script is run under node, over the stand-in browser of `console_page`: for the list,
//! which follows what is recorded and not the time slider, with the console's own fold of what the
//! built dash sends of a real project; and for what is said when the list cannot be told or the page
//! has stopped updating. An open question about the run's spec (spec 231) is read on the page over
//! the core the dash serves, with its status line, beside `rigger status` and its `--line` form; and so is one
//! the owner does not know the answer to (spec 241, criterion 2). The served styles are read for a narrow window.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at, over_the_served_core};

use common::cli::{
    append_whole_events, claimed_text, clone_at, emit_decision, handed_text, question_line,
    question_lines, recorded_at, rigger_file, run_rigger_envs_ok, run_rigger_ok, scoped_run_stream,
    seed_run_events, start_run, temp_store_project, the_owners_since, this_host, typed, typed_now,
    HostsRecord,
};
use common::fixtures::{
    a_harm, a_question, answering, asking_about, at, claiming, handing_over, insert_aged_rows,
    on_piece, raising, stamped, waiting_on, what_an_answer_does, OF_B,
};
use common::served::{open_stream, page_blocks, read_frame, served_console_body};
use rigger::blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD;
use rigger::console::{self, VIEWS};
use rigger::contextgraph::{META_ACTOR, TYPE_DECISION_MADE};
use rigger::eventstore::{utc, Event};
use rigger::ledger::{
    AttentionEntry, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED,
};
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::META_SPAWN;
use rigger_domain::prompt_surface::{fill, QUESTION_WAITED_ON, QUESTION_WAITED_ON_BY_NONE};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// The driver's `needs`, which fails unless the dock lists just `listed`, each entry's piece and
/// words joined as `rigger status` joins them, says `said` in the list's place and `stopped` of the
/// page's updating, null where it says nothing; and `record`, which streams one event.
const NEEDS: &str = r#"
const place = function(id){ const e = document.getElementById(id);
  if (!e || e.within !== null) throw new Error("no place beside every view: " + id); return e; };
const words = function(id){ return place(id).hidden ? null : place(id).textContent; };
const needs = function(listed, said, stopped, when){
  same([place("dock").hidden, place("needs").kids.map(function(li){ return texts(li).join(": "); }), words("needsNone"), words("needsStopped")],
    [false, listed, said, stopped], when); };
const record = function(event){ source.on.event({ data: JSON.stringify(event) }); };
"#;

/// The driver's `CORE` answering as the served core does over `FOLDS`, the dock after each position
/// from 0 on: at the head it holds for a reset or a new record, at the moment asked for otherwise,
/// and a record it holds already with its last answer.
const CORE_OVER_FOLDS: &str = r#"
let held = [], answered = null;
const fold = function(at){ return answered = { dock: FOLDS.filter(function(f){ return f[0] <= at; }).pop()[1] }; };
CORE.fold_reset = function(given){ held = given.events.map(function(e){ return e.position; }); return fold(Math.max.apply(null, [0].concat(held))); };
CORE.fold_at = function(given){ return fold(given.position); };
CORE.fold_push = function(event){ if (held.includes(event.position)) return answered;
  held.push(event.position); return fold(event.position); };
"#;

/// What `rigger status` run in `root` lists under "needs you", a line each.
fn needs_you_of_status(root: &Path) -> Vec<String> {
    let status = run_rigger_ok(root, &["status"]);
    let (_, after) = status.split_once("needs you:\n").expect("a needs-you list");
    (after.lines().map_while(|line| line.strip_prefix("  ")))
        .map(str::to_string)
        .collect()
}

/// What `rigger status` lists for `needs`, and what the page says in its list's place, null for a
/// list that names something.
fn as_status_and_page_say(needs: &[String]) -> (Vec<String>, Value) {
    if needs.is_empty() {
        let nothing = "Nothing needs a human right now. Walk away - you will be tapped.";
        return (vec![nothing.to_string()], json!("Nothing needs you"));
    }
    (needs.to_vec(), Value::Null)
}

/// The dock after each record of what a snapshot sends, `[position, entries]`, the first after none:
/// [`console::fold`] over the records of questions from before the run and then the run's.
fn folds_of(snapshot: &Value) -> Value {
    let sent = |list: &str| snapshot[list].as_array().unwrap().clone();
    let event = |wire: &Value| {
        let data = wire["data"].to_string().into_bytes();
        let mut event = Event::new(wire["type"].as_str().unwrap(), data);
        event.position = wire["position"].as_u64().unwrap();
        event.recorded_at = at(wire["recorded_at"].as_u64().unwrap());
        event
    };
    let asked_before = sent("asked_before");
    let run = sent("events");
    let after = |records: usize| {
        let read: Vec<Event> = (asked_before.iter().chain(&run[..records]))
            .map(event)
            .collect();
        let position = records.checked_sub(1).map(|last| &run[last]["position"]);
        let dock = console::fold(&read, 0, Path::new("")).unwrap().dock;
        json!([position.unwrap_or(&json!(0)), dock.entries()])
    };
    (0..=run.len()).map(after).collect()
}

/// The next record the dash sends on `stream`.
fn next_record(stream: &mut impl BufRead) -> Value {
    loop {
        let frame = read_frame(stream).expect("the dash streams the record");
        if frame.event == "event" {
            return serde_json::from_str(&frame.data).unwrap();
        }
    }
}

/// Run `drive` over [`NEEDS`] and [`CORE_OVER_FOLDS`] against the console page handed the snapshot
/// the built dash over `root` answers; `claim` is what it proves.
fn drive_over_the_project(root: &Path, drive: &str, claim: &str) {
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    drive_over_the_snapshot(&snapshot, &folds_of(&snapshot), drive, claim);
}

/// Run `drive` over [`NEEDS`] and [`CORE_OVER_FOLDS`], whose folds are `folds`, against the console
/// page handed `snapshot`; `claim` is what it proves.
fn drive_over_the_snapshot(snapshot: &Value, folds: &Value, drive: &str, claim: &str) {
    let drive = format!(
        "{NEEDS} const FOLDS = {folds}; {CORE_OVER_FOLDS} Object.assign(SNAPSHOT, {snapshot}); {drive}"
    );
    drive_page("", "UTC", true, &drive, claim);
}

/// Start a run in `root` that needs a person for each kind of reason: an operator's hold, whose
/// reason holds markup, a piece given up on, one waiting for the answer to a question asked before
/// the run, a gate stopped on a defect of the spec, and a piece failing again and again.
fn seed_a_run_needing_a_person(root: &Path) {
    let decided = |data: Value| data.to_string();
    let asked = decided(raising("q-1", "wait?", &a_question()));
    seed_run_events(root, &[(TYPE_DECISION_MADE, &asked)]);
    start_run(root, "r1", "specs/x.md");
    let claim = decided(claiming("c-1", "q-1", on_piece(a_harm(), "u-waits")));
    let failed = json!({"id": "u-fail", "attempts": REJECT_RECURRENCE_DIAGNOSE_THRESHOLD, "cause": "reject"});
    seed_run_events(
        root,
        &[
            (TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            (TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
            (TYPE_UNIT_STARTED, r#"{"id":"u-waits"}"#),
            (TYPE_DECISION_MADE, &claim),
            (TYPE_UNIT_ESCALATED, r#"{"id":"u-waits"}"#),
            (TYPE_UNIT_STARTED, r#"{"id":"plan-critique"}"#),
            (
                TYPE_UNIT_ESCALATED,
                r#"{"id":"plan-critique","reason":"amend the spec"}"#,
            ),
            (TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            (TYPE_UNIT_FAILED, &failed.to_string()),
            (TYPE_UNIT_STARTED, r#"{"id":"u-going"}"#),
        ],
    );
    run_rigger_ok(root, &["hold", "--reason", "<b>a deploy</b> & more"]);
}

/// The lines of [`seed_a_run_needing_a_person`]'s run, in `rigger status`'s order.
fn every_kind_of_need() -> Vec<String> {
    vec![
        "run: held - operator - <b>a deploy</b> & more".to_string(),
        "u-esc: escalated after exhausting remediation".to_string(),
        format!("u-waits: {}", waiting_on("q-1")),
        "plan-critique: amend the spec".to_string(),
        AttentionEntry::reject_recurrence("u-fail", REJECT_RECURRENCE_DIAGNOSE_THRESHOLD).line(),
    ]
}

/// GIVEN a project with nothing recorded, one whose run needs nobody, and one whose run needs a
/// person for every kind of reason, WHEN its console is opened, THEN every view says "Nothing needs
/// you" or lists what `rigger status` lists, each entry's piece and words, in its order; AND with
/// the slider stepped back to before any of it was so, every view still does.
#[test]
fn every_view_lists_what_rigger_status_lists_wherever_the_slider_is() {
    // (the case, what the project records, what needs a person)
    type Case = (&'static str, fn(&Path), Vec<String>);
    let cases: [Case; 3] = [
        ("nothing recorded", |_| {}, vec![]),
        (
            "a run that needs nobody",
            |root| {
                start_run(root, "r1", "specs/x.md");
                seed_run_events(root, &[(TYPE_UNIT_STARTED, r#"{"id":"u-going"}"#)]);
            },
            vec![],
        ),
        (
            "every kind of need",
            seed_a_run_needing_a_person,
            every_kind_of_need(),
        ),
    ];
    for (case, seed, needs) in cases {
        let project = temp_store_project();
        let root = project.path();
        seed(root);
        let (listed, said) = as_status_and_page_say(&needs);
        assert_eq!(needs_you_of_status(root), listed, "{case}: rigger status");
        let drive = format!(
            r#"
            await settle();
            const every = function(when){{ for (const view of {views}) {{ tab(view); needs({needs}, {said}, null, view + when); }} }};
            every(", live");
            if (SNAPSHOT.events.length) {{ slide(SNAPSHOT.events[0].position);
              same(document.getElementById("cursor").textContent.endsWith("replay"), true, "stepped back"); }}
            every(", stepped back");
            "#,
            views = json!(VIEWS.map(|(view, _)| view)),
            needs = json!(needs),
        );
        let claim = format!("{case}: every view says what needs a person");
        drive_over_the_project(root, &drive, &claim);
    }
}

/// GIVEN the slider stepped back, WHEN what needs a person comes and goes in the run, THEN the list
/// follows each record as it is streamed; AND a record streamed twice, which the core answers with
/// the moment the slider shows, changes nothing.
#[test]
fn the_list_follows_what_is_recorded_while_the_slider_is_back() {
    let project = temp_store_project();
    let root = project.path();
    start_run(root, "r1", "specs/x.md");
    seed_run_events(
        root,
        &[
            (TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            (TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
            (
                TYPE_UNIT_RESUMED,
                r#"{"unit":"u-esc","attempts_granted":1,"by":"operator"}"#,
            ),
        ],
    );
    let drive = r#"
        const [escalated, resumed] = SNAPSHOT.events.splice(2), first = SNAPSHOT.events[0].position;
        SNAPSHOT.head = SNAPSHOT.events[1].position;
        const ESCALATED = ["u-esc: escalated after exhausting remediation"];
        await settle(); slide(first);
        needs([], "Nothing needs you", null, "before");
        record(escalated); needs(ESCALATED, null, null, "a piece is given up on");
        slide(first); needs(ESCALATED, null, null, "stepped back again");
        same(CORE.fold_push(escalated).dock, [], "the core answers a repeat with the moment shown");
        record(escalated); needs(ESCALATED, null, null, "the same record again");
        record(resumed); needs([], "Nothing needs you", null, "the piece is resumed");
    "#;
    drive_over_the_project(root, drive, "the list follows the record, not the slider");
}

/// GIVEN the console opened on a run whose spec a question asked before it is open about, its slider
/// stepped back, WHEN a piece is given up on, then held by that question, the run is held and
/// released by the operator, and a new run of another spec starts, THEN after each record the built dash's own stream sends, the
/// list is what `rigger status` lists at that moment.
#[test]
fn the_list_is_what_rigger_status_lists_after_each_record_the_dash_streams() {
    let project = temp_store_project();
    let root = project.path();
    let asked = raising("q-1", "wait?", &a_question()).to_string();
    seed_run_events(root, &[(TYPE_DECISION_MADE, &asked)]);
    start_run(root, "r1", "specs/x.md");
    seed_run_events(root, &[(TYPE_UNIT_STARTED, r#"{"id":"u-waits"}"#)]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let since = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), since);

    let open = format!("run: {}", question_lines(root, &["q-1"])[0]);
    let waits = format!("u-waits: {}", waiting_on("q-1"));
    let held = "run: held - operator - a deploy".to_string();
    // (what is recorded, how, what needs a person then)
    type Step = (&'static str, fn(&Path), Vec<String>);
    let steps: [Step; 5] = [
        (
            "a piece is given up on",
            |root| seed_run_events(root, &[(TYPE_UNIT_ESCALATED, r#"{"id":"u-waits"}"#)]),
            vec![
                "u-waits: escalated after exhausting remediation".to_string(),
                open,
            ],
        ),
        (
            "a question from before the run holds it",
            |root| {
                let claim = claiming("c-1", "q-1", on_piece(a_harm(), "u-waits")).to_string();
                seed_run_events(root, &[(TYPE_DECISION_MADE, &claim)]);
            },
            vec![waits.clone()],
        ),
        (
            "the operator holds the run",
            |root| drop(run_rigger_ok(root, &["hold", "--reason", "a deploy"])),
            vec![held, waits.clone()],
        ),
        (
            "the operator releases it",
            |root| drop(run_rigger_ok(root, &["release"])),
            vec![waits],
        ),
        (
            "a new run starts",
            |root| start_run(root, "r2", "specs/y.md"),
            vec![],
        ),
    ];

    let mut recorded = snapshot.clone();
    let mut drive = String::from("await settle(); slide(SNAPSHOT.events[0].position);\n");
    for (step, record, needs) in steps {
        record(root);
        let (listed, said) = as_status_and_page_say(&needs);
        assert_eq!(needs_you_of_status(root), listed, "{step}: rigger status");
        let event = next_record(&mut stream);
        drive += &format!(
            "record({event}); needs({}, {said}, null, {});\n",
            json!(needs),
            json!(step),
        );
        recorded["events"].as_array_mut().unwrap().push(event);
    }
    drive_over_the_snapshot(
        &snapshot,
        &folds_of(&recorded),
        &drive,
        "the list is rigger status's after each record the dash streams",
    );
}

/// AN OPEN QUESTION ABOUT THE RUN'S SPEC NEEDS A PERSON (spec 231): given a question that holds no
/// piece, asked in the run or before it started, by any path of the spec, WHEN `rigger status`, its
/// `--line` form and the console page are read, THEN each says that a person is needed and the first
/// and the last name the question and who asked it, by the actor stamped on it before the role of its
/// spawn; AND once it is answered none does, on the page from the record of
/// the answer on, the slider moved back before it showing the status line of that moment. A question
/// about another spec, and any while the run has no spec, is in none of them, and one a piece waits
/// on is listed with that piece alone. But one that is the owner's (spec 241), raised at a terminal or
/// handed over to him, is an entry of its own whatever spec it is about, in a run with none and beside the
/// piece that waits on it, and says which pieces wait on it or that none does.
#[test]
fn an_open_question_about_the_runs_spec_needs_a_person_until_it_is_answered() {
    /// How a question came to be the owner's.
    #[derive(Clone, Copy, PartialEq)]
    enum His {
        Raised,
        HandedOver,
    }
    struct Case {
        name: &'static str,
        /// The spec the run records, ROOT being the project's folder.
        run_of: &'static str,
        asked_before_the_run: bool,
        /// Whether an agent asked it, its actor and its spawn stamped on the record.
        by_an_agent: bool,
        /// The spec as the question gives it, and as the page shows that.
        about: [&'static str; 2],
        /// Whether a claim on the question holds the run's piece, handed back for it.
        holds: bool,
        /// Whether the piece a claim holds is handed back, or still worked on.
        handed_back: bool,
        /// Whether the question is listed as needing a person by itself.
        listed: bool,
        /// How it came to be the owner's, where it is.
        his: Option<His>,
    }
    let case = |name, run_of, about| Case {
        name,
        run_of,
        asked_before_the_run: false,
        by_an_agent: false,
        about: [about; 2],
        holds: false,
        handed_back: true,
        listed: true,
        his: None,
    };
    let cases = [
        case("asked in the run", "specs/x.md", "specs/x.md"),
        Case {
            asked_before_the_run: true,
            ..case("asked before the run started", "specs/x.md", "specs/x.md")
        },
        Case {
            by_an_agent: true,
            ..case("asked by an agent", "specs/x.md", "specs/x.md")
        },
        case("by another path of it", "specs/x.md", "./specs/x.md"),
        Case {
            about: ["ROOT/specs/x.md", "specs/x.md"],
            ..case("by its whole path", "./specs/x.md", "")
        },
        Case {
            about: ["ROOT-2/x.md", "x.md"],
            ..case("about a spec outside the project", "ROOT-2/x.md", "")
        },
        Case {
            listed: false,
            ..case("about another spec", "specs/x.md", "specs/y.md")
        },
        Case {
            listed: false,
            about: ["ROOT-2/specs/x.md", ""],
            ..case("about one of its name in another project", "specs/x.md", "")
        },
        Case {
            listed: false,
            ..case("in a run with no spec", "", "specs/x.md")
        },
        Case {
            holds: true,
            listed: false,
            ..case("a piece waits on it", "specs/x.md", "specs/x.md")
        },
        Case {
            by_an_agent: true,
            listed: false,
            ..case("an agent's about another spec", "specs/x.md", "specs/y.md")
        },
        Case {
            by_an_agent: true,
            his: Some(His::HandedOver),
            ..case("an agent's handed over", "specs/x.md", "specs/y.md")
        },
        Case {
            his: Some(His::HandedOver),
            ..case(
                "one from before the mark handed over",
                "specs/x.md",
                "specs/y.md",
            )
        },
        Case {
            his: Some(His::Raised),
            ..case("raised at a terminal", "specs/x.md", "specs/x.md")
        },
        Case {
            asked_before_the_run: true,
            his: Some(His::Raised),
            ..case(
                "raised at a terminal about another spec",
                "specs/x.md",
                "specs/y.md",
            )
        },
        Case {
            his: Some(His::Raised),
            ..case(
                "raised at a terminal in a run with no spec",
                "",
                "specs/x.md",
            )
        },
        Case {
            holds: true,
            his: Some(His::HandedOver),
            ..case(
                "one a piece waits on handed over",
                "specs/x.md",
                "specs/x.md",
            )
        },
        Case {
            holds: true,
            handed_back: false,
            his: Some(His::Raised),
            ..case(
                "one that holds a piece still worked on",
                "specs/x.md",
                "specs/y.md",
            )
        },
    ];
    for case in cases {
        let name = case.name;
        let project = temp_store_project();
        let root = project.path();
        let recorded = |spec: &str| spec.replace("ROOT", root.to_str().unwrap());
        let decide =
            |data: Value| seed_run_events(root, &[(TYPE_DECISION_MADE, &data.to_string())]);
        let ask = || {
            let asked = asking_about("q-1", &recorded(case.about[0]));
            if case.his == Some(His::Raised) {
                return emit_decision(root, &asked);
            }
            if !case.by_an_agent {
                return decide(asked);
            }
            let asked = Event::new(TYPE_DECISION_MADE, asked.to_string().into_bytes())
                .with_meta(META_ACTOR, "rust-engineer")
                .with_meta(META_SPAWN, "u1/implementer#0");
            append_whole_events(root, &[asked]);
        };
        if case.asked_before_the_run {
            ask();
        }
        start_run(root, "r1", &recorded(case.run_of));
        seed_run_events(root, &[(TYPE_UNIT_STARTED, r#"{"id":"u"}"#)]);
        if !case.asked_before_the_run {
            ask();
        }
        if case.holds {
            decide(claiming("c-1", "q-1", on_piece(a_harm(), "u")));
        }
        let waits = case.holds && case.handed_back;
        if waits {
            seed_run_events(root, &[(TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#)]);
        }
        if case.his == Some(His::HandedOver) {
            emit_decision(root, &handing_over("h-1", "q-1", "only he knows"));
        }
        // What needs a person and the status line, while the question is open and once it is answered.
        let question = || {
            let mut line = match case.by_an_agent {
                true => question_line(root, "q-1", "rust-engineer on u1", "holds no work"),
                false => question_line(root, "q-1", "no name given", "holds no work"),
            };
            if case.his == Some(His::HandedOver) {
                line += &handed_text(root, "h-1", "no name given", "only he knows");
            }
            if case.holds {
                let held = "it holds u (harm that cannot be undone: every stored row is dropped)";
                line += &claimed_text(root, "c-1", "for u by no name given", held);
                line += &what_an_answer_does("u");
            }
            line += &match (case.his, case.holds) {
                (None, _) => String::new(),
                (Some(_), true) => fill(QUESTION_WAITED_ON, &[("pieces", "u")]),
                (Some(_), false) => QUESTION_WAITED_ON_BY_NONE.to_string(),
            };
            format!("run: {line}")
        };
        let given_back = "u: handed back for question q-1 (left: none), answered by no name given \
                          (q-1)";
        // The words before the health word of the status line, `u` in focus until it is handed back.
        let counts = if waits { "- . 0/1" } else { "u . 0/1" };
        let said = |needs: Vec<String>| {
            let health = if needs.is_empty() {
                "working"
            } else {
                "needs-you"
            };
            (needs, format!("{counts} units . {health}"))
        };
        let piece = waits.then(|| format!("u: {}", waiting_on("q-1")));
        let open = said(
            (piece.into_iter())
                .chain(case.listed.then(question))
                .collect(),
        );
        let answered = said(waits.then(|| given_back.to_string()).into_iter().collect());
        let terminal_says = |(needs, line): &(Vec<String>, String), when: &str| {
            let (listed, _) = as_status_and_page_say(needs);
            assert_eq!(needs_you_of_status(root), listed, "{name}, {when}: status");
            let printed = run_rigger_ok(root, &["status", "--line"]);
            assert_eq!(
                printed,
                format!("{line}\n"),
                "{name}, {when}: status --line"
            );
        };
        terminal_says(&open, "open");

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(root, state.path());
        let snapshot = json_at(&served, "/api/console/snapshot");
        let head = snapshot["head"].as_u64().unwrap();
        let mut stream = open_stream(served.parse().unwrap(), head);
        decide(answering("a-1", "q-1", "go on"));
        terminal_says(&answered, "answered");

        let page_says = |(needs, line): &(Vec<String>, String), when: &str| {
            let [given, shown] = case.about.map(recorded);
            let needs: Vec<String> = (needs.iter())
                .map(|need| need.replace(&given, &shown))
                .collect();
            let (_, said) = as_status_and_page_say(&needs);
            let (needs, line) = (json!(needs), json!([line]));
            format!(
                r#"needs({needs}, {said}, null, "{when}"); same(saidBy(["statusline"]), {line}, "{when}: the status line");"#
            )
        };
        let drive = format!(
            r#"
            await settle();
            {}
            record({});
            await settle();
            {}
            slide({head});
            same(saidBy(["statusline"]), {}, "back before the answer");
            "#,
            page_says(&open, "open"),
            next_record(&mut stream),
            page_says(&answered, "answered"),
            json!([open.1]),
        );
        let drive = format!(
            "{NEEDS} Object.assign(SNAPSHOT, {snapshot});\n{}",
            over_the_served_core(state.path(), &drive)
        );
        drive_page("", "UTC", true, &drive, name);
    }
}

/// WHAT CANNOT BE TOLD IS NEVER "NOTHING NEEDS YOU": while the page loads; when its core or its
/// snapshot fails, or the run cannot be folded, with the reason; and from a record that cannot be
/// folded on, though a later one can, until the snapshot is read again.
#[test]
fn the_page_says_that_it_cannot_tell_and_why_until_the_run_is_read() {
    // (the case, whether the page's core loads, what fails, what is said of it)
    let cases = [
        ("the core is not there", false, "", "down"),
        (
            "the snapshot is refused",
            true,
            r#"snapshotRefused = "dash: no store";"#,
            "dash: no store",
        ),
        (
            "the run cannot be folded",
            true,
            r#"CORE.fold_reset = function(){ return { error: "fold_reset: no fold" }; };"#,
            "fold_reset: no fold",
        ),
    ];
    for (case, boots, fails, why) in cases {
        let drive = format!(
            r#"{NEEDS} {fails}
            needs([], "Cannot tell yet what needs you: the page is loading", null, "as it opens");
            await settle();
            needs([], "Cannot tell what needs you: " + {why}, null, "once it has failed");
            "#,
            why = json!(why),
        );
        drive_page("", "UTC", boots, &drive, case);
    }

    let drive = format!(
        r#"{NEEDS}
        let answer = {{ dock: [] }};
        CORE.fold_reset = CORE.fold_push = function(){{ return answer; }};
        await settle(); needs([], "Nothing needs you", null, "loaded");
        answer = {{ error: "fold_push: no fold" }}; record({{ type: "UnitFailed", position: 6 }});
        needs([], "Cannot tell what needs you: fold_push: no fold", null, "a record that cannot be folded");
        answer = {{ dock: [] }}; record({{ type: "UnitStarted", position: 7 }});
        needs([], "Cannot tell what needs you: fold_push: no fold", null, "a later one that can");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle(); source.onopen();
        needs([], "Nothing needs you", null, "read again");
        "#
    );
    drive_page("", "UTC", true, &drive, "a record that cannot be folded");
}

/// WHEN THE PAGE STOPS UPDATING it says so, and since when in the reader's zone, beside the list as
/// it then stood, and takes that back only once the stream is open again: after a connection the
/// browser opens anew by itself; and after one it does not, once the snapshot is read again, whose
/// list then stands, or, when that fails, never, with the reason.
#[test]
fn a_page_that_stopped_updating_says_since_when_until_the_stream_is_open_again() {
    let opening = format!(
        r#"{NEEDS}
        let dock = [{{ kind: "escalated", subject: "u-1", detail: "given up" }}];
        CORE.fold_reset = function(){{ return {{ dock: dock }}; }};
        const stopped = function(at){{ return "The page stopped updating " + new Date(at).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short" }}) + "."; }};
        const AT = 1767000000000, LIST = ["u-1: given up"];
        const failing = function(at, state){{ Date.now = function(){{ return at; }}; source.readyState = state; source.onerror(); }};
        await settle(); needs(LIST, null, null, "updating");
        "#
    );
    let cases = [
        (
            "a dropped connection",
            r#"
            failing(AT, 0); needs(LIST, null, stopped(AT), "dropped");
            failing(AT + 3600000, 0); needs(LIST, null, stopped(AT), "not opened yet");
            source.onopen(); needs(LIST, null, null, "open again");
            failing(AT + 7200000, 0); needs(LIST, null, stopped(AT + 7200000), "dropped a second time");
            "#,
        ),
        (
            "a closed stream",
            r#"
            const closed = source; dock = [];
            failing(AT, EventSource.CLOSED); needs(LIST, null, stopped(AT), "closed");
            await settle(); same(source === closed, false, "the stream is opened anew");
            needs([], "Nothing needs you", stopped(AT), "read again and not open yet");
            source.onopen(); needs([], "Nothing needs you", null, "open again");
            "#,
        ),
        (
            "a closed stream whose snapshot is refused",
            r#"
            const closed = source; snapshotRefused = "dash: no store";
            failing(AT, EventSource.CLOSED); await settle();
            needs(LIST, null, stopped(AT) + " It could not be read again: dash: no store. Reload the page.", "refused");
            same(source === closed, true, "no stream is opened");
            "#,
        ),
    ];
    for (case, drive) in cases {
        let drive = format!("{opening}{drive}");
        drive_page("", "America/New_York", true, &drive, case);
    }
}

/// AT EVERY WINDOW WIDTH the place that says what needs a person shows: no style of the page takes
/// the dock away, and in a window too narrow for it beside the view it stands above the view, within
/// the window.
#[test]
fn no_style_hides_what_needs_a_person_in_a_narrow_window() {
    let page = served_console_body();
    let style = page_blocks(&page, "style").join("\n");
    let rules: Vec<&str> = (style.split('}'))
        .filter(|rule| rule.contains("dock") && rule.contains('{'))
        .collect();
    assert!(!rules.is_empty(), "the dock has a style");
    for rule in rules {
        assert!(!rule.contains("display:none"), "{rule}");
        assert!(!rule.contains("visibility:hidden"), "{rule}");
    }
    let (_, narrow) = (style.split_once("@media (max-width:1100px){"))
        .expect("a window too narrow for the dock beside the view has its own style");
    let (narrow, _) = narrow.split_once("\n}").expect("which ends");
    let narrow: Vec<&str> = narrow.lines().map(str::trim).collect();
    for rule in [
        "#app{grid-template-columns:minmax(0,1fr)}",
        "main.body{grid-template-columns:minmax(0,1fr);grid-template-rows:auto minmax(0,1fr)}",
    ] {
        assert!(narrow.contains(&rule), "{rule} is not among {narrow:?}");
    }
    assert!(
        (narrow.iter()).any(|rule| rule.starts_with("aside.dock{order:-1;")),
        "the dock is not above the view: {narrow:?}"
    );
}

/// THE PIECES AN ENTRY NAMES ARE THOSE OF THIS CLONE'S RUN (spec 241): given two of the owner's questions
/// about another spec than the run's, one that holds two pieces of the run, one of an earlier run and one of
/// another clone's run, and one an agent of that other clone raised, which holds a piece there alone and
/// which was handed over here, WHEN the operator lists what needs a person, THEN `rigger status` and the page
/// alike name the run's own two pieces on the first, by name, and say on the second that none waits; and
/// `rigger watch` prints neither.
#[test]
fn the_owners_question_names_each_piece_of_this_clones_run_that_waits_on_it_and_no_others() {
    let project = temp_store_project();
    let root = project.path();
    let (clone, host) = (clone_at(root).0, this_host());
    let record = |whose: [&str; 4], type_: &str, data: Value| {
        let event = Event::new(type_, data.to_string().into_bytes());
        append_whole_events(root, &[stamped(event, whose)]);
    };
    let starts = |whose: [&str; 4], units: &[&str]| {
        let run = json!({"run": whose[0], "spec": "specs/x.md"});
        record(whose, TYPE_RUN_STARTED, run);
        for unit in units {
            record(whose, TYPE_UNIT_STARTED, json!({"id": unit}));
        }
    };
    let claims = |piece: &str| {
        let claim = claiming(&format!("c-{piece}"), "q-1", on_piece(a_harm(), piece));
        emit_decision(root, &claim);
    };
    starts(["r0", &clone, &host, "engine"], &["w"]);
    emit_decision(root, &asking_about("q-1", "specs/y.md"));
    claims("w");
    starts(["r1", &clone, &host, "engine"], &["v", "u"]);
    claims("v");
    claims("u");
    starts(OF_B, &["t"]);
    for data in [
        asking_about("q-2", "specs/y.md"),
        claiming("c-t1", "q-1", a_harm()),
        claiming("c-t2", "q-2", a_harm()),
    ] {
        let event = Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes());
        let by_their_agent = event.with_meta(META_SPAWN, "t/implementer#0");
        append_whole_events(root, &[stamped(by_their_agent, OF_B)]);
    }
    emit_decision(root, &handing_over("h-2", "q-2", "only he knows"));

    let listed = needs_you_of_status(root);
    let [first, second] = &listed[..] else {
        panic!("two entries: {listed:#?}");
    };
    let both = fill(QUESTION_WAITED_ON, &[("pieces", "u, v")]);
    assert!(first.starts_with("run: q-1 asked by "), "{first}");
    assert!(first.ends_with(&both), "{first}");
    assert!(second.starts_with("run: q-2 asked by "), "{second}");
    assert!(second.ends_with(QUESTION_WAITED_ON_BY_NONE), "{second}");
    let watched = run_rigger_ok(root, &["watch", "--once"]);
    let printed: Vec<&str> = (watched.lines())
        .filter(|line| line.starts_with("open question: "))
        .collect();
    assert_eq!(printed, Vec::<&str>::new(), "they are about another spec");

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let drive = format!(
        r#"await settle(); needs({}, null, null, "open");"#,
        json!(listed)
    );
    let drive = format!(
        "{NEEDS} Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the pieces that wait");
}

/// THE PAGE GIVES A QUESTION BACK WHERE THE RECORD DOES (spec 241): given a question an agent raised about
/// another spec than the run's, handed to the owner within a second, when an "I don't know" he typed earlier in
/// that second is passed on, then it is his still; when one he typed later in it is, it is the orchestrator's;
/// handed over again, it is his since then; and once a line of his answers it, it is nobody's. After each,
/// `rigger status` and the page, over the records and the core the built dash serves, list the same.
#[test]
fn the_page_lists_the_owners_question_as_rigger_status_does_after_each_answer_of_his() {
    let project = temp_store_project();
    let (root, host) = (project.path(), HostsRecord::new());
    start_run(root, "r1", "specs/x.md");
    // A whole second an hour ago, as the host writes one, and in nanoseconds.
    let second = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3600;
    let second_text = utc(at(second));
    let rows = [
        (2, asking_about("q-1", "specs/y.md"), 0),
        (3, handing_over("h-1", "q-1", "only he knows"), 700),
    ]
    .map(|(revision, data, millis)| {
        let recorded = (second * 1000 + millis) as i64 * 1_000_000;
        (revision, TYPE_DECISION_MADE, data.to_string(), recorded)
    });
    insert_aged_rows(
        &rigger_file(root, "events.db"),
        &scoped_run_stream(root),
        &rows,
    );

    let typed_at = |millis: u32| {
        let moment = format!("{}.{millis}Z", second_text.trim_end_matches('Z'));
        typed(&format!("l-{millis}"), &moment, "I don't know")
    };
    let passes_on = |line: Value| {
        host.writes("s-1", &[line]);
        let args = ["say", "--owner", "--answers", "q-1"];
        run_rigger_envs_ok(root, &args, &host.hands("s-1"));
    };
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    // What is listed then, the question since when it is the owner's or nothing where that is `None`.
    let both_list = |his_since: Option<&str>, when: &str| {
        let status = needs_you_of_status(root);
        let his = his_since.map(|since| {
            let [entry] = &status[..] else {
                panic!("{when}: one entry: {status:#?}");
            };
            assert!(entry.starts_with("run: q-1 asked by "), "{when}: {entry}");
            assert!(entry.contains(&the_owners_since(since)), "{when}: {entry}");
            entry.clone()
        });
        let needs = Vec::from_iter(his);
        let (listed, said) = as_status_and_page_say(&needs);
        assert_eq!(status, listed, "{when}: rigger status");
        let snapshot = json_at(&served, "/api/console/snapshot");
        let drive = format!(
            "await settle(); needs({}, {said}, null, {});",
            json!(needs),
            json!(when)
        );
        let drive = format!(
            "{NEEDS} Object.assign(SNAPSHOT, {snapshot});\n{}",
            over_the_served_core(state.path(), &drive)
        );
        drive_page("", "UTC", true, &drive, when);
    };

    both_list(Some(&second_text), "handed over");
    passes_on(typed_at(400));
    both_list(Some(&second_text), "typed before it was handed over");
    passes_on(typed_at(900));
    both_list(None, "typed after it was handed over");
    emit_decision(root, &handing_over("h-2", "q-1", "he knows by now"));
    both_list(Some(&recorded_at(root, "h-2")), "handed over again");
    passes_on(typed_now("l-now", "go on"));
    both_list(None, "answered");
}
