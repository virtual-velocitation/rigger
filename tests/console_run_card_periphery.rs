//! Periphery for spec 325, THE RAIL'S RUN CARD: what `console::figures` answers of a log of several runs,
//! read up to one moment after another, beside the brief and the Agents view of the same records; and what
//! the console's rail draws of that answer: the served page's own script is run under node, over the
//! stand-in browser of `console_page`, for runs the built dash sends, folded by the core it serves, and
//! for each form of the answer.
//!
//! NOT OWNED HERE: when the run last moved, which the same answer tells (`console_frontier_chip_periphery`).

use crate::common;
use crate::console_messages_periphery::sent;
use crate::console_page::{drive_page, over_the_served_core};

use common::cli::{dash_over, json_at, read_run_events, seed_on_the_run, temp_store_project};
use common::fixtures::{
    dated, decision, ev, ev_value, launched_again, of_unit, piece_account, positioned,
    requested_spawn, stopped_for_silence,
};
use common::served::{next_frame, open_stream};
use rigger::console::figures::figures;
use rigger::console::unix_seconds;
use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_REVIEW_FINDING};
use rigger::dash::{AgentPageView, AgentsView, BriefView};
use rigger::eventstore::Event;
use rigger::ledger::{TYPE_UNIT_INTEGRATED, TYPE_UNIT_STARTED};
use rigger::messages::{Act, Agent};
use rigger::run::list::Archive;
use rigger::run::opened::OpenedRun;
use rigger::run::{RunStarted, TYPE_RUN_STARTED};
use rigger::spawn::{SpawnEvent, SpawnResult, META_SPAWN};
use rigger_domain::telling::receipt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::{Duration, UNIX_EPOCH};

/// The start of the run `run` of the spec `spec` on `base`, each "" where the start records none.
pub fn start(run: &str, spec: &str, base: &str) -> Event {
    let started = RunStarted {
        run: run.to_string(),
        spec: spec.to_string(),
        base: base.to_string(),
        ..RunStarted::default()
    };
    started.to_event().unwrap()
}

fn finding(id: &str) -> Event {
    let finding = json!({"id": id, "file": "src/a.rs", "summary": "said"});
    ev_value(TYPE_REVIEW_FINDING, finding)
}

