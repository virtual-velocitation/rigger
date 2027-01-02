//! Periphery tests for specs 302 and 326: the console's Theater draws the project's current run in the
//! workflow the run recorded, as the rail and the Plan read it, or, where none is on record, in the one the
//! project declares today. The built binary's dash is asked for today's over a real project as its file is
//! written, changed, broken and gone; the route is proven to read the workflow alone; and the served page's
//! own script is run under node, over a stand-in browser built from the served markup, for what a person
//! reads in the tab and when the page asks again.
//! What the core answers the page here is the fold's own drawing (`rigger::console::theater`) of
//! the records each case names, or of those the built dash sends of a real project.

use crate::common;
use crate::console_brief_periphery::recorded;
use crate::console_next_periphery::WORKFLOW as TODAYS;
use crate::console_page::{
    answered, dash_over, drive_page, json_at, over_the_served_core, stage, started, three_stages,
};

use common::cli::{
    init_event_log, rigger_file, run_rigger_ok, seed_on_the_run, seed_run_events, start_run,
    temp_rigger_project, temp_store_project,
};
use common::fixtures::{
    a_harm, a_question, claiming, ev, ev_at, on_piece, raising, run_started, subdirectory_of,
    temp_git_project_with_commit, waiting_on, STAGE_KEYS_LISTED,
};
use common::git::{nested_worktree, relocated_worktree};
use common::served::{body_of, get_raw_reading_workflow, header_value, http_probe, split_response};
use rigger::console::next::next;
use rigger::console::plan::plan;
use rigger::console::theater::{theater, DeclaredStage, META_STAGES};
use rigger::dash::WorkflowView;
use rigger::eventstore::Event;
use rigger::run::{carrying_workflow, RunStarted, META_DEFINITION};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The route the page asks for the project's workflow.
const WORKFLOW: &str = "/api/console/workflow";

/// GIVEN a project whose workflow file is written, changed, broken and gone, WHEN its one dash is
/// asked for the workflow each time, THEN it answers what the file says at that moment: every stage
/// with its needs and its gates in declared order, and the one the conductor fans out into pieces
/// marked - an agent's own stage, not the planner that produces the plan, not a review by lenses,
/// and the first of two - or why there is none to read.
#[test]
fn the_built_dash_answers_the_workflow_the_project_declares_at_that_moment() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());

    let whole = "gates:
  build: {run: make}
  style: {run: tidy}
stages:
  draft: {agent: p, strategy: fan-out, produces: dag}
  critique: {agents: [x], strategy: fan-out, adjudicator: a, needs: [draft]}
  implement: {agent: i, strategy: Fan-Out, needs: [critique], gates: [style, build]}
  rework: {agent: i, strategy: fan-out, needs: [implement]}
  checkin: {agent: c, needs: [rework, implement]}
";
    let unknown_key = format!(
        "parse workflow: stages.build.agnet: unknown key{STAGE_KEYS_LISTED} at line 2 column 11"
    );
    // (the workflow file, the stages answered or why there are none)
    type Case<'a> = (Option<&'a str>, Result<Value, &'a str>);
    let cases: [Case; 6] = [
        (
            None,
            Err("there is no .rigger/workflow.yml in this project"),
        ),
        (
            Some(whole),
            Ok(json!([
                {"name": "checkin", "needs": ["rework", "implement"], "fans_out": false, "gates": []},
                {"name": "critique", "needs": ["draft"], "fans_out": false, "gates": []},
                {"name": "draft", "needs": [], "fans_out": false, "gates": []},
                {"name": "implement", "needs": ["critique"], "fans_out": true, "gates": ["style", "build"]},
                {"name": "rework", "needs": ["implement"], "fans_out": false, "gates": []},
            ])),
        ),
        (
            Some("stages:\n  build: {agent: b}\n"),
            Ok(json!([{"name": "build", "needs": [], "fans_out": false, "gates": []}])),
        ),
        (Some("defaults: {}\n"), Ok(json!([]))),
        (Some("stages:\n  build: {agnet: b}\n"), Err(&unknown_key)),
        (
            None,
            Err("there is no .rigger/workflow.yml in this project"),
        ),
    ];
    let file = rigger_file(root, "workflow.yml");
    for (text, want) in cases {
        match text {
            Some(text) => std::fs::write(&file, text).unwrap(),
            None if file.exists() => std::fs::remove_file(&file).unwrap(),
            None => {}
        }
        match want {
            Ok(stages) => {
                assert_eq!(
                    json_at(&served, WORKFLOW),
                    json!({ "stages": stages }),
                    "{text:?}"
                )
            }
            Err(why) => {
                let answer = http_probe(&served, WORKFLOW).expect("the dash answers");
                assert_eq!(
                    (answer.lines().next(), body_of(&answer)),
                    (Some("HTTP/1.1 500 Internal Server Error"), why),
                    "{text:?}"
                );
            }
        }
    }
}

