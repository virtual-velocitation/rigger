//! Periphery tests for spec 323, what the Briefing draws of a run's brief. The served page's own script is
//! run under node, over the stand-in browser of `console_page`, and handed what the dash answers the
//! brief's route about a run of hand-built records: each block of the brief with its entries and their
//! order, on an opened run and, of the clone's current run, above the two lists; the blocks left out of a
//! run with nothing to show in them; what its last block says of each state; what is said where a part or
//! the whole cannot be read, or the archive may hold more; how the clone's current run is handed over,
//! from the matter the stream sends or the lines the dash answers of its state; and when the page asks for it. And the page is
//! opened on a dash the built binary serves, over the core that dash serves, and handed the brief that dash
//! answers of a run the built `rigger` drove, for the tokens its sessions reported (spec 324).
//!
//! NOT OWNED HERE: what the brief's route answers of a run (`console_brief_periphery`), the words of each
//! entry of what is next, which the console's rail draws too (`console_next_periphery`), and what a saved
//! copy shows (`console_saved_copy_periphery`, `console_saved_understanding_periphery`).

use crate::console_brief_periphery::{
    account, answered, began, began_for, closing, deciding, done, escalated, held, landed,
    landed_at, our_start, plan, planned, replaced, sent_back, start, swept, token_runs, verdict,
    whole_brief_of, worked, Records, BRIEF, FROM, LIST_WORDS, OURS, RUN, SHORT,
};
use crate::console_page::{
    dash_over, drive_page, drive_this_page, file_in, json_at, over_the_served_core,
};

use crate::common::cli::{
    judge_reports, judged_project, read_run_events, ready_to_merge, rigger_file, run_on_arms,
    run_rigger_ok, seed_on_the_run, started_run, status_offers, temp_store_project,
};
use crate::common::fixtures::{ev, ev_value, requested_spawn};
use crate::common::served::http_probe;
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::ledger::{
    short_run_id, HandOver, ReleaseReady, TYPE_DAG_RECORDED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
};
use rigger::matters::{About, Kind, Matter, MERGED_IN_ALTERED_FORM};
use rigger::retention::EPISODE_ARCHIVE;
use rigger::run::list::Archive;
use rigger::run::{RunStarted, META_RUN_ID};
use serde_json::{json, Value};

/// The address of [`RUN`], opened.
fn opened() -> String {
    format!("#/brief/{RUN}")
}

/// `drive` with what these tests read of the page: `briefs`, the requests for a run's brief; `answer`,
/// which answers the last of them; `at`, the time `n` seconds past [`FROM`] in the reader's own zone;
/// `drawn`, each block of the brief as its name and its rows, a row being its kind and the facts it holds,
/// each what stands in an element of its own among the words, or the kind of a part of the line that has
/// one, the line at hand with a `>` after them, and
/// a line of no kind its words; `draws`, which fails unless the brief is just `blocks`; and `says`, which
/// fails unless nothing stands in its place but the one sentence that holds `words`, or nothing at all
/// where that is null.
fn over_a_brief(drive: &str) -> String {
    format!(
        r#"
        const briefs = function(){{ return askedRun.filter(function(a){{ return a.url.split("?")[0] === "{BRIEF}"; }}); }};
        const answer = async function(ok, body, status){{ briefs().pop()(ok, body, status); await settle(); }};
        const at = function(n){{ return new Date(({FROM} + n) * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const facts = function(e){{ return /^(mono|said)$/.test(e.className) ? [e.textContent] : e.kids.flatMap(function(kid){{
          const kind = kid.getAttribute("data-kind"); return kind ? [kind] : facts(kid); }}); }};
        const rowsOf = function(e){{
          const kind = e.getAttribute("data-state") || e.getAttribute("data-kind");
          if (kind) return [[kind].concat(facts(e), e.getAttribute("aria-current") === "step" ? [">"] : [])];
          return e.tagName === "LI" ? [[e.textContent]] : e.kids.flatMap(rowsOf); }};
        const drawn = function(){{ return el("runBrief").kids.map(function(block){{
          return [block.getAttribute("data-part")].concat(rowsOf(block)); }}); }};
        const draws = function(blocks, what){{ same(drawn(), blocks, what); }};
        const says = function(words, what){{
          const said = texts(el("runBrief")).filter(Boolean);
          same([said.length, words === null || said[0].includes(words)], [words === null ? 0 : 1, true], what + ": " + said); }};
        {drive}
        "#
    )
}

/// The driver's `told`: the rows of the block of the closing account and of the block of the pieces'.
const TOLD: &str = r#"const told = function(){ return drawn().filter(function(block){
  return block[0] === "closing" || block[0] === "accounts"; }).flatMap(function(block){ return block.slice(1); }); };"#;

/// The brief [`worked`] makes.
fn of_worked() -> Value {
    whole_brief_of(worked(), "", Archive::Read)
}

