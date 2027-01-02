//! Periphery for spec 323, WHAT IS NEXT IN A RUN: what `console::next` answers, in the form the page
//! and a brief are sent, of the log a real `rigger run` leaves, read up to one record after another as
//! the slider reads it, in the stages the built dash answers of the project's own workflow, and what the
//! page answers of the same log by the records that dash sends and the core it serves, and the brief of
//! that run. And what the console's rail draws of that answer: the served page's own script is run under
//! node, over the stand-in browser of `console_page`, for a run the built dash sends, folded by the core
//! it serves, as an agent of it is launched again, and for each form of the answer.
//!
//! NOT OWNED HERE: the table of every place a unit can stand, over records made by hand
//! (`rigger-console`'s `next.rs` tests), and when the page asks for the workflow
//! (`console_theater_periphery`).

use crate::common;
use crate::console_brief_periphery::verdict;
use crate::console_page::{drive_page, drive_this_page, over_the_served_core, with_a_script_in};

use common::cli::{
    backdate_store_file_by, dash_over, emit_unit_proposed, handed_over, json_at, read_run_events,
    record_launch, rigger_file, run_on_arms_beside, run_rigger_ok, seed_on_the_run, start_run,
    temp_store_project, write_spec_project, ISOLATED_WORKER,
};
use common::fixtures::{
    closing_account, commit_definitions, ended_unmerged, ev_value, of_unit, requested_spawn,
    stopped_for_silence, temp_git_project_with_commit, unit_status, SAME_AS_BEFORE,
};
use common::served::{next_frame, open_stream_with_progress_since, served_console_body};
use rigger::console::next::{next, Entry, Next, State, Tally};
use rigger::console::theater::DeclaredStage;
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::dash::BriefView;
use rigger::eventstore::Event;
use rigger::ledger::{
    short_run_id, TYPE_DAG_RECORDED, TYPE_DEFERRED_GATE_FAILED, TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED,
};
use rigger::progress::{SpawnLaunched, ENDED_COMPLETED, ENDED_STOPPED};
use rigger::run::list::Archive;
use rigger::run::opened::OpenedRun;
use rigger::run::{RunReleased, RunStarted};
use serde_json::{json, Value};
use std::time::{Duration, UNIX_EPOCH};

const SPEC: &str = "specs/views.md";

/// A plan and its critique, a piece for each proposal, a closing stage, and a gate at the run's end.
pub(crate) const WORKFLOW: &str = r#"defaults:
  grounder: nop
  max_retries: 3
gates:
  ok: { run: "true", kind: core }
  late: { run: "true", kind: deferred }
stages:
  plan:
    agent: planner
    produces: dag
  plan-critique:
    needs: [plan]
    adjudicator: judge
  implement:
    needs: [plan-critique]
    agent: worker
    strategy: fan-out
    gates: [ok, late]
    on_pass: merge
    review: { adjudicator: judge }
  checkin:
    needs: [implement]
    agent: worker
    gates: [ok]
    on_pass: merge
"#;

/// The place in `events` after the first record that is `moment`: its type, then the id it names where
/// it names one.
fn after(events: &[Event], moment: &str) -> usize {
    let is_it = |event: &Event| {
        let said: Value = event.decode().unwrap_or_default();
        let id = said["id"].as_str().unwrap_or_default();
        format!("{} {id}", event.type_).trim_end() == moment
    };
    let at = events.iter().position(is_it);
    at.unwrap_or_else(|| panic!("no record is {moment:?}")) + 1
}

