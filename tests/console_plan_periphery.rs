//! Periphery tests for spec 326: what a person reads in the console's Plan tab. The served page's own
//! script is run under node, over the stand-in browser of `console_page`, for the boxes and the arrows
//! it draws of an answer of the core, the words that stand there at each moment of a run, and that
//! both follow the slider. What the core answers the page here is its own reading
//! (`rigger::console::plan`) of the records each case names.
//!
//! NOT OWNED HERE: which pieces, needs, columns and rows a run has (`rigger-console`'s `plan.rs` tests).

use crate::common;
use crate::console_page::drive_page;

use common::fixtures::{ev, run_started};
use rigger::console::plan::plan;
use rigger::console::theater::DeclaredStage;
use serde_json::{json, Value};

/// A workflow that plans in a stage of its own, builds the pieces and closes with a check-in.
fn stages() -> Vec<DeclaredStage> {
    serde_json::from_value(json!([
        {"name": "checkin", "needs": ["implement"], "fans_out": false},
        {"name": "implement", "needs": ["plan"], "fans_out": true},
        {"name": "plan", "needs": [], "fans_out": false},
    ]))
    .unwrap()
}

/// What the core answers of a run of `records` in the stages `declared`.
fn started(records: &[(&str, &str)], declared: Vec<DeclaredStage>) -> Value {
    let mut read = vec![run_started("r1", &[])];
    read.extend(records.iter().map(|(type_, body)| ev(type_, body)));
    let mut answer = json!(plan(&read, 0, declared).expect("the records fold"));
    answer["run"] = json!("started");
    answer
}

/// `drive` with `said`, the words over the graph, and `drawn`, the graph: the size it takes, each box as
/// its text, its column and its row, and each arrow as the boxes it leads from and to, or null while it is
/// hidden. An arrow leads from the middle of a box's right side to the middle of another's left one, and is
/// drawn before every box, so under it; and `planIs`, by which the core answers the Plan with what it is
/// given answers, and the rest of the page with no run.
fn over_the_plan(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "plan") throw new Error("the Plan holds no element " + id); return e; }};
        const said = function(){{ return at("planSaid").kids.map(function(p){{ return p.textContent; }}); }};
        const WIDE = 230, HIGH = 64, COLUMN = 330, ROW = 120, EDGE = 24;
        const drawn = function(){{
          if (at("planGraph").hidden) return null;
          const svg = at("planDrawn"), kids = at("planPieces").kids;
          const number = function(e, name){{ return Number(e.getAttribute(name)); }};
          kids.forEach(function(kid){{ same(kid.namespaceURI, svg.namespaceURI, "an element of the drawing"); }});
          const boxes = kids.filter(function(kid){{ return kid.tagName === "foreignObject"; }});
          const arrows = kids.filter(function(kid){{ return kid.tagName === "path"; }});
          const inOrder = arrows.concat(boxes).map(function(kid){{ return kids.indexOf(kid); }});
          same(inOrder, kids.map(function(kid, n){{ return n; }}), "the arrows stand under the boxes");
          const side = function(x, y, along){{ const found = boxes.filter(function(box){{
              return number(box, "x") + along === x && number(box, "y") + HIGH / 2 === y; }});
            same(found.length, 1, "one box at " + x + "," + y); return found[0].textContent; }};
          return {{
            size: [number(svg, "width"), number(svg, "height")],
            boxes: boxes.map(function(box){{
              same([number(box, "width"), number(box, "height")], [WIDE, HIGH], "the size of a box");
              same(box.kids.map(function(kid){{ return kid.title; }}), [box.textContent], "its id whole under the pointer");
              return [box.textContent, (number(box, "x") - EDGE) / COLUMN, (number(box, "y") - EDGE) / ROW]; }}),
            arrows: arrows.map(function(arrow){{
              same(arrow.getAttribute("marker-end"), "url(#planArrow)", "its head");
              const way = arrow.getAttribute("d").match(/-?[\d.]+/g).map(Number);
              return [side(way[0], way[1], WIDE), side(way[6], way[7], 0)]; }}),
          }}; }};
        const size = function(columns, rows){{
          return [2 * EDGE + (columns - 1) * COLUMN + WIDE, 2 * EDGE + (rows - 1) * ROW + HIGH]; }};
        const planIs = function(answer){{ CORE.view = function(given){{
          return given.name === "plan" ? answer(given) : {{ run: "none" }}; }}; }};
        {drive}"##
    )
}