/// THE BRIEF OF AN OPENED RUN: given a run with a piece that landed at once, one rejected twice and one
/// rejected and then failed on a check, WHEN its address is opened in two zones, THEN its brief stands
/// under what the run is headed by and above its account, in this order: its spec's name and the moment of
/// its newest record; its id, how long it took, the agents it asked for and its pieces landed of planned;
/// where each piece stands and how many agents are at work, over its closing account and who checked it;
/// what landed, each in one line; each reject with why and how many findings more; the decisions, each with
/// whether the planner or the operator made it, its words whole and what replaced it; what happens next; each piece's account with what it left undone;
/// and what the page is made from. Words of the record that hold markup show as text.
#[test]
fn an_opened_run_shows_its_brief_above_its_account() {
    let mut marked = of_worked();
    marked["decisions"]["entries"][1]["words"] = json!("<b>A table</b>, not a list.");
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let drive = over_a_brief(&format!(
            r##"
            await settle(); says(null, "before the answer");
            same(briefs().map(function(a){{ return a.url; }}), ["{BRIEF}?id={RUN}"], "asked for by the run's id");
            await answer(true, {marked});
            draws([
              ["headline", ["headline", "9-views", at(73)]],
              ["figures", ["run", "{SHORT}"], ["elapsed", "1 minute 13 seconds"], ["spawns", "0"], ["tokens-unrecorded"],
                ["landed", "3", "3"]],
              ["summary", ["piece", "a", "integrated", "1"], ["piece", "b", "integrated", "3"], ["piece", "c", "integrated", "3"],
                ["at-work", "0"]],
              ["closing", ["written", "adjudicator", "Every view is drawn.", "What was asked.", "All of it.", "Nothing."]],
              ["landed", ["landed", "a", "a is drawn.", at(50), "c-a", "0"],
                ["landed", "c", "c is drawn.", at(60), "c-c", "1", "left-undone"], ["landed", "b", "b is drawn.", at(61), "c-b", "2"]],
              ["rejected", ["reject", "critique", "1", "no piece draws the list"], ["reject", "b", "1", "the list is empty", "1"],
                ["reject", "c", "1", "the view is blank"], ["reject", "b", "2", "the count is still off"]],
              ["decisions", ["decision", "d-list", "planner", {words}, "d-table"],
                ["decision", "d-table", "operator", "<b>A table</b>, not a list."]],
              ["next", ["done"]],
              ["accounts", ["account", "a", "a is drawn."], ["account", "c", "c is drawn.", "the legend"],
                ["account", "b", "b is drawn."]],
              ["footer"],
            ], "the brief");
            const order = ["openHeading", "runBrief", "lists", "openAccount"].map(function(id){{ return __ALL.indexOf(el(id)); }});
            same(order, order.slice().sort(function(a, b){{ return a - b; }}), "where it stands");
            same([el("openTop"), el("open"), el("lists")].map(function(e){{ return e.hidden; }}), [false, false, true], "with the run");
            "##,
            words = json!(LIST_WORDS),
        ));
        let claim = format!("an opened run shows its brief as {tz} reads it");
        drive_page(&opened(), tz, true, &drive, &claim);
    }
}

/// A PIECE NOT LANDED KEEPS ITS ACCOUNT: given a run with a piece that landed and one that has not, each
/// with an account, WHEN its brief is drawn, THEN the account of each stands whole after what happens next,
/// with what it left undone, and the landed ones alone have a line among what landed; AND an account whose
/// words for what was not done are blank says nothing of it, on its piece's line or in the account.
#[test]
fn a_piece_not_landed_keeps_its_account() {
    let records = planned(vec![
        (40, account("a", "")),
        (41, account("b", "the legend")),
        (42, landed("a")),
        (43, account("c", " \n")),
        (44, landed("c")),
    ]);
    let brief = whole_brief_of(records, "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().slice(-3).map(function(block){{ return block[0]; }}), ["next", "accounts", "footer"], "after what happens next");
        same(drawn().find(function(block){{ return block[0] === "accounts"; }}),
          ["accounts", ["account", "a", "a is drawn."], ["account", "b", "b is drawn.", "the legend"],
            ["account", "c", "c is drawn."]], "each whole");
        same(drawn().find(function(block){{ return block[0] === "landed"; }}),
          ["landed", ["landed", "a", "a is drawn.", at(42), "0"], ["landed", "c", "c is drawn.", at(44), "0"]],
          "what landed");"#
    ));
    let claim = "a piece not landed keeps its account";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// WHAT WAS ASKED IS TOLD APART FROM WHAT WAS DONE: given landed pieces with an account, with a criterion
/// and no account, and with neither, WHEN the brief is drawn, THEN the line of the second holds the first
/// sentence of its criterion and is of another kind than an account's line, and that of the third holds its
/// other facts alone.
#[test]
fn a_landed_piece_with_no_account_is_told_by_what_was_asked() {
    let records = planned(vec![
        (40, began_for("b", "The beta view is drawn. As drawn.")),
        (41, account("a", "")),
        (42, landed("a")),
        (43, landed_at("b", "0123456789")),
        (44, landed("c")),
    ]);
    let brief = whole_brief_of(records, "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().find(function(block){{ return block[0] === "landed"; }}), ["landed",
          ["landed", "a", "a is drawn.", at(42), "0"],
          ["landed-asked", "b", "The beta view is drawn.", at(43), "0123456", "0"],
          ["landed", "c", at(44), "0"]], "what landed");"#
    ));
    let claim = "a landed piece with no account";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// EACH FIGURE IS ITS OWN: given a run with one of its three pieces landed, which asked for three agents of
/// whom one is at work, WHEN its brief is drawn, THEN the line of figures says the agents asked for and the
/// pieces landed of planned, and the summary under it the one at work.
#[test]
fn each_figure_of_the_brief_is_told_apart_from_the_others() {
    let records = planned(vec![
        (40, began("a")),
        (41, requested_spawn("a/implementer#0")),
        (42, answered("a/implementer#0")),
        (43, requested_spawn("a/adjudicator#0")),
        (44, answered("a/adjudicator#0")),
        (45, landed("a")),
        (46, began("b")),
        (47, requested_spawn("b/implementer#0")),
    ]);
    let brief = whole_brief_of(records, "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().slice(1, 3), [
          ["figures", ["run", "{SHORT}"], ["elapsed", "47 seconds"], ["spawns", "3"], ["tokens-unrecorded"], ["landed", "1", "3"]],
          ["summary", ["piece", "a", "integrated", "1"], ["piece", "b", "building (attempt 1)", "1"], ["piece", "c", "not started"],
            ["at-work", "1"]]], "the figures");"#
    ));
    drive_page(&opened(), "UTC", true, &drive, "each figure is told apart");
}

