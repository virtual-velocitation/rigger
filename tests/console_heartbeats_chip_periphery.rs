//! Periphery for the heartbeats chip of the console's health strip (spec 325): how many of the agents at
//! work no "No sign of life" matter names, and whether one stands. The served page's own script is run
//! under node, over the stand-in browser of `console_page`, for a run the built dash sends, folded by the
//! core it serves.
//!
//! NOT OWNED HERE: when that matter stands (`rigger-domain`'s `matters.rs` tests), what the rail draws of it
//! (`console_needs_you_periphery`), and when the page has stopped updating or the record cannot be read
//! (`console_health_strip_periphery`).

use crate::common;
use crate::console_health_strip_periphery::STRIP;
use crate::console_page::{drive_page, over_the_served_core};

use common::cli::{a_silent_agent, dash_over, json_at, seed_on_the_run, start_run};
use common::cli::{read_run_events, temp_store_project};
use common::fixtures::{at, held_event, of_unit, released_event, requested_spawn};
use common::served::{next_frame, open_stream};
use rigger::eventstore::Event;
use rigger::ledger::TYPE_UNIT_STARTED;
use rigger::matters::{About, Matter};
use rigger::spawn::{SpawnEvent, SpawnResult};
use serde_json::{json, Value};

/// The driver's `beats`, which holds the chip to a state and its text, and `grey`, which holds it to no
/// known state and no number and answers its words; `tell`, which streams the run's matters; and `comes`,
/// which streams one record.
const CHIP: &str = r#"
const beats = function(state, text, when){ const c = chip("heartbeats"); same([c.state, c.text], ["sig " + state, text], when); return c.said; };
const grey = function(when){ return beats("stale", "heartbeats", when); };
const tell = function(matters){ frame("matters", { matters: matters }); };
const comes = function(data){ source.on.event({ data: data }); };
"#;

/// The "No sign of life" matter that names `agents`, as the dash sends it.
fn silent(agents: &[&str]) -> Value {
    let agents = agents.iter().map(|agent| agent.to_string()).collect();
    let matter = Matter {
        about: About::Agents(agents),
        ..a_silent_agent(
            "",
            at(1_767_310_200),
            at(1_767_319_200),
            false,
            String::new(),
        )
    };
    matter.json()
}

