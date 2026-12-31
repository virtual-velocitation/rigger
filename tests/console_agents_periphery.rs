//! Periphery tests for spec 302's Agents view: who is at work now. The built binary's dash is asked
//! for the agents beside `rigger status --json` over one store, as a run starts, is held twice and
//! ends; and the served page's own script is run under node, over the stand-in browser of
//! `console_page`, for what a person reads of each agent, what stands in the list's place with none
//! at work or a read that failed, and when the page asks again.

use crate::common;
use crate::console_page::{dash_over, drive_page, json_at};
use rigger::progress::STARTING;

use common::cli::{
    another_project_records, append_run_events, configure_workdir, current_run_id_of,
    init_event_log, one_unanswered_spawn, plant_marker, rigger_file, run_rigger_ok, seed_owned,
    seed_released_hold, seed_run_events, start_run, temp_rigger_project, with_run_store,
    with_store_file, SPAWN,
};
use common::fixtures::{dated_ago, run_held_event, subdirectory_of, temp_git_project_with_commit};
use common::git::{nested_worktree, relocated_worktree};
use common::served::{body_of, http_probe};
use rigger::eventstore::ExpectedRevision;
use rigger::progress::AgentProgress;
use rigger::run::RunHeld;
use rigger::spawn::{SpawnResult, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// The route the page asks for the agents at work.
const AGENTS: &str = "/api/console/agents";

/// The agents `rigger status --json` prints, without what it says of the dash, which has no id.
fn status_agents(root: &std::path::Path) -> Vec<Value> {
    let printed = run_rigger_ok(root, &["status", "--json"]);
    let printed: Vec<Value> = serde_json::from_str(printed.trim()).unwrap();
    (printed.into_iter())
        .filter(|entry| entry.get("id").is_some())
        .collect()
}

/// GIVEN one running dash, WHEN it is asked for the agents before any run, while two are at work in a
/// run released from one hold and held again, and once both have answered, THEN it lists the agents
/// `rigger status --json` prints then, in that order and with nothing different but the role added,
/// each age between the one printed just before and the one just after.
#[test]
fn the_built_dash_lists_the_agents_rigger_status_prints() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    assert_eq!(json_at(&served, AGENTS)["agents"], json!([]), "no log");
    assert!(
        !rigger_file(root, "events.db").exists(),
        "the read makes no log"
    );

    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    let (busy, starting) = ("a/implementer#0", "b/lens:sdet#1");
    seed_run_events(root, &[("UnitStarted", r#"{"id":"a"}"#)]);
    for (id, unit) in [(busy, "a"), (starting, "b"), ("c/adversary#0", "c")] {
        let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": "go"});
        seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    }
    let answered = |id: &str| {
        let result = serde_json::to_string(&SpawnResult::ok(id, "done")).unwrap();
        seed_run_events(root, &[(TYPE_SPAWN_RESULT, &result)]);
    };
    answered("c/adversary#0");
    let run_id = current_run_id_of(root).unwrap();
    with_store_file(root, "progress.db", |store| {
        let report = AgentProgress {
            id: busy.to_string(),
            activity: "ran <b>the tests</b>".to_string(),
            revision: None,
        };
        rigger::progress_store::append_stamped(store, &run_id, &report, "a report").unwrap();
    });
    // Last touched 17 h 10 min ago, five minutes before a hold released five minutes ago; a second
    // hold has stood for two minutes. That leaves eight minutes outside the holds.
    let scratch = common::default_scratch_root(root);
    let marker = rigger::liveness::marker_path(scratch.to_str().unwrap(), &run_id, busy).unwrap();
    plant_marker(&marker, 17 * 3600 + 600);
    seed_released_hold(root, 17 * 3600 + 300, 300);
    with_run_store(root, |store| {
        let held = dated_ago(run_held_event(&RunHeld::default()), 120);
        store
            .append(rigger::conductor::STREAM, ExpectedRevision::Any, &[held])
            .unwrap();
    });

    let before = status_agents(root);
    let answer = json_at(&served, AGENTS);
    let after = status_agents(root);
    let agents = answer["agents"].as_array().unwrap();
    let named = |rows: &[Value]| -> Vec<Value> {
        (rows.iter())
            .map(|row| {
                let mut row = row.clone();
                for age in ["activity_age_s", "liveness_age_s", "milestone_age_s"] {
                    if let Some(age) = row.get_mut(age) {
                        *age = json!("aged");
                    }
                }
                row
            })
            .collect()
    };
    let with_roles: Vec<Value> = (named(&before).into_iter().zip(["implementer", "lens:sdet"]))
        .map(|(mut row, role)| {
            row["role"] = json!(role);
            row
        })
        .collect();
    assert_eq!(before.len(), 2, "status prints both: {before:?}");
    assert_eq!(named(agents), with_roles);
    for age in ["activity_age_s", "liveness_age_s", "milestone_age_s"] {
        let of = |rows: &[Value]| rows[0][age].as_u64().unwrap();
        // The dash reads a marker's age in whole seconds before this route counts the holds out of
        // it, so it may read one second under what status reads.
        let between = of(&before).saturating_sub(1)..=of(&after);
        assert!(between.contains(&of(agents)), "{age}: {answer} {before:?}");
    }
    let silent = agents[0]["liveness_age_s"].as_u64().unwrap();
    assert!((479..600).contains(&silent), "outside both holds: {silent}");

    answered(busy);
    answered(starting);
    assert_eq!(status_agents(root), Vec::<Value>::new(), "none by status");
    assert_eq!(
        json_at(&served, AGENTS)["agents"],
        json!([]),
        "none at work"
    );
}

/// GIVEN a log that is no database, WHEN the built dash is asked for the agents, THEN it answers a
/// 500 with the reason, and the next answer over a log stands again.
#[test]
fn a_store_the_built_dash_cannot_read_is_no_answer_of_none_at_work() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let db = rigger_file(root, "events.db");
    std::fs::write(&db, "this is no database, whatever its name").unwrap();
    let why = rigger::eventstore::sqlite::Store::open(db.to_str().unwrap());
    let why = why.err().unwrap().to_string();
    let answer = http_probe(&served, AGENTS).expect("the dash answers");
    assert_eq!(
        (answer.lines().next(), body_of(&answer)),
        (
            Some("HTTP/1.1 500 Internal Server Error"),
            format!("dash: reading the store failed: {why}").as_str()
        )
    );
    std::fs::remove_file(&db).unwrap();
    init_event_log(root);
    with_run_store(root, |store| {
        append_run_events(store, &[("RunStarted", r#"{"run":"r1"}"#)])
    });
    assert_eq!(json_at(&served, AGENTS)["agents"], json!([]));
}

/// `drive` with what it reads and answers: `held`, an element of the Agents view by its id, `place`,
/// what stands there as `[the rows or null with no table shown, the words in the list's place or
/// null, the moment it is of or null]`, `when`, a time in the reader's own zone, and the answers
/// `NONE`, `ONE` and `TWO`, judged at `AS_OF`, 23:30:10 on 1 January 2026 UTC, which is the next day
/// in Tokyo and the same evening in New York.
fn over_the_answers(drive: &str) -> String {
    let as_of = 1_767_310_210_u64;
    let markup = "<img src=x onerror=alert(1)>";
    let one = json!({"id": "a/implementer#0", "unit": "a", "stage": "a", "role": "implementer",
        "latest_activity": "ran the tests", "activity_age_s": 0, "liveness_age_s": 1});
    let busy = json!({"id": format!("<i>{markup}"), "unit": format!("piece {markup}"), "stage": "s",
        "role": format!("role {markup}"), "latest_activity": format!("doing {markup}"),
        "activity_age_s": 86_410, "liveness_age_s": 3_700, "last_milestone": "UnitStarted",
        "milestone_age_s": 9});
    let starting = json!({"id": "b/lens:sdet#1", "unit": "b", "stage": "b", "role": "lens:sdet",
        "latest_activity": "starting"});
    let answer = |agents: &[Value]| json!({"as_of": as_of, "agents": agents});
    format!(
        r#"
        const AS_OF = {as_of}, NONE = {}, ONE = {}, TWO = {};
        const held = function(id){{ const e = document.getElementById(id);
          if (!e || e.within !== "agents") throw new Error("the Agents view holds no element " + id); return e; }};
        const said = function(id){{ return held(id).hidden ? null : held(id).textContent; }};
        const place = function(){{ return [held("agentsTable").hidden ? null
          : held("agents").kids.map(function(tr){{ return tr.kids.map(texts); }}), said("agentsNone"), said("agentsAsOf")]; }};
        const when = function(seconds){{ return new Date(seconds * 1000).toLocaleString(undefined,
          {{ dateStyle: "medium", timeStyle: "short", timeZone: process.env.TZ }}); }};
        const ONE_ROW = [["a"], ["implementer", "a/implementer#0"], ["ran the tests"], [when(AS_OF), "0s ago"], ["1s ago outside holds"]];
        {drive}
        "#,
        answer(&[]),
        answer(&[one]),
        answer(&[busy, starting]),
    )
}

/// WHAT A ROW READS, in two zones: the piece, the role with the id that names the agent, what it last
/// reported doing, when in the reader's own zone and how long ago, and its sign of life in the words
/// `rigger status` uses, each as the text it is; `starting` and dashes for one that has reported
/// nothing and has no marker; in the order answered, beside the moment the answer is of.
#[test]
fn the_view_lists_each_agent_as_text_with_its_report_and_sign_of_life() {
    let drive = over_the_answers(
        r#"
        same(place(), [null, null, null], "nothing is said before an answer");
        askedAgents[0](true, TWO); await settle();
        const M = "<img src=x onerror=alert(1)>";
        same(place(), [[
          [["piece " + M], ["role " + M, "<i>" + M], ["doing " + M], [when(AS_OF - 86410), "86410s ago"], ["3700s ago outside holds"]],
          [["b"], ["lens:sdet", "b/lens:sdet#1"], ["starting"], ["-"], ["-"]],
        ], null, "As of " + when(AS_OF)], "both agents");
        "#,
    );
    for tz in ["Asia/Tokyo", "America/New_York"] {
        let claim = format!("the Agents view lists the agents as {tz} reads them");
        drive_page("#/agents", tz, true, &drive, &claim);
    }
}

/// IN THE LIST'S PLACE: with none at work it says so; a read that is refused or lost says why, with
/// no row and no moment of an earlier answer, and never that none is at work; and each answer
/// replaces what the one before drew. The page's core and snapshot failing changes none of it.
#[test]
fn the_place_of_the_list_says_none_is_at_work_or_why_it_cannot_tell() {
    let drive = over_the_answers(
        r#"
        const AT = "As of " + when(AS_OF);
        for (const [n, [what, answer, want]] of [
          ["none", function(ask){ ask(true, NONE); }, [null, "No agent is at work.", AT]],
          ["one", function(ask){ ask(true, ONE); }, [[ONE_ROW], null, AT]],
          ["refused", function(ask){ ask(false, "dash: <b>why</b>"); }, [null, "The agents could not be read: dash: <b>why</b>", null]],
          ["none again", function(ask){ ask(true, NONE); }, [null, "No agent is at work.", AT]],
          ["lost", function(ask){ ask.lost("Failed to fetch"); }, [null, "The agents could not be read: Failed to fetch", null]],
          ["one again", function(ask){ ask(true, ONE); }, [[ONE_ROW], null, AT]],
        ].entries()) {
          answer(askedAgents[n]); await settle(); same(place(), want, what); elapse();
        }
        same(failures("agents"), [], "each is said in the list's place alone");
        "#,
    );
    for boots in [true, false] {
        let claim = format!("the Agents view says what stands, its core loading: {boots}");
        drive_page("#/agents", "UTC", boots, &drive, &claim);
    }
}

/// THE PRESENT WHATEVER THE SLIDER SHOWS: the view says that the slider does not move it, live and
/// stepped back, and moving the slider neither asks anew nor changes what is drawn.
#[test]
fn the_view_shows_the_present_while_the_slider_is_back_and_says_so() {
    let drive = over_the_answers(
        r#"
        const SAYS = "Who is at work now: the time slider does not move this list.";
        same(said("agentsNow"), SAYS, "before an answer");
        await settle(); askedAgents[0](true, ONE); await settle();
        const drawn = place(), count = askedAgents.length;
        slide(1); await settle(); cursor("event 1/5 . replay", "stepped back");
        same([said("agentsNow"), place(), askedAgents.length], [SAYS, drawn, count], "stepped back");
        elapse(); same(askedAgents.length, count + 1, "it keeps current while the slider is back");
        askedAgents[count](true, NONE); await settle();
        same(place(), [null, "No agent is at work.", "As of " + when(AS_OF)], "with the present");
        "#,
    );
    let claim = "the Agents view shows the present whatever the slider shows";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// WHEN THE PAGE ASKS: when the view is shown and never while it is hidden, and again three seconds
/// after each answer, a failed one too, for as long as it is shown. However often it is shown, one
/// request is under way at most and one timer waits.
#[test]
fn the_view_asks_again_by_itself_while_it_is_shown_and_stops_when_it_is_hidden() {
    let drive = over_the_answers(
        r#"
        const count = function(want, when){ same(askedAgents.length, want, when); };
        await settle(); count(0, "a hidden view asks for nothing");
        tab("agents"); tab("agents"); count(1, "shown twice, it asks once");
        same(elapse(), [], "and nothing waits beside the request");
        askedAgents[0](true, ONE); await settle(); count(1, "an answer asks for nothing at once");
        same(elapse(), [3000], "one timer after the answer"); count(2, "which asks again");
        askedAgents[1](false, "down"); await settle();
        same(elapse(), [3000], "and after a failure"); count(3, "which asks again too");
        askedAgents[2](true, ONE); await settle();
        tab("agents"); count(4, "shown again, it asks at once");
        same(elapse(), [], "in the place of the timer that waited");
        askedAgents[3](true, ONE); await settle();
        tab("plan"); same(elapse(), [3000], "the timer of a view that was left"); count(4, "asks for nothing");
        same(elapse(), [], "and none is set after it");
        tab("agents"); count(5, "shown once more"); tab("plan");
        askedAgents[4](true, NONE); await settle(); elapse(); count(5, "left while it asked");
        same(elapse(), [], "it stops");
        "#,
    );
    let claim = "the Agents view keeps current while it is shown";
    drive_page("", "UTC", true, &drive, claim);
}

/// WHAT A PERSON READS OF THE BUILT DASH'S OWN ANSWER: an agent the log holds, its piece, role, id
/// and report, and the sign of life its marker gives.
#[test]
fn the_view_reads_the_built_dashs_own_answer() {
    let project = temp_rigger_project();
    let root = project.path();
    let state = tempfile::tempdir().unwrap();
    init_event_log(root);
    start_run(root, "r1", "specs/x.md");
    let id = "u-a/implementer#0";
    let request = json!({"id": id, "unit": "u-a", "stage": "u-a", "prompt": "go"});
    seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
    let (_dash, served) = dash_over(root, state.path());
    let answer = json_at(&served, AGENTS);
    let drive = over_the_answers(&format!(
        r#"
        const REAL = {answer};
        askedAgents[0](true, REAL); await settle();
        same(place(), [[[["u-a"], ["implementer", "{id}"], ["{STARTING}"], ["-"], ["-"]]], null,
          "As of " + when(REAL.as_of)], "the built dash's answer");
        "#
    ));
    let claim = "the Agents view reads the built dash's answer";
    drive_page("#/agents", "UTC", true, &drive, claim);
}

/// THE CURRENT RUN OF THE OPEN PROJECT ALONE, in the words `rigger status` prints for a person: from
/// wherever in the project the dash is opened, over a log that also holds an earlier run's agents that
/// never answered and a later run of another project. An agent whose id the earlier run used too says
/// nothing of what was reported, or of the marker that was touched, in that run.
#[test]
fn the_view_says_what_rigger_status_prints_of_the_current_run_of_the_open_project() {
    // (where the dash is opened, the directory that placement makes)
    type Placement = (&'static str, fn(&Path) -> PathBuf);
    let placements: [Placement; 4] = [
        ("the root", Path::to_path_buf),
        ("a subdirectory", subdirectory_of),
        ("a nested worktree", |root| {
            nested_worktree(root, "rigger-wt-agents")
        }),
        ("a relocated worktree", |root| {
            relocated_worktree(root, "rigger-wt-agents")
        }),
    ];
    for (placement, place) in placements {
        let repo = temp_git_project_with_commit();
        let root = &repo.path().canonicalize().unwrap();
        init_event_log(root);
        let (_workdir, scratch) = configure_workdir(root, "");
        let touched = |run: &str, id: &str, ago: u64| {
            let marker = rigger::liveness::marker_path(&scratch, run, id).unwrap();
            plant_marker(&marker, ago);
        };
        let requested = |id: &str, unit: &str| {
            let request = json!({"id": id, "unit": unit, "stage": unit, "prompt": "go"});
            seed_run_events(root, &[(TYPE_SPAWN_REQUESTED, &request.to_string())]);
        };
        seed_owned(root, &one_unanswered_spawn("r1", None));
        requested("old/implementer#0", "old");
        run_rigger_ok(root, &["progress", SPAWN, "did the earlier run's work"]);
        touched("r1", SPAWN, 5);
        let lens = "b/lens:sdet#1";
        seed_owned(root, &one_unanswered_spawn("r2", None));
        requested(lens, "b");
        run_rigger_ok(root, &["progress", lens, "read <b>the diff</b>"]);
        touched("r2", lens, 100);
        another_project_records(root, &one_unanswered_spawn("x1", None));

        let printed = run_rigger_ok(root, &["status"]);
        let lines: Vec<&str> = printed.lines().collect();
        let said: Vec<Value> = (lines.windows(2))
            .filter_map(|pair| {
                let doing = pair[1].trim().strip_prefix("doing: ")?;
                let id = pair[0].trim().split(" [").next().unwrap();
                Some(json!([
                    id,
                    doing.split(" | last store event").next().unwrap()
                ]))
            })
            .collect();
        assert_eq!(said.len(), 2, "status prints both agents: {printed}");

        let state = tempfile::tempdir().unwrap();
        let (_dash, served) = dash_over(&place(root), state.path());
        let answer = json_at(&served, AGENTS);
        let drive = format!(
            "const REAL = {answer}, SAID = {}, NOTHING = {};",
            json!(said),
            json!(STARTING)
        ) + r#"
            // The two were read moments apart, so an age is held to its words and not its number.
            const aged = function(words){ return words.replace(/\d+s ago/g, "Ns ago"); };
            askedAgents[0](true, REAL); await settle();
            const drawn = place()[0];
            same(drawn.map(function(row){ return [row[0][0], row[1][0]]; }),
              [["a", "implementer"], ["b", "lens:sdet"]], "each piece and role");
            same(drawn.map(function(row){
                return [row[1][1], aged(row[2][0] + " (" + row[3].slice(-1)[0] + ") | heartbeat " + row[4][0])]; }),
              SAID.map(function(said){ return [said[0], aged(said[1])]; }), "as rigger status prints them");
            same(SAID.map(function(said){ return aged(said[1]); }), [NOTHING + " (-) | heartbeat -",
              "read <b>the diff</b> (Ns ago) | heartbeat Ns ago outside holds"], "of this run alone");
            "#;
        let claim = format!("the Agents view says what rigger status prints, from {placement}");
        let drive = over_the_answers(&drive);
        drive_page("#/agents", "UTC", true, &drive, &claim);
    }
}