/// THE LINE OF FIGURES SAYS WHAT THE AGENTS SPENT IN TOKENS (spec 324): given a run whose agents' results
/// report their usage, some of them, each of them or none, WHEN its brief is drawn, THEN the line says the
/// sum, that it is at least that and from how many of the agents that ended where some gave no figure, and
/// that none was recorded where none did.
#[test]
fn the_line_of_figures_says_what_the_agents_spent_in_tokens() {
    let rows = [
        json!(["tokens-at-least", "1k", "3", "4"]),
        json!(["tokens", "1k"]),
        json!(["tokens-unrecorded"]),
        json!(["tokens", "0"]),
    ];
    for ((case, records, _), row) in token_runs().into_iter().zip(rows) {
        let brief = whole_brief_of(records, "", Archive::Read);
        let drive = over_a_brief(&format!(
            r#"await settle(); await answer(true, {brief});
            same(drawn()[1][4], {row}, "the tokens");"#
        ));
        drive_page(&opened(), "UTC", true, &drive, case);
    }
}

/// A COUNT OF TOKENS IN SHORT: whole thousands, never more than were counted, and the count itself under one.
#[test]
fn the_line_of_figures_gives_the_tokens_in_thousands() {
    let (_, records, _) = token_runs().into_iter().next().expect("a run");
    let mut brief = whole_brief_of(records, "", Archive::Read);
    for (sum, short) in [
        (999, "999"),
        (1_000, "1k"),
        (1_999, "1k"),
        (104_459_877, "104459k"),
    ] {
        brief["tokens"] = json!({"sum": sum, "reported": 1, "results": 1});
        let drive = over_a_brief(&format!(
            r#"await settle(); await answer(true, {brief});
            same(drawn()[1][4], ["tokens", "{short}"], "the tokens");"#
        ));
        drive_page(&opened(), "UTC", true, &drive, short);
    }
}

/// THE TOKENS OF A RUN RIGGER DROVE (spec 324): given a run of the built `rigger` in which one session ends
/// with no result of its own, the next names no count, which the host records as zeros, and the judge's
/// reports each of its four counts as Claude Code names them, WHEN its Briefing draws the brief the built
/// dash answers, THEN the line of figures says the sum is at least those four, from how many of the agents
/// that ended; and it says the same once a later run of its clone started and `rigger reset --runs` moved
/// the run's mechanics to the archive, and with that archive gone, since no result of an agent goes there.
#[test]
fn the_line_of_figures_says_the_tokens_of_a_run_rigger_drove() {
    let dir = judged_project();
    let root = dir.path();
    let judged = judge_reports();
    let arms = format!(
        r#"  *"Do the unit."*)
    [ "$RIGGER_SPAWN" = a/implementer#0 ] && exit 1
    echo work > work.txt ;;
  *"Rule on it."*)
{judged}"#
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the run ends well; stderr:\n{err}\nstdout:\n{out}");
    let start = read_run_events(root).swap_remove(0);
    let id = start.decode::<RunStarted>().unwrap().run;

    let state = tempfile::tempdir().unwrap();
    let brief = || {
        let (_dash, served) = dash_over(root, state.path());
        json_at(&served, &format!("{BRIEF}?id={id}"))
    };
    let draws = |brief: &Value, case: &str| {
        let drive = over_a_brief(&format!(
            r#"await settle(); await answer(true, {brief});
            const figures = drawn().find(function(block){{ return block[0] === "figures"; }}).slice(1);
            same(figures.filter(function(row){{ return row[0].startsWith("tokens"); }}),
              [["tokens-at-least", "4k", "2", "3"]], "the tokens");"#
        ));
        drive_page(&opened(), "UTC", true, &drive, case);
    };
    let driven = brief();
    draws(&driven, "the clone's current run");

    // A later run of the same clone, whose newest run a reset keeps.
    let mut later = started_run("later", "");
    later.meta = start.meta;
    (later.meta).insert(META_RUN_ID.to_string(), "later".to_string());
    seed_on_the_run(root, later);
    run_rigger_ok(root, &["reset", "--runs"]);
    let archive = rigger_file(root, EPISODE_ARCHIVE);
    for stands in ["read", "absent"] {
        let brief = brief();
        let case = format!("an earlier run, its archive {stands}");
        assert_eq!(
            brief["archive"],
            json!({"state": stands}),
            "premise: {case}"
        );
        assert_eq!(brief["tokens"], driven["tokens"], "{case}");
        draws(&brief, &case);
        if stands == "read" {
            std::fs::remove_file(&archive).unwrap();
        }
    }
}

/// What the page draws of `brief`, but for its headline, its figures and its footer, is `blocks`, of the
/// run opened by its address.
fn assert_draws(brief: &Value, blocks: &Value, case: &str) {
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().filter(function(block){{ return !/^(headline|figures|footer)$/.test(block[0]); }}), {blocks}, "the blocks");"#
    ));
    drive_page(&opened(), "UTC", true, &drive, case);
}

/// The block that says where the run's pieces stand: each of `clauses`, a unit, its state and its attempt
/// where it has one, then that `at_work` agents are at work.
fn summary(clauses: &[&[&str]], at_work: &str) -> Value {
    let clause = |facts: &&[&str]| json!([&["piece"], *facts].concat());
    let clauses = clauses.iter().map(clause);
    let rows = clauses.chain([json!(["at-work", at_work])]);
    json!([vec![json!("summary")], rows.collect()].concat())
}

const A_NOT_STARTED: [&[&str]; 3] = [
    &["a", "not started"],
    &["b", "not started"],
    &["c", "not started"],
];

