//! Periphery for spec 325, THE CHURN CHIP: how many pieces `console::figures` answers await a finding
//! audit, beside what the needs-you list of the same records holds; and the chip the console's strip draws
//! of it: the served page's own script is run under node, over the stand-in browser of `console_page`, for
//! a run the built dash sends, folded by the core it serves, and for each form of the answer.

use crate::common;
use crate::console_page::{drive_page, over_the_served_core};

use common::cli::{dash_over, json_at, read_run_events, seed_on_the_run, temp_store_project};
use common::fixtures::{ev, ev_value, of_unit, positioned};
use common::served::{next_frame, open_stream};
use rigger::console::figures::figures;
use rigger::console::fold;
use rigger::eventstore::Event;
use rigger::ledger::{
    ATTENTION_REJECT_RECURRENCE, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_RESUMED,
    TYPE_UNIT_STARTED,
};
use serde_json::{json, Value};
use std::path::Path;

fn start(run: &str) -> Event {
    ev("RunStarted", &json!({"run": run}).to_string())
}

/// `unit` started and failed for the `attempts`th time.
fn failing(unit: &str, attempts: u32) -> [Event; 2] {
    let failed = json!({"id": unit, "attempts": attempts, "cause": "reject"});
    [
        of_unit(TYPE_UNIT_STARTED, unit),
        ev_value(TYPE_UNIT_FAILED, failed),
    ]
}

/// THE COUNT IS THE NEEDS-YOU LIST'S: given a run whose pieces fail, one of them short of an audit and one
/// given up on, when two await an audit, one of them is resumed, and a second run starts, then at each
/// moment the figure is the number of reject-recurrence entries the needs-you list of the same records
/// holds, and the second run's is of its own pieces alone.
#[test]
fn the_churn_figure_counts_what_the_needs_you_list_holds() {
    let mut escalated = failing("d", 3).to_vec();
    escalated.push(of_unit(TYPE_UNIT_ESCALATED, "d"));
    let resumed = ev_value(TYPE_UNIT_RESUMED, json!({"unit": "a", "by": "operator"}));
    // (the moment, the records that come by then, the pieces that await an audit)
    let rows: [(&str, Vec<Event>, usize); 5] = [
        (
            "none",
            [vec![start("r0")], failing("a", 2).to_vec(), escalated].concat(),
            0,
        ),
        ("two", [failing("a", 3), failing("b", 4)].concat(), 2),
        ("one of them resumed", vec![resumed], 1),
        (
            "a second run after one that had two",
            [failing("c", 3).to_vec(), vec![start("r1")]].concat(),
            0,
        ),
        ("the second with one", failing("a", 3).to_vec(), 1),
    ];
    let mut log = Vec::new();
    for (moment, records, want) in rows {
        log.extend(records);
        let read = positioned(log.clone());
        let listed = fold(&read, 3, Path::new(""))
            .expect("the log folds")
            .dock
            .needs_you;
        let listed = (listed.iter()).filter(|e| e.kind == ATTENTION_REJECT_RECURRENCE);
        assert_eq!(listed.count(), want, "the needs-you list, {moment}");
        let answer = figures(&read, &[], 3).expect("the log folds");
        assert_eq!(answer.awaiting_audit, want, "the figure, {moment}");
    }
}

/// The driver's `churn`, the churn chip's state and text, and `says`, what it says of them under the
/// pointer and to assistive technology.
const CHURN: &str = r#"
const churn = function(){ const c = chip("churn"); return [c.state, c.text]; };
const says = function(){ return chip("churn").said; };
"#;

