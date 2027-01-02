//! Periphery for spec 325, THE BUDGET PILL, last in the console's health strip: the token figure
//! `console::figures` answers of a run, beside the brief's of the same records, and what the served
//! page's own script, run under node over the stand-in browser of `console_page`, says of it.

use crate::console_brief_periphery::{answered, start, token_runs, Records, FROM, OURS};
use crate::console_page::{drive_page, over_the_served_core};
// A start with no clone of its own, which the dash's seeding stamps with the project's.
use crate::console_run_card_periphery::start as start_here;

use crate::common::cli::{
    dash_over, json_at, read_run_events, seed_on_the_run, temp_store_project,
};
use crate::common::fixtures::{dated, positioned, reported_result, requested_spawn};
use crate::common::served::{next_frame, open_stream};
use rigger::console::figures::figures;
use rigger::dash::BriefView;
use rigger::eventstore::Event;
use rigger::run::list::Archive;
use rigger::run::opened::OpenedRun;
use rigger::run::TYPE_RUN_STARTED;
use serde_json::{json, Value};

/// The token figure of the log of `records`: as the run's figures give it, and as the brief of its
/// newest run does.
fn tokens_by_both(records: &Records) -> [Value; 2] {
    let dated = records.iter().map(|(at, e)| dated(e.clone(), FROM + at));
    let log = positioned(dated.collect());
    let figured = figures(&log, &[], 3).expect("the log folds");
    let started = log.iter().rposition(|e| e.type_ == TYPE_RUN_STARTED);
    let run = OpenedRun {
        events: log[started.unwrap()..].to_vec(),
        archive: Archive::Read,
        latest: true,
    };
    let brief = json!(BriefView::of(&run, &[], 3).expect("the run folds"));
    [json!(figured.tokens), brief["tokens"].clone()]
}

/// THE RUN'S TOKENS HAVE ONE FIGURE: given a run whose agents' results report their usage, some of
/// them, each of them, none, or one of nothing spent, then the run's figures hold the sum, how many
/// results report one and how many there are, as its brief does; AND once a second run has started
/// after one that spent tokens, they hold the second's alone.
#[test]
fn the_figures_hold_the_tokens_the_brief_of_the_run_does() {
    for (case, records, want) in token_runs() {
        assert_eq!(tokens_by_both(&records), [want.clone(), want], "{case}");
    }

    let [(_, mut records, spent), ..] = token_runs();
    assert_ne!(spent["sum"], json!(0), "premise: the first run spent");
    let later = start("run-later", OURS, "specs/10-more.md", "");
    // (the moment, the records that come by then, the figure)
    let rows: [(&str, Records, [u64; 3]); 2] = [
        ("the second run at its start", vec![(100, later)], [0, 0, 0]),
        (
            "with a result of its own",
            vec![
                (101, requested_spawn("a/implementer#0")),
                (102, reported_result("a/implementer#0", [1, 1, 1, 1])),
            ],
            [4, 1, 1],
        ),
    ];
    for (moment, comes, [sum, reported, results]) in rows {
        records.extend(comes);
        let want = json!({"sum": sum, "reported": reported, "results": results});
        assert_eq!(tokens_by_both(&records), [want.clone(), want], "{moment}");
    }
}

/// The driver's `pill`, the class and text of the strip's last chip, which is held each time, beyond what
/// `chip` holds of every chip, to say its text and then words that say no cap is set.
/// `sum`, `atLeast` and `unrecorded` hold it to the three forms of a run's figure, and `noFigure` to none.
const PILL: &str = r#"
const pill = function(){ const shown = chip("budget");
  same([shown.said.startsWith(shown.text + ": "), /\bno cap\b/i.test(shown.said)], [true, true], shown.said);
  const places = ["storeChip", "budgetChip", "addressSaid"].map(function(id){ return __ALL.indexOf(document.getElementById(id)); });
  same(places, places.slice().sort(function(a, b){ return a - b; }), "the last of the strip");
  return [shown.state, shown.text]; };
const sum = function(figure, when){ same(pill(), ["sig pill", "budget " + figure + " tok"], when); };
const atLeast = function(figure, from, of, when){ const [form, text] = pill();
  same([form, text.startsWith("budget at least " + figure + " tok"), text.match(/\d+k?/g)],
    ["sig pill", true, [figure, from, of]], when); };
const UNRECORDED = new Set();
const unrecorded = function(when){ const [form, text] = pill();
  same([form, text.match(/\d/), text !== "budget", UNRECORDED.add(text).size], ["sig pill", null, true, 1], when); };
const noFigure = function(when){ same(pill(), ["sig pill stale", "budget"], when);
  return document.getElementById("budgetChip").getAttribute("aria-label"); };
"#;