/// WHAT HAPPENS NEXT ALWAYS STANDS, and a block with nothing to show does not: given a run of which
/// nothing came yet, one held, one whose plan is being made, one no clone goes on with, held or not, one
/// with nothing to come and no state, and one replaced after it was done, WHEN its brief is drawn, THEN no
/// block of what landed, what was rejected or what was decided stands, and the last says what is next, the
/// state that holds ahead of it, or where each unit is.
#[test]
fn what_happens_next_stands_where_nothing_else_does() {
    let not_yet = json!(["closing", ["not-yet"]]);
    let to_come = [
        json!(["ready-to-build", "a", ">"]),
        json!(["ready-to-build", "b"]),
        json!(["waits", "c", "a", "b"]),
        json!(["once-every-piece-lands", "checkin", "0", "3"]),
    ];
    let next = |rows: &[Value]| json!([&[json!("next")], rows].concat());
    let held_ahead = [&[json!(["held", "operator"])], &to_come[..]].concat();
    let making = vec![
        (0, our_start()),
        (5, began("plan")),
        (6, requested_spawn("plan/implementer#0")),
        (10, plan()),
    ];
    let over = vec![
        (0, our_start()),
        (10, ev_value(TYPE_DAG_RECORDED, json!({"units": ["a"]}))),
        (20, began("a")),
        (30, escalated("a")),
    ];
    let nobodys = json!(["no-clones-current"]);
    let not_started = summary(&A_NOT_STARTED, "0");
    // (the case, the run's records, its blocks)
    let rows: Vec<(&str, Records, Value)> = vec![
        (
            "nothing came yet",
            planned(vec![]),
            json!([not_started, not_yet, next(&to_come)]),
        ),
        (
            "held",
            planned(vec![(40, held())]),
            json!([not_started, not_yet, next(&held_ahead)]),
        ),
        (
            "its plan being made",
            making,
            json!([
                [
                    "summary",
                    ["planning", "plan", "building (attempt 1)", "1"],
                    ["planning", "critique", "not started"],
                    ["at-work", "1"]
                ],
                not_yet,
                next(&[
                    json!(["at-work", "implementer", "plan", "1", ">"]),
                    json!(["waits", "critique", "plan"]),
                    json!(["once-every-piece-lands", "checkin"]),
                ]),
            ]),
        ),
        (
            "its one unit handed back",
            over,
            json!([
                summary(&[&["a", "escalated (awaiting a human)", "1"]], "0"),
                json!(["closing", ["not-written"]]),
                next(&[json!(["a: escalated (awaiting a human)"])]),
            ]),
        ),
        (
            "no clone goes on with it",
            replaced(planned(vec![])),
            json!([not_started, not_yet, next(std::slice::from_ref(&nobodys))]),
        ),
        (
            "held, and no clone goes on with it",
            replaced(planned(vec![(40, held())])),
            json!([
                not_started,
                not_yet,
                next(&[nobodys, json!(["held", "operator"])])
            ]),
        ),
    ];
    for (case, records, blocks) in rows {
        assert_draws(&whole_brief_of(records, "", Archive::Read), &blocks, case);
    }
    let after_it_was_done = whole_brief_of(replaced(done()), "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {after_it_was_done});
        same(drawn().slice(-2), [["next", ["done"]], ["footer"]], "the last block");"#
    ));
    let claim = "a done run with a later one says that it is done and no more";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// WHAT IS SAID OF THE CLOSING ACCOUNT AND OF EACH REJECT: given a run whose closing account is at each
/// place one can be, and one with a reject with no reason, one with one and one with further findings beside
/// an attempt failed for another cause, WHEN its brief is drawn, THEN each place has its own words, with who
/// checked the account or refused it or that nobody did, and each reject has one line: its piece, its
/// attempt, why where anything says, and how many findings more where there are more.
#[test]
fn each_form_of_an_account_and_of_a_failure_is_told() {
    let accounts = |closing: Value, accounts: Value| {
        let mut brief = of_worked();
        brief["closing"] = closing;
        brief["accounts"] = accounts;
        brief
    };
    let none = || json!({"entries": [], "unread": 0});
    let written = |checked: Value| {
        let mut closing = of_worked()["closing"].clone();
        closing["checked"] = checked;
        closing
    };
    let told = |checked: &[&str]| {
        let words = [
            "Every view is drawn.",
            "What was asked.",
            "All of it.",
            "Nothing.",
        ];
        json!([&["written"], checked, &words[..]].concat())
    };
    let one_piece = json!({
        "state": "one-piece", "account": {"unit": "a", "summary": "s", "not_done": ""},
        "checked": {"by": "judge"},
    });
    // (the closing account, the pieces' accounts, the rows of the two blocks that tell them)
    let rows = [
        (
            json!({"state": "not-recorded"}),
            Value::Null,
            json!([["not-recorded"]]),
        ),
        (json!({"state": "not-yet"}), none(), json!([["not-yet"]])),
        (
            json!({"state": "not-written"}),
            none(),
            json!([["not-written"]]),
        ),
        (
            json!({"state": "cannot-tell"}),
            none(),
            json!([["cannot-tell"]]),
        ),
        (one_piece, none(), json!([["one-piece", "a", "judge"]])),
        (written(json!("nobody")), none(), json!([told(&[])])),
        (
            written(json!({"by": "judge"})),
            none(),
            json!([told(&["judge"])]),
        ),
        (
            written(json!({"refused-by": "judge"})),
            none(),
            json!([told(&["judge"])]),
        ),
        (
            json!({"state": "not-yet"}),
            json!({"entries": [{"unit": "a", "summary": "s", "not_done": ""}], "unread": 2}),
            json!([["not-yet"], ["unread", "2"], ["account", "a", "s"]]),
        ),
    ];
    let steps: Vec<String> = (rows.into_iter())
        .map(|(closing, pieces, block)| {
            let brief = accounts(closing, pieces);
            format!(
                r#"await answer(true, {brief});
                same(told(), {block}, "told");
                words.add(texts(el("runBrief").kids.find(function(block){{ return block.getAttribute("data-part") === "closing"; }}).kids[0]).join(""));
                push("DecisionMade"); await settle();"#
            )
        })
        .collect();
    let drive = over_a_brief(&format!(
        r#"const words = new Set(); {TOLD} await settle(); {}
        same(words.size, 8, "each place has words of its own");"#,
        steps.join("\n")
    ));
    let claim = "each place a closing account can be is told";
    drive_page(&opened(), "UTC", true, &drive, claim);

    let reject = |unit: &str, attempt: u32, findings: &[&str]| {
        let rest = json!({"review_reason": verdict("", findings)});
        sent_back(unit, attempt, "reject", rest)
    };
    let records = planned(vec![
        (40, reject("b", 0, &[])),
        (41, sent_back("b", 1, "gate:test", json!({}))),
        (42, reject("b", 2, &["<b>The list</b> is empty. So."])),
        (43, reject("c", 0, &["The list is empty.", "No.", "Nor."])),
    ]);
    let brief = whole_brief_of(records, "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().find(function(block){{ return block[0] === "rejected"; }}), ["rejected",
          ["reject", "b", "1"], ["reject", "b", "3", "<b>The list</b> is empty."],
          ["reject", "c", "1", "The list is empty.", "2"]], "each reject");"#
    ));
    let claim = "each form of a reject is told";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// A PART THAT CANNOT BE READ SAYS SO IN ITS PLACE, and the rest goes on: given a run with a record of each
