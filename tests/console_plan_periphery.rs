//! Periphery tests for spec 326: what a person reads in the console's Plan tab. The served page's own
//! script is run under node, over the stand-in browser of `console_page`, for the boxes and the arrows
//! it draws of an answer of the core, what each box says of its piece and in which colour, the words that
//! stand there at each moment of a run, the table of how each gate last ended for each piece, and that all
//! of it follows the slider. What the core answers the page there is its own reading
//! (`rigger::console::plan`) of the records each case names; the tests of the built dash have the records
//! from it and the answer from the core it serves.
//!
//! NOT OWNED HERE: which pieces, needs, columns and rows a run has, how each of its pieces stands, and what
//! each gate's cell is (`rigger-console`'s `plan.rs` and `gates.rs` tests).

use crate::common;
use crate::console_next_periphery::WORKFLOW;
use crate::console_page::{
    answered, drive_page, over_the_served_core, stage, started, the_snapshot_sent, three_stages,
};
use crate::console_theater_periphery::marked;

use common::cli::{
    dash_over, emit_unit_proposed, handed_over, json_at, rigger_file, run_on_arms_beside,
    seed_on_the_run, start_run, temp_store_project, write_spec_project, ISOLATED_WORKER,
};
use common::fixtures::{
    commit_definitions, ended_unmerged, ev_value, failed, gate_record, of_unit, requested_spawn,
    run_started, temp_git_project_with_commit, unit_status,
};
use common::served::{page_blocks, served_console_body};
use rigger::conductor::TYPE_UNIT_PROPOSED;
use rigger::console::plan::{self, Plan};
use rigger::console::theater::{DeclaredStage, InWorkflow};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::eventstore::Event;
use rigger::ledger::{
    META_CONTRADICTION, REVIEW_ONLY_NO_ARTIFACT, TYPE_DAG_RECORDED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_STARTED,
};
use rigger::spawn::{SpawnEvent, SpawnResult};
use serde_json::json;
use std::path::Path;

/// What the core answers of the Plan of `read`, of no launch record.
fn plan(
    read: &[Event],
    max_retries: u32,
    declared: Vec<DeclaredStage>,
) -> Result<InWorkflow<Plan>, serde_json::Error> {
    plan::plan(read, &[], max_retries, declared)
}

/// `drive` with `said`, the words over the graph, `boxes`, the box of each piece, whose first line is its
/// id, and `drawn`, the graph: the size it takes, each box as its id, its column and its row, and each
/// arrow as the boxes it leads from and to, or null while it is hidden; `chained`, the line on the longest
/// chain, or null while it is hidden, and the arrows marked as its own. An arrow leads from the middle of a
/// box's right side to the middle of another's left one, in the one curve of `curve` between neighbouring
/// columns and past every box, inside the drawing, where it skips a column. It is drawn before every box, so
/// under it, and a plain one before every marked one; `NOT_STARTED`, `NO_PLAN` and `MAKING`, the words of three moments of a
/// run; and `planIs`, by which the core answers the Plan with what it is given answers, and the rest of the
/// page with no run.
fn over_the_plan(drive: &str) -> String {
    format!(
        r##"
        const at = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "plan") throw new Error("the Plan holds no element " + id); return e; }};
        const said = function(){{ return at("planSaid").kids.map(function(p){{ return p.textContent; }}); }};
        const boxes = function(){{ return at("planPieces").kids.filter(function(kid){{
          return kid.tagName === "foreignObject"; }}).map(function(kid){{ return kid.kids[0]; }}); }};
        const WIDE = 230, HIGH = 64, COLUMN = 330, ROW = 120, EDGE = 24;
        const drawn = function(){{
          if (at("planGraph").hidden) return null;
          const svg = at("planDrawn"), kids = at("planPieces").kids;
          const idOf = function(box){{ return box.kids[0].kids[0].textContent; }};
          const number = function(e, name){{ return Number(e.getAttribute(name)); }};
          kids.forEach(function(kid){{ same(kid.namespaceURI, svg.namespaceURI, "an element of the drawing"); }});
          const boxes = kids.filter(function(kid){{ return kid.tagName === "foreignObject"; }});
          const arrows = kids.filter(function(kid){{ return kid.tagName === "path"; }});
          const inOrder = arrows.concat(boxes).map(function(kid){{ return kids.indexOf(kid); }});
          same(inOrder, kids.map(function(kid, n){{ return n; }}), "the arrows stand under the boxes");
          const marks = arrows.map(function(arrow){{ return Number(arrow.getAttribute("class") === "chain"); }});
          same(marks, marks.slice().sort(), "the marked arrows stand over the plain ones, which may run along them");
          const side = function(x, y, along){{ const found = boxes.filter(function(box){{
              return number(box, "x") + along === x && number(box, "y") + HIGH / 2 === y; }});
            same(found.length, 1, "one box at " + x + "," + y); return idOf(found[0]); }};
          // Points along an arrow, close enough together that none of its curves leaps a box.
          const along = function(d){{
            let at = []; const points = [];
            d.match(/[A-Z][^A-Z]*/g).forEach(function(part){{
              const n = part.match(/-?[\d.]+/g).map(Number);
              if (part[0] === "M") {{ at = n; return; }}
              const by = part[0] === "H" ? [at[0], at[1], n[0], at[1], n[0], at[1]] : n;
              same([part[0] === "H" || part[0] === "C", by.length], [true, 6], "a part of an arrow: " + part);
              for (let step = 0; step <= 100; step++) {{ const t = step / 100, u = 1 - t;
                points.push([0, 1].map(function(i){{
                  return u * u * u * at[i] + 3 * u * u * t * by[i] + 3 * u * t * t * by[2 + i] + t * t * t * by[4 + i]; }})); }}
              at = by.slice(4); }});
            return points; }};
          const curve = function(way){{ const [x, y] = way, [toX, toY] = way.slice(-2), middle = (x + toX) / 2;
            return "M" + x + "," + y + " C" + middle + "," + y + " " + middle + "," + toY + " " + toX + "," + toY; }};
          const clear = function(d){{ along(d).forEach(function([x, y]){{
            same([x >= 0 && x <= number(svg, "width") && y >= 0 && y <= number(svg, "height"), boxes.filter(function(box){{
              const left = number(box, "x"), top = number(box, "y");
              return x > left && x < left + WIDE && y > top && y < top + HIGH; }}).map(idOf)], [true, []],
              "in the drawing and behind no box at " + x + "," + y + " of " + d); }}); }};
          return {{
            size: [number(svg, "width"), number(svg, "height")],
            boxes: boxes.map(function(box){{
              same([number(box, "width"), number(box, "height")], [WIDE, HIGH], "the size of a box");
              return [idOf(box), (number(box, "x") - EDGE) / COLUMN, (number(box, "y") - EDGE) / ROW]; }}),
            arrows: arrows.map(function(arrow){{
              const head = {{ plain: "url(#planArrow)", chain: "url(#planArrowChain)" }};
              same(arrow.getAttribute("marker-end"), head[arrow.getAttribute("class") || "plain"], "its head");
              const d = arrow.getAttribute("d"), way = d.match(/-?[\d.]+/g).map(Number), end = way.slice(-2);
              const columns = (end[0] - way[0] + WIDE) / COLUMN;
              if (columns === 1) same(d, curve(way), "an arrow to the next column");
              if (Math.abs(columns) > 1) clear(d);
              return [side(way[0], way[1], WIDE), side(end[0], end[1], 0)]; }}),
          }}; }};
        const chained = function(){{
          const arrows = at("planPieces").kids.filter(function(kid){{ return kid.tagName === "path"; }});
          return [at("planChain").hidden ? null : at("planChain").textContent, drawn().arrows.filter(function(_, n){{
            return arrows[n].getAttribute("class") === "chain"; }})]; }};
        const size = function(columns, rows){{
          return [2 * EDGE + (columns - 1) * COLUMN + WIDE, 2 * EDGE + (rows - 1) * ROW + HIGH]; }};
        const NOT_STARTED = "The run had not started at the moment the slider shows.";
        const NO_PLAN = "No plan is recorded yet.", MAKING = "The plan is still being made.";
        const planIs = function(answer){{ CORE.view = function(given){{
          return given.name === "plan" ? answer(given) : {{ run: "none" }}; }}; }};
        {drive}"##
    )
}