/// THE PILL SAYS WHAT THE RUN HAS SPENT AT THE MOMENT THE SLIDER SHOWS: given a run of a clone whose
/// run before it spent tokens, when its console is open, then the built dash's page says no tokens were
/// recorded while no agent has ended and while none that ended reported any, "at least" the sum, with
/// how many of those that ended reported it, once one does; stepped back it says what stood then, and
/// before the start no figure. WHEN another run starts, THEN it says that run's alone: the sum where
/// every agent that ended reported it.
#[test]
fn the_pill_says_the_tokens_of_the_run_at_the_moment_the_slider_shows() {
    let project = temp_store_project();
    let root = project.path();
    let seed = |events: Vec<Event>| {
        for event in events {
            seed_on_the_run(root, event);
        }
    };
    let (a, b, c) = ("a/implementer#0", "b/implementer#0", "c/implementer#0");
    seed(vec![
        start_here("r0", "specs/9-before.md", ""),
        requested_spawn("z/implementer#0"),
        reported_result("z/implementer#0", [900_000, 0, 0, 0]),
        start_here("r1", "specs/325-the-frame.md", ""),
        requested_spawn(a),
        requested_spawn(b),
        answered(a),
        reported_result(b, [400, 0, 12_000, 0]),
    ]);
    let places: Vec<u64> = read_run_events(root).iter().map(|e| e.position).collect();
    let (started, none_did) = (places[3], places[6]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);
    let later = vec![
        start_here("r2", "specs/10-more.md", ""),
        requested_spawn(a),
        reported_result(a, [0, 3_000, 0, 0]),
        requested_spawn(b),
        reported_result(b, [0, 0, 0, 5_000]),
        requested_spawn(c),
        answered(c),
    ];
    let count = later.len();
    seed(later);
    let frames: Vec<String> = (0..count)
        .map(|_| next_frame(&mut stream, "event").data)
        .collect();
    let first_result = read_run_events(root)[places.len() + 2].position;

    let drive = format!(
        r#"{PILL}
        const [START, ASKED, ONE, ASKED_B, TWO, ASKED_C, SILENT] = {frames};
        const comes = function(){{ for (const frame of arguments) source.on.event({{ data: frame }}); }};
        atLeast("12k", "1", "2", "live");
        slide({started}); unrecorded("stepped back to where none has ended");
        slide({none_did}); unrecorded("stepped back to where none that ended reported");
        slide({started} - 1); noFigure("before the start");
        key("End"); atLeast("12k", "1", "2", "live again");

        comes(START); unrecorded("another run starts, and has spent nothing");
        comes(ASKED, ONE); sum("3k", "every agent that ended reported");
        comes(ASKED_B, TWO); sum("8k", "the sum of both");
        comes(ASKED_C, SILENT); atLeast("8k", "2", "3", "one of the three reports none");
        slide({first_result}); sum("3k", "stepped back in the new run");
        "#,
        frames = json!(frames),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the pill says the run's tokens");
}

/// THE PILL FOLLOWS A RUN THAT STARTS ON AN OPEN PAGE, AND KEEPS WHAT IT HAD: given a console opened on a
/// project with no run, when one starts and its agents end, then the pill says no figure, then no tokens
/// recorded, then the sum, a spend of nothing being a figure. Stepped to the newest record, it stays
/// as others come, and while a read of the record fails or the page has stopped updating
/// it says what it said, at the present and stepped back.
#[test]
fn the_pill_follows_a_run_that_starts_on_an_open_page_and_keeps_its_figure() {
    let project = temp_store_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);
    let (a, b) = ("a/implementer#0", "b/implementer#0");
    let records = [
        start_here("r1", "specs/325-the-frame.md", ""),
        requested_spawn(a),
        reported_result(a, [0; 4]),
        requested_spawn(b),
        reported_result(b, [999, 0, 0, 0]),
    ];
    let frames = records.map(|event| {
        seed_on_the_run(root, event);
        next_frame(&mut stream, "event").data
    });
    let nothing_spent = read_run_events(root)[2].position;

    let drive = format!(
        r#"{PILL}
        const [START, ASKED, NOTHING, ASKED_B, SPENT] = {frames};
        const comes = function(frame){{ source.on.event({{ data: frame }}); }};
        source.onopen(); noFigure("no run");
        comes(START); unrecorded("a run starts"); comes(ASKED); unrecorded("its agent is at work");
        comes(NOTHING); sum("0", "the agent spent nothing, and said so");
        key("ArrowLeft"); unrecorded("a step back"); key("ArrowRight"); sum("0", "stepped to the newest record");
        comes(ASKED_B); comes(SPENT); sum("0", "the slider stays as more comes");
        key("End"); sum("999", "at the present");
        source.on.read({{ data: JSON.stringify({{ failed: "no store" }}) }});
        same(chip("store").state, "sig crit", "premise: a read of the record fails"); sum("999", "the store is red");
        source.readyState = 0; source.onerror();
        same(chip("dash").state, "sig warn", "premise: the page stopped updating"); sum("999", "the page stopped");
        slide({nothing_spent}); sum("0", "stepped back while it is stopped"); key("End"); sum("999", "and on again");
        "#,
        frames = json!(frames),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the pill follows a new run");
}

/// THE PILL HAS NO FIGURE WHERE THE RUN CANNOT BE TOLD: before the run is read, with no run, before
/// its start, where the core cannot answer and where the page's opening was refused, it is grey with no
/// number and says why, each in words of its own.
#[test]
fn the_pill_has_no_figure_where_the_run_cannot_be_told() {
    let drive = format!(
        r#"{PILL}
        const notes = [noFigure("before the run is read")];
        await settle();
        for (const [what, answer, holds] of [["no run", {{ run: "none" }}, "rigger run <spec>"],
            ["not started", {{ run: "not-started" }}, ""], ["not read", {{ error: "fold_reset: <b>why</b>" }}, "fold_reset: <b>why</b>"]]) {{
          CORE.view = function(){{ return answer; }};
          slide(5);
          const note = noFigure(what);
          same(note.includes(holds), true, what + ": " + note);
          notes.push(note);
        }}
        same(new Set(notes).size, notes.length, "each says another thing");
        "#
    );
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the pill says why it has no figure",
    );

    let drive = format!(
        r#"{PILL}
        snapshotRefused = "dash: <b>no store</b>";
        await settle();
        same(noFigure("the opening was refused").includes("dash: <b>no store</b>"), true, "why");
        "#
    );
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the pill says why the run is not read",
    );
}