/// THE HEARTBEATS CHIP (spec 325), first in the strip: given a run with two agents at work, it counts those
/// of them that no "No sign of life" matter the page holds names, red exactly while one stands, a hold of
/// the run included, and green while none does; AND it is grey with no number, each time in words of its
/// own, before the page knows of the matters and of whether the run is held, while the run is held and no
/// matter stands, at every earlier moment, one the newest record became included, before the run's start,
/// while the page has stopped updating and while the record cannot be read, whatever matter stands.
#[test]
fn the_heartbeats_chip_counts_the_agents_at_work_no_matter_names() {
    let project = temp_store_project();
    let root = project.path();
    let (builder, lens) = ("a/implementer#0", "a/lens:sdet#0");
    start_run(root, "r1", "specs/x.md");
    for event in [
        of_unit(TYPE_UNIT_STARTED, "a"),
        requested_spawn(builder),
        requested_spawn(lens),
    ] {
        seed_on_the_run(root, event);
    }
    let started = read_run_events(root)[0].position;

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let head = snapshot["head"].as_u64().unwrap();
    let mut stream = open_stream(served.parse().unwrap(), head);
    let mut streamed = |event: Event| {
        seed_on_the_run(root, event);
        next_frame(&mut stream, "event").data
    };
    let ends = |agent: &str| SpawnResult::ok(agent, "done").to_event().unwrap();
    let coming = [
        held_event("the operator stops the run", "operator"),
        released_event("operator", 1),
        ends(lens),
        ends(builder),
    ]
    .map(&mut streamed);

    let drive = format!(
        r#"{STRIP}{CHIP}
        const [HELD, RELEASED, LENS_ENDS, BUILDER_ENDS] = {coming}, BOTH = {both}, BUILDER = {one};
        const places = ["health", "heartbeatsChip"].map(function(id){{ return __ALL.indexOf(document.getElementById(id)); }});
        same(places[1], places[0] + 1, "first in the strip");
        const said = [];
        await opened(); said.push(grey("before any matters arrived"));
        tell([]); said.push(grey("before the workflow is read, in whose stages what is next says that the run is held"));
        askedWorkflow.forEach(function(ask){{ ask(true, {{ stages: [] }}); }}); await settle();
        beats("good", "heartbeats 2 of 2", "no matter");
        const red = beats.bind(null, "crit");

        tell([BOTH]);
        const named = red("heartbeats 0 of 2", "the matter names both");
        same({agents}.map(function(agent){{ return named.includes(agent); }}), [true, true], named);
        tell([BUILDER]); red("heartbeats 1 of 2", "the matter names one of them");
        tell([Object.assign({{}}, BOTH, {{ kind: "nothing_moving" }})]); beats("good", "heartbeats 2 of 2", "a matter of another kind");

        // Each with the matter and without: the moment shown, the page and the record.
        for (const [matters, state, text] of [[[], "good", "heartbeats 2 of 2"], [[BOTH], "crit", "heartbeats 0 of 2"]]) {{
          tell(matters);
          key("ArrowLeft"); const past = grey("stepped back, " + state);
          key("ArrowRight"); same(document.getElementById("range").value, "{head}", "premise: stepped to the newest"); beats(state, text, "the newest record, stepped to");
          slide({started} - 1); const before = grey("before the start, " + state);
          key("End"); beats(state, text, "live again");
          drop(); const dropped = grey("the page has stopped updating, " + state);
          source.onopen(); beats(state, text, "it is updated again");
          read("row 7 is no record"); const failed = grey("store is red, " + state);
          same(failed.includes("row 7 is no record"), true, failed);
          read(null); beats(state, text, "the record reads again");
          if (!matters.length) said.push(past, before, dropped, failed);
          else same([past, before, dropped, failed], said.slice(2), "the same words whatever matter stands");
        }}

        comes(HELD); red("heartbeats 0 of 2", "held, with the matter");
        tell([]); said.push(grey("held, and no matter"));
        key("ArrowLeft"); key("ArrowRight"); same(grey("held, at the newest record stepped to"), said[said.length - 1], "says that it is held");
        comes(RELEASED); same(grey("a record arrives while the slider stays"), said[2], "what was the newest is a past moment");
        key("End"); beats("good", "heartbeats 2 of 2", "released");

        tell([BOTH]); comes(LENS_ENDS); red("heartbeats 0 of 1", "one ended before the next matters arrive");
        tell([]); beats("good", "heartbeats 1 of 1", "the next arrive");
        comes(BUILDER_ENDS); beats("good", "heartbeats 0 of 0", "no agent at work");
        tell([BOTH]); red("heartbeats 0 of 0", "the matter stands though each agent it names ended");
        same(new Set(said).size, said.length, "each grey says another thing");
        "#,
        coming = json!(coming),
        both = silent(&[builder, lens]),
        one = silent(&[builder]),
        agents = json!([builder, lens]),
    );
    let drive = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &drive)
    );
    drive_page("", "UTC", true, &drive, "the chip follows the run");
}

/// WITH NOTHING READ OF A RUN the chip is grey with no number and says why: before the page is read, where
/// its opening failed, and, though the page is updated and its matters are read, with no run recorded.
#[test]
fn the_heartbeats_chip_is_grey_where_no_run_is_told() {
    let project = temp_store_project();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(project.path(), state.path());
    let snapshot = json_at(&served, "/api/console/snapshot");
    let no_run = format!(
        r#"{STRIP}{CHIP}
        await opened(); tell([]);
        const said = grey("no run");
        same(said.includes("rigger run <spec>"), true, said);"#
    );
    let no_run = format!(
        "Object.assign(SNAPSHOT, {snapshot});\n{}",
        over_the_served_core(state.path(), &no_run)
    );
    let unread = format!(
        r#"{STRIP}{CHIP}
        snapshotRefused = "no store";
        const loading = grey("before the page is read"); await settle();
        same(grey("its opening failed") === loading, false, "it says that the page is no longer loading");"#
    );
    for (drive, claim) in [(no_run, "no run"), (unread, "the run is not read")] {
        drive_page("", "UTC", true, &drive, claim);
    }
}