/// WHAT IS NEXT AT EACH STEP OF A RUN RIGGER DROVE: given a plan its critique rejects once, two
/// pieces, the second of which needs the first, the first rejected once in review, a hold placed and
/// released while the second is built, a closing stage and a gate at the run's end, the planner recording
/// a decision, its re-plan one in place of it, a builder one of its own and the operator, at a terminal, one
/// in place of the re-plan's, when the log is read up to each step,
/// then `next` answers that step: who is at work and at which attempt, the
/// critique giving way to a re-plan, what goes back, what waits and for which, how many pieces landed,
/// the merge, the gate to pass, and the hold and the end of the run as its state; AND the run's brief, in
/// the workflow the run itself recorded, holds the same entries and counts the one agent at work, and
/// the built dash answers the finished run's with its figures and what came of it, each reject with why, as
/// its own judge said it, and the planner's two decisions and the operator's without the builder's; AND a console open on the run, sent each
/// record as it comes, answers and lists the same at each step, and again at each once the slider is
/// stepped back to it.
#[test]
fn next_answers_each_step_of_a_run_rigger_drove() {
    let agent = |id: &str| {
        format!("---\nid: {id}\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nDo the unit.\n")
    };
    let (planner, judge) = (agent("planner"), agent("judge"));
    let agents = [
        ("planner", &*planner),
        ("worker", ISOLATED_WORKER),
        ("judge", &*judge),
    ];
    let criteria = ["the alpha view is drawn", "the beta view is drawn"];
    let text = format!(
        "# Views\n\n## Done when\n\n- [ ] {}\n- [ ] {}\n",
        criteria[0], criteria[1]
    );
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_spec_project(root, &agents, WORKFLOW, SPEC, &text);
    commit_definitions(root);

    let propose = |id: &str, criterion: &str, needs: Value| {
        emit_unit_proposed(
            &json!({"id": id, "agent": "worker", "criterion": criterion, "needs": needs}),
        )
    };
    // The planner takes a decision, its re-plan one in place of it, a builder one of its own, and the
    // operator one in place of the re-plan's.
    let taken = json!({"id": "d-rows", "summary": "Each view is rows.\n\nA row is read fastest."});
    let in_its_place =
        json!({"id": "d-cards", "summary": "Each view is cards.", "supersedes": "d-rows"});
    let a_builders = json!({"id": "d-file", "summary": "The rows stand in one file."});
    let the_operators =
        json!({"id": "d-mock", "summary": "As the mock has it.", "supersedes": "d-cards"});
    let bin = common::rigger_bin();
    let bin = bin.display();
    let decide = |decision: &Value| format!("'{bin}' emit DecisionMade '{decision}' >&2 || exit 1");
    // The plan's judge requires two findings, the piece's none, under words of its own.
    let of_plan = verdict(
        "",
        &["No piece draws the list. Add one.", "A need is missing."],
    );
    let of_piece = verdict("The view is blank. Draw it.", &[]);
    let arms = format!(
        r#"  *"Do the unit."*)
    case "$RIGGER_SPAWN" in
      plan/*)
        case "$RIGGER_SPAWN" in
          plan/replan#1) {decide_second} ;;
          *) {decide_first} ;;
        esac
{alpha}{beta}    echo '{done}' ;;
      plan-critique/adjudicator#0) printf '%s' '{of_plan}' ;;
      u-alpha/adjudicator#0) printf '%s' '{of_piece}' ;;
      */adjudicator#*) echo '{{"verdict":"approve"}}' ;;
      u-beta/implementer#0)
        '{bin}' hold --reason look >&2 && '{bin}' release >&2 || exit 1
        (unset RIGGER_SPAWN; {decide_at_a_terminal}) || exit 1
        echo beta > beta.txt; echo '{done}' ;;
      u-alpha/implementer#0) {decide_own}; echo alpha > u-alpha.txt; echo '{done}' ;;
      */implementer#*) echo "$RIGGER_SPAWN" >> "${{RIGGER_SPAWN%%/*}}.txt"; echo '{done}' ;;
      *) exit 1 ;;
    esac
    ;;
"#,
        alpha = propose("u-alpha", criteria[0], json!([])),
        beta = propose("u-beta", criteria[1], json!(["u-alpha"])),
        done = handed_over("done"),
        decide_first = decide(&taken),
        decide_second = decide(&in_its_place),
        decide_own = decide(&a_builders),
        decide_at_a_terminal = decide(&the_operators),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) =
        run_on_arms_beside(root, &["run", SPEC], scratch.path(), &arms, |_| {});
    assert!(ok, "the run ends well; stderr:\n{err}\nstdout:\n{out}");

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let declared = json_at(&served, "/api/console/workflow");
    let declared: Vec<DeclaredStage> = serde_json::from_value(declared["stages"].clone()).unwrap();

    let at_work = |role: &str, unit: &str, attempt: u32| json!({"kind": "at-work", "role": role, "unit": unit, "attempt": attempt});
    let judge =
        |unit: &str, attempt: u32| json!({"kind": "judge-rules", "unit": unit, "attempt": attempt});
    let back =
        |unit: &str, attempt: u32| json!({"kind": "goes-back", "unit": unit, "attempt": attempt});
    let merge =
        |unit: &str, attempt: u32| json!({"kind": "merge-next", "unit": unit, "attempt": attempt});
    let waits = |unit: &str, needs: &[&str]| json!({"kind": "waits", "unit": unit, "needs": needs});
    let ready = |unit: &str| json!({"kind": "ready-to-build", "unit": unit});
    let close = |pieces: Value| json!({"kind": "once-every-piece-lands", "unit": "checkin", "pieces": pieces});
    let of_two = |landed: u32| close(json!({"landed": landed, "planned": 2}));
    let to_pass = || json!({"kind": "gates-to-pass", "gates": ["late"]});
    let goes_on =
        |entries: Value| json!({"states": [], "entries": entries, "at_hand": 0, "standing": []});
    let held = json!([{"state": "held", "by": "operator"}]);
    let with_state = |states: &Value, mut answer: Value| {
        answer["states"] = states.clone();
        answer
    };
    let builds_beta = || goes_on(json!([at_work("implementer", "u-beta", 1), of_two(1)]));

    // (the record the log is read up to, what is next there)
    let rows = [
        (
            "SpawnRequested plan/implementer#0",
            goes_on(json!([
                at_work("implementer", "plan", 1),
                waits("plan-critique", &["plan"]),
                close(Value::Null)
            ])),
        ),
        (
            "SpawnRequested plan-critique/adjudicator#0",
            goes_on(json!([judge("plan-critique", 1), close(Value::Null)])),
        ),
        (
            "UnitFailed plan-critique",
            goes_on(json!([back("plan-critique", 2), close(Value::Null)])),
        ),
        (
            "SpawnRequested plan/replan#1",
            goes_on(json!([at_work("replan", "plan", 1), close(Value::Null)])),
        ),
        (
            "UnitIntegrated plan-critique",
            goes_on(json!([
                ready("u-alpha"),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/implementer#0",
            goes_on(json!([
                at_work("implementer", "u-alpha", 1),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/adjudicator#0",
            goes_on(json!([
                judge("u-alpha", 1),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "UnitFailed u-alpha",
            goes_on(json!([
                back("u-alpha", 2),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/implementer#1",
            goes_on(json!([
                at_work("implementer", "u-alpha", 2),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "UnitIntegrated u-alpha",
            goes_on(json!([ready("u-beta"), of_two(1)])),
        ),
        ("SpawnRequested u-beta/implementer#0", builds_beta()),
        ("RunHeld", with_state(&held, builds_beta())),
        ("RunReleased", builds_beta()),
        (
            "UnitIntegrated u-beta",
            goes_on(json!([ready("checkin"), to_pass()])),
        ),
        (
            "SpawnRequested checkin/implementer#0",
            goes_on(json!([at_work("implementer", "checkin", 1), to_pass()])),
        ),
        ("UnitIntegrated checkin", goes_on(json!([to_pass()]))),
    ];
    let events = read_run_events(root);
    // What is next as the rail is told it, which the run's brief is held to.
    let answered = |read: &[Event]| {
        let next = next(read, &[], 3, declared.clone()).expect("the log folds");
        let next = json!(next.answer);
        let run = OpenedRun {
            events: read.to_vec(),
            archive: Archive::Read,
            latest: true,
        };
        let brief = json!(BriefView::of(&run, &[], 3).expect("the run folds"));
        let entries = next["entries"].as_array().unwrap().iter();
        let busy =
            entries.filter(|entry| entry["kind"] == "at-work" || entry["kind"] == "judge-rules");
        assert_eq!(
            (&brief["next"], &brief["at_work"]),
            (&next, &json!(busy.count())),
            "the brief up to {:?}",
            read.last().map(|event| &event.type_)
        );
        next
    };
    // (the position the slider is at, the step it is, what is next there)
    let mut steps: Vec<(u64, &str, Value)> = Vec::new();
    for (moment, want) in rows {
        let read = &events[..after(&events, moment)];
        assert_eq!(answered(read), want, "{moment}");
        steps.push((read[read.len() - 1].position, moment, want));
    }

    // The piece approved at its second attempt, the record of its merge not there yet.
    let merged = after(&events, "UnitIntegrated u-alpha") - 1;
    let approved = goes_on(json!([
        merge("u-alpha", 2),
        waits("u-beta", &["u-alpha"]),
        of_two(0)
    ]));
    assert_eq!(answered(&events[..merged]), approved, "before its merge");
    steps.push((events[merged - 1].position, "before its merge", approved));

    let done =
        json!({"states": [{"state": "done"}], "entries": [], "at_hand": null, "standing": []});
    assert_eq!(answered(&events), done, "the whole run");
    let second = |event: &Event| event.recorded_at.duration_since(UNIX_EPOCH).unwrap();
    let (first, last) = (second(&events[0]), second(&events[events.len() - 1]));
    let release: RunReleased = (events[after(&events, "RunReleased") - 1].decode()).unwrap();
    let id = events[0].decode::<RunStarted>().unwrap().run;
    let landed = |unit: &str, rejects: u32| {
        let landing = &events[after(&events, &format!("UnitIntegrated {unit}")) - 1];
        let at = landing.valid_from.duration_since(UNIX_EPOCH).unwrap();
        let commit = landing.decode::<Value>().unwrap()["commit"].clone();
        json!({
            "unit": unit, "account": SAME_AS_BEFORE, "asked": "", "at": at.as_secs(),
            "rejects": rejects, "left_undone": false, "commit": &commit.as_str().unwrap()[..7],
        })
    };
    // Rigger records what the plan's judge requires in the judge's own line alone.
    let of_critique = events[after(&events, "UnitFailed plan-critique") - 1].decode::<Value>();
    assert_eq!(of_critique.unwrap()["required"], json!([]));
    let rejected = |unit: &str, why: &str, more: usize| json!({"unit": unit, "attempt": 1, "why": why, "more": more});
    let account = |unit: &str| json!({"unit": unit, "summary": SAME_AS_BEFORE, "not_done": ""});
    let mut closing = closing_account(&id, SAME_AS_BEFORE)["account"].take();
    closing.as_object_mut().unwrap().remove("of");
    closing["summary"] = json!(SAME_AS_BEFORE);
    let brief = json!({
        "latest": true,
        "archive": {"state": "read"},
        "plan": "recorded",
        "no_clones_current": false,
        "run": short_run_id(&id),
        "name": "views",
        "at": last.as_secs(),
        "elapsed_s": (last - first - Duration::from_secs(release.held_for_s)).as_secs(),
        // The plan, its re-plan and the critique's two rulings; a builder and a judge for each of the
        // three attempts at a piece; and the closing stage's builder.
        "spawns": 4 + 3 * 2 + 1,
        // Every one ended, no session's result naming a token count, which the host writes as zeros.
        "tokens": {"sum": 0, "reported": 4 + 3 * 2 + 1, "results": 4 + 3 * 2 + 1},
        "tally": {"landed": 2, "planned": 2},
        "workflow_recorded": true,
        "planning": [],
        "pieces": [
            {"id": "u-alpha", "state": "integrated", "attempt": 2},
            {"id": "u-beta", "state": "integrated", "attempt": 1},
        ],
        "at_work": 0,
        "next": done,
        "unread": 0,
        // The workflow declares no review of its closing stage.
        "closing": {"state": "written", "account": closing, "checked": "nobody"},
        "accounts": {"entries": [account("u-alpha"), account("u-beta")], "unread": 0},
        "landed": {
            "entries": [landed("u-alpha", 1), landed("u-beta", 0)],
            "unread": 0,
        },
        "rejected": {
            "entries": [
                rejected("plan-critique", "No piece draws the list.", 1),
                rejected("u-alpha", "The view is blank.", 0),
            ],
            "unread": 0,
        },
        "decisions": {
            "entries": [
                {"id": "d-rows", "by": "planner", "words": taken["summary"], "replaced_by": "d-cards"},
                {"id": "d-cards", "by": "planner", "words": in_its_place["summary"], "replaced_by": "d-mock"},
                {"id": "d-mock", "by": "operator", "words": the_operators["summary"], "replaced_by": null},
            ],
            "unread": 0,
        },
    });
    let route = format!("/api/console/run/brief?id={id}");
    assert_eq!(json_at(&served, &route), brief, "the finished run's brief");
    steps.push((events[events.len() - 1].position, "the whole run", done));

    steps.sort_by_key(|(position, ..)| *position);
    for (_, _, want) in &mut steps {
        want["run"] = json!("started");
        want["workflow"] = json!("recorded");
    }
    let drive = format!(
        r#"{RAIL}
        await answerWorkflow({workflow});
        const STEPS = {steps};
        const stands = function(want, when){{
          same(window.page.runNow("next"), want, when);
          same(drawn()[1].map(function(line){{ return [line[1], line[3]]; }}),
            want.entries.map(function(entry, at){{ return [entry.kind, at === want.at_hand]; }}), when + ": the rail"); }};
        for (const [position, step, want] of STEPS) {{
          while (coming.length && coming[0].position <= position) source.on.event({{ data: JSON.stringify(coming.shift()) }});
          stands(want, "as it comes, " + step);
        }}
        same(coming, [], "every record came");
        for (const [position, step, want] of STEPS.reverse()) {{ slide(position); stands(want, "stepped back, " + step); }}
        "#,
        workflow = json_at(&served, "/api/console/workflow"),
        steps = json!(steps),
    );
    // A prompt of the run holds backticks, which the harness's own text cannot, so node reads a file.
    let snapshot = state.path().join("snapshot.json");
    let sent = json_at(&served, "/api/console/snapshot").to_string();
    std::fs::write(&snapshot, sent).unwrap();
    let drive = format!(
        r#"Object.assign(SNAPSHOT, JSON.parse(process.mainModule.require("fs").readFileSync({}, "utf8")));
        const coming = SNAPSHOT.events.splice(1); SNAPSHOT.head = SNAPSHOT.events[0].position;
        {}"#,
        json!(snapshot),
        over_the_served_core(state.path(), &drive)
    );
    let page = with_a_script_in(&served_console_body(), &["map"], "window.page = page;");
    let claim = "the page says what is next at each step of a run as rigger reads it";
    drive_this_page(&page, "", "UTC", true, &drive, claim);
}

/// The driver's `drawn`, what the rail's Next block holds, beside every view, as four lists: each state
/// of the run with the facts said of it; each entry's number, its kind, its facts and whether it is
/// marked as the one at hand; where each unit stands; and what it says besides. A fact is what stands in
/// an element of its own among the words.
const RAIL: &str = r#"
const facts = function(e){ return e.className === "mono" ? [e.textContent] : e.kids.flatMap(facts); };
const drawn = function(){
  const block = document.getElementById("next");
  if (!block || block.within !== null || document.getElementById("dock").hidden) throw new Error("no Next beside every view");
  const states = [], lines = [], standing = [], said = saidBy(["nextNone"]).filter(function(note){ return note !== null; });
  block.kids.forEach(function(kid){
    const state = kid.getAttribute("data-state");
    if (state !== null) states.push([state].concat(facts(kid)));
    else if (kid.tagName === "OL") kid.kids.forEach(function(li){
      lines.push([li.kids[0].textContent, li.getAttribute("data-kind"), facts(li.kids[1]), li.getAttribute("aria-current") === "step"]); });
    else if (kid.tagName === "UL") kid.kids.forEach(function(li){ standing.push(li.textContent); });
    else said.push(kid.textContent);
  });
  return [states, lines, standing, said]; };
const answerWorkflow = async function(answer){
  askedWorkflow.forEach(function(ask){ ask(true, answer); }); await settle(); };
"#;

/// What the rail draws of a run: its `states`, its `lines`, the one at `at_hand` marked, and nothing
/// beside them.
fn rail(states: Value, lines: &[(&str, &[&str])], at_hand: Option<usize>) -> Value {
    let line = |(at, (kind, facts)): (usize, &(&str, &[&str]))| {
        json!([(at + 1).to_string(), kind, facts, at_hand == Some(at)])
    };
    let lines: Vec<Value> = lines.iter().enumerate().map(line).collect();
    json!([states, lines, [], []])
}

/// THE RAIL LISTS WHAT IS NEXT (spec 323), given a run with a unit at nearly every place, one of them
/// over with its work unmerged at its second attempt, and a gate that failed at its end, WHEN its
/// console is open on any view, THEN the built dash's page lists, numbered and in the Theater's order,
/// one line for each unit that has one and then the run's, each with its facts, and marks the one at
/// hand, which is not the first; AND once the operator holds the run, says so above the same lines; AND
/// stepped back, it lists what was next then, and forward again what is.
#[test]
fn the_rail_lists_what_is_next_at_the_moment_the_slider_shows() {
    let project = temp_store_project();
    let root = project.path();
    std::fs::write(rigger_file(root, "workflow.yml"), WORKFLOW).unwrap();
    let before = ev_value(
        TYPE_DECISION_MADE,
        json!({"id": "d-0", "summary": "before the run"}),
    );
    seed_on_the_run(root, before);
    start_run(root, "r1", "specs/x.md");
    let failed = |unit: &str| {
        let failed = json!({"id": unit, "attempts": 1, "attempt": 0, "cause": "reject"});
        ev_value(TYPE_UNIT_FAILED, failed)
    };
    let started = |unit: &str| of_unit(TYPE_UNIT_STARTED, unit);
    let landed = |unit: &str| of_unit(TYPE_UNIT_INTEGRATED, unit);
    let plan = json!({
        "units": ["plan", "plan-critique", "u-back", "u-build", "u-done", "u-judge", "u-merge",
            "u-over", "u-ready", "u-waits", "checkin"],
        "planning": ["plan", "plan-critique"],
        "needs": {"plan-critique": ["plan"], "u-waits": ["u-build", "u-done", "u-ready"]},
        "deferred": ["late"],
    });
    for event in [
        ev_value(TYPE_DAG_RECORDED, plan),
        started("plan"),
        landed("plan"),
        landed("plan-critique"),
        started("u-done"),
        landed("u-done"),
        started("u-back"),
        failed("u-back"),
        started("u-build"),
        requested_spawn("u-build/implementer#0"),
        started("u-judge"),
        failed("u-judge"),
        requested_spawn("u-judge/adjudicator#1"),
        started("u-merge"),
        unit_status("u-merge", "reviewed"),
        started("u-over"),
        failed("u-over"),
        ended_unmerged("u-over", 1),
        ev_value(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "late"})),
    ] {
        seed_on_the_run(root, event);
    }
    run_rigger_ok(root, &["hold", "--reason", "look"]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let lines: &[(&str, &[&str])] = &[
        ("goes-back", &["u-back", "2"]),
        ("at-work", &["implementer", "u-build", "1"]),
        ("judge-rules", &["u-judge", "2"]),
        ("merge-next", &["u-merge", "1"]),
        ("ready-to-build", &["u-ready"]),
        ("waits", &["u-waits", "u-build", "u-ready"]),
        ("once-every-piece-lands", &["checkin", "1", "8"]),
        ("gates-failed", &["late"]),
    ];
    let planned: &[(&str, &[&str])] = &[
        ("ready-to-build", &["plan"]),
        ("waits", &["plan-critique", "plan"]),
        ("once-every-piece-lands", &["checkin"]),
    ];
    let drive = format!(
        r#"{RAIL}
        const onlySays = function(when){{ const now = drawn(); same([now.slice(0, 3), now[3].length], [[[], [], []], 1], when); }};
        onlySays("before the workflow's answer");
        await answerWorkflow({workflow});
        const LIVE = {live}, HELD = {held}, PLANNED = {planned};
        same(drawn(), LIVE, "live");
        for (const view of ["agents", "theater", "brief"]) {{ tab(view); same(drawn(), LIVE, view); }}
        slide(SNAPSHOT.events[1].position); same(drawn(), PLANNED, "stepped back to the plan");
        source.on.event({{ data: JSON.stringify(hold) }});
        same(drawn(), PLANNED, "a record that comes in while it is stepped back");
        slide(1); onlySays("before the run");
        key("End"); same(drawn(), HELD, "live again, the run held");
        "#,
        workflow = json_at(&served, "/api/console/workflow"),
        live = rail(json!([]), lines, Some(1)),
        held = rail(json!([["held", "operator"]]), lines, Some(1)),
        planned = rail(json!([]), planned, Some(0)),
    );
    let drive = format!(
        r#"Object.assign(SNAPSHOT, {snapshot});
        const hold = SNAPSHOT.events.pop(); SNAPSHOT.head = SNAPSHOT.events[SNAPSHOT.events.length - 1].position;
        {}"#,
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the rail lists what is next");
}

/// AN AGENT LAUNCHED AGAIN IS ON THE RAIL WHILE THAT LAUNCH IS OPEN (spec 324): given a run held, its agent
/// stopped for silence, and released, and the console open on it, WHEN a later driver launches that agent
/// again, which writes no record of the run, THEN the launch the built dash streams puts the agent among
/// what is next, and the one that closes it takes it out, each asking the brief of the clone's current run
/// again, once however often it is sent, and that of no other run, and moving the slider nowhere; the
/// newest record stepped to holds the agent as the live page does, the fault stepped back to holds nobody,
/// and a page opened while the agent works holds the same at each. A record that comes while the newest is
/// stepped to makes that one an earlier moment, and the rail says at once who was at work by then. Once records of the run came while it
/// worked and after, the earlier of them stepped back to holds the agent, though its launch has closed. An
/// open launch of the run before, of an agent of the same id, puts nobody there. Nothing the page was sent
/// names the folder the agent was launched in or the project's.
#[test]
fn the_rail_holds_an_agent_launched_again_while_that_launch_is_open() {
    let agent = "u-a/implementer#0";
    let project = temp_store_project();
    let root = project.path();
    std::fs::write(rigger_file(root, "workflow.yml"), WORKFLOW).unwrap();
    start_run(root, "r0", "");
    start_run(root, "r1", "specs/x.md");
    let plan = json!({
        "units": ["plan", "plan-critique", "u-a", "checkin"],
        "planning": ["plan", "plan-critique"],
    });
    let silent = stopped_for_silence(agent).into_iter();
    for event in [
        ev_value(TYPE_DAG_RECORDED, plan),
        of_unit(TYPE_UNIT_INTEGRATED, "plan"),
        of_unit(TYPE_UNIT_INTEGRATED, "plan-critique"),
        of_unit(TYPE_UNIT_STARTED, "u-a"),
    ]
    .into_iter()
    .chain(silent.map(|(_, event)| event))
    {
        seed_on_the_run(root, event);
    }
    let folder = "/home/mia/work/tree";
    let opens = |launch| SpawnLaunched {
        spawn: agent.to_string(),
        launch,
        dir: folder.to_string(),
        ..Default::default()
    };
    let closes = |launch, ended| SpawnLaunched::closed(agent, launch, "", ended, "");
    record_launch(root, "r1", &opens(0));
    record_launch(root, "r1", &closes(0, ENDED_STOPPED));
    for store in ["events.db", "progress.db"] {
        backdate_store_file_by(root, store, Duration::from_secs(7200));
    }
    record_launch(root, "r0", &opens(0));

    let state = tempfile::tempdir().unwrap();
    let (dash, served) = dash_over(root, state.path());
    let snapshot = || json_at(&served, "/api/console/snapshot");
    let workflow = json_at(&served, "/api/console/workflow");
    let before = snapshot();
    let [head, progress_head] = ["head", "progress_head"].map(|key| before[key].as_u64().unwrap());
    let mut stream = open_stream_with_progress_since(served.parse().unwrap(), head, progress_head);
    let mut streamed = |launch: &SpawnLaunched| {
        record_launch(root, "r1", launch);
        next_frame(&mut stream, "launch").data
    };
    let opening = streamed(&opens(1));
    let at_work = snapshot();
    let closing = streamed(&closes(1, ENDED_COMPLETED));
    for sent in [
        &before.to_string(),
        &opening,
        &at_work.to_string(),
        &closing,
    ] {
        for named in [folder, root.to_str().unwrap()] {
            assert!(!sent.contains(named), "{named}: {sent}");
        }
    }

    let close: (&str, &[&str]) = ("once-every-piece-lands", &["checkin", "0", "1"]);
    let works: (&str, &[&str]) = ("at-work", &["implementer", "u-a", "1"]);
    let over_a_run = |snapshot: &Value, drive: &str| {
        let drive = format!(
            r#"{RAIL}
            await answerWorkflow({workflow});
            const NOBODY = {nobody}, WORKS = {at_work}, AT_THE_FAULT = {at_the_fault};
            const HEAD = {head}, FAULT = SNAPSHOT.events.find(function(e){{ return e.type === "SpawnResult"; }}).position;
            {drive}"#,
            nobody = rail(json!([]), &[close], None),
            at_work = rail(json!([]), &[works, close], Some(0)),
            at_the_fault = rail(json!([["held", ""]]), &[close], None),
        );
        let drive = over_the_served_core(state.path(), &drive);
        format!("Object.assign(SNAPSHOT, {snapshot});\n{drive}")
    };
    let as_it_comes = over_a_run(
        &before,
        &format!(
            r##"
            const OPENING = {opening}, CLOSING = {closing};
            const LIVE = "LIVE . event " + HEAD + "/" + HEAD;
            const launched = function(launch){{ source.on.launch({{ data: JSON.stringify(launch) }}); }};
            const briefs = function(run){{ return fetched.filter(function(url){{ return url === "/api/console/run/brief?id=" + run; }}).length; }};
            const answerBriefs = async function(){{ askedRun.splice(0).forEach(function(ask){{ ask(false, "down"); }}); await settle(); }};
            same(drawn(), NOBODY, "released, and not launched again");
            slide(FAULT); same(drawn(), AT_THE_FAULT, "at the fault");
            key("End"); tab("brief"); await settle(); await answerBriefs();
            let asked = briefs("r1");

            launched(OPENING); same(drawn(), WORKS, "the launch arrives alone");
            cursor(LIVE, "the slider stays");
            same(briefs("r1"), ++asked, "the brief is asked again"); await answerBriefs();
            launched(OPENING); same([drawn(), briefs("r1")], [WORKS, asked], "the launch sent again");
            slide(FAULT); same(drawn(), AT_THE_FAULT, "stepped back to the fault");
            location.hash = "#/brief?at=" + HEAD; await settle(); cursor("event " + HEAD + "/" + HEAD + " . replay", "stepped to the newest");
            same(drawn(), WORKS, "at the newest record, stepped to"); await answerBriefs(); asked = briefs("r1");

            launched(CLOSING); same(drawn(), NOBODY, "the launch closes");
            same(briefs("r1"), ++asked, "and the brief is asked again"); await answerBriefs();

            location.hash = "#/brief/r0"; await settle(); await answerBriefs();
            asked = [briefs("r0"), briefs("r1")];
            launched(Object.assign({{}}, OPENING, {{ launch: 2, position: CLOSING.position + 1 }}));
            same([drawn(), briefs("r0"), briefs("r1")], [WORKS].concat(asked), "another run's brief is open");

            const recorded = function(position, later){{ source.on.event({{ data: JSON.stringify({{ type: "DecisionMade", run: "r1",
              position: position, recorded_at: OPENING.recorded_at + later, data: {{ id: "d-" + position, summary: "said" }} }}) }}); }};
            const stepTo = async function(position){{ location.hash = "#/brief?at=" + position; await settle(); }};
            await stepTo(HEAD); same(drawn(), WORKS, "stepped to the newest again");
            recorded(HEAD + 1, 0); same(drawn(), NOBODY, "a record comes, and the one shown was made before the launch");
            await stepTo(HEAD + 1); same(drawn(), WORKS, "stepped to that record");
            launched(Object.assign({{}}, CLOSING, {{ launch: 2, position: CLOSING.position + 2, recorded_at: OPENING.recorded_at + 60 }}));
            same(drawn(), NOBODY, "the launch closes while it is the newest");
            recorded(HEAD + 2, 120); same(drawn(), WORKS, "a record comes, and the one shown was made while the agent worked");
            same(document.getElementById("range").value, String(HEAD + 1), "the slider stays there");
            "##
        ),
    );
    drive_page(
        "",
        "UTC",
        true,
        &as_it_comes,
        "the rail follows the launches as they come",
    );
    let opened_since = over_a_run(
        &at_work,
        r#"
        same(drawn(), WORKS, "live");
        slide(FAULT); same(drawn(), AT_THE_FAULT, "stepped back to the fault");
        "#,
    );
    drive_page(
        "",
        "UTC",
        true,
        &opened_since,
        "the rail holds an agent at work as the page opens",
    );

    let decided = |id: &str| {
        let decision = json!({"id": id, "summary": "said"});
        seed_on_the_run(root, ev_value(TYPE_DECISION_MADE, decision));
    };
    // A dash keeps each record as it first read it, so none is up while the stores are aged.
    drop(dash);
    record_launch(root, "r1", &opens(2));
    decided("while-it-works");
    for store in ["events.db", "progress.db"] {
        backdate_store_file_by(root, store, Duration::from_secs(3600));
    }
    record_launch(root, "r1", &closes(2, ENDED_COMPLETED));
    decided("once-it-ended");
    let (_dash, served) = dash_over(root, state.path());
    let stepped_back = over_a_run(
        &json_at(&served, "/api/console/snapshot"),
        r#"
        const at = function(type){ return SNAPSHOT.events.filter(function(e){ return e.type === type; }).map(function(e){ return e.position; }); };
        const [WHILE, SINCE] = at("DecisionMade"), [RELEASED] = at("RunReleased");
        same(drawn(), NOBODY, "live, its launch closed");
        slide(WHILE); same(drawn(), WORKS, "at a record made while it worked");
        slide(RELEASED); same(drawn(), NOBODY, "at the release, before it was launched again");
        slide(SINCE); same(drawn(), NOBODY, "at the newest record");
        "#,
    );
    drive_page(
        "",
        "UTC",
        true,
        &stepped_back,
        "an earlier moment holds who was at work by then",
    );
}

/// EACH FORM OF THE ANSWER reads as itself on the rail: a state of the run with no line, two states at
/// once, the lines the run above has none of, where each unit stands where there is neither, and, in
/// words of its own each, a run with nothing of any of these, no run, one that had not started, one that
/// is not read, with why, and lines given though no workflow is on record and today's could not be read, with why. Words of the
/// record that hold markup show as text.
#[test]
fn the_rail_says_each_form_of_the_answer() {
    let of = |next: Next| {
        let mut answer = json!(next);
        answer["run"] = json!("started");
        answer["workflow"] = json!("not-recorded");
        answer
    };
    let states = |states: Vec<State>| Next {
        states,
        ..Next::default()
    };
    let entries = |entries: Vec<Entry>| Next {
        entries,
        at_hand: Some(0),
        ..Next::default()
    };
    let held = || State::Held {
        by: "<b>mia</b>".to_string(),
    };
    let closing = |landed| Entry::OnceEveryPieceLands {
        unit: "checkin".to_string(),
        pieces: Some(Tally { landed, planned: 3 }),
    };
    let to_pass = Entry::GatesToPass {
        gates: vec!["e2e".to_string(), "<i>late</i>".to_string()],
    };
    let ready = Entry::ReadyToBuild {
        unit: "<b>u</b>".to_string(),
    };
    let standing = Next {
        standing: vec!["u: <b>building</b>".to_string(), "v: verified".to_string()],
        ..Next::default()
    };
    let mut stands = rail(json!([]), &[], None);
    stands[2] = json!(standing.standing);
    let nothing = || rail(json!([]), &[], None);
    let read = json!([true, {"stages": []}]);
    let unread = json!([false, "parse workflow: <u>x</u>"]);
    // (the case, the workflow's answer, the core's, what is drawn, what its one note holds if it has one)
    let cases = json!([
        ["done", read, of(states(vec![State::Done])), rail(json!([["done"]]), &[], None), null],
        ["held and stopped", read, of(states(vec![held(), State::SpecDefect])),
            rail(json!([["held", "<b>mia</b>"], ["spec-defect"]]), &[], None), null],
        ["the closing stage and the gates to pass", read, of(entries(vec![closing(0), to_pass])),
            rail(json!([]), &[("once-every-piece-lands", &["checkin", "0", "3"]),
                ("gates-to-pass", &["e2e", "<i>late</i>"])], Some(0)), null],
        ["where each unit stands", read, of(standing), stands, null],
        ["nothing yet", read, of(Next::default()), nothing(), ""],
        ["no run", read, {"run": "none"}, nothing(), "rigger run <spec>"],
        ["not started", read, {"run": "not-started"}, nothing(), ""],
        ["not read", read, {"error": "fold_reset: <b>why</b>"}, nothing(), "fold_reset: <b>why</b>"],
        ["the workflow unread", unread, of(entries(vec![ready])),
            rail(json!([]), &[("ready-to-build", &["<b>u</b>"])], Some(0)), "parse workflow: <u>x</u>"],
    ]);
    let drive = format!(
        r#"{RAIL}
        const notes = [];
        await settle();
        for (const [what, [ok, body], answer, want, holds] of {cases}) {{
          CORE.view = function(asked){{ same([asked.name, asked.position, asked.stages], ["next", 5, ok ? body.stages : []], what + ": what the core is asked");
            return answer; }};
          push("RunStarted"); slide(5);
          askedWorkflow[askedWorkflow.length - 1](ok, body); await settle();
          const now = drawn(), said = now[3]; now[3] = [];
          same([now, said.length], [want, holds === null ? 0 : 1], what);
          if (holds === null) continue;
          same(said[0].includes(holds), true, what + ": " + said[0]);
          notes.push(said[0]);
        }}
        same(new Set(notes).size, notes.length, "each note says another thing");
        "#
    );
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the rail says each form of the answer",
    );
}

/// A CONSOLE WHOSE RUN FAILED TO LOAD says on the rail why what is next cannot be told.
#[test]
fn the_rail_says_why_what_is_next_cannot_be_told() {
    let drive = format!(
        r#"{RAIL}
        snapshotRefused = "dash: <b>no store</b>";
        await answerWorkflow({{ stages: [] }});
        const [, lines, , said] = drawn();
        same([lines, said.length, said[0].includes("dash: <b>no store</b>")], [[], 1, true], said[0]);
        "#
    );
    drive_page("", "UTC", true, &drive, "the rail says why it cannot tell");
}