/// THE WORKFLOW IS ASKED FOR BY ITSELF: its route answers from the workflow provider with every
/// other provider refusing to be asked, and a read that fails is a 500 carrying its reason alone.
#[test]
fn the_workflow_route_reads_the_workflow_alone() {
    let read = || {
        Ok(WorkflowView {
            stages: vec![DeclaredStage {
                gates: vec!["style".to_string(), "build".to_string()],
                ..stage("build", &["plan"], true)
            }],
        })
    };
    let raw = get_raw_reading_workflow(WORKFLOW, read);
    let (headers, body) = split_response(&raw);
    assert_eq!(headers.lines().next(), Some("HTTP/1.1 200 OK"));
    assert_eq!(
        header_value(headers, "Content-Type"),
        Some("application/json")
    );
    assert_eq!(
        serde_json::from_slice::<Value>(body).unwrap(),
        json!({"stages": [
            {"name": "build", "needs": ["plan"], "fans_out": true, "gates": ["style", "build"]}
        ]})
    );

    let raw = get_raw_reading_workflow(WORKFLOW, || Err("why".to_string()));
    let (headers, body) = split_response(&raw);
    assert_eq!(
        (headers.lines().next(), body),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            b"why".as_slice()
        )
    );
}

/// `drive` with `shown`, what the Theater draws: the text of each paragraph and heading and the
/// rows of each table, in order; and `theaterIs`, by which the core answers the Theater with what it is
/// given answers, and what is next, which the page asks beside every view, with no run.
fn over_the_theater(drive: &str) -> String {
    format!(
        r#"
        const shown = function(){{
          const run = document.getElementById("theaterRun");
          if (!run || run.within !== "theater") throw new Error("the Theater holds no element theaterRun");
          return run.kids.map(function(kid){{ return kid.tagName !== "TABLE" ? kid.textContent :
            kid.kids.map(function(part){{ return part.kids.map(function(tr){{ return tr.kids.map(function(cell){{ return cell.textContent; }}); }}); }}); }}); }};
        const theaterIs = function(answer){{ CORE.view = function(given){{
          return given.name === "theater" ? answer(given) : {{ run: "none" }}; }}; }};
        const HEAD = [["Piece", "State", "Attempt, counted or not"]];
        const DRAWN = "The run's own workflow was not recorded. The project's workflow is drawn, as it stands today.";
        const CHANGED = "The run's workflow changed after it started. The one in force at this moment is drawn.";
        {drive}"#
    )
}