/// WHAT A PERSON SEES IN THE TAB, for each answer to the workflow's request and of the core: each piece
/// one box in its column and row with an arrow to each that needs it, one that skips a column,
/// a circle and a piece that needs itself among them, text of the record that holds markup shown as text; or, in words, that there is no run,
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
    let skipping = (
        "DagRecorded",
        r#"{"units":["a","b","c","d","e"],"needs":{"c":["a"],"d":["b","c"],"e":["a","c"]}}"#,
    );
    let wide_circle = (
        "DagRecorded",
        r#"{"units":["x","y","z"],"needs":{"x":["z"],"y":["x"],"z":["y"]}}"#,
    );
    let no_piece = ("DagRecorded", r#"{"units":["plan"],"planning":["plan"]}"#);
    let drive = over_the_plan(&format!(
        r#"
        const STAGES = {stages}, GOOD = [true, {{ stages: STAGES }}];
        const HOLDS_NONE = "The plan on record holds no piece.";
        const UNPLANNED = "The run's plan was not recorded. The pieces that started are drawn, with no needs, since none is known.";
        const UNREAD = "The project's workflow could not be read, so no closing stage is told apart from the pieces: ";
        const PIECES = {{ size: size(3, 2),
          boxes: [["<b>a</b>", 0, 0], ["b", 0, 1], ["c", 1, 0], ["d", 2, 0]],
          arrows: [["b", "c"], ["<b>a</b>", "d"], ["<b>a</b>", "c"], ["c", "d"]] }};
        // (what is drawn, the workflow's answer, the stages the core is handed, what it answers, the words, the graph)
        const cases = [
          ["a planned run", GOOD, STAGES, {whole}, [], PIECES],
          ["its plan still being made", GOOD, STAGES, {making}, [MAKING], PIECES],
          ["pieces that need one another", GOOD, STAGES, {circle}, [], {{ size: size(2, 2),
            boxes: [["x", 0, 0], ["y", 1, 0], ["z", 0, 1]], arrows: [["y", "x"], ["x", "y"], ["z", "z"]] }}],
          ["needs that skip a column, to a higher and to a lower row", GOOD, STAGES, {skipping}, [], {{ size: size(3, 2),
            boxes: [["a", 0, 0], ["b", 0, 1], ["c", 1, 0], ["d", 2, 0], ["e", 2, 1]],
            arrows: [["b", "d"], ["a", "e"], ["c", "e"], ["a", "c"], ["c", "d"]] }}],
          ["a need that leads back over a column", GOOD, STAGES, {wide_circle}, [], {{ size: size(3, 1),
            boxes: [["x", 0, 0], ["y", 1, 0], ["z", 2, 0]], arrows: [["z", "x"], ["x", "y"], ["y", "z"]] }}],
          ["pieces with no plan", GOOD, STAGES, {unplanned}, [UNPLANNED],
            {{ size: size(1, 2), boxes: [["u", 0, 0], ["v", 0, 1]], arrows: [] }}],
          ["no plan yet", GOOD, STAGES, {empty}, [NO_PLAN], null],
          ["only the planning so far", GOOD, STAGES, {only_planning}, [MAKING, HOLDS_NONE], null],
          ["a plan with no piece", GOOD, STAGES, {holds_none}, [HOLDS_NONE], null],
          ["a workflow that cannot be read", [false, "<u>x</u>: unknown key"], [], {no_workflow},
            [UNREAD + "<u>x</u>: unknown key"], {{ size: size(1, 2), boxes: [["checkin", 0, 0], ["u", 0, 1]], arrows: [] }}],
          ["nor a plan", [false, "why"], [], {empty}, [UNREAD + "why", NO_PLAN], null],
          ["no run", GOOD, STAGES, {{ run: "none" }}, ["No run recorded; start one with rigger run <spec>."], null],
          ["a run that had not started", GOOD, STAGES, {{ run: "not-started" }}, [NOT_STARTED], null],
          ["a run that cannot be read", GOOD, STAGES, {{ error: "<b>why</b>" }}, ["The plan is not drawn: <b>why</b>"], null],
          ["a planned run again", GOOD, STAGES, {whole}, [], PIECES],
        ];
        let given, answer = {{ run: "none" }};
        planIs(function(asked){{ given = asked; return answer; }});
        await settle();
        same([said(), drawn()], [[], null], "nothing is said before the workflow's answer");
        for (const [what, [ok, body], stages, answered, words, graph] of cases) {{
          answer = answered;
          tab("theater"); tab("plan"); // the Theater is what asks anew
          askedWorkflow[askedWorkflow.length - 1](ok, body); await settle();
          same(said(), words, what + ": the words");
          same(drawn(), graph, what);
          same(given, {{ name: "plan", position: 5, stages: stages }}, what + ": what the core is asked");
          same(failures("plan").filter(function(text){{ return text.startsWith("This view failed"); }}), [], what);
        }}
        "#,
        stages = json!(three_stages("plan")),
        whole = started(plan, &[planned, landed], three_stages("plan")),
        making = started(plan, &[planned], three_stages("plan")),
        circle = started(plan, &[circle], three_stages("plan")),
        skipping = started(plan, &[skipping], three_stages("plan")),
        wide_circle = started(plan, &[wide_circle], three_stages("plan")),
        unplanned = started(
            plan,
            &[
                ("UnitStarted", r#"{"id":"v"}"#),
                ("UnitStarted", r#"{"id":"u"}"#)
            ],
            three_stages("plan")
        ),
        empty = started(plan, &[], three_stages("plan")),
        only_planning = started(plan, &[no_piece], three_stages("plan")),
        holds_none = started(plan, &[no_piece, landed], three_stages("plan")),
        no_workflow = started(
            plan,
            &[("DagRecorded", r#"{"units":["checkin","u"]}"#)],
            vec![]
        ),
    ));
    let claim = "the Plan draws the pieces of the run and their needs";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// `drive` with `table`, how each gate last ended for each piece: the headings of the columns, then each row's
/// cells, each as its lines, or null while there is no table; `gatesSaid`, the words over it, or null while
/// nothing is said of gates; and `UNRECORDED` and `NOT_RUN`, two of those.
fn over_the_gates(drive: &str) -> String {
    format!(
        r##"
        const gatesSaid = function(){{ return at("planGates").hidden ? null
          : at("planGatesSaid").kids.map(function(p){{ return p.textContent; }}); }};
        const table = function(){{
          if (at("planGates").hidden || at("planGatesTable").hidden) return null;
          const [head, body] = at("planGatesTable").kids[0].kids, lines = function(cell){{
            return cell.kids.map(function(line){{ return line.textContent; }}); }};
          return [head.kids[0].kids.map(function(th){{ same(th.getAttribute("scope"), "col", "a heading"); return th.textContent; }})]
            .concat(body.kids.map(function(row){{ return row.kids.map(lines); }})); }};
        const UNRECORDED = "The run's own workflow was not recorded, so which gates it declares for a piece is not known: those a proposal names and those that ran are shown.";
        const NOT_RUN = "\"not run\" means that this run's record holds no run of the gate for the piece.";
        {drive}"##
    )
}

/// HOW EACH GATE LAST ENDED FOR EACH PIECE, under the graph: a heading for each gate and a row for each piece,
/// each cell in words, a tick or a cross beside those of a run with the attempt where it was an earlier one and
/// that it ran on the merged tree, text of the record that holds markup shown as text; over it what "not run"
/// means, and, where the run's own workflow was not recorded, that it was not. With no gate to show it says so
/// and draws no table, and with no piece or no plan to read there is neither.
#[test]
fn the_plan_says_how_each_gate_last_ended_for_each_piece() {
    let gated = vec![DeclaredStage {
        gates: vec!["tests".to_string(), "late".to_string()],
        ..stage("implement", &[], true)
    }];
    let start = || run_started("r1", &[]);
    let planned = || {
        let plan = json!({"units": ["<b>a</b>", "b", "c"], "deferred": ["late"]});
        ev_value(TYPE_DAG_RECORDED, plan)
    };
    let ran =
        |key: &str, gate: &str, pass: bool| gate_record(key, json!({"gate": gate, "pass": pass}));
    let verdicts = || {
        vec![
            ran("<b>a</b>/gate:tests#0", "tests", false),
            failed("<b>a</b>", 0),
            ran("b/gate:tests#0", "tests", true),
            ran("b/postmerge-gate:<i>x</i>#0", "<i>x</i>", false),
        ]
    };
    let of = |read: Vec<Event>| answered(plan, &read, gated.clone());
    let drive = over_the_plan(&over_the_gates(&format!(
        r#"
        const AT_THE_END = ["at the run's end"], UNDECLARED = ["not declared"];
        const RECORDED = [["Piece", "tests", "late", "<i>x</i>"],
          [["<b>a</b>"], ["✗ failed", "attempt 1"], AT_THE_END, UNDECLARED],
          [["b"], ["✓ passed"], AT_THE_END, ["✗ failed", "on the merged tree"]],
          [["c"], ["not run"], AT_THE_END, UNDECLARED]];
        const BY_RUNS = [["Piece", "<i>x</i>", "tests"],
          [["<b>a</b>"], ["not run"], ["✗ failed", "attempt 1"]],
          [["b"], ["✗ failed", "on the merged tree"], ["✓ passed"]],
          [["c"], ["not run"], ["not run"]]];
        const NO_GATE = "No gate is on record for any piece of the run.";
        // (what the run is at, what the core answers, the words, the table)
        const cases = [
          ["gates of a recorded workflow", {recorded}, [NOT_RUN], RECORDED],
          ["no workflow on record", {unrecorded}, [UNRECORDED, NOT_RUN], BY_RUNS],
          ["nor a gate", {no_gate}, [UNRECORDED, NO_GATE], null],
          ["a workflow that declares none", {none_declared}, [NO_GATE], null],
          ["no piece", {no_piece}, null, null],
          ["the recorded workflow again", {recorded}, [NOT_RUN], RECORDED],
          ["a run that cannot be read", {{ error: "why" }}, null, null],
        ];
        let answer = {{ run: "none" }};
        planIs(function(){{ return answer; }});
        await settle();
        askedWorkflow.forEach(function(given){{ given(true, {{ stages: [] }}); }}); await settle();
        same([gatesSaid(), table()], [null, null], "no run");
        for (const [what, answered, words, drawn] of cases) {{
          answer = answered; tab("theater"); tab("plan"); await settle();
          same(gatesSaid(), words, what + ": the words");
          same(table(), drawn, what);
        }}
        "#,
        recorded = of([vec![marked(start(), &gated), planned()], verdicts()].concat()),
        unrecorded = of([vec![start(), planned()], verdicts()].concat()),
        no_gate = of(vec![start(), planned()]),
        none_declared = of(vec![
            marked(start(), &[stage("implement", &[], true)]),
            planned()
        ]),
        no_piece = of(vec![marked(start(), &gated)]),
    )));
    let claim = "the Plan says how each gate last ended for each piece";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// A GATE'S NAME AND A PIECE'S STAY ON ONE LINE in the table, which scrolls where it is too wide.
#[test]
fn a_gates_name_does_not_wrap_in_the_tables_heading() {
    let style = page_blocks(&served_console_body(), "style").join("\n");
    let rule = "#planGatesTable :is(th,td:first-child){white-space:nowrap}";
    assert!(
        style.lines().any(|line| line.trim() == rule),
        "the page has no style {rule}"
    );
}

/// EACH BOX SAYS HOW ITS PIECE STANDS: under its id the state's short tag and, each only where there is
/// one, that it is ready to build or what it waits for, its rejects and its commit, in the colour of that
/// tag, with all of it whole, the state's line and what the piece needs besides, as its accessible name
/// and under the pointer, text of the record that holds markup shown as text. The keyboard reaches each
/// box.
#[test]
fn each_box_says_how_its_piece_stands_in_words_and_by_its_colour() {
    let drive = over_the_plan(&format!(
        r#"
        const piece = function(id, needs, column, row, stands){{ return Object.assign({{ id: id, needs: needs, column: column,
          row: row, state: "not started", tag: "not started", before_start: null, rejects: 0, commit: null }}, stands); }};
        planIs(function(){{ return {{ run: "started", workflow: "recorded", is_recorded: true, is_being_made: false, chain: null,
          gates: {{ columns: [], rows: [] }}, pieces: [
          piece("a", [], 0, 0, {{}}),
          piece("b", [], 0, 1, {{ before_start: {{ kind: "ready-to-build", unit: "b" }}, rejects: 1 }}),
          piece("<b>c</b>", ["a", "b"], 1, 0, {{ state: "reject-recurrence #1/2 (<i>reject</i>)", tag: "reject-recurrence",
            before_start: {{ kind: "waits", unit: "<b>c</b>", needs: ["a", "b"] }}, rejects: 2, commit: "0123456" }}),
          piece("d", ["a"], 1, 1, {{ state: "integrated", tag: "integrated", commit: "89abcde" }}),
        ] }}; }});
        await settle();
        askedWorkflow.forEach(function(answer){{ answer(true, {{ stages: {stages} }}); }}); await settle();
        // (the lines of the box, its colour, its accessible name)
        const want = [
          [["a", "not started"], "is-not-started", "a; not started"],
          [["b", "not started · ready to build · 1 reject"], "is-not-started", "b; not started; ready to build; 1 reject"],
          [["<b>c</b>", "reject-recurrence · waits for a, b · 2 rejects · 0123456"], "is-reject-recurrence",
            "<b>c</b>; reject-recurrence #1/2 (<i>reject</i>); waits for a, b; needs a, b; 2 rejects; commit 0123456"],
          [["d", "integrated · 89abcde"], "is-integrated", "d; integrated; needs a; commit 89abcde"],
        ];
        same(boxes().map(function(box){{
          same([box.title, box.getAttribute("role"), box.getAttribute("tabindex")], [box.getAttribute("aria-label"), "group", "0"],
            "one text under the pointer and as its name, on a box the keyboard reaches");
          const [is, colour] = box.className.split(" "); same(is, "piece", "a box");
          return [box.kids.map(function(line){{ return line.textContent; }}), colour, box.getAttribute("aria-label")];
        }}), want, "what each box says");
        "#,
        stages = json!(three_stages("plan")),
    ));
    let claim = "each box says how its piece stands";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE BOX THE KEYBOARD IS AT keeps it as the Plan is drawn anew, by an event or by the slider, for as long
/// as its piece is drawn, and nothing takes it where no box had it.
#[test]
fn the_box_the_keyboard_is_at_keeps_it_as_the_plan_is_drawn_anew() {
    let both = ("DagRecorded", r#"{"units":["a","b"]}"#);
    let only_a = ("DagRecorded", r#"{"units":["a"]}"#);
    let drive = over_the_plan(&format!(
        r#"
        const AT = {{ 1: {{ run: "not-started" }}, 3: {only_a}, 5: {both}, 6: {both} }};
        planIs(function(given){{ return AT[given.position]; }});
        let taken = []; El.prototype.focus = function(){{ document.activeElement = this; taken.push(this.kids[0].textContent); }};
        await settle();
        askedWorkflow.forEach(function(answer){{ answer(true, {{ stages: {stages} }}); }}); await settle();
        same([boxes().length, taken], [2, []], "drawn with the keyboard elsewhere");
        const before = boxes()[1]; document.activeElement = before;
        push("DagRecorded"); await settle();
        same([taken, document.activeElement === boxes()[1], before === boxes()[1]], [["b"], true, false], "after an event");
        taken = []; slide(3); await settle();
        same([boxes().length, taken], [1, []], "its piece is drawn no more");
        "#,
        both = started(plan, &[both], three_stages("plan")),
        only_a = started(plan, &[only_a], three_stages("plan")),
        stages = json!(three_stages("plan")),
    ));
    let claim = "the box the keyboard is at keeps it";
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE LONGEST CHAIN STILL TO LAND is named over the graph, its pieces in order with their number, and the
/// arrows from each of them to the next are marked, no other; or the line says that the pieces to land need
/// one another, that every piece landed or that none is left to land, and no arrow is marked. With no piece
/// there is no line.
#[test]
fn the_plan_marks_the_longest_chain_still_to_land_and_says_it_in_words() {
    let three = (
        "DagRecorded",
        r#"{"units":["<b>a</b>","b","c","d"],
            "needs":{"b":["<b>a</b>"],"c":["<b>a</b>","b"],"d":["<b>a</b>"]}}"#,
    );
    let circle = (
        "DagRecorded",
        r#"{"units":["x","y","z"],"needs":{"x":["y"],"y":["x"],"z":["x"]}}"#,
    );
    let landed = |id: &str| ("UnitIntegrated", json!({ "id": id }).to_string());
    let after = |ids: &[&str], rest: &[(&str, &str)]| {
        let landed: Vec<_> = ids.iter().map(|id| landed(id)).collect();
        let landed = landed.iter().map(|(type_, body)| (*type_, body.as_str()));
        let records: Vec<_> = [three]
            .into_iter()
            .chain(landed)
            .chain(rest.iter().copied())
            .collect();
        started(plan, &records, three_stages("plan"))
    };
    let unmerged = ("UnitStatus", r#"{"id":"d","status":"ended-unmerged"}"#);
    let drive = over_the_plan(&format!(
        r#"
        // (what the run is at, what the core answers, the line, the arrows marked)
        const cases = [
          ["a chain of three", {whole}, "The longest chain still to land is 3 pieces: <b>a</b>, b, c.", [["<b>a</b>", "b"], ["b", "c"]]],
          ["one piece left", {one}, "The longest chain still to land is 1 piece: d.", []],
          ["a circle", {circle}, "There is no longest chain still to land: pieces still to land need one another in a circle, x among them.", []],
          ["every piece landed", {all}, "Every piece has landed.", []],
          ["one ended unmerged", {none}, "No piece is still to land: each has landed or ended with its work unmerged.", []],
        ];
        let answer = {none_planned};
        planIs(function(){{ return answer; }});
        await settle();
        askedWorkflow.forEach(function(given){{ given(true, {{ stages: [] }}); }}); await settle();
        for (const [what, answered, line, marked] of cases) {{
          answer = answered; tab("theater"); tab("plan"); await settle();
          same(chained(), [line, marked], what);
        }}
        answer = {none_planned}; tab("theater"); tab("plan"); await settle();
        same([at("planChain").hidden, drawn()], [true, null], "no piece");
        "#,
        whole = after(&[], &[]),
        one = after(&["<b>a</b>", "b", "c"], &[]),
        circle = started(plan, &[circle], three_stages("plan")),
        all = after(&["<b>a</b>", "b", "c", "d"], &[]),
        none = after(&["<b>a</b>", "b", "c"], &[unmerged]),
        none_planned = started(plan, &[], three_stages("plan")),
    ));
    let claim = "the Plan marks the longest chain still to land";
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
        const BEFORE = [[NOT_STARTED], null], UNPLANNED = [[NO_PLAN], null];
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
        none = started(plan, &[], three_stages("plan")),
        first = started(plan, &[first], three_stages("plan")),
        second = started(plan, &[first, second], three_stages("plan")),
        stages = json!(three_stages("plan")),
    ));
    let claim = "the Plan follows the slider";
    drive_page("#/plan?at=1", "UTC", true, &drive, claim);
}

/// WHILE THE PAGE OPENS the Plan says nothing of the run, and once the run is read or could not be, it draws
/// it or says that read's own reason, with no graph, whichever of the run and the workflow came first and
/// where the tab is opened only afterwards.
#[test]
fn the_plan_says_why_the_run_was_not_read_and_nothing_before_that_is_known() {
    let no_store = "The current run could not be read: dash: <b>no store</b>";
    // (whether the core loads, whether the store can be read, whether the workflow is answered first, what
    // the Plan says in the end)
    let cases = [
        (true, true, true, "No plan is recorded yet."),
        (true, true, false, "No plan is recorded yet."),
        (true, false, true, no_store),
        (true, false, false, no_store),
        (false, true, true, "The current run could not be read: down"),
    ];
    for (boots, is_store_read, is_workflow_first, want) in cases {
        let drive = over_the_plan(&format!(
            r#"
            if (!{is_store_read}) snapshotRefused = "dash: <b>no store</b>";
            planIs(function(){{ return {empty}; }});
            const heard = [], answer = function(){{ askedWorkflow[0](true, {{ stages: [] }}); }};
            const hear = async function(){{ for (let i = 0; i < 60; i++) {{ await null;
              if (JSON.stringify(said()) !== JSON.stringify(heard[heard.length - 1])) heard.push(said()); }} }};
            if ({is_workflow_first}) answer();
            await hear();
            if (!{is_workflow_first}) {{ answer(); await hear(); }}
            same([heard, drawn()], [[[], [{want}]], null], "as the page opens");
            tab("fleet"); tab("plan"); same([said(), drawn()], [[{want}], null], "opened afterwards");
            "#,
            empty = started(plan, &[], vec![]),
            want = json!(want),
        ));
        let claim = format!("the Plan says {want:?}, the workflow first: {is_workflow_first}");
        drive_page("#/plan", "UTC", boots, &drive, &claim);
    }
}

/// [`over_the_dash_of`] a run whose records are `records`, which a decision made before the run stands before,
/// with no workflow on record.
fn over_the_built_dash(records: Vec<Event>, opening: &str, drive: &str, claim: &str) {
    let project = temp_store_project();
    let root = project.path();
    std::fs::write(rigger_file(root, "workflow.yml"), WORKFLOW).unwrap();
    let before = json!({"id": "d-0", "summary": "before the run"});
    seed_on_the_run(root, ev_value(TYPE_DECISION_MADE, before));
    start_run(root, "r1", "specs/x.md");
    for event in records {
        seed_on_the_run(root, event);
    }
    over_the_dash_of(root, opening, drive, claim);
}

/// `drive` on the console the built dash serves of the project at `root`: the page over the core the dash
/// serves, its snapshot read and the workflow's request answered as the dash answers it. `opening`, run
/// before the page reads its first answer, may hold back some of the snapshot.
fn over_the_dash_of(root: &Path, opening: &str, drive: &str, claim: &str) {
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = over_the_plan(&format!(
        r#"
        askedWorkflow.forEach(function(answer){{ answer(true, {workflow}); }}); await settle();
        {drive}"#,
        workflow = json_at(&served, "/api/console/workflow"),
    ));
    let drive = format!(
        r#"Object.assign(SNAPSHOT, {snapshot});
        {opening}
        {}"#,
        over_the_served_core(state.path(), &drive),
        snapshot = the_snapshot_sent(state.path(), &served),
    );
    drive_page("#/plan", "UTC", true, &drive, claim);
}

/// THE PLAN OF A RUN ON THE RECORD (spec 326), given a run that planned, had its plan judged and planned
/// again, WHEN its console is open on the Plan, THEN the built dash's page draws, by the core it serves,
/// the pieces of the plan that stands, without the units that plan and the closing stage; AND once a
/// record comes that replaces the plan, those of the new one, without the piece it drops; AND stepped
/// back, the plan that stood then, still being made before its last planning unit landed, or why there is
/// none.
#[test]
fn the_built_dash_draws_the_plan_that_stood_at_each_moment_of_a_run() {
    let first = json!({
        "units": ["plan", "plan-critique", "a", "b", "c", "checkin"],
        "planning": ["plan", "plan-critique"],
        "needs": {"plan-critique": ["plan"], "a": ["plan-critique"], "b": ["plan-critique"],
            "c": ["a", "b"], "checkin": ["a", "b", "c"]},
    });
    let second = json!({
        "units": ["plan", "plan-critique", "b", "c", "d", "checkin"],
        "planning": ["plan", "plan-critique"],
        "needs": {"c": ["b"], "d": ["b", "c"], "checkin": ["b", "c", "d"]},
    });
    let records = vec![
        ev_value(TYPE_DAG_RECORDED, first),
        of_unit(TYPE_UNIT_INTEGRATED, "plan"),
        of_unit(TYPE_UNIT_INTEGRATED, "plan-critique"),
        ev_value(TYPE_DAG_RECORDED, second),
    ];
    let opening = "const replanned = SNAPSHOT.events.pop(); \
        SNAPSHOT.head = SNAPSHOT.events[SNAPSHOT.events.length - 1].position;";
    let drive = r#"
        const FIRST = { size: size(2, 2), boxes: [["a", 0, 0], ["b", 0, 1], ["c", 1, 0]], arrows: [["b", "c"], ["a", "c"]] };
        const SECOND = { size: size(3, 1), boxes: [["b", 0, 0], ["c", 1, 0], ["d", 2, 0]], arrows: [["b", "d"], ["b", "c"], ["c", "d"]] };
        const stands = function(words, graph, when){ same([said(), drawn()], [words, graph], when); };
        stands([], FIRST, "live");
        source.on.event({ data: JSON.stringify(replanned) });
        stands([], SECOND, "planned again");
        const planned = SNAPSHOT.events.findIndex(function(e){ return e.type === "DagRecorded"; });
        // (the record the slider is at, counted from the first plan's, the words, the graph)
        for (const [from, words, graph] of [[2, [], FIRST], [1, [MAKING], FIRST], [0, [MAKING], FIRST], [-1, [NO_PLAN], null]]) {
          slide(SNAPSHOT.events[planned + from].position); stands(words, graph, "stepped back to " + from); }
        same(SNAPSHOT.events[0].type, "RunStarted", "the first record sent");
        slide(SNAPSHOT.events[0].position - 1); stands([NOT_STARTED], null, "before the run");
        key("End"); stands([], SECOND, "live again");
        "#;
    let claim = "the built dash draws the plan that stood";
    over_the_built_dash(records, opening, drive, claim);
}

/// EACH BOX OF A RUN ON THE RECORD SAYS HOW ITS PIECE STANDS (spec 326), given a piece whose landing a
/// later review took back, one rebuilt after its adjudicator's reject, one landed from an earlier run, one
/// ready and one that waits, WHEN its console is open on the Plan, THEN the built dash's page says each, by
/// the core it serves: the records it sends carry the contradiction, the adjudicator's answer and each
/// landing's commit that the box is read from; AND stepped back before the landing was taken back, the piece
/// stands landed at its commit.
#[test]
fn the_built_dash_says_how_each_piece_stands() {
    let plan = json!({
        "units": ["plan", "a", "b", "c", "d", "e"],
        "planning": ["plan"],
        "needs": {"e": ["a", "c", "d"]},
    });
    let judge = "b/adjudicator#0";
    let landed_before = json!({
        "id": "c", "commit": REVIEW_ONLY_NO_ARTIFACT,
        "landed_from": {"unit": "c", "run": "r0", "spec": "specs/x.md", "commit": "fedcba9876"},
    });
    let records = vec![
        ev_value(TYPE_DAG_RECORDED, plan),
        of_unit(TYPE_UNIT_INTEGRATED, "plan"),
        of_unit(TYPE_UNIT_STARTED, "a"),
        of_unit(TYPE_UNIT_STARTED, "b"),
        requested_spawn(judge),
        SpawnResult::ok(judge, "done").to_event().unwrap(),
        failed("b", 0),
        unit_status("b", "green"),
        ev_value(TYPE_UNIT_INTEGRATED, landed_before),
        ev_value(
            TYPE_UNIT_INTEGRATED,
            json!({"id": "a", "commit": "0123456789"}),
        ),
        failed("a", 0).with_meta(META_CONTRADICTION, "the list is empty"),
    ];
    let drive = r#"
        const stands = function(){ return boxes().map(function(box){
          return [box.kids[1].textContent, box.className, box.getAttribute("aria-label")]; }); };
        // The boxes of b to e, the last of which waits for what is given.
        const rest = function(on){ return [
          ["building · 1 reject", "piece is-building", "b; building (attempt 2); 1 reject"],
          ["integrated · fedcba9", "piece is-integrated", "c; integrated; commit fedcba9"],
          ["not started · ready to build", "piece is-not-started", "d; not started; ready to build"],
          ["not started · waits for " + on, "piece is-not-started",
            "e; not started; waits for " + on + "; needs a, c, d"],
        ]; };
        const TAKEN_BACK = [["reject-recurrence · 1 reject", "piece is-reject-recurrence",
          "a; reject-recurrence #1/2 (reject); 1 reject"]].concat(rest("a, d"));
        const LANDED = [["integrated · 0123456", "piece is-integrated", "a; integrated; commit 0123456"]]
          .concat(rest("d"));
        same(stands(), TAKEN_BACK, "live");
        slide(SNAPSHOT.events[SNAPSHOT.events.length - 2].position);
        same(stands(), LANDED, "before its landing was taken back");
        key("End"); same(stands(), TAKEN_BACK, "live again");
        "#;
    let claim = "the built dash says how each piece stands";
    over_the_built_dash(records, "", drive, claim);
}

/// THE LONGEST CHAIN OF A RUN ON THE RECORD (spec 326), given pieces in two lines of need, one whose first
/// piece landed and whose last was rejected once and then ended with its work unmerged, WHEN its console is
/// open on the Plan, THEN the built dash's page names and marks, by the core it serves, the other line, since
/// a piece that never lands is not still to land: the attempt its end was marked at reaches the core; AND
/// stepped back, the chain that was then the longest; and no line before there is a plan.
#[test]
fn the_built_dash_marks_the_chain_that_was_still_to_land_at_each_moment() {
    let plan = json!({
        "units": ["a", "b", "c", "d", "e"],
        "needs": {"b": ["a"], "c": ["b"], "e": ["d"]},
    });
    let records = vec![
        ev_value(TYPE_DAG_RECORDED, plan),
        of_unit(TYPE_UNIT_INTEGRATED, "a"),
        failed("c", 0),
        ended_unmerged("c", 1),
    ];
    let drive = r#"
        const line = function(pieces){ return "The longest chain still to land is " + pieces + "."; };
        const AT_THE_HEAD = [line("2 pieces: d, e"), [["d", "e"]]];
        const BEFORE_IT_ENDED = [line("2 pieces: b, c"), [["b", "c"]]];
        same(chained(), AT_THE_HEAD, "live");
        const planned = SNAPSHOT.events.findIndex(function(e){ return e.type === "DagRecorded"; });
        // (the record the slider is at, counted from the plan's, the line and the arrows marked)
        for (const [from, stands] of [[2, BEFORE_IT_ENDED], [1, BEFORE_IT_ENDED],
            [0, [line("3 pieces: a, b, c"), [["a", "b"], ["b", "c"]]]]]) {
          slide(SNAPSHOT.events[planned + from].position); same(chained(), stands, "stepped back to " + from); }
        slide(SNAPSHOT.events[planned - 1].position);
        same([at("planChain").hidden, drawn()], [true, null], "before the plan");
        key("End"); same(chained(), AT_THE_HEAD, "live again");
        "#;
    let claim = "the built dash marks the chain that was still to land";
    over_the_built_dash(records, "", drive, claim);
}

/// HOW EACH GATE LAST ENDED, OF A RUN ON THE RECORD (spec 326), given a piece whose own gate passed and one
/// whose gate failed on the merged tree after it passed, a proposal that adds a gate the plan leaves to the
/// run's end, and no recorded workflow, WHEN its console is open on the Plan, THEN the built dash's page
/// says each in its cell, by the core it serves, with the records it sends: the proposal, the plan's gates
/// at the run's end and each verdict under its key; AND stepped back before the last verdict, as it stood.
#[test]
fn the_built_dash_says_how_each_gate_last_ended_for_each_piece() {
    let plan = json!({"units": ["plan", "a", "b"], "planning": ["plan"], "deferred": ["late"]});
    let proposal = json!({"id": "a", "criterion": "x", "gates": ["ok", "late"]});
    let ran = |key: &str, pass: bool| gate_record(key, json!({"gate": "ok", "pass": pass}));
    let records = vec![
        ev_value(TYPE_UNIT_PROPOSED, proposal),
        ev_value(TYPE_DAG_RECORDED, plan),
        of_unit(TYPE_UNIT_INTEGRATED, "plan"),
        ran("a/gate:ok#0", true),
        ran("b/gate:ok#0", true),
        ran("b/postmerge-gate:ok#0", false),
    ];
    let drive = over_the_gates(
        r#"
        const AT_THE_END = ["at the run's end"];
        const of = function(b){ return [["Piece", "late", "ok"],
          [["a"], AT_THE_END, ["✓ passed"]], [["b"], AT_THE_END, b]]; };
        const LIVE = of(["✗ failed", "on the merged tree"]);
        same([gatesSaid()[0], table()], [UNRECORDED, LIVE], "live");
        slide(SNAPSHOT.events[SNAPSHOT.events.length - 2].position);
        same(table(), of(["✓ passed"]), "before the last verdict");
        key("End"); same(table(), LIVE, "live again");
        "#,
    );
    let claim = "the built dash says how each gate last ended for each piece";
    over_the_built_dash(records, "", &drive, claim);
}

/// The workflow a run is driven by whose pieces are gated by, in this order, one gate that is red until a file
/// is there, one the plan leaves to the run's end and one of the piece's own diff, with one that no stage names.
const GATED: &str = r#"defaults:
  grounder: nop
  max_retries: 3
gates:
  tests: { run: "test -e fixed.txt", kind: core }
  late: { run: "true", kind: deferred }
  fmt: { run: "true", kind: core, post_merge: false }
  extra: { run: "true", kind: core }
stages:
  plan:
    agent: planner
    produces: dag
  implement:
    needs: [plan]
    agent: worker
    strategy: fan-out
    gates: [tests, late, fmt]
    on_pass: merge
    review: { adjudicator: judge }
"#;

/// HOW EACH GATE LAST ENDED, OF A RUN RIGGER DROVE (spec 326): given a piece whose gate is red at its first
/// attempt and green at its second, one that needs it and whose proposal adds a gate, and a project whose
/// workflow was changed since, WHEN the run's console is open on the Plan, THEN the gates the run's own
/// workflow declares stand in the order it declares them, before the proposal's, and each cell says what the
/// driver recorded under its own keys: a pass on the merged tree; the piece's own pass where the gate is
/// skipped on the merged tree; that the gate is left to the run's end; or that it is not declared for the
/// piece; AND stepped back to the first attempt's failure, that the gate failed at that attempt.
#[test]
fn the_built_dash_says_how_each_gate_of_a_run_rigger_drove_last_ended() {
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
    let [alpha, beta] = criteria;
    let text = format!("# Views\n\n## Done when\n\n- [ ] {alpha}\n- [ ] {beta}\n");
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_spec_project(root, &agents, GATED, "specs/views.md", &text);
    commit_definitions(root);
    let propose = |id: &str, criterion: &str, needs: &[&str], gates: &[&str]| {
        emit_unit_proposed(&json!({
            "id": id, "agent": "worker", "criterion": criterion, "needs": needs, "gates": gates,
        }))
    };
    let arms = format!(
        r#"  *"Do the unit."*)
    case "$RIGGER_SPAWN" in
      plan/implementer#0)
{alpha}{beta}    echo '{done}' ;;
      u-alpha/implementer#1) echo mended > fixed.txt; echo '{done}' ;;
      */implementer#0) echo drawn > "${{RIGGER_SPAWN%%/*}}.txt"; echo '{done}' ;;
      */adjudicator#*) echo '{{"verdict":"approve"}}' ;;
      *) exit 1 ;;
    esac
    ;;
"#,
        alpha = propose("u-alpha", alpha, &[], &[]),
        beta = propose("u-beta", beta, &["u-alpha"], &["extra"]),
        done = handed_over("done"),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) = run_on_arms_beside(
        root,
        &["run", "specs/views.md"],
        scratch.path(),
        &arms,
        |_| {},
    );
    assert!(ok, "the run ends well; stderr:\n{err}\nstdout:\n{out}");
    std::fs::write(rigger_file(root, "workflow.yml"), WORKFLOW).unwrap();

    let drive = over_the_gates(
        r#"
        const COLUMNS = ["Piece", "tests", "late", "fmt", "extra"], AT_THE_END = ["at the run's end"];
        const PASSED = ["✓ passed"], MERGED = ["✓ passed", "on the merged tree"];
        const ENDED = [COLUMNS, [["u-alpha"], MERGED, AT_THE_END, PASSED, ["not declared"]],
          [["u-beta"], MERGED, AT_THE_END, PASSED, MERGED]];
        same([gatesSaid(), table()], [[NOT_RUN], ENDED], "the whole run");
        const failed = SNAPSHOT.events.filter(function(e){ return e.type === "UnitFailed"; });
        same(failed.map(function(e){ return e.data.id; }), ["u-alpha"], "the one failure");
        slide(failed[0].position);
        same([gatesSaid(), table()], [[NOT_RUN], [COLUMNS,
          [["u-alpha"], ["✗ failed", "attempt 1"], AT_THE_END, ["✓ passed", "attempt 1"], ["not declared"]],
          [["u-beta"], ["not run"], AT_THE_END, ["not run"], ["not run"]]]], "at the red gate's end");
        key("End"); same(table(), ENDED, "the whole run again");
        "#,
    );
    let claim = "the built dash says how each gate of a driven run last ended";
    over_the_dash_of(root, "", &drive, claim);
}

/// THE GRAPH AND THE TABLE ARE SCROLLED BY THE KEYBOARD: each can be reached with it, and the two keys that
/// scroll it sideways are kept from the page, which would step the run by them; every other key goes on to the
/// page.
#[test]
fn the_keys_that_scroll_the_graph_or_the_table_do_not_step_the_run() {
    let drive = over_the_plan(
        r#"
        await settle();
        for (const id of ["planGraph", "planGatesTable"]) {
          const reaches = function(key){ let on = true;
            at(id).fire("keydown", { key: key, stopPropagation: function(){ on = false; } }); return on; };
          same(["ArrowLeft", "ArrowRight", "End", " ", "5"].map(reaches), [false, false, true, true, true], id + ": what reaches the page");
        }
        "#,
    );
    let claim = "the keys that scroll the graph and the table are their own";
    drive_page("#/plan", "UTC", true, &drive, claim);
}