/// THE FIGURES ARE THE CURRENT RUN'S ALONE: given a run with requests and findings of its own, when a
/// second starts, has two agents at work, one of them launched again after a silence stop, and is done
/// with a request left open, and a third starts and asks for an agent, then the figures at each moment are
/// those of the run that had last started by then; AND the brief of the same records has the same spec,
/// the same number of agents asked for and the same number at work, and the Agents view has the same
/// agents at work, so the request left open in the done run reads there, in the list and on its own page,
/// as without a result.
#[test]
fn the_figures_are_those_of_the_run_that_last_started() {
    const DONE: &str = "done with a request left open";
    let (again, beside, open) = ("a/implementer#0", "a/lens:sdet#0", "a/adversary#0");
    let launches = launched_again(again).map(|(second, event)| dated(event, second));
    let launches = &launches[..3];
    let silent = stopped_for_silence(again);
    let works = [
        vec![(21, of_unit(TYPE_UNIT_STARTED, "a"))],
        silent,
        vec![(85, requested_spawn(beside)), (86, finding("f-2"))],
    ];
    // No result here reports its tokens, so a run's figure of them says how many results it has.
    let spent = |results: u64| json!({"sum": 0, "reported": 0, "results": results});
    let of_second = |spawns: u64, at_work: &[&str], findings: u64, results: u64| {
        json!({"spec": "specs/325-the-frame.md", "name": "325-the-frame", "number": "325", "base": "main",
            "spawns": spawns, "at_work": at_work, "findings": findings,
            "decisions": 0, "latest": null, "awaiting_audit": 0, "tokens": spent(results)})
    };
    let of_third = |spawns: u64, at_work: &[&str], findings: u64| {
        json!({"spec": "", "name": "", "number": null, "base": null,
            "spawns": spawns, "at_work": at_work, "findings": findings,
            "decisions": 0, "latest": null, "awaiting_audit": 0, "tokens": spent(0)})
    };
    // (the moment, the records that come by then, the run's launch records, its figures)
    type Row<'a> = (&'a str, Vec<(u64, Event)>, &'a [Event], Value);
    let rows: Vec<Row> = vec![
        (
            "the first run",
            vec![
                (10, start("r0", "specs/before.md", "before")),
                (11, requested_spawn("z/implementer#0")),
                (12, finding("f-0")),
                (13, finding("f-1")),
            ],
            &[],
            json!({"spec": "specs/before.md", "name": "before", "number": null, "base": "before",
                "spawns": 1, "at_work": ["z/implementer#0"], "findings": 2,
                "decisions": 0, "latest": null, "awaiting_audit": 0, "tokens": spent(0)}),
        ),
        (
            "the second at its start",
            vec![(20, start("r1", "specs/325-the-frame.md", "main"))],
            &[],
            of_second(0, &[], 0, 0),
        ),
        (
            "with agents at work",
            works.concat(),
            launches,
            of_second(2, &[again, beside], 1, 1),
        ),
        (
            DONE,
            vec![
                (100, of_unit(TYPE_UNIT_INTEGRATED, "a")),
                (110, requested_spawn(open)),
            ],
            launches,
            of_second(3, &[], 1, 1),
        ),
        (
            "the third at its start, which records no spec and no base",
            vec![(200, start("r2", "", ""))],
            &[],
            of_third(0, &[], 0),
        ),
        (
            "the third with an agent of its own",
            vec![(201, requested_spawn(beside)), (202, finding("f-3"))],
            &[],
            of_third(1, &[beside], 1),
        ),
    ];
    let now = UNIX_EPOCH + Duration::from_secs(300);
    let none = HashMap::new();
    let mut log = Vec::new();
    for (moment, records, launches, want) in rows {
        log.extend(records.into_iter().map(|(second, e)| dated(e, second)));
        let read = positioned(log.clone());
        let mut answer = json!(figures(&read, launches, 3).expect("the log folds"));
        let done = answer.as_object_mut().unwrap().remove("done");
        assert_eq!(done, Some(json!(moment == DONE)), "done, {moment}");
        for frontiers in ["moved", "newest"] {
            answer.as_object_mut().unwrap().remove(frontiers);
        }
        assert_eq!(answer, want, "{moment}");

        let started = read.iter().rposition(|e| e.type_ == TYPE_RUN_STARTED);
        let run = OpenedRun {
            events: read[started.unwrap()..].to_vec(),
            archive: Archive::Read,
            latest: true,
        };
        let brief = json!(BriefView::of(&run, launches, 3).expect("the run folds"));
        let counted = want["at_work"].as_array().unwrap().len();
        assert_eq!(
            [&brief["name"], &brief["spawns"], &brief["at_work"]],
            [&want["name"], &want["spawns"], &json!(counted)],
            "the brief, {moment}"
        );

        let agents = json!(AgentsView::of(&run.events, launches, &none, now).unwrap());
        let listed = agents["pieces"].as_array().unwrap().iter();
        let states: HashMap<&str, &str> = listed
            .flat_map(|piece| piece["agents"].as_array().unwrap())
            .map(|agent| {
                let [id, state] = ["id", "state"].map(|key| agent[key].as_str().unwrap());
                (id, state)
            })
            .collect();
        let mut working: Vec<&str> = (states.iter())
            .filter(|(_, state)| **state == "working")
            .map(|(id, _)| *id)
            .collect();
        working.sort_unstable();
        assert_eq!(json!(working), want["at_work"], "the Agents view, {moment}");
        let left_open = (moment == DONE).then_some("no-result");
        assert_eq!(
            states.get(open).copied(),
            left_open,
            "in the list, {moment}"
        );
        if left_open.is_some() {
            let page = AgentPageView::of(open, &run.events, launches, &none, now).unwrap();
            assert_eq!(json!(page)["state"], json!(left_open), "its own page");
        }
    }
}

/// The driver's `card`, what the rail's Run card holds beside every view: its rows as their names and what
/// each says, in order, and the note in their place, or null. `shows` holds it to just those rows, and
/// `says` to a note alone, which it answers.
const CARD: &str = r#"
const card = function(){
  const list = document.getElementById("runCard"), rows = [];
  if (list.within !== null || document.getElementById("dock").hidden) throw new Error("no Run card beside every view");
  for (let at = 0; at < list.kids.length; at += 2) rows.push([list.kids[at].textContent, list.kids[at + 1].textContent]);
  return [rows, saidBy(["runNone"])[0]]; };
const shows = function(rows, when){ same(card(), [rows, null], when); };
const says = function(when){ const [rows, note] = card(); same([rows, !!note], [[], true], when); return note; };
const pathUnder = function(){ return document.getElementById("runCard").kids[1].title; };
"#;

/// The rows of the card of a run, in their order.
fn rows(spec: &str, base: &str, [asked, at_work, decisions, findings]: [u64; 4]) -> Value {
    json!([
        ["spec", spec],
        ["base", base],
        ["agents asked for", asked.to_string()],
        ["agents at work", at_work.to_string()],
        ["decisions", decisions.to_string()],
        ["findings", findings.to_string()],
    ])
}