/// THE CHIP FOLLOWS THE RUN AND THE SLIDER: given a clone that had a run before, whose run has two pieces
/// awaiting an audit, then the built dash's page counts them in amber, third in the strip; stepped back it
/// counts those of that moment, one in amber and none in green, and before the start it is grey with no
/// number and says what the card says.
#[test]
fn the_strip_counts_the_pieces_that_await_an_audit_at_the_moment_the_slider_shows() {
    let project = temp_store_project();
    let root = project.path();
    let events = [
        vec![start("r0")],
        failing("z", 3).to_vec(),
        vec![start("r1")],
        failing("a", 3).to_vec(),
        failing("b", 3).to_vec(),
    ]
    .concat();
    for event in events {
        seed_on_the_run(root, event);
    }
    let places: Vec<u64> = read_run_events(root).iter().map(|e| e.position).collect();
    let (started, first_failed) = (places[3], places[5]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let drive = format!(
        r#"{CHURN}
        const order = ["churnChip", "dashChip", "storeChip"].map(function(id){{
          return __ALL.indexOf(document.getElementById(id)); }});
        same(order, order.slice().sort(function(a, b){{ return a - b; }}), "ahead of the dots");
        const two = ["sig warn", "churn 2 awaiting audit"];
        same(churn(), two, "live");
        slide({first_failed}); same(churn(), ["sig warn", "churn 1 awaiting audit"], "one");
        slide({started}); same(churn(), ["sig good", "churn 0 awaiting audit"], "none");
        slide({started} - 1); same(churn(), ["sig stale", "churn"], "before the start");
        same(says().includes(saidBy(["runNone"])[0]), true, "it says why: " + says());
        key("End"); same(churn(), two, "live again");
        "#
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the churn chip over the run");
}

/// THE CHIP FOLLOWS WHAT COMES: given the console of a clone that has had no run, grey with no number, when a
/// run starts and its pieces fail, each record as the dash streams it, then the chip counts a piece from
/// its third failure and not its second, no longer counts it once it is resumed, keeps the count of the
/// moment the slider is at while another piece fails, and keeps what it had while the page has stopped
/// updating; AND once a second run starts it counts that run's pieces alone.
#[test]
fn the_churn_chip_follows_the_records_that_come_while_the_page_is_open() {
    let project = temp_store_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);

    let [a_started, a_second] = failing("a", 2);
    let [_, a_third] = failing("a", 3);
    let [b_started, b_third] = failing("b", 3);
    let resumed = ev_value(TYPE_UNIT_RESUMED, json!({"unit": "a", "by": "operator"}));
    let [c_started, c_third] = failing("c", 3);
    // (the record that comes, how many pieces the chip counts once it has)
    let records = [
        (start("r0"), 0),
        (a_started, 0),
        (a_second, 0),
        (a_third, 1),
        (b_started, 1),
        (b_third, 2),
        (resumed, 1),
        (c_started, 1),
        (c_third, 2),
        (start("r1"), 0),
    ];
    let comes: Vec<Value> = (records.into_iter())
        .map(|(record, count)| {
            seed_on_the_run(root, record);
            json!([next_frame(&mut stream, "event").data, count])
        })
        .collect();
    let drive = format!(
        r#"{CHURN}
        const counts = function(n){{ return ["sig " + (n ? "warn" : "good"), "churn " + n + " awaiting audit"]; }};
        same(churn(), ["sig stale", "churn"], "no run");
        same(says().includes(saidBy(["runNone"])[0]), true, "it says why: " + says());
        source.onopen();
        const COMES = {comes}, places = [], NEW_RUN = COMES.pop();
        for (const [data, count] of COMES) {{
          const back = count === 2;
          if (back) slide(places[places.length - 2]);
          const before = churn();
          source.on.event({{ data: data }});
          if (back) {{ same(churn(), before, "stepped back, as it comes: " + data); key("End"); }}
          same(churn(), counts(count), "after " + data);
          places.push(JSON.parse(data).position);
        }}
        source.readyState = 0; source.onerror();
        same(chip("dash").state, "sig warn", "premise: the page has stopped updating");
        same(churn(), counts(2), "it keeps what it had");
        source.onopen(); source.on.event({{ data: NEW_RUN[0] }});
        same(churn(), counts(NEW_RUN[1]), "the second run's alone");
        slide(places[places.length - 1]); same(churn(), ["sig stale", "churn"], "a moment before the second run");
        "#,
        comes = json!(comes),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the churn chip as records come");
}

/// EACH FORM OF THE ANSWER reads as itself on the chip: before the run is read, none awaiting, two, no run,
/// one that had not started, one that could not be read, with why, and a page whose opening failed.
#[test]
fn the_churn_chip_says_each_form_of_the_answer() {
    let started = |awaiting: u32| {
        json!({"run": "started", "spec": "", "name": "", "base": null,
            "spawns": 0, "at_work": [], "findings": 0, "awaiting_audit": awaiting,
            "tokens": {"sum": 0, "reported": 0, "results": 0}})
    };
    // (the case, the core's answer, the chip's state, its text)
    let cases: Value = json!([
        ["none awaiting", started(0), "sig good", "churn 0 awaiting audit"],
        ["two awaiting", started(2), "sig warn", "churn 2 awaiting audit"],
        ["no run", {"run": "none"}, "sig stale", "churn"],
        ["not started", {"run": "not-started"}, "sig stale", "churn"],
        ["not read", {"error": "fold_reset: <b>why</b>"}, "sig stale", "churn"],
    ]);
    let drive = format!(
        r#"{CHURN}
        same(churn(), ["sig stale", "churn"], "before the run is read");
        const words = new Set([says()]);
        await settle();
        for (const [what, answer, state, text] of {cases}) {{
          CORE.view = function(){{ return answer; }};
          slide(5);
          same(churn(), [state, text], what);
          if (state === "sig stale") same(says().includes(saidBy(["runNone"])[0]), true, what + ": " + says());
          words.add(says());
        }}
        same(words.size, {count}, "each says another thing");
        "#,
        count = cases.as_array().unwrap().len() + 1,
    );
    drive_page("", "UTC", true, &drive, "the churn chip's forms");

    let failed = format!(
        r#"{CHURN}
        snapshotRefused = "dash: <b>no store</b>";
        await settle();
        same(churn(), ["sig stale", "churn"], "the run is not read");
        same(says().includes(snapshotRefused), true, says());
        "#
    );
    drive_page(
        "",
        "UTC",
        true,
        &failed,
        "the churn chip after a failed opening",
    );
}