/// WHAT A PERSON SEES IN THE TAB, for each answer to the workflow's request and of the core: each piece
/// one box in its column and row with an arrow to each that needs it, a circle and a piece that needs itself
/// among them, text of the record that holds markup shown as text; or, in words, that there is no run,
/// that it had not started, why it cannot be read, that no plan is recorded yet or that it holds no piece,
/// each with no graph; and, over what is drawn, that the plan is still being made, that it was not
/// recorded, or why the workflow cannot be read. Nothing of one answer stands under the next.
#[test]
fn the_plan_draws_the_pieces_and_their_needs_or_says_why_there_are_none() {
    let landed = ("UnitIntegrated", r#"{"id":"plan"}"#);
    let planned = (
        "DagRecorded",
        r#"{"units":["<b>a</b>","b","c","checkin","d","plan"],"planning":["plan"],
            "needs":{"<b>a</b>":["plan"],"b":["plan"],"c":["<b>a</b>","b"],"d":["<b>a</b>","c"],
                "checkin":["<b>a</b>","b","c","d"]}}"#,
    );
    let circle = (
        "DagRecorded",
        r#"{"units":["x","y","z"],"needs":{"x":["y"],"y":["x"],"z":["z"]}}"#,
    );
    let no_piece = ("DagRecorded", r#"{"units":["plan"],"planning":["plan"]}"#);
    let drive = over_the_plan(&format!(
        r#"
        const STAGES = {stages}, GOOD = [true, {{ stages: STAGES }}];
        const MAKING = "The plan is still being made.", HOLDS_NONE = "The plan on record holds no piece.";
        const NO_PLAN = "No plan is recorded yet.";
        const UNPLANNED = "The run's plan was not recorded. The pieces that started are drawn, with no needs, since none is known.";
        const UNREAD = "The project's workflow could not be read, so no closing stage is told apart from the pieces: ";
        const PIECES = {{ size: size(3, 2),
          boxes: [["<b>a</b>", 0, 0], ["b", 0, 1], ["c", 1, 0], ["d", 2, 0]],
          arrows: [["<b>a</b>", "c"], ["b", "c"], ["<b>a</b>", "d"], ["c", "d"]] }};
        // (what is drawn, the workflow's answer, the stages the core is handed, what it answers, the words, the graph)
        const cases = [
          ["a planned run", GOOD, STAGES, {whole}, [], PIECES],
          ["its plan still being made", GOOD, STAGES, {making}, [MAKING], PIECES],
          ["pieces that need one another", GOOD, STAGES, {circle}, [], {{ size: size(2, 2),
            boxes: [["x", 0, 0], ["y", 1, 0], ["z", 0, 1]], arrows: [["y", "x"], ["x", "y"], ["z", "z"]] }}],
          ["pieces with no plan", GOOD, STAGES, {unplanned}, [UNPLANNED],
            {{ size: size(1, 2), boxes: [["u", 0, 0], ["v", 0, 1]], arrows: [] }}],
          ["no plan yet", GOOD, STAGES, {empty}, [NO_PLAN], null],
          ["only the planning so far", GOOD, STAGES, {only_planning}, [MAKING, HOLDS_NONE], null],
          ["a plan with no piece", GOOD, STAGES, {holds_none}, [HOLDS_NONE], null],
          ["a workflow that cannot be read", [false, "<u>x</u>: unknown key"], [], {no_workflow},
            [UNREAD + "<u>x</u>: unknown key"], {{ size: size(1, 2), boxes: [["checkin", 0, 0], ["u", 0, 1]], arrows: [] }}],
          ["nor a plan", [false, "why"], [], {empty}, [UNREAD + "why", NO_PLAN], null],
          ["no run", GOOD, STAGES, {{ run: "none" }}, ["No run recorded; start one with rigger run <spec>."], null],
          ["a run that had not started", GOOD, STAGES, {{ run: "not-started" }},
            ["The run had not started at the moment the slider shows."], null],
          ["a run that cannot be read", GOOD, STAGES, {{ error: "<b>why</b>" }}, ["The plan is not drawn: <b>why</b>"], null],
          ["a planned run again", GOOD, STAGES, {whole}, [], PIECES],
        ];
        let given, answer = {{ run: "none" }};
        planIs(function(asked){{ given = asked; return answer; }});
        await settle();
        same([said(), drawn()], [[], null], "nothing is said before the workflow's answer");
        for (const [what, [ok, body], stages, answered, words, graph] of cases) {{
          tab("plan");
          answer = answered;
          askedWorkflow[askedWorkflow.length - 1](ok, body); await settle();
          same(said(), words, what + ": the words");
          same(drawn(), graph, what);
          same(given, {{ name: "plan", position: 5, stages: stages }}, what + ": what the core is asked");
          same(failures("plan").filter(function(text){{ return text.startsWith("This view failed"); }}), [], what);
        }}
        "#,
        stages = json!(stages()),
        whole = started(&[planned, landed], stages()),
        making = started(&[planned], stages()),
        circle = started(&[circle], stages()),
        unplanned = started(
            &[
                ("UnitStarted", r#"{"id":"v"}"#),
                ("UnitStarted", r#"{"id":"u"}"#)
            ],
            stages()
        ),
        empty = started(&[], stages()),
        only_planning = started(&[no_piece], stages()),
        holds_none = started(&[no_piece, landed], stages()),
        no_workflow = started(&[("DagRecorded", r#"{"units":["checkin","u"]}"#)], vec![]),
    ));
    let claim = "the Plan draws the pieces of the run and their needs";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE TIME SLIDER moves the Plan: it is drawn at the moment the slider is at, however it got there, in
/// the workflow the page already has and with no request of its own. Live, it follows each event.
#[test]
fn the_plan_follows_the_position_the_slider_shows() {
    let first = ("DagRecorded", r#"{"units":["a","b"],"needs":{"b":["a"]}}"#);
    let second = ("DagRecorded", r#"{"units":["b","c"],"needs":{"b":["c"]}}"#);
    let drive = over_the_plan(&format!(
        r#"
        const AT = {{ 1: {{ run: "not-started" }}, 3: {none}, 5: {first}, 6: {second} }};
        planIs(function(given){{ return AT[given.position]; }});
        const BEFORE = [["The run had not started at the moment the slider shows."], null];
        const UNPLANNED = [["No plan is recorded yet."], null];
        const of = function(boxes, arrow){{ return [[], {{ size: size(2, 1), boxes: boxes, arrows: [arrow] }}]; }};
        const FIRST = of([["a", 0, 0], ["b", 1, 0]], ["a", "b"]), SECOND = of([["b", 1, 0], ["c", 0, 0]], ["c", "b"]);
        const shown = function(){{ return [said(), drawn()]; }};
        await settle();
        askedWorkflow.forEach(function(answer){{ answer(true, {{ stages: {stages} }}); }}); await settle();
        same(shown(), BEFORE, "opened by a link to a moment before the run");
        const requests = askedWorkflow.length;
        // (what moves the slider, what stands in the tab)
        const moves = [
          ["to the head", function(){{ key("End"); }}, FIRST],
          ["back by the slider", function(){{ slide(3); }}, UNPLANNED],
          ["back by a step", function(){{ key("ArrowLeft"); }}, BEFORE],
          ["on by a step", function(){{ key("ArrowRight"); }}, FIRST],
          ["an event while it is back", function(){{ slide(3); push("DagRecorded"); }}, UNPLANNED],
          ["to the new head", function(){{ key("End"); }}, SECOND],
        ];
        for (const [what, move, stands] of moves) {{ move(); await settle(); same(shown(), stands, what); }}
        same(askedWorkflow.length, requests, "no move asks for the workflow");
        "#,
        none = started(&[], stages()),
        first = started(&[first], stages()),
        second = started(&[first, second], stages()),
        stages = json!(stages()),
    ));
    let claim = "the Plan follows the slider";
    drive_page("#/plan?at=1", "UTC", true, &drive, claim);
}

/// THE GRAPH IS SCROLLED BY THE KEYBOARD: it can be reached with it, and the two keys that scroll it
/// sideways are kept from the page, which would step the run by them; every other key goes on to the page.
#[test]
fn the_keys_that_scroll_the_graph_do_not_step_the_run() {
    let drive = over_the_plan(
        r#"
        await settle();
        const reaches = function(key){ let on = true;
          at("planGraph").fire("keydown", { key: key, stopPropagation: function(){ on = false; } }); return on; };
        same(["ArrowLeft", "ArrowRight", "End", " ", "5"].map(reaches), [false, false, true, true, true], "what reaches the page");
        "#,
    );
    let claim = "the keys that scroll the graph are its own";
    drive_page("#/plan", "UTC", true, &drive, claim);
}