/// WHAT A PERSON READS IN THE TAB of a run that recorded no workflow, for each answer to the workflow's
/// request and of the core: the stages in the order their needs give with each piece in its place, one not started among them;
/// the pieces no stage holds, under their own words; words where a stage or a run has no piece; no
/// run; a run that is not loaded; and, where the workflow cannot be read, why, with the pieces and
/// their states. Text of the record that holds markup shows as text. Nothing of one answer stands
/// under the next.
#[test]
fn the_theater_draws_the_run_in_the_projects_workflow_or_says_why_it_does_not() {
    let records = [
        (
            "DagRecorded",
            r#"{"units":["checkin","<b>plan</b>","u1","u2"],"planning":["<b>plan</b>"]}"#,
        ),
        ("UnitStarted", r#"{"id":"<b>plan</b>"}"#),
        ("UnitIntegrated", r#"{"id":"<b>plan</b>"}"#),
        ("UnitStarted", r#"{"id":"u1"}"#),
        (
            "UnitFailed",
            r#"{"id":"u1","attempts":1,"attempt":0,"cause":"gate:<i>fmt</i>","max_retries":2}"#,
        ),
    ];
    let whole = three_stages("<b>plan</b>");
    let no_fan_out = vec![stage("<b>plan</b>", &[], false)];
    let two_needs = vec![
        stage("a", &[], false),
        stage("b", &[], false),
        stage("c", &["a", "b"], true),
    ];
    let of = |stages: &[DeclaredStage]| json!({ "stages": stages });
    let plan = json!(["<b>plan</b>", "integrated", "1"]);
    let u1 = json!(["u1", "reject-recurrence #1/2 (gate:<i>fmt</i>)", "2"]);
    let waiting = |id: &str| json!([id, "not started", "none yet"]);
    let every = json!([plan, waiting("checkin"), u1, waiting("u2")]);
    let drive = over_the_theater(&format!(
        r#"
        const NONE = "No piece of the run stands in this stage.";
        const UNREAD = "The run's own workflow was not recorded, and the project's could not be read: ";
        // (what is drawn, the workflow's answer, the stages the core is handed, what it answers, what stands in the tab)
        const cases = [
          ["a run in its stages", [true, {whole}], {whole_stages}, {in_whole},
            [DRAWN, "<b>plan</b>", [HEAD, [{plan}]],
             "implement", "Fans out into the pieces of the work, after <b>plan</b>.", [HEAD, [{u1}, {u2}]],
             "checkin", "After implement.", [HEAD, [{checkin}]]]],
          ["no stage that fans out", [true, {no_fan_out}], {no_fan_out_stages}, {in_no_fan_out},
            [DRAWN, "<b>plan</b>", [HEAD, [{plan}]],
             "Pieces of the run that no stage of the workflow, as it stands today, holds", [HEAD, [{checkin}, {u1}, {u2}]]]],
          ["a run with no piece yet", [true, {two_needs}], {two_needs_stages}, {empty},
            [DRAWN, "a", NONE, "b", NONE,
             "c", "Fans out into the pieces of the work, after a, b.", NONE]],
          ["a workflow with no stage", [true, {{ stages: [] }}], [], {in_none},
            [DRAWN, "Pieces of the run that no stage of the workflow, as it stands today, holds", [HEAD, {every}]]],
          ["neither a stage nor a piece", [true, {{ stages: [] }}], [], {nothing},
            [DRAWN, "The run has no piece yet."]],
          ["a workflow that cannot be read", [false, "parse workflow: <u>x</u>: unknown key"], [], {in_none},
            [UNREAD + "parse workflow: <u>x</u>: unknown key", [HEAD, {every}]]],
          ["nor a piece", [false, "why"], [], {nothing}, [UNREAD + "why", "The run has no piece yet."]],
          ["a dash that is gone", ["lost", "Failed to fetch"], [], {in_none}, [UNREAD + "Failed to fetch", [HEAD, {every}]]],
          ["no run", [true, {whole}], {whole_stages}, {{ run: "none" }},
            ["No run recorded; start one with rigger run <spec>."]],
          ["no run and no workflow", [false, "why"], [], {{ run: "none" }},
            ["No run recorded; start one with rigger run <spec>."]],
          ["a run not loaded", [true, {whole}], {whole_stages}, {{ error: "<b>why</b>" }},
            ["The run is not drawn: <b>why</b>"]],
        ];
        let given, answer = {{ run: "none" }};
        theaterIs(function(asked){{ given = asked; return answer; }});
        await settle();
        same(shown(), [], "nothing is said before the workflow's answer");
        for (const [what, [ok, body], stages, answered, stands] of cases) {{
          tab("theater");
          answer = answered;
          const last = askedWorkflow[askedWorkflow.length - 1];
          if (ok === "lost") last.lost(body); else last(ok, body);
          await settle();
          same(shown(), stands, what);
          same(given, {{ name: "theater", position: 5, stages: stages }}, what + ": what the core is asked");
        }}
        "#,
        whole = of(&whole),
        whole_stages = json!(whole),
        no_fan_out = of(&no_fan_out),
        no_fan_out_stages = json!(no_fan_out),
        two_needs = of(&two_needs),
        two_needs_stages = json!(two_needs),
        in_whole = started(theater, &records, whole.clone()),
        in_no_fan_out = started(theater, &records, no_fan_out.clone()),
        in_none = started(theater, &records, vec![]),
        empty = started(theater, &[], two_needs.clone()),
        nothing = started(theater, &[], vec![]),
        u2 = waiting("u2"),
        checkin = waiting("checkin"),
    ));
    let claim = "the Theater draws the run in the project's workflow";
    drive_page("#/theater", "UTC", true, &drive, claim);
}

/// THE TIME SLIDER moves the Theater: it is drawn at the moment the slider is at, however it got
/// there, in the workflow it already has and with no request of its own, and says so where the run
/// had not started by then. Live, it follows each event.
#[test]
fn the_theater_follows_the_position_the_slider_shows() {
    let one = [("DagRecorded", r#"{"units":["u1"]}"#)];
    let two = [one[0], ("UnitStarted", r#"{"id":"u1"}"#)];
    let three = [one[0], two[1], ("UnitIntegrated", r#"{"id":"u1"}"#)];
    let fan = || vec![stage("implement", &[], true)];
    let drive = over_the_theater(&format!(
        r#"
        const AT = {{ 1: {{ run: "not-started" }}, 3: {one}, 5: {two}, 6: {three} }};
        theaterIs(function(given){{ return AT[given.position]; }});
        const NOT_YET = ["The run had not started at the moment the slider shows."];
        const with_ = function(state, attempt){{ return [DRAWN, "implement", "Fans out into the pieces of the work.", [HEAD, [["u1", state, attempt]]]]; }};
        const WAITS = with_("not started", "none yet"), BUILDS = with_("building (attempt 1)", "1"), LANDED = with_("integrated", "1");
        await settle();
        askedWorkflow.forEach(function(answer){{ answer(true, {{ stages: {stages} }}); }}); await settle();
        same(shown(), NOT_YET, "opened by a link to a moment before the run");
        const requests = askedWorkflow.length;
        // (what moves the slider, what stands in the tab)
        const moves = [
          ["to the head", function(){{ key("End"); }}, BUILDS],
          ["back by the slider", function(){{ slide(3); }}, WAITS],
          ["back by a step", function(){{ key("ArrowLeft"); }}, NOT_YET],
          ["on by a step", function(){{ key("ArrowRight"); }}, BUILDS],
          ["an event while it is back", function(){{ slide(3); push("UnitIntegrated"); }}, WAITS],
          ["to the new head", function(){{ key("End"); }}, LANDED],
        ];
        for (const [what, move, stands] of moves) {{ move(); await settle(); same(shown(), stands, what); }}
        same(askedWorkflow.length, requests, "no move asks for the workflow");
        "#,
        one = started(theater, &one, fan()),
        two = started(theater, &two, fan()),
        three = started(theater, &three, fan()),
        stages = json!(fan()),
    ));
    let claim = "the Theater follows the slider";
    drive_page("#/theater?at=1", "UTC", true, &drive, claim);
}

/// `event` as the page's feed marks a pin of the run's definition that put `stages` in force.
pub(crate) fn marked(event: Event, stages: &[DeclaredStage]) -> Event {
    event.with_meta(META_STAGES, json!(stages).to_string())
}

/// IN WHICH WORKFLOW EACH VIEW SAYS IT READS THE RUN (spec 326): given one on record, the Theater, the
/// rail and the Plan say nothing of the project's file, whether it can be read or not; given none, the
/// Theater says that it was not recorded and that today's is drawn, and, where that cannot be read, each of
/// the three says why. Where a later pin changed it, the Theater alone says that it changed. What it draws
/// beside those words names the workflow that holds no stage for a piece.
#[test]
fn the_views_say_nothing_of_the_projects_workflow_where_the_run_recorded_its_own() {
    let own = || vec![stage("build", &[], true)];
    let holds_no_piece = || vec![stage("only", &[], false)];
    let todays = || vec![stage("implement", &[], true)];
    let start = || run_started("r1", &[]);
    let planned = || ev("DagRecorded", r#"{"units":["u"]}"#);
    let repinned = || marked(ev("DecisionMade", r#"{"id":"d-1"}"#), &own());
    // What each view answers of `read`, the page having passed `stages`.
    let views = |read: &[Event], stages: Vec<DeclaredStage>| {
        json!({
            "theater": answered(theater, read, stages.clone()),
            "next": answered(|read, max, stages| next(read, &[], max, stages), read, stages.clone()),
            "plan": answered(|read, max, stages| plan(read, &[], max, stages), read, stages),
        })
    };
    let recorded = [marked(start(), &own()), planned()];
    let changed = [marked(start(), &todays()), planned(), repinned()];
    let unplaced = [marked(start(), &holds_no_piece()), planned()];
    let none = [start(), planned()];
    let drive = over_the_theater(&format!(
        r#"
        const READ = [true, {{ stages: {todays} }}], UNREAD = [false, "<u>x</u>: unknown key"];
        const WHY = "The project's workflow could not be read, so no closing stage is told apart from the pieces: <u>x</u>: unknown key";
        const U = [HEAD, [["u", "not started", "none yet"]]], FANS_OUT = "Fans out into the pieces of the work.";
        // (the workflow on record, today's file, what the core answers, the Theater, the rail's note, the Plan's words)
        const cases = [
          ["on record", UNREAD, {recorded_unread}, ["build", FANS_OUT, U], null, []],
          ["on record", READ, {recorded_read}, ["build", FANS_OUT, U], null, []],
          ["none", READ, {none_read}, [DRAWN, "implement", FANS_OUT, U], null, []],
          ["none", UNREAD, {none_unread},
            ["The run's own workflow was not recorded, and the project's could not be read: <u>x</u>: unknown key", U], WHY, [WHY]],
          ["changed", UNREAD, {changed}, [CHANGED, "build", FANS_OUT, U], null, []],
          ["one that holds no stage for the piece", UNREAD, {unplaced},
            ["only", "No piece of the run stands in this stage.", "Pieces of the run that no stage of its workflow holds", U], null, []],
        ];
        await settle();
        for (const [record, [ok, body], views, theater, rail, plan] of cases) {{
          const when = record + ", today's file " + (ok ? "read" : "not read");
          CORE.view = function(given){{ return views[given.name] || {{ run: "none" }}; }};
          tab("theater"); askedWorkflow[askedWorkflow.length - 1](ok, body); await settle();
          same(shown(), theater, when + ": the Theater");
          same(saidBy(["nextNone"]), [rail], when + ": the rail");
          tab("plan"); await settle();
          same(document.getElementById("planSaid").kids.map(function(p){{ return p.textContent; }}), plan, when + ": the Plan");
        }}
        "#,
        todays = json!(todays()),
        recorded_unread = views(&recorded, vec![]),
        recorded_read = views(&recorded, todays()),
        none_read = views(&none, todays()),
        none_unread = views(&none, vec![]),
        changed = views(&changed, vec![]),
        unplaced = views(&unplaced, vec![]),
    ));
    let claim = "the views say nothing of the project's workflow where the run recorded its own";
    drive_page("#/theater", "UTC", true, &drive, claim);
}

/// THE WORKFLOW CHANGED FROM THE PIN ON (spec 326): the Theater says so at the pin that changed the run's
/// stages, in whose stages it then draws the run, and not at a moment before it, which it draws in those
/// the run started with.
#[test]
fn the_theater_says_that_the_workflow_changed_from_the_pin_on_that_changed_it() {
    let pin = ev("DecisionMade", r#"{"id":"d-1"}"#);
    let read = [
        marked(run_started("r1", &[]), &[stage("first", &[], true)]),
        marked(pin, &[stage("second", &[], true)]),
    ];
    let drive = over_the_theater(&format!(
        r#"
        const AT = {{ 3: {before}, 5: {after} }};
        theaterIs(function(given){{ return AT[given.position]; }});
        await settle();
        askedWorkflow.forEach(function(answer){{ answer(true, {{ stages: [] }}); }}); await settle();
        const DRAWS = ["Fans out into the pieces of the work.", "No piece of the run stands in this stage."];
        const BEFORE = ["first"].concat(DRAWS), AFTER = [CHANGED, "second"].concat(DRAWS);
        same(shown(), AFTER, "at the pin");
        slide(3); same(shown(), BEFORE, "before it");
        key("End"); same(shown(), AFTER, "at the pin again");
        "#,
        before = answered(theater, &read[..1], vec![]),
        after = answered(theater, &read, vec![]),
    ));
    let claim = "the Theater says that the workflow changed from the pin on";
    drive_page("#/theater", "UTC", true, &drive, claim);
}

/// THE THREE VIEWS DRAW THE WORKFLOW THE RUN RECORDED (spec 326), given a run on the record whose workflow
/// differs from the project's file as it stands, WHEN its console is open, THEN the built dash's page, by the
/// core it serves, draws the Theater in the recorded stages, without a word of the file, and the rail and the
/// Plan tell the recorded closing stage apart from the piece, which by the file is a piece too; AND once a
/// record comes that pins a workflow without that stage, the three draw the run in that one, where it is a
/// piece, and the Theater says that the workflow changed; AND stepped back, as they did before that pin.
#[test]
fn the_built_dash_draws_a_run_in_the_workflow_it_recorded() {
    let project = temp_store_project();
    let root = project.path();
    std::fs::write(rigger_file(root, "workflow.yml"), TODAYS).unwrap();
    let start = RunStarted {
        run: "r1".to_string(),
        spec: "specs/x.md".to_string(),
        workflow: recorded(&[
            ("plan", &[]),
            ("implement", &["plan"]),
            ("wrap-up", &["implement"]),
        ]),
        ..RunStarted::default()
    };
    seed_on_the_run(root, start.to_event().unwrap());
    seed_run_events(
        root,
        &[
            (
                "DagRecorded",
                r#"{"units":["plan","u","wrap-up"],"planning":["plan"],
                    "needs":{"u":["plan"],"wrap-up":["u"]}}"#,
            ),
            ("UnitStarted", r#"{"id":"plan"}"#),
            ("UnitIntegrated", r#"{"id":"plan"}"#),
        ],
    );
    let pin = ev("DecisionMade", r#"{"id":"d-1"}"#).with_meta(META_DEFINITION, "2");
    let without_it = recorded(&[("plan", &[]), ("implement", &["plan"])]);
    seed_on_the_run(root, carrying_workflow(pin, &without_it));

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = over_the_theater(&format!(
        r#"
        askedWorkflow.forEach(function(answer){{ answer(true, {workflow}); }}); await settle();
        const WAITS = ["not started", "none yet"], PLAN = ["plan", [HEAD, [["plan", "integrated", "1"]]]];
        const FANS_OUT = ["implement", "Fans out into the pieces of the work, after plan."];
        const U = ["u"].concat(WAITS), WRAP_UP = ["wrap-up"].concat(WAITS), READY = "u is ready to build";
        const draw = async function(when, theater, rail, plan){{
          tab("theater"); await settle(); same(shown(), theater, when + ": the Theater");
          const lines = document.getElementById("next").kids[0].kids.map(function(li){{ return li.kids[1].textContent; }});
          same(lines, rail, when + ": the rail");
          tab("plan"); await settle();
          const pieces = document.getElementById("planPieces").kids.filter(function(kid){{ return kid.tagName === "foreignObject"; }});
          same(pieces.map(function(kid){{ return kid.kids[0].kids[0].textContent; }}), plan, when + ": the Plan"); }};
        const asStarted = [PLAN.concat(FANS_OUT, [[HEAD, [U]], "wrap-up", "After implement.", [HEAD, [WRAP_UP]]]),
          [READY, "wrap-up runs once every piece lands: 0 of 1 landed"], ["u"]];
        const asPinned = [[CHANGED].concat(PLAN, FANS_OUT, [[HEAD, [U, WRAP_UP]]]), [READY, "wrap-up waits for these to land: u"], ["u", "wrap-up"]];
        await draw("as it started", ...asStarted);
        source.on.event({{ data: JSON.stringify(pin) }}); await draw("at the pin", ...asPinned);
        slide(SNAPSHOT.head); await draw("before the pin", ...asStarted);
        key("End"); await draw("at the pin again", ...asPinned);
        "#,
        workflow = json_at(&served, WORKFLOW),
    ));
    let drive = format!(
        r#"Object.assign(SNAPSHOT, {snapshot});
        const pin = SNAPSHOT.events.pop(); SNAPSHOT.head = SNAPSHOT.events[SNAPSHOT.events.length - 1].position;
        {}"#,
        over_the_served_core(state.path(), &drive),
        snapshot = json_at(&served, "/api/console/snapshot"),
    );
    let claim = "the built dash draws a run in the workflow it recorded";
    drive_page("#/theater", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS FOR THE WORKFLOW, which the Theater and what is next share (spec 323): as it
/// opens, when a run starts and when a closed stream is recovered, whichever view is shown, and when the
/// Theater is, and at no other event; and of two requests under way the later one's answer stands,
/// whichever comes in last.
#[test]
fn the_page_asks_for_the_workflow_when_it_may_have_changed() {
    let drive = over_the_theater(
        r#"
        theaterIs(function(given){ return { run: "started", workflow: "not-recorded", unplaced: [],
          stages: given.stages.map(function(stage){ return Object.assign({ pieces: [] }, stage); }) }; });
        const named = function(name){ return { stages: [{ name: name, needs: [], fans_out: false }] }; };
        const drawn = function(){ return shown()[1]; };
        await settle();
        // (what happens, what does it, how many requests the page has made by then)
        const asks = [
          ["the page opens", function(){}, 1],
          ["a run starts, the Theater hidden", function(){ push("RunStarted"); }, 2],
          ["the Theater is shown", function(){ tab("theater"); }, 3],
          ["a run starts, the Theater shown", function(){ push("RunStarted"); }, 4],
          ["other events", function(){ ["UnitStarted", "DagRecorded", "UnitIntegrated"].forEach(push); }, 4],
        ];
        for (const [what, happens, requests] of asks) { happens(); same(askedWorkflow.length, requests, what); }
        askedWorkflow[3](true, named("newer")); await settle();
        same(drawn(), "newer", "the later request's answer is drawn");
        askedWorkflow[2](true, named("older")); await settle();
        same(drawn(), "newer", "and an older answer does not take its place");
        tab("theater"); askedWorkflow[4](true, named("newest")); await settle();
        same(drawn(), "newest", "the tab clicked again asks again");
        tab("plan"); push("UnitStarted"); same(askedWorkflow.length, 5, "the Theater left");
        source.readyState = 2; source.onerror(); await settle();
        same(askedWorkflow.length, 6, "a closed stream is recovered");
        "#,
    );
    let claim = "the page asks for the workflow when it may have changed";
    drive_page("", "UTC", true, &drive, claim);
}

/// WHILE THE PAGE OPENS the Theater says nothing of the run, and once the run is read or could not be, it
/// draws it or says that read's own reason, as the rail beside it does, whichever of the run and the workflow
/// came first and where the tab is opened only afterwards. Of a read that failed it never says that the core
/// or the run is not loaded, nor that the run is not drawn.
#[test]
fn the_theater_says_why_the_run_was_not_read_and_nothing_before_that_is_known() {
    let no_store = "dash: <b>no store</b>";
    // (whether the core loads, why the store cannot be read, whether the workflow is answered first, what
    // the Theater's words hold in the end)
    let cases = [
        (true, Some(no_store), true, no_store),
        (true, Some(no_store), false, no_store),
        (false, None, true, "down"),
        (true, None, true, "no piece yet"),
        (true, None, false, "no piece yet"),
    ];
    for (boots, refused, is_workflow_first, want) in cases {
        let is_read = boots && refused.is_none();
        let drive = over_the_theater(&format!(
            r#"
            snapshotRefused = {refused};
            theaterIs(function(given){{ return given.position ? {empty} : {{ error: "the run is not loaded yet" }}; }});
            const heard = [], answer = function(){{ askedWorkflow.forEach(function(ask){{ ask(true, {{ stages: [] }}); }}); }};
            const hear = async function(){{ for (let i = 0; i < 60; i++) {{ await null;
              if (JSON.stringify(shown()) !== JSON.stringify(heard[heard.length - 1])) heard.push(shown()); }} }};
            const holds = function(when){{ const words = shown().join(" ");
              same([words.includes({want}), /not loaded|not drawn/.test(words)], [true, false], when + ": " + words); }};
            if ({is_workflow_first}) answer();
            await hear();
            if (!{is_workflow_first}) {{ answer(); await hear(); }}
            same([heard.length, heard[0]], [2, []], "as the page opens: " + JSON.stringify(heard));
            holds("in the end");
            if (!{is_read}) same(saidBy(["needsNone"])[0].includes({want}), true, "the rail gives the same reason");
            tab("fleet"); tab("theater"); holds("opened afterwards");
            same(failures("theater"), [], "no failure of the view");
            "#,
            refused = json!(refused),
            empty = started(theater, &[], vec![]),
            want = json!(want),
        ));
        let claim = format!("the Theater says {want:?}, the workflow first: {is_workflow_first}");
        drive_page("#/theater", "UTC", boots, &drive, &claim);
    }
}

/// THE OPEN PROJECT'S CURRENT RUN IN THAT PROJECT'S WORKFLOW, over what the built dash itself sends:
/// from wherever in the project the dash is opened, each piece stands in its stage with the state
/// `rigger status` prints of it, one held by a question from before the run among them and none of
/// an earlier run; and stepped back to the plan, the same pieces stand there not started.
#[test]
fn the_theater_draws_the_built_dashs_own_run_in_the_words_of_rigger_status() {
    // (where the dash is opened, the directory that placement makes)
    type Placement = (&'static str, fn(&Path) -> PathBuf);
    let placements: [Placement; 4] = [
        ("the root", Path::to_path_buf),
        ("a subdirectory", subdirectory_of),
        ("a nested worktree", |root| {
            nested_worktree(root, "rigger-wt-theater")
        }),
        ("a relocated worktree", |root| {
            relocated_worktree(root, "rigger-wt-theater")
        }),
    ];
    let workflow = "stages:
  checkin: {agent: c, needs: [implement]}
  implement: {agent: i, strategy: fan-out, needs: [plan-critique]}
  plan: {agent: p, strategy: fan-out, produces: dag}
  plan-critique: {agent: a, needs: [plan]}
";
    for (placement, place) in placements {
        let repo = temp_git_project_with_commit();
        let root = &repo.path().canonicalize().unwrap();
        init_event_log(root);
        std::fs::write(rigger_file(root, "workflow.yml"), workflow).unwrap();

        let asked = raising("q-1", "wait?", &a_question()).to_string();
        let claim = claiming("c-1", "q-1", on_piece(a_harm(), "u-waits")).to_string();
        start_run(root, "r1", "specs/old.md");
        seed_run_events(
            root,
            &[
                ("UnitStarted", r#"{"id":"u-old"}"#),
                ("DecisionMade", &asked),
            ],
        );
        start_run(root, "r2", "specs/x.md");
        seed_run_events(
            root,
            &[
                (
                    "DagRecorded",
                    r#"{"units":["plan","plan-critique","u-done","u-fail","u-next","u-waits","checkin"],
                        "planning":["plan","plan-critique"]}"#,
                ),
                ("UnitStarted", r#"{"id":"plan"}"#),
                ("UnitIntegrated", r#"{"id":"plan"}"#),
                ("UnitStarted", r#"{"id":"plan-critique"}"#),
                ("UnitIntegrated", r#"{"id":"plan-critique"}"#),
                ("UnitStarted", r#"{"id":"u-done"}"#),
                ("UnitIntegrated", r#"{"id":"u-done"}"#),
                ("UnitStarted", r#"{"id":"u-fail"}"#),
                (
                    "UnitFailed",
                    r#"{"id":"u-fail","attempts":1,"attempt":0,"cause":"gate:<i>fmt</i>","max_retries":2}"#,
                ),
                ("UnitStarted", r#"{"id":"u-waits"}"#),
                ("DecisionMade", &claim),
                ("UnitEscalated", r#"{"id":"u-waits"}"#),
            ],
        );
        let (failed, waits) = (
            "reject-recurrence #1/2 (gate:<i>fmt</i>)",
            waiting_on("q-1"),
        );
        let printed = run_rigger_ok(root, &["status"]);
        let (_, blockers) = printed.split_once("current blockers:\n").expect(&printed);
        let said: Vec<&str> = (blockers.lines())
            .map_while(|line| line.strip_prefix("  "))
            .collect();
        assert_eq!(
            said,
            [format!("u-fail: {failed}"), format!("u-waits: {waits}")],
            "rigger status"
        );

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(&place(root), state.path());
        let snapshot = json_at(&served, "/api/console/snapshot");
        let answer = json_at(&served, WORKFLOW);
        // What the core answers at each position the page can show: the fold's drawing of what the
        // snapshot sends up to it, after the records of questions from before the run.
        let sent = |list: &str| -> Vec<_> {
            (snapshot[list].as_array().unwrap().iter())
                .map(|sent| {
                    let position = sent["position"].as_u64().unwrap();
                    ev_at(
                        position,
                        sent["type"].as_str().unwrap(),
                        sent["data"].clone(),
                    )
                })
                .collect()
        };
        let (asked_before, run) = (sent("asked_before"), sent("events"));
        let stages: Vec<DeclaredStage> = serde_json::from_value(answer["stages"].clone()).unwrap();
        let answers: Value = (1..=run.len())
            .map(|records| {
                let read = [&asked_before, &run[..records]].concat();
                let mut drawn = json!(theater(&read, 0, stages.clone()).unwrap());
                drawn["run"] = json!("started");
                json!([run[records - 1].position, drawn])
            })
            .collect();
        let drive = over_the_theater(&format!(
            r#"
            const REAL = {answer}, ANSWERS = {answers};
            Object.assign(SNAPSHOT, {snapshot});
            theaterIs(function(given){{ same(given.stages, REAL.stages, "the stages the core is handed");
              return ANSWERS.filter(function(a){{ return a[0] <= given.position; }}).pop()[1]; }});
            const stands = function(plan, critique, pieces){{ return [DRAWN,
              "plan", [HEAD, [["plan"].concat(plan)]],
              "plan-critique", "After plan.", [HEAD, [["plan-critique"].concat(critique)]],
              "implement", "Fans out into the pieces of the work, after plan-critique.", [HEAD, pieces],
              "checkin", "After implement.", [HEAD, [["checkin", "not started", "none yet"]]]]; }};
            const WAITS = ["not started", "none yet"], LANDED = ["integrated", "1"];
            await settle(); askedWorkflow.forEach(function(ask){{ ask(true, REAL); }}); await settle();
            same(shown(), stands(LANDED, LANDED, [["u-done"].concat(LANDED), ["u-fail", {failed}, "2"],
              ["u-next"].concat(WAITS), ["u-waits", {waits}, "1"]]), "live");
            slide(SNAPSHOT.events[1].position); await settle();
            same(shown(), stands(WAITS, WAITS, ["u-done", "u-fail", "u-next", "u-waits"].map(function(id){{
              return [id].concat(WAITS); }})), "stepped back to the plan");
            "#,
            failed = json!(failed),
            waits = json!(waits),
        ));
        let claim = format!("the Theater draws the run of the project opened from {placement}");
        drive_page("#/theater", "UTC", true, &drive, &claim);
    }
}