/// part that does not decode, one of neither a plan nor a workflow on record, WHEN its brief is drawn, THEN
/// each such part stands with how many records it lacks, beside what it does hold, and the summary says
/// what the run does not record.
#[test]
fn a_part_that_cannot_be_read_says_so_in_its_place() {
    let garbled = planned(vec![
        (40, ev(TYPE_UNIT_INTEGRATED, "{")),
        (41, ev(TYPE_UNIT_FAILED, "{")),
        (42, ev(TYPE_DECISION_MADE, "{")),
        (43, deciding("d", "")),
    ]);
    let unread = |part: &str| json!([part, ["unread", "1"]]);
    let mut stands = summary(&A_NOT_STARTED, "0");
    stands
        .as_array_mut()
        .unwrap()
        .insert(1, json!(["unread", "2"]));
    let blocks = json!([
        stands,
        ["closing", ["not-yet"]],
        unread("landed"),
        unread("rejected"),
        [
            "decisions",
            ["unread", "1"],
            ["decision", "d", "operator", "d"]
        ],
        [
            "next",
            ["ready-to-build", "a", ">"],
            ["ready-to-build", "b"],
            ["waits", "c", "a", "b"],
            ["once-every-piece-lands", "checkin", "0", "3"]
        ],
        unread("accounts"),
    ]);
    let brief = whole_brief_of(garbled, "", Archive::Read);
    assert_draws(&brief, &blocks, "a record of each part does not decode");

    let bare = vec![(0, start(RUN, OURS, "", "")), (40, landed("a"))];
    let brief = whole_brief_of(bare, "", Archive::Read);
    let drive = over_a_brief(&format!(
        r#"await settle(); await answer(true, {brief});
        same(drawn().slice(0, 3), [["headline", ["headline", at(40)]],
          ["figures", ["run", "{SHORT}"], ["elapsed", "40 seconds"], ["spawns", "0"], ["tokens-unrecorded"]],
          ["summary", ["no-workflow"], ["plan-not-recorded"], ["piece", "a", "integrated", "1"], ["at-work", "0"]]], "what it lacks");"#
    ));
    let claim = "a run of no spec, no plan and no workflow says so";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// WHERE THE ARCHIVE MAY HOLD MORE: given an earlier run whose archive is gone or cannot be read, its
/// requests and its plan moved there, WHEN its brief is drawn, THEN it says what stands of the archive and
/// tells no place of a piece, no count of agents asked for or of pieces landed of planned, and no time it
/// took; the tokens its agents' results report (spec 324), what landed, what was rejected and what was
/// decided, which no archive takes, stand. With the
/// archive read, or for its clone's latest run, all of it is told.
#[test]
fn no_figure_is_told_as_fact_where_the_archive_may_hold_more() {
    let unreadable = || Archive::Unreadable {
        reason: "why <b>not</b>".to_string(),
    };
    let asked = [
        (
            whole_brief_of(replaced(swept(worked())), "", unreadable()),
            "why <b>not</b>",
        ),
        (
            whole_brief_of(replaced(swept(worked())), "", Archive::Absent),
            "episodes.db",
        ),
        (
            whole_brief_of(replaced(worked()), "", Archive::Absent),
            "episodes.db",
        ),
    ];
    for (brief, said) in asked {
        let drive = over_a_brief(&format!(
            r#"await settle(); await answer(true, {brief});
            same(drawn().slice(0, 4), [["headline", ["headline", "9-views", at(73)]], ["archive"],
              ["figures", ["run", "{SHORT}"], ["tokens-unrecorded"]],
              ["summary", ["at-work", "0"]]], "no figure");
            same(el("runBrief").kids[1].textContent.includes({said}), true, "what stands of the archive");
            same(drawn().map(function(block){{ return [block[0], block.length]; }}).slice(4),
              [["closing", 2], ["landed", 4], ["rejected", 5], ["decisions", 3], ["next", 2], ["accounts", 4], ["footer", 1]],
              "the rest stands");"#,
            said = json!(said),
        ));
        drive_page(&opened(), "UTC", true, &drive, "no figure is told as fact");
    }
    let whole = [
        whole_brief_of(replaced(worked()), "", Archive::Read),
        whole_brief_of(worked(), "", unreadable()),
    ];
    for brief in whole {
        let drive = over_a_brief(&format!(
            r#"await settle(); await answer(true, {brief});
            same(drawn().slice(1, 3).map(function(block){{ return [block[0], block.length]; }}), [["figures", 6], ["summary", 5]], "all of it");"#
        ));
        drive_page(&opened(), "UTC", true, &drive, "all of it is told");
    }
}

/// THE CURRENT RUN'S BRIEF STANDS ABOVE THE TWO LISTS: given the clone's current run, WHEN the Briefing is
/// opened with no run in its address, THEN that run is asked for by its whole id once the page has read
/// which it is, and its brief stands above the lists; a run that starts takes its place, the first one's
/// late answer dropped; and opened by its own address, or by another's, that run's brief stands instead.
/// Where no run is recorded the page says so there, where that could not be read it says why, and where a
/// start names no id it says that.
#[test]
fn the_current_runs_brief_stands_above_the_two_lists() {
    let drive = over_a_brief(&format!(
        r##"
        SNAPSHOT.run_id = "{RUN}";
        const urls = function(){{ return briefs().map(function(a){{ return a.url.split("?")[1]; }}); }};
        const BRIEF = {brief}, blocks = function(){{ return drawn().length; }};
        says(null, "before the page has read which run it is"); same(urls(), [], "none is asked for");
        await settle(); same(urls(), ["id={RUN}"], "asked for by its whole id");
        await answer(true, BRIEF);
        same([blocks(), el("lists").hidden, el("open").hidden, el("openTop").hidden], [10, false, true, true], "above the lists");

        push("UnitStarted"); await settle(); same([urls().length, blocks()], [2, 10], "it stands while it is asked for again");
        source.on.event({{ data: JSON.stringify({{ type: "RunStarted", position: 7, data: {{ run: "r/2" }} }}) }}); await settle();
        says(null, "nothing of the first run stands once another started");
        await answer(true, BRIEF); says(null, "nor its late answer"); same(urls().pop(), "id=r%2F2", "the new run is asked for");
        await answer(true, BRIEF); same(blocks(), 10, "and drawn");

        location.hash = "#/brief/r9"; await settle(); says(null, "another run is opened");
        same(urls().pop(), "id=r9", "and asked for"); await answer(true, BRIEF); same(blocks(), 10, "and drawn");
        el("openBack").click(); await settle(); says(null, "back at the lists"); same(urls().pop(), "id=r%2F2", "the current run again");
        "##,
        brief = of_worked(),
    ));
    let claim = "the current run's brief stands above the lists";
    drive_page("#/brief", "UTC", true, &drive, claim);

    // (whether the page loads, what it reads of the run, what stands in the brief's place)
    let cases = [
        (true, "SNAPSHOT.run_id = '';", "o run recorded"),
        (false, "", "could not be read"),
        (
            true,
            r#"CORE.fold_reset = function(){ return { run: { id: "", spec: "s" } }; };"#,
            "names no run id",
        ),
    ];
    for (boots, given, words) in cases {
        let drive = over_a_brief(&format!(
            r#"{given} await settle(); says({words:?}, "in the brief's place"); same(briefs().length, 0, "none is asked for");"#
        ));
        let claim = format!("the Briefing says {words:?}");
        drive_page("#/brief", "UTC", boots, &drive, &claim);
    }
}

/// WHEN THE BRIEF IS ASKED FOR AGAIN, AND WHERE IT FAILS: given an opened run, WHEN any record arrives, an
/// account of its own among them, THEN its brief is asked for again and the new one drawn in place of the
/// one that stood; never behind another view. One that could not be read says why in its own place while
/// the account stands, and an id no run has is said in the heading's place alone.
#[test]
fn the_brief_is_asked_for_again_as_any_record_arrives() {
    let before = planned(vec![(40, began("a")), (41, account("b", ""))]);
    let after = [
        before.clone(),
        vec![(50, account("a", "")), (51, closing())],
    ]
    .concat();
    let [before, after] = [before, after].map(|records| whole_brief_of(records, "", Archive::Read));
    let drive = over_a_brief(&format!(
        r##"
        {TOLD}
        await settle(); await answer(true, {before}); await answer(true, {before});
        same(told(), [["not-yet"], ["account", "b", "b is drawn."]], "one account");
        push("DecisionMade"); await settle(); await answer(true, {after});
        same(told(), [["written", "Every view is drawn.", "What was asked.", "All of it.", "Nothing."],
          ["account", "b", "b is drawn."], ["account", "a", "a is drawn."]], "once the accounts are recorded");
        let n = briefs().length;
        for (const type of ["RunHeld", "SpawnResult", "GateVerdict", "ReviewFinding"]) {{
          push(type); await settle(); same(briefs().length, ++n, type); await answer(true, {after}); }}
        tab("plan"); push("DecisionMade"); await settle(); same(briefs().length, n, "never behind another view");

        location.hash = "{opened}"; await settle(); await answer(false, "the log is <b>no</b> log");
        says("the log is <b>no</b> log", "why, in the brief's place");
        askedRun.filter(function(a){{ return a.url.startsWith("/api/console/run/account?"); }}).pop()(true,
          {{ latest: true, archive: {{ state: "read" }}, asked: {{ kind: "not-recorded" }}, plan: "recorded", unread: 0, pieces: [] }});
        await settle(); same(texts(el("openAccount")).slice(0, 2), ["What was asked", "not recorded"], "the account stands");
        push("UnitStarted"); await settle(); await answer(false, "no run", 404); says(null, "that no run has the id is not said here");
        "##,
        opened = opened(),
    ));
    let claim = "the brief follows the record";
    drive_page(&opened(), "UTC", true, &drive, claim);
}

/// A RUN THE STREAM DID NOT TELL OF: given the current run's brief above the lists, WHEN the dash refuses
/// to go on with the stream and the page reads the run again, THEN the brief is that of the run it then
/// reads, nothing of the first one standing, and where none is recorded any more the page says so there.
#[test]
fn the_brief_follows_the_run_read_again_once_the_stream_was_refused() {
    let drive = over_a_brief(&format!(
        r#"
        const refuse = async function(){{ source.readyState = EventSource.CLOSED; source.onerror(); await settle(); }};
        SNAPSHOT.run_id = "{RUN}"; await settle(); await answer(true, {brief}); same(drawn().length, 10, "the first run's");

        SNAPSHOT.run_id = "r/2"; await refuse();
        same(briefs().pop().url, "{BRIEF}?id=r%2F2", "the run read again is asked for");
        says(null, "nothing of the first run stands"); await answer(true, {brief}); same(drawn().length, 10, "and drawn");

        SNAPSHOT.run_id = ""; const n = briefs().length; await refuse();
        says("o run recorded", "no run is recorded any more"); same(briefs().length, n, "none is asked for");
        "#,
        brief = of_worked(),
    ));
    let claim = "the brief follows the run read again";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// THE BRIEFING OVER THE BUILT DASH: given a project whose clone has a run, WHEN its console is opened at
/// the Briefing over the core the built dash serves, THEN the page asks the dash for that run by the id the
/// run was started under, whole, and draws the brief the dash answers, which names the run as every view
/// prints it; and WHEN a piece's account is recorded, THEN it asks again and draws the account the same dash
/// then answers.
#[test]
fn the_briefing_draws_the_built_dashs_brief_of_the_current_run() {
    let id = "0f6415bb-6f59-4ab0-b72a-10826e6c1277";
    let project = temp_store_project();
    let root = project.path();
    let started = RunStarted {
        run: id.to_string(),
        spec: "specs/9-views.md".to_string(),
        ..RunStarted::default()
    };
    seed_on_the_run(root, started.to_event().unwrap());
    seed_on_the_run(root, landed("a"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let address = format!("{BRIEF}?id={id}");
    let before = json_at(&served, &address);
    seed_on_the_run(root, account("a", "the legend"));
    let after = json_at(&served, &address);
    let drive = over_a_brief(&format!(
        r#"Object.assign(SNAPSHOT, {snapshot});
        {}"#,
        over_the_served_core(
            state.path(),
            &format!(
                r#"await settle(); same(briefs().pop().url, {address:?}, "the run is asked for whole");
                const told = function(){{ return drawn().filter(function(block){{ return block[0] === "accounts"; }})
                  .flatMap(function(block){{ return block.slice(1); }}); }};
                await answer(true, {before});
                same(drawn()[1][1], ["run", {short:?}], "its id"); same(drawn()[0][1][1], "9-views", "its name");
                same(told(), [], "no account yet"); const n = briefs().length;
                push("DecisionMade"); await settle(); same(briefs().length, n + 1, "asked for again"); await answer(true, {after});
                same(told(), [["account", "a", "a is drawn.", "the legend"]], "the account recorded since");"#,
                short = short_run_id(id),
            )
        ),
        snapshot = json_at(&served, "/api/console/snapshot"),
    ));
    let claim = "the Briefing draws the built dash's brief";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// The frame of the stream that holds `matters`.
fn frame(matters: &[Matter]) -> Value {
    let matters: Vec<Value> = matters.iter().map(Matter::json).collect();
    json!(json!({ "matters": matters }).to_string())
}

/// THE CURRENT RUN'S BRIEF SAYS HOW TO HAND THE WORK OVER: given the clone's current run, WHEN the dash
/// answers a handoff of it and no "ready to merge" matter is streamed, THEN a Release block stands after
/// what happens next, ahead of the pieces' accounts, with the lines `rigger status` prints of it, drawn as they are, and the headline says
/// the run is ready; WHEN the matter is streamed, THEN its commands and its caution stand in their place,
/// though the dash answers no handoff; WHEN neither holds, or another run is open, THEN no such block
/// stands and the headline says no such thing, and of another run the state is not asked for. Both are
/// asked for again as a record arrives or the matters change, and a state that cannot be read says so in
/// the block's place. A run that starts has nothing of the run before's matter handed over as its own.
#[test]
fn the_current_runs_brief_says_how_to_hand_the_work_over() {
    let release = ReleaseReady {
        run_branch: "rigger-run".to_string(),
        base: "main".to_string(),
        integrated_units: 4,
        hand_over: HandOver::Merge,
        pr_command: "git switch main\ngit merge rigger-run".to_string(),
        open_questions: Some(vec!["q-1: which view?".to_string()]),
    };
    let lines = release.lines();
    let state = json!({ "release_ready": release, "release_lines": lines });
    let released: Vec<Value> = lines.iter().map(|line| json!(["release", line])).collect();
    let commands = vec!["git fetch".to_string(), "git merge rigger-run".to_string()];
    let merge = ready_to_merge(&[landed("a")], false, commands);
    let merging = [
        json!(["command", "git fetch"]),
        json!(["command", "git merge rigger-run"]),
        json!(["caution", MERGED_IN_ALTERED_FORM]),
    ];
    let failed_gate = Matter {
        kind: Kind::GateFailed,
        about: About::Gates(vec!["fmt".to_string()]),
        commands: Vec::new(),
        caution: None,
        ..merge.clone()
    };
    let drive = over_a_brief(&format!(
        r##"
        SNAPSHOT.run_id = "{RUN}";
        const BRIEF = {brief}, STATE = {state};
        const handedOver = function(){{ const blocks = drawn(), at = blocks.findIndex(function(b){{ return b[0] === "release"; }});
          return [blocks[0][1][0], at < 0 ? null : blocks[at].slice(1), at < 0 ? null : [blocks[at - 1][0], blocks[at + 1][0]]]; }};
        const NEITHER = ["headline", null, null];
        const is = function(lines, what){{ same(handedOver(), ["ready", lines, ["next", "accounts"]], what); }};
        const state = async function(ok, body, status){{ askedState.pop()(ok, body, status); await settle(); }};
        const tell = async function(data){{ source.on.matters({{ data: data }}); await settle(); }};
        await settle(); same(askedState.length, 1, "asked with the brief"); await answer(true, BRIEF);
        same(handedOver(), NEITHER, "before the state is answered");
        await state(true, STATE); is({released}, "the lines status prints");

        await tell({failed}); is({released}, "a matter of another kind hands nothing over");
        same(askedState.length, 1, "asked again as the matters change"); await state(true, STATE);
        await tell({merge}); is({merging}, "the matter's commands in their place");
        await state(true, {{}}); is({merging}, "with no handoff answered");
        await tell({none}); await state(true, {{}}); same(handedOver(), NEITHER, "with neither");

        push("UnitStarted"); await settle(); same([askedState.length, briefs().length], [1, 2], "asked again with the brief");
        await state(true, STATE); await answer(true, BRIEF); is({released}, "drawn again");
        push("UnitStarted"); await settle(); await state(false, "the log is <b>no</b> log"); await answer(true, BRIEF);
        same(handedOver(), ["headline", [["release-unread", "the log is <b>no</b> log"]], ["next", "accounts"]], "not read");

        await tell({merge}); await state(true, STATE);
        location.hash = "#/brief/r9"; await settle(); await answer(true, BRIEF);
        same([handedOver(), askedState.length], [NEITHER, 0], "another run");
        await tell({none}); await tell({merge}); same([handedOver(), askedState.length], [NEITHER, 0], "nor as matters change");
        location.hash = "#/brief/{RUN}"; await settle(); same(askedState.length, 1, "the current run by its address");
        await answer(true, BRIEF); is({merging}, "handed over there too");

        el("openBack").click(); await settle(); await state(true, STATE); await answer(true, BRIEF);
        is({merging}, "and back above the lists");
        source.on.event({{ data: JSON.stringify({{ type: "RunStarted", position: 7, data: {{ run: "r/2" }} }}) }}); await settle();
        await state(true, {{}}); await answer(true, BRIEF);
        same(handedOver(), NEITHER, "the run before's matter hands nothing of the new run over");
        "##,
        brief = of_worked(),
        released = json!(released),
        merging = json!(merging),
        failed = frame(&[failed_gate]),
        merge = frame(&[merge]),
        none = frame(&[]),
    ));
    let claim = "the current run's brief says how to hand the work over";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// A SAVED COPY HANDS NOTHING OVER: given a finished run whose work is not merged, WHEN the file the built
/// dash makes of it is opened, THEN its brief holds no Release block and nothing is asked for.
#[test]
fn a_saved_copy_says_nothing_of_handing_the_work_over() {
    let project = temp_store_project();
    let root = project.path();
    let started = RunStarted {
        run: RUN.to_string(),
        ..RunStarted::default()
    };
    seed_on_the_run(root, started.to_event().unwrap());
    seed_on_the_run(root, landed("a"));
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    assert!(
        !json_at(&served, "/api/state")["release_lines"].is_null(),
        "premise: the served dash hands the run over"
    );
    let made = http_probe(&served, &format!("/api/console/run/file?id={RUN}")).unwrap();
    let drive = over_a_brief(
        r#"await settle();
        same(drawn().map(function(b){ return b[0]; }).filter(function(b){ return /^(headline|next|release|footer)$/.test(b); }),
          ["headline", "next", "footer"], "no hand-over");
        same([drawn()[0][1][0], fetched], ["headline", []], "and nothing asked");"#,
    );
    let claim = "a saved copy says nothing of handing the work over";
    drive_this_page(file_in(made.as_bytes()), "", "UTC", false, &drive, claim);
}

/// A RUN READ AGAIN IS NOT HANDED OVER BY THE ONE BEFORE: given the current run's brief with the commands
/// of its "ready to merge" matter, WHEN the dash refuses to go on with the stream and the page reads the
/// same run again, THEN its commands still stand; WHEN it reads a run started since, whose start no stream
/// told it of, THEN that run's brief offers none of those commands and does not say it is ready; and WHEN
/// its own matter is streamed, THEN that one's commands stand.
#[test]
fn a_run_read_again_once_the_stream_was_refused_is_not_handed_over_by_the_one_before() {
    let of = |command: &str| {
        frame(&[ready_to_merge(
            &[landed("a")],
            false,
            vec![command.to_string()],
        )])
    };
    let drive = over_a_brief(&format!(
        r#"
        const BRIEF = {brief};
        const handedOver = function(){{ const release = drawn().find(function(b){{ return b[0] === "release"; }});
          return [drawn()[0][1][0], release ? release[1] : null]; }};
        const tell = async function(data){{ source.on.matters({{ data: data }}); await settle(); }};
        SNAPSHOT.run_id = "{RUN}"; await settle(); await answer(true, BRIEF); await tell({first});
        const FIRST = ["ready", ["command", "git merge first"]]; same(handedOver(), FIRST, "the first run's");
        const refuse = async function(){{ source.readyState = EventSource.CLOSED; source.onerror(); await settle(); }};
        await refuse(); await answer(true, BRIEF); same(handedOver(), FIRST, "kept while it is the current run");

        SNAPSHOT.run_id = "r/2"; await refuse();
        same(briefs().pop().url, "{BRIEF}?id=r%2F2", "premise: the run read again is asked for");
        await answer(true, BRIEF); same(handedOver(), ["headline", null], "nothing of the first run's");
        await tell({second}); same(handedOver(), ["ready", ["command", "git merge second"]], "its own");
        "#,
        brief = whole_brief_of(done(), "", Archive::Read),
        first = of("git merge first"),
        second = of("git merge second"),
    ));
    let claim = "a run read again is not handed over by the one before";
    drive_page("#/brief", "UTC", true, &drive, claim);
}

/// THE BRIEFING HANDS OVER AS `rigger status` DOES: given a project whose clone's run is done and not
/// merged, WHEN its Briefing draws what the built dash answers of the brief and of the run's state, THEN
/// its Release block holds, line for line, the hand-over the built `rigger status` prints of that run.
#[test]
fn the_briefing_hands_over_in_the_lines_the_built_status_prints() {
    let project = temp_store_project();
    let root = project.path();
    let started = RunStarted {
        run: RUN.to_string(),
        ..RunStarted::default()
    };
    seed_on_the_run(root, started.to_event().unwrap());
    seed_on_the_run(root, landed("a"));
    let printed = status_offers(root);
    assert!(!printed.is_empty(), "premise: status hands the run over");
    let printed: Vec<Value> = (printed.iter())
        .map(|line| json!(["release", line]))
        .collect();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let drive = over_a_brief(&format!(
        r#"SNAPSHOT.run_id = "{RUN}"; await settle(); await answer(true, {brief});
        askedState.pop()(true, {answered}); await settle();
        same(drawn().find(function(b){{ return b[0] === "release"; }}), ["release"].concat({printed}), "as status prints it");"#,
        brief = json_at(&served, &format!("{BRIEF}?id={RUN}")),
        answered = json_at(&served, "/api/state"),
        printed = json!(printed),
    ));
    let claim = "the Briefing hands over as rigger status does";
    drive_page("#/brief", "UTC", true, &drive, claim);
}