/// THE RUN CARD FOLLOWS THE RUN AND THE SLIDER: given a run of a clone that had one before, when its
/// console is open on any view, though the project's workflow is not read, then the built dash's page
/// shows, last in the rail, the number of the run's spec, with its whole path under the pointer, its base and its figures;
/// stepped back it shows those of that moment, and before the start that it had not started. WHEN another
/// run starts while the page is stepped back, THEN that moment is one before the start, and live the card
/// shows the new run's own base and figures as they come; AND a run whose start records neither spec nor
/// base says so of each, though the dash has a base of its own to name. Once the page reads the run again, the
/// card is that run's at the moment the slider is at.
#[test]
fn the_rail_shows_the_figures_of_the_run_at_the_moment_the_slider_shows() {
    let project = temp_store_project();
    let root = project.path();
    let seed = |events: Vec<Event>| {
        for event in events {
            seed_on_the_run(root, event);
        }
    };
    let (builder, lens) = ("a/implementer#0", "a/lens:sdet#0");
    seed(vec![
        start("r0", "specs/9-before.md", "before"),
        requested_spawn("z/implementer#0"),
        finding("f-0"),
        finding("f-1"),
        start("r1", "specs/325-the-frame.md", "main"),
        of_unit(TYPE_UNIT_STARTED, "a"),
        requested_spawn(builder),
        SpawnResult::ok(builder, "done").to_event().unwrap(),
        finding("f-2"),
        requested_spawn(lens),
    ]);
    let places: Vec<u64> = read_run_events(root).iter().map(|e| e.position).collect();
    let (started, asked_once) = (places[4], places[6]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);
    // Each record as the stream sends it, read before a later run takes the run's place.
    let mut streamed = |events: Vec<Event>| -> Vec<String> {
        let count = events.len();
        seed(events);
        (0..count)
            .map(|_| next_frame(&mut stream, "event").data)
            .collect()
    };
    let second = streamed(vec![
        start("r2", "specs/10-more.md", "release/2"),
        requested_spawn("b/implementer#0"),
        finding("f-3"),
    ]);
    let bare = streamed(vec![start("r3", "", "")]);
    let own = json_at(&served, "/api/console/snapshot")["base"].clone();
    assert_ne!(own, json!(""), "premise: the dash names a base of its own");

    let drive = format!(
        r#"{CARD}
        const comes = function(frame){{ source.on.event({{ data: frame }}); }};
        const [START, ASKED, ...REST] = {second}, [BARE] = {bare}, LIVE = {live};
        const places = ["nextHead", "next", "runHead", "runNone", "runCard", "scrub"].map(function(id){{
          return __ALL.indexOf(document.getElementById(id)); }});
        same(places, places.slice().sort(function(a, b){{ return a - b; }}), "the last section of the rail");
        same(document.getElementById("runHead").textContent, "Run", "its heading");
        same(askedWorkflow.length, 1, "the workflow is asked for and not answered");

        shows(LIVE, "live");
        same(pathUnder(), "specs/325-the-frame.md", "the whole path of the spec");
        for (const view of ["agents", "theater", "brief"]) {{ tab(view); shows(LIVE, view); }}
        slide({asked_once}); shows({at_first}, "stepped back to the first request");
        slide({started}); shows({at_start}, "stepped back to the start");
        slide({started} - 1); const before = says("a moment before the start");
        key("End"); shows(LIVE, "live again");

        slide({asked_once}); comes(START);
        same(says("another run starts while the page is stepped back"), before, "it had not started then");
        key("End"); shows({second_start}, "the new run at its start");
        comes(ASKED); shows({second_asked}, "as its first agent is asked for");
        REST.forEach(comes); shows({second_found}, "as its finding comes");
        comes(BARE); shows({bare_start}, "a start with no spec and no base");

        slide({asked_once}); says("stepped back to before that run");
        source.readyState = EventSource.CLOSED; source.onerror(); await settle();
        shows({at_first}, "the run read again, as the dash first sent it, while the page is stepped back");
        "#,
        second = json!(second),
        bare = json!(bare),
        live = rows("325", "main", [2, 1, 0, 1]),
        at_first = rows("325", "main", [1, 1, 0, 0]),
        at_start = rows("325", "main", [0, 0, 0, 0]),
        second_start = rows("10", "release/2", [0, 0, 0, 0]),
        second_asked = rows("10", "release/2", [1, 1, 0, 0]),
        second_found = rows("10", "release/2", [1, 1, 0, 1]),
        bare_start = rows("spec not recorded", "not recorded", [0, 0, 0, 0]),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the rail shows the run's figures");
}

/// EACH FORM OF THE ANSWER reads as itself on the card: a run, whose words that hold markup show as text and
/// whose spec has no short form, one whose spec has a short form with no number, and, each in words of its own in the place of the rows, no run, one that
/// had not started and one that could not be read, with why. A launch, which makes no record of the run,
/// has the card read again.
#[test]
fn the_card_says_each_form_of_the_answer() {
    let started = json!({"run": "started", "spec": "specs/<b>.md", "name": "", "base": "<i>b</i>",
        "spawns": 12, "at_work": ["u/<b>x</b>#0", "v/implementer#0"], "findings": 3,
        "decisions": 4, "latest": {"id": "d-<b>", "at": 1_700_000_000},
        "tokens": {"sum": 0, "reported": 0, "results": 0}});
    let mut unnumbered = started.clone();
    unnumbered["name"] = json!("notes-on-it");
    let mut launched = started.clone();
    launched["at_work"] = json!(["v/implementer#0"]);
    // (the case, the core's answer, the rows, what the note in their place holds, null with none)
    let cases = json!([
        ["a run", started, rows("specs/<b>.md", "<i>b</i>", [12, 2, 4, 3]), null],
        ["a spec with no number", unnumbered, rows("notes-on-it", "<i>b</i>", [12, 2, 4, 3]), null],
        ["no run", {"run": "none"}, [], "rigger run <spec>"],
        ["not started", {"run": "not-started"}, [], ""],
        ["not read", {"error": "fold_reset: <b>why</b>"}, [], "fold_reset: <b>why</b>"],
    ]);
    let drive = format!(
        r#"{CARD}
        const notes = [says("before the run is read")];
        await settle();
        for (const [what, answer, want, holds] of {cases}) {{
          let asked = null;
          CORE.view = function(given){{ asked = [given.name, given.position]; return answer; }};
          slide(5);
          same(asked, ["figures", 5], what + ": what the core is asked");
          same(saidBy(["runLatest"]), [holds === null ? "Latest decision d-<b> \u00b7 22:13" : null],
            what + ": the line under the rows");
          if (holds === null) {{ shows(want, what); continue; }}
          const note = says(what);
          same(note.includes(holds), true, what + ": " + note);
          notes.push(note);
        }}
        same(new Set(notes).size, notes.length, "each note says another thing");

        CORE.launch_push = function(){{ return {{ is_new: true }}; }};
        CORE.view = function(){{ return {launched}; }};
        source.on.launch({{ data: "{{}}" }});
        shows({at_work}, "an agent is launched again, which makes no record of the run");
        "#,
        at_work = rows("specs/<b>.md", "<i>b</i>", [12, 1, 4, 3]),
    );
    drive_page(
        "",
        "UTC",
        true,
        &drive,
        "the card says each form of the answer",
    );
}

/// A TIME IS TOLD ON THE 24-HOUR CLOCK in a locale that tells it by 12 hours: the latest decision's clock as
/// hours and minutes alone, in the evening as at midnight, and under the pointer its date and time with the
/// short name of the reader's zone.
#[test]
fn the_latest_decision_is_timed_on_a_24_hour_clock_with_its_zone_under_the_pointer() {
    let drive = r#"
        await settle();
        for (const [at, clock] of [["2027-01-03T00:46:07Z", "18:46"], ["2027-01-02T06:00:00Z", "00:00"]]) {
          CORE.view = function(){ return { run: "started", spec: "specs/1-a.md", name: "", base: "main", spawns: 0,
            at_work: [], findings: 0, decisions: 1, latest: { id: "d-1", at: Date.parse(at) / 1000 },
            tokens: { sum: 0, reported: 0, results: 0 } }; };
          slide(5);
          same([saidBy(["runLatest"])[0], document.getElementById("runLatest").title],
            ["Latest decision d-1 \u00b7 " + clock, "Jan 2, 2027, " + clock + " CST"], at);
        }
        "#;
    let claim = "the latest decision's time";
    drive_page("", "America/Chicago", true, drive, claim);
}

/// A CONSOLE WHOSE RUN FAILED TO LOAD says on the card why it has no rows.
#[test]
fn the_card_says_why_the_run_cannot_be_told() {
    let drive = format!(
        r#"{CARD}
        snapshotRefused = "dash: <b>no store</b>";
        await settle();
        const note = says("the run is not read");
        same(note.includes("dash: <b>no store</b>"), true, note);
        "#
    );
    drive_page("", "UTC", true, &drive, "the card says why it has no rows");
}

/// THE CARD COUNTS THE RUN'S DECISIONS AND NAMES THE LATEST: given a run in which its planner, the
/// operator and another agent each decided one thing, and then a message, a receipt, an account and a
/// decision whose body cannot be read were recorded, when its console is open, then the built dash's page
/// shows three decisions, and under the rows the id and clock time, in the reader's zone, of the other
/// agent's, with its date under the pointer; stepped back to before that one it shows two and names the
/// operator's, and at the run's start none and no line. WHEN another run starts, THEN the card shows its
/// count of none and no line, and then its decisions alone.
#[test]
fn the_card_counts_the_decisions_and_names_the_latest() {
    let project = temp_store_project();
    let root = project.path();
    let seed = |events: Vec<Event>| {
        for event in events {
            seed_on_the_run(root, event);
        }
    };
    let decided = |id: &str| decision(json!({"id": id, "summary": "chosen"}));
    // One of an agent of the run: one that names no run is the project's, and the page is not sent it.
    let sender = Agent {
        run: "r1".to_string(),
        spawn: "a/implementer#0".to_string(),
        piece: None,
    };
    let message = sent(root, Act::Tells, Some(&sender), &[], "the list moves");
    seed(vec![
        start("r0", "specs/9-before.md", "before"),
        decided("d-before"),
        start("r1", "specs/325-the-frame.md", "main"),
        decided("d-plan").with_meta(META_SPAWN, "plan/implementer#0"),
        decided("d-operator"),
        decided("d-<lens>").with_meta(META_SPAWN, "a/lens:sdet#0"),
        message,
        receipt("1", "receipts/session/s", "s", &[], Vec::new()),
        decision(piece_account("a", "drawn", "")).with_meta(META_SPAWN, "a/implementer#0"),
        ev(TYPE_DECISION_MADE, "{"),
    ]);
    let log = read_run_events(root);
    let (started, operator, lens) = (log[2].position, &log[4], &log[5]);

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let fed = snapshot["events"].as_array().unwrap().iter();
    let fed: Vec<u64> = fed.map(|e| e["position"].as_u64().unwrap()).collect();
    let of_the_run: Vec<u64> = log[2..].iter().map(|e| e.position).collect();
    assert_eq!(fed, of_the_run, "premise: the page is sent each record");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);
    seed(vec![
        start("r2", "specs/10-more.md", "release/2"),
        decided("d-next"),
    ]);
    let second = [(); 2].map(|()| next_frame(&mut stream, "event").data);
    let next_at = unix_seconds(read_run_events(root).last().unwrap().recorded_at);

    let drive = format!(
        r#"{CARD}
        const latest = function(id, secs, when){{
          const date = timeSaid(secs), clock = date.match(/\d\d:\d\d/)[0];
          same([saidBy(["runLatest"])[0], document.getElementById("runLatest").title],
            ["Latest decision " + id + " \u00b7 " + clock, date], when); }};
        const noLine = function(when){{ same(saidBy(["runLatest"]), [null], when); }};

        shows({live}, "live"); latest("d-<lens>", {lens_at}, "live");
        same(document.getElementById("runCard").kids[9].title !== "", true, "what is counted, under the pointer");
        slide({before_lens}); shows({two}, "stepped back to before the last decision");
        latest("d-operator", {operator_at}, "stepped back to before the last decision");
        slide({started}); shows({at_start}, "a run with no decision yet"); noLine("no decision");
        key("End"); latest("d-<lens>", {lens_at}, "live again");
        slide({started} - 1); says("a moment before the start"); noLine("before the start");
        key("End");

        const [START, DECIDED] = {second};
        source.on.event({{ data: START }}); shows({new_start}, "the new run at its start");
        noLine("the new run has decided nothing");
        source.on.event({{ data: DECIDED }}); shows({new_one}, "the new run's decision alone");
        latest("d-next", {next_at}, "the new run's decision");
        "#,
        second = json!(second),
        live = rows("325", "main", [0, 0, 3, 0]),
        two = rows("325", "main", [0, 0, 2, 0]),
        at_start = rows("325", "main", [0, 0, 0, 0]),
        new_start = rows("10", "release/2", [0, 0, 0, 0]),
        new_one = rows("10", "release/2", [0, 0, 1, 0]),
        before_lens = lens.position - 1,
        lens_at = unix_seconds(lens.recorded_at),
        operator_at = unix_seconds(operator.recorded_at),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page(
        "",
        "Asia/Kolkata",
        true,
        &drive,
        "the card counts the run's decisions",
    );
}
