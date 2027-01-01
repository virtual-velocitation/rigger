//! Periphery for spec 93, criterion 4 ("ONE FOLD"): `rigger status` (`cmd_status` in the
//! binary) prints its statusline and its needs-you lines through `rigger::console`'s
//! [`console::fold`], never a second, independently-composed copy of either. The statusline is
//! the first line of a run that is neither held nor started and records no dash URL; a started
//! run's goes under its run header, and a held run's status opens with its HELD line (spec 105,
//! WHAT A PERSON SEES), which this file drives through the real hold verbs.
//!
//! WHY THIS FILE. `cmd_status` is a PRIVATE free function in the `rigger` BINARY crate
//! (`src/main.rs`), unreachable from an integration-test crate under `tests/` other than by
//! spawning the compiled binary (mirrors `tests/cause_wire_periphery.rs`'s identical situation
//! for the same command's blocker lines). `console.rs`'s own colocated `mod tests` already
//! proves the fold itself (unit statuses agree with `ledger::project`, blockers with
//! `blocker::from_state`, the dock's needs-you arms, the statusline's health words) against
//! hand-built in-memory `Event`s; this file proves the OTHER half - that the real compiled
//! `rigger status`, reading a real on-disk store, prints exactly what that fold computes,
//! through a real `argv` -> `main()` -> `cmd_status` dispatch and a real SQLite round trip.
//!
//! It also drives where `rigger status` and its `--json` form show the run's matters (spec 322), each
//! line and value compared with what the matter's own functions answer. NOT OWNED HERE: when each kind
//! of matter stands (`rigger-driver`'s `matters.rs` tests and `tests/matters_periphery.rs`).

use crate::common;

use std::path::Path;
use std::time::Duration;

use common::cli::read_run_events;
use common::cli::run_rigger;
use common::cli::seed_run_events;
use common::cli::temp_store_project;
use common::cli::{
    a_run_ended_mid_unit, backdate_store_file_by, current_run_progress_events, driver_record,
    held_line_parts, plant_marker, release_the_unit, run_rigger_envs, run_rigger_ok, seed_a_run,
    seed_a_supervisor_beat, seed_on_the_run, seed_store, start_run, step_lock_free, write_scaffold,
    ISOLATED_WORKER, POLLS_BESIDE_A_RUN,
};
use common::fixtures::{
    a_harm, a_question, add_origin_main, claiming, cleanup, dated_ago, ended_unmerged, ev,
    git_ok_with_identity, git_out, hold_naming, landed_run, on_piece, raising, requested_spawn,
    run_held_event, temp_git_project_with_commit, wait_until_for, write_file,
};
use rigger::contextgraph::TYPE_DECISION_MADE;
use rigger::eventstore::Event;
use rigger::ledger::{self, AttentionEntry, HandOver, ATTENTION_HELD, ATTENTION_RELEASED};
use rigger::liveness;
use rigger::matters::{About, Due, Kind, Length, Matter, Who, MERGED_IN_ALTERED_FORM};
use rigger::operator_lines::{a_start_sets_it_going, NOT_YOURS_YET};
use rigger::progress::TYPE_SUPERVISOR_BEAT;
use rigger::run::{RunStarted, HOLD_BY_HOST};
use serde_json::{json, Value};

/// The reason the operator holds a run with in this file.
const REASON: &str = "a deploy is landing";

/// What `rigger status` lists under `needs you:` where nothing does.
const NOTHING_NEEDS_YOU: &str =
    "  Nothing needs a human right now. Walk away - you will be tapped.";

/// The operator's `rigger hold` on the current run, for [`REASON`].
const HOLD: &[&str] = &["hold", "--reason", REASON];

/// The operator's `rigger release` of the current run's hold.
const RELEASE: &[&str] = &["release"];

/// Hold `root`'s current run as the host does on a rate limit, needing no person.
fn seed_a_host_hold(root: &Path) {
    let hold = hold_naming("rate_limit", "wait it out", HOLD_BY_HOST);
    seed_on_the_run(root, run_held_event(&hold));
}

/// The fault the conductor-fault holds in this file name, over two lines.
const FAULT: &str = "worktree: git worktree add failed\nfatal: the path already exists";

/// Hold `root`'s current run as the conductor does on [`FAULT`], for the orchestrator.
fn seed_a_conductor_fault_hold(root: &Path) {
    seed_on_the_run(
        root,
        run_held_event(&common::fixtures::conductor_fault_hold(FAULT)),
    );
}

/// Hold `root`'s current run as the conductor does when [`FAULT`] recurs after a release, for a
/// person.
fn seed_a_recurred_fault_hold(root: &Path) {
    seed_on_the_run(
        root,
        run_held_event(&common::fixtures::recurred_fault_hold(FAULT)),
    );
}

/// Hold `root`'s current run as the host does on a failed login, needing a person.
fn seed_a_login_hold(root: &Path) {
    let hold = rigger::run::RunHeld {
        needs_person: true,
        ..hold_naming("auth", "log in again", HOLD_BY_HOST)
    };
    seed_on_the_run(root, run_held_event(&hold));
}

/// ONE FOLD, the CLI's use of the core: for a run with an escalated unit, `rigger status`'s
/// FIRST printed line is exactly `console::fold`'s `statusline` computed independently by this
/// test from a real store round trip, and the needs-you section names that unit through
/// `console::fold`'s own dock line - not a second, hand-composed rendering.
#[test]
fn rigger_status_first_line_and_needs_you_section_are_the_consoles_own_fold() {
    let proj = temp_store_project();
    let root = proj.path();
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-esc"}"#),
            ("UnitEscalated", r#"{"id":"u-esc"}"#),
        ],
    );

    let (out, err, ok) = run_rigger(root, &["status"]);
    assert!(ok, "rigger status must succeed: {err}");

    let events = read_run_events(root);
    let want =
        rigger::console::fold(&events, 3, root).expect("console::fold over the real read-back");

    let first_line = out.lines().next().unwrap_or("");
    assert_eq!(
        first_line, want.statusline,
        "the first printed line must be console::fold's own statusline; got:\n{out}"
    );

    assert!(
        out.contains("needs you:"),
        "a non-empty dock must print a needs-you section; got:\n{out}"
    );
    for line in want.dock.lines() {
        assert!(
            out.contains(&line),
            "expected the needs-you section to carry {line:?}; got:\n{out}"
        );
    }

    // ConsoleState.blockers (this criterion's third fold fact, alongside the statusline and
    // the dock): the escalated unit is ALSO a current blocker (spec 19a's classifier already
    // covers `Escalated`), so the SAME real run must print a "current blockers:" section
    // carrying console::fold's own blocker line - proving the field the "ONE FOLD" Done-when
    // names ("blockers") agrees with the real binary too, not only the statusline and the dock.
    assert!(
        out.contains("current blockers:"),
        "an escalated unit is also a current blocker; got:\n{out}"
    );
    for line in &want.blockers {
        assert!(
            out.contains(line.as_str()),
            "expected the current-blockers section to carry {line:?}; got:\n{out}"
        );
    }
}

/// The dock's OTHER needs-you arm - reject-recurrence, INCLUDING its resumed guard - proven
/// through the same real `argv` -> `cmd_status` -> real-store round trip the escalated arm
/// already gets above: the dock's reject-recurrence arm mirrors `blocker::classify`'s resumed
/// guard through the real binary, not only through `console.rs`'s own colocated unit test.
#[test]
fn rigger_status_needs_you_covers_the_reject_recurrence_arm() {
    let proj = temp_store_project();
    let root = proj.path();
    let threshold = rigger::blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD;
    let failed = format!(r#"{{"id":"u-fail","attempts":{threshold},"cause":"reject"}}"#);
    seed_run_events(
        root,
        &[
            // A unit at the reject-recurrence diagnose threshold, never resumed: must appear.
            ("UnitStarted", r#"{"id":"u-fail"}"#),
            ("UnitFailed", failed.as_str()),
            // A unit an operator has since resumed: must NOT appear - the resumed guard
            // dock's reject-recurrence arm now shares with blocker::classify.
            ("UnitStarted", r#"{"id":"u-resumed"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-resumed","attempts":3,"cause":"reject"}"#,
            ),
            ("UnitEscalated", r#"{"id":"u-resumed"}"#),
            (
                "UnitResumed",
                r#"{"unit":"u-resumed","attempts_granted":2,"by":"operator"}"#,
            ),
        ],
    );

    let (out, err, ok) = run_rigger(root, &["status"]);
    assert!(ok, "rigger status must succeed: {err}");

    let events = read_run_events(root);
    let want =
        rigger::console::fold(&events, 3, root).expect("console::fold over the real read-back");
    assert_eq!(
        want.dock.needs_you.len(),
        1,
        "fixture must exercise exactly the u-fail reject-recurrence arm, with u-resumed \
         excluded: {:?}",
        want.dock.needs_you
    );

    assert!(
        out.contains("needs you:"),
        "a non-empty dock must print a needs-you section; got:\n{out}"
    );
    for line in want.dock.lines() {
        assert!(
            out.contains(&line),
            "expected the needs-you section to carry {line:?}; got:\n{out}"
        );
    }

    // Pin the literal fact directly, independent of `want`: a regression in console::fold's
    // own dock logic (not only in cmd_status's wiring of it) would also break it.
    assert!(
        out.contains(&format!(
            "u-fail: {threshold} failed attempts, the loop is still remediating - audit the \
             findings (rigger-diagnose-churn)"
        )),
        "expected the reject-recurrence line for u-fail; got:\n{out}"
    );

    // The regression this round fixes, pinned through the real binary: a just-resumed unit
    // must not read as still-needs-you.
    assert!(
        !out.contains(&rigger::ledger::AttentionEntry::reject_recurrence("u-resumed", 3).line()),
        "a just-resumed unit must not appear as reject-recurrence; got:\n{out}"
    );
}

/// A clean run (no units at all) prints the console's `healthy` statusline as its first line,
/// and the needs-you section says so explicitly rather than rendering an empty header - so an
/// operator reading a quiet run's status never wonders whether the needs-you check even ran.
#[test]
fn rigger_status_reports_nothing_needs_you_on_a_clean_run() {
    let proj = temp_store_project();
    let root = proj.path();

    let (out, err, ok) = run_rigger(root, &["status"]);
    assert!(ok, "rigger status must succeed on an empty store: {err}");

    let first_line = out.lines().next().unwrap_or("");
    assert_eq!(first_line, "- . 0/0 units . healthy");
    assert!(
        out.contains("Nothing needs a human right now"),
        "an empty dock must say so explicitly; got:\n{out}"
    );
}

/// The console's needs-you/statusline surface is human-table-only: `--json` carries none of its text,
/// and its top level stays a bare array (spec 10/14's liveness contract).
#[test]
fn rigger_status_json_is_unaffected_by_the_console_surface() {
    let proj = temp_store_project();
    let root = proj.path();
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-esc"}"#),
            ("UnitEscalated", r#"{"id":"u-esc"}"#),
        ],
    );

    let (out, err, ok) = run_rigger(root, &["status", "--json"]);
    assert!(ok, "rigger status --json must succeed: {err}");
    let value: serde_json::Value = serde_json::from_str(out.trim()).expect("valid JSON");
    assert!(
        value.is_array(),
        "the top level must stay a bare array (spec 10/14's liveness contract): {out}"
    );
    assert!(
        !out.contains("needs you:"),
        "the console's human rendering must not leak into --json: {out}"
    );
}

/// `console::dock` and `console::statusline` are independently reachable PUBLIC library API,
/// not merely private helpers [`console::fold`] composes internally - any external consumer
/// (this test crate today, the WASM member crate criterion 2 builds tomorrow) can call them
/// directly and get the exact facts `fold` embeds. Proven over events a REAL SQLite
/// append/read-back round trip produced, not the hand-built in-memory `Event`s `console.rs`'s
/// own colocated `mod tests` uses - so a real store/serialization defect reaching either
/// function's inputs would show here even where it cannot show there. Also closes the two
/// `ConsoleState` fields (`units`, `blockers`) neither periphery test above independently
/// asserts, and the `UnitStatuses` type alias they are keyed by.
#[test]
fn console_dock_and_statusline_are_reachable_directly_over_a_real_store_round_trip() {
    let proj = temp_store_project();
    let root = proj.path();
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-esc"}"#),
            ("UnitEscalated", r#"{"id":"u-esc"}"#),
            ("UnitStarted", r#"{"id":"u-building"}"#),
        ],
    );

    let events = read_run_events(root);
    let run = rigger::ledger::project(&events).expect("project a real read-back stream");
    let waiting = rigger::questions::waiting(&events);
    let blockers = rigger::blocker::from_state(&run, 3, &waiting);

    // dock(): called directly, bypassing fold entirely.
    let dock = rigger::console::dock(&run, &events, &waiting, &[]);
    assert_eq!(dock.needs_you.len(), 1, "{:?}", dock.needs_you);
    assert_eq!(dock.needs_you[0].unit, "u-esc");
    assert_eq!(
        dock.lines(),
        vec!["u-esc: escalated after exhausting remediation"]
    );

    // statusline(): likewise called directly.
    let line = rigger::console::statusline(&run, &blockers, &dock);
    assert_eq!(line, "u-building . 0/2 units . needs-you");

    // fold() over the SAME real read-back stream must equal the direct calls above,
    // byte-for-byte - the ONE FOLD guarantee, proven this time on the two fields
    // (`units`, `blockers`) this file's other tests check only through their printed text.
    let state =
        rigger::console::fold(&events, 3, root).expect("fold the same real read-back stream");
    assert_eq!(state.units.get("u-esc"), Some(&"escalated"));
    assert_eq!(state.units.get("u-building"), Some(&"grounding"));
    assert_eq!(state.blockers, rigger::blocker::lines(&blockers));
    assert_eq!(state.dock, dock);
    assert_eq!(state.statusline, line);
}

/// Spec 105's WHAT A PERSON SEES through the compiled `rigger status`: given a started run the host
/// or the operator (through `rigger hold`) holds, when the operator asks for its status, then it
/// opens with the HELD line, ending that the run resumes by itself only for a host hold a
/// supervisor beat watched within 90 s, then the hold's detail a line each, indented; a conductor
/// fault's hold names the orchestrator's action, or a person's once the fault recurred after a
/// release; the statusline under the run header reads `held` while
/// the dock lists nothing but the hold, and `needs-you` beside any other entry; and the needs-you
/// section lists the open hold first, under its own cause and never an earlier released hold's,
/// for a hold whose latest `RunHeld` needs a person, and nothing for one that needs none. A hold
/// the operator released prints no HELD line and lists nothing.
/// `rigger status --line` prints that same statusline alone, and the statusline, the needs-you and
/// the current-blocker lines are `console::fold`'s own.
#[test]
fn rigger_status_shows_a_person_the_hold_in_its_held_line_statusline_and_needs_you_section() {
    struct Case {
        name: &'static str,
        /// The run's history past its start, before the operator acts.
        seed: fn(&Path),
        /// The verbs the operator runs, in order, before asking for the status.
        verbs: &'static [&'static [&'static str]],
        /// How long before the status the one supervisor beat landed, `None` for no beat.
        beat: Option<Duration>,
        /// The HELD line past its duration, `None` for no HELD line.
        held: Option<String>,
        /// The lines of the hold's detail the HELD line is followed by.
        detail: &'static [&'static str],
        statusline: &'static str,
        needs_you: Vec<String>,
    }
    let nothing: fn(&Path) = |_| {};
    let operator_held = format!("operator - {REASON}; rigger release ends it");
    let operator_entry = format!("run: held - operator - {REASON}");
    let host_released = "rate_limit - wait it out; rigger release ends it".to_string();
    let fault_lines: &[&str] = &[
        "worktree: git worktree add failed",
        "fatal: the path already exists",
    ];
    let orchestrator =
        rigger_domain::agent::cause_row(rigger_domain::agent::CONDUCTOR_FAULT).action;
    let recurred = rigger_domain::agent::FAULT_RECURRED.action;
    let threshold = rigger::blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD;
    let cases = vec![
        Case {
            name: "a host hold needing no person, under a beat just landed",
            seed: seed_a_host_hold,
            verbs: &[],
            beat: Some(Duration::ZERO),
            held: Some("rate_limit - wait it out; the run resumes by itself".to_string()),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![],
        },
        Case {
            name: "a host hold needing no person, under a beat two minutes old",
            seed: seed_a_host_hold,
            verbs: &[],
            beat: Some(Duration::from_secs(120)),
            held: Some(host_released.clone()),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![],
        },
        Case {
            name: "an operator hold",
            seed: nothing,
            verbs: &[HOLD],
            beat: None,
            held: Some(operator_held.clone()),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![operator_entry.clone()],
        },
        Case {
            name: "a host hold the operator holds over",
            seed: seed_a_host_hold,
            verbs: &[HOLD],
            beat: None,
            held: Some(operator_held.clone()),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![operator_entry.clone()],
        },
        Case {
            name: "an operator hold after a released hold of another cause that needed a person",
            seed: seed_a_login_hold,
            verbs: &[RELEASE, HOLD],
            beat: None,
            held: Some(operator_held.clone()),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![operator_entry.clone()],
        },
        Case {
            name: "a hold needing a person the host holds over needing none",
            seed: |root| {
                seed_a_login_hold(root);
                seed_a_host_hold(root);
            },
            verbs: &[],
            beat: None,
            held: Some(host_released),
            detail: &[],
            statusline: "- . 0/0 units . held",
            needs_you: vec![],
        },
        Case {
            name: "an operator hold beside a unit failing past the recurrence threshold",
            seed: |root| {
                let attempts = rigger::blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD;
                let failed = format!(r#"{{"id":"u-fail","attempts":{attempts},"cause":"reject"}}"#);
                let started = r#"{"id":"u-fail"}"#;
                seed_run_events(
                    root,
                    &[("UnitStarted", started), ("UnitFailed", failed.as_str())],
                );
            },
            verbs: &[HOLD],
            beat: None,
            held: Some(operator_held),
            detail: &[],
            statusline: "u-fail . 0/1 units . needs-you",
            needs_you: vec![
                operator_entry,
                AttentionEntry::reject_recurrence("u-fail", threshold).line(),
            ],
        },
        Case {
            name: "an operator hold the operator released",
            seed: nothing,
            verbs: &[HOLD, RELEASE],
            beat: None,
            held: None,
            detail: &[],
            statusline: "- . 0/0 units . healthy",
            needs_you: vec![],
        },
        Case {
            name: "a conductor fault, held for the orchestrator",
            seed: seed_a_conductor_fault_hold,
            verbs: &[],
            beat: None,
            held: Some(format!(
                "conductor-fault - {orchestrator}; rigger release ends it"
            )),
            detail: fault_lines,
            statusline: "- . 0/0 units . held",
            needs_you: vec![],
        },
        Case {
            name: "a conductor fault that recurred after a release, held for a person",
            seed: seed_a_recurred_fault_hold,
            verbs: &[],
            beat: None,
            held: Some(format!(
                "conductor-fault - {recurred}; rigger release ends it"
            )),
            detail: fault_lines,
            statusline: "- . 0/0 units . held",
            needs_you: vec![format!("run: held - conductor-fault - {recurred}")],
        },
    ];
    for case in cases {
        let name = case.name;
        let dir = temp_store_project();
        let root = dir.path();
        let run_id = seed_a_run(root);
        (case.seed)(root);
        for verb in case.verbs {
            let (_, err, ok) = run_rigger(root, verb);
            assert_eq!((ok, err.as_str()), (true, ""), "{name}: rigger {verb:?}");
        }
        if let Some(ago) = case.beat {
            seed_a_supervisor_beat(root);
            backdate_store_file_by(root, "progress.db", ago);
        }

        let want = rigger::console::fold(&read_run_events(root), 3, root).unwrap();
        assert_eq!(
            (want.statusline.as_str(), want.dock.lines()),
            (case.statusline, case.needs_you.clone()),
            "{name}: the console's own fold"
        );

        let (out, err, ok) = run_rigger(root, &["status"]);
        assert_eq!((ok, err.as_str()), (true, ""), "{name}: rigger status");
        let mut expected = Vec::new();
        if let Some(held) = &case.held {
            // The HELD line's duration is the wall clock's, every hold here raised moments ago.
            let first = out.lines().next().unwrap_or_default();
            let (held_for, _) = held_line_parts(first)
                .unwrap_or_else(|| panic!("{name}: the status opens with the HELD line:\n{out}"));
            let secs: f64 = held_for.parse().unwrap();
            assert!(
                (0.0..60.0).contains(&secs),
                "{name}: held since the hold was raised; got {held_for}s"
            );
            expected.push(format!("HELD {held_for}s - {held}"));
            expected.extend(case.detail.iter().map(|line| format!("  {line}")));
        }
        expected.push(format!("run {}", rigger::ledger::short_run_id(&run_id)));
        expected.push(case.statusline.to_string());
        expected.push("needs you:".to_string());
        if case.needs_you.is_empty() {
            expected.push(NOTHING_NEEDS_YOU.to_string());
        }
        expected.extend(case.needs_you.iter().map(|line| format!("  {line}")));
        if !want.blockers.is_empty() {
            expected.push("current blockers:".to_string());
            expected.extend(want.blockers.iter().map(|line| format!("  {line}")));
        }
        assert_eq!(
            out.lines().collect::<Vec<_>>(),
            expected,
            "{name}: rigger status"
        );
        assert_eq!(
            run_rigger(root, &["status", "--line"]),
            (format!("{}\n", case.statusline), String::new(), true),
            "{name}: rigger status --line"
        );
    }
}

/// The attention fold the dock lists a hold from, `ledger::hold_attention`, over what the hold
/// verbs write to a real store: given a host hold raised ten minutes back that the operator holds
/// over with `rigger hold` and ends with `rigger release`, then a second hold the operator raises
/// and releases at once, the fold yields one `held` entry per hold, naming the reason of its
/// latest `RunHeld`, and one `released` entry per release, naming the `held_for_s` that release
/// recorded.
#[test]
fn hold_attention_folds_what_the_hold_verbs_write_into_one_held_and_one_released_entry_per_hold() {
    let dir = temp_store_project();
    let root = dir.path();
    seed_a_run(root);
    let host = hold_naming("rate_limit", "wait it out", HOLD_BY_HOST);
    seed_on_the_run(root, dated_ago(run_held_event(&host), 600));
    for verb in [HOLD, RELEASE, HOLD, RELEASE] {
        let (_, err, ok) = run_rigger(root, verb);
        assert_eq!((ok, err.as_str()), (true, ""), "rigger {verb:?}");
    }

    let held_for: Vec<u64> = common::cli::run_payloads(root, rigger::run::TYPE_RUN_RELEASED)
        .iter()
        .map(|release| release["held_for_s"].as_u64().unwrap())
        .collect();
    assert!(
        matches!(held_for[..], [first, second] if (600..660).contains(&first) && second < 60),
        "each release records how long its own hold stood, the first ten minutes: {held_for:?}"
    );
    let held = || AttentionEntry::run_scoped(ATTENTION_HELD, format!("held - operator - {REASON}"));
    let released = |secs: u64| {
        AttentionEntry::run_scoped(ATTENTION_RELEASED, format!("released after {secs}s"))
    };
    assert_eq!(
        rigger::ledger::hold_attention(&rigger::ledger::holds(&read_run_events(root))),
        Some(vec![
            held(),
            released(held_for[0]),
            held(),
            released(held_for[1])
        ])
    );
}

/// What plain `rigger status` prints of `root`'s run from its needs-you list on.
fn from_needs_you(root: &Path) -> Vec<String> {
    let status = run_rigger_ok(root, &["status"]);
    let (_, after) = status.split_once("needs you:\n").expect("a needs-you list");
    after.lines().map(str::to_string).collect()
}

/// What `rigger status --json` appends to the agents it lists for `root`.
fn beside_the_agents(root: &Path) -> Vec<Value> {
    let printed = run_rigger_ok(root, &["status", "--json"]);
    let printed: Vec<Value> = serde_json::from_str(printed.trim()).unwrap();
    let entries = printed.into_iter();
    entries
        .skip_while(|entry| entry.get("id").is_some())
        .collect()
}

/// `lines`, each indented as `rigger status` lists one.
fn listed(lines: Vec<String>) -> Vec<String> {
    lines.iter().map(|line| format!("  {line}")).collect()
}

/// GIVEN a run with an agent at work whose driver left no record and whose last sign is a beat or its
/// agent's marker, in a project that sets `allowed_time` and not to rigger's own number, WHEN the
/// operator reads `rigger status` before that time has run out since that sign, THEN the matter is in a
/// section of its own and nothing needs him; AND once it has, the matter is under `needs you:`, after
/// what the dock lists, with no word that nothing needs him and no other section; AND each time
/// `--json` holds its values beside the agents, and names `rigger status` as what to run where a dead
/// driver left its record.
#[test]
fn a_stopped_run_is_listed_apart_until_its_allowed_time_runs_out_and_then_needs_you() {
    const AGENT: &str = "u/implementer#0";
    const SPEC: &str = "specs/x.md";
    let allowed = Duration::from_secs(600);
    // (the case, how long ago the last beat was, how long ago the marker was touched where there is
    // one, whether a piece escalated, whether the matter is the owner's)
    let rows = [
        ("younger than its time", 300, None, false, false),
        ("older than its time", 900, None, false, true),
        ("older, beside what the dock lists", 900, None, true, true),
        (
            "younger by its agent's marker",
            900,
            Some(300),
            false,
            false,
        ),
    ];
    for (case, beaten, touched, escalated, is_owners) in rows {
        let dir = temp_store_project();
        let root = dir.path();
        let workflow = format!("defaults:\n  allowed_time: {}\n", allowed.as_secs());
        write_file(&root.join(".rigger/workflow.yml"), workflow.as_bytes());
        let start = RunStarted {
            run: "r1".to_string(),
            spec: SPEC.to_string(),
            ..Default::default()
        };
        seed_on_the_run(root, start.to_event().unwrap());
        if escalated {
            seed_on_the_run(root, ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#));
        }
        seed_on_the_run(root, ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#));
        seed_on_the_run(root, requested_spawn(AGENT));
        seed_a_supervisor_beat(root);
        backdate_store_file_by(root, "events.db", Duration::from_secs(beaten + 60));
        backdate_store_file_by(root, "progress.db", Duration::from_secs(beaten));
        let scratch = common::default_scratch_root(root);
        let marker = liveness::marker_path(scratch.to_str().unwrap(), "r1", AGENT).unwrap();
        if let Some(ago) = touched {
            plant_marker(&marker, ago);
        }

        let beats = current_run_progress_events(root, TYPE_SUPERVISOR_BEAT);
        let last_beat = *liveness::beat_times(&beats).last().unwrap();
        let since = match touched {
            Some(_) => std::fs::metadata(&marker).unwrap().modified().unwrap(),
            None => last_beat,
        };
        let matter = Matter {
            kind: Kind::NoSignOfLife,
            about: About::Agents(vec![AGENT.to_string()]),
            since,
            who: Who::NobodyYet,
            due: Due {
                at: since + allowed,
                length: Length::Short,
                of_project: true,
                is_owners,
            },
            commands: vec![a_start_sets_it_going(SPEC)],
            caution: None,
        };

        let console = rigger::console::fold(&read_run_events(root), 3, root).unwrap();
        let dock = console.dock.lines();
        assert_eq!(dock.len(), usize::from(escalated), "{case}: {dock:?}");
        let mut expected = listed(dock);
        if is_owners {
            expected.extend(listed(matter.lines()));
        } else {
            expected.push(NOTHING_NEEDS_YOU.to_string());
            expected.push(NOT_YOURS_YET.to_string());
            expected.extend(listed(matter.lines()));
        }
        if !console.blockers.is_empty() {
            expected.push("current blockers:".to_string());
            expected.extend(listed(console.blockers));
        }
        assert_eq!(from_needs_you(root), expected, "{case}");
        assert_eq!(beside_the_agents(root), [matter.json()], "{case}: --json");

        // A dead driver's record, which plain `rigger status` would relaunch and `--json` leaves.
        write_file(&root.join(".rigger/step.lock"), b"{}");
        let recorded = Matter {
            commands: vec!["rigger status".to_string()],
            ..matter
        };
        assert_eq!(beside_the_agents(root), [recorded.json()], "{case}: record");
    }
}

/// GIVEN a run nothing has moved in for long, whose one piece ended unmerged, WHEN that piece waits for
/// the answer to a question asked before the run, THEN the run has no matter, since the question says
/// why; AND with no claim of that question on it, nothing moves in the run.
#[test]
fn a_run_whose_piece_waits_for_a_question_from_before_it_is_not_nothing_moving() {
    for (claims, kinds) in [(true, vec![]), (false, vec!["nothing_moving"])] {
        let dir = temp_store_project();
        let root = dir.path();
        let asked = raising("q-1", "wait?", &a_question()).to_string();
        seed_on_the_run(root, ev(TYPE_DECISION_MADE, &asked));
        start_run(root, "r1", "specs/x.md");
        seed_on_the_run(root, ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#));
        if claims {
            let claim = claiming("c-1", "q-1", on_piece(a_harm(), "u")).to_string();
            seed_on_the_run(root, ev(TYPE_DECISION_MADE, &claim));
        }
        seed_on_the_run(root, ended_unmerged("u", 0));
        seed_on_the_run(root, ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"v"}"#));
        backdate_store_file_by(root, "events.db", Duration::from_secs(3600));
        let told = beside_the_agents(root);
        let told: Vec<&Value> = told.iter().map(|matter| &matter["kind"]).collect();
        assert_eq!(told, kinds, "a claim on it: {claims}");
    }
}

/// The branch the work of [`seed_a_finished_run`]'s run is on.
const ITEM: &str = "rigger/item/x";

/// Record a finished run of the repository at `root`, its work one commit on [`ITEM`] past the `main`
/// that is checked out, and its base named `base`.
fn seed_a_finished_run(root: &Path, base: &str) {
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    seed_store(root);
    let start = git_out(root, &["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "-b", ITEM]);
    write_file(&root.join("work"), b"work");
    git(&["add", "work"]);
    git(&["commit", "-q", "-m", "work"]);
    let work = git_out(root, &["rev-parse", "HEAD"]);
    git(&["checkout", "-q", "main"]);
    for event in landed_run(base, &start, &work) {
        seed_on_the_run(root, event);
    }
}

/// The matter of the finished run of `events`, landed by `commands`, at rigger's own long time.
fn ready_to_merge(events: &[Event], is_owners: bool, commands: Vec<String>) -> Matter {
    let since = events.last().unwrap().recorded_at;
    Matter {
        kind: Kind::ReadyToMerge,
        about: About::Run,
        since,
        who: Who::NobodyYet,
        due: Due {
            at: since + rigger::watch::DEAD_DRIVER_QUIET_BOUND,
            length: Length::Long,
            of_project: false,
            is_owners,
        },
        commands,
        caution: Some(MERGED_IN_ALTERED_FORM),
    }
}

/// GIVEN a finished run whose work is not on its base, in a repository with no remote, WHEN the
/// operator reads `rigger status`, THEN the matter says it is ready to merge, with the commands that
/// land it and the caution, apart from what needs him until rigger's own long time has run out and
/// under it from then on, the hand-over printed last each time; `--json` holds its values; AND once
/// those commands are run neither is there.
#[test]
fn a_finished_run_is_ready_to_merge_until_its_work_is_on_its_base() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let git = |args: &[&str]| git_ok_with_identity(root, args);
    git(&["branch", "-M", "main"]);
    seed_a_finished_run(root, "main");

    let long = rigger::watch::DEAD_DRIVER_QUIET_BOUND;
    for (aged, is_owners) in [(Duration::ZERO, false), (long, true)] {
        backdate_store_file_by(root, "events.db", aged);
        let events = read_run_events(root);
        let commands = vec!["git switch main".to_string(), format!("git merge {ITEM}")];
        let matter = ready_to_merge(&events, is_owners, commands);
        let release = ledger::project(&events)
            .unwrap()
            .release_ready(ITEM, "main", || Some(HandOver::Merge), || Some(vec![]))
            .unwrap();

        let told = from_needs_you(root);
        let apart = [NOTHING_NEEDS_YOU, NOT_YOURS_YET].map(str::to_string);
        let mut opens = if is_owners { vec![] } else { apart.to_vec() };
        opens.extend(listed(matter.lines()));
        assert_eq!(told[..opens.len()], opens, "{is_owners}");
        assert!(told.ends_with(&release.lines()), "{is_owners}: {told:?}");
        assert_eq!(beside_the_agents(root), [matter.json()], "{is_owners}");
    }

    git(&["merge", "-q", ITEM]);
    assert_eq!(from_needs_you(root)[0], NOTHING_NEEDS_YOU);
    let status = from_needs_you(root);
    assert!(!status.contains(&NOT_YOURS_YET.to_string()), "{status:?}");
    assert_eq!(beside_the_agents(root), [] as [Value; 0], "it is landed");
}

/// GIVEN a finished run handed over by a pull request, whose base was last fetched before it finished,
/// WHEN the operator reads `rigger status`, THEN its hand-over is printed and it is no matter; AND once
/// he fetches, though that finds nothing new, it is ready to merge by the commands of that hand-over;
/// AND once that matter is his, `rigger status --line` still says what the record alone folds to.
#[test]
fn a_run_handed_over_by_a_pull_request_is_a_matter_once_its_base_is_fetched() {
    const BASE: &str = "origin/main";
    let dir = temp_git_project_with_commit();
    let bare = tempfile::tempdir().unwrap();
    let root = dir.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    add_origin_main(root, bare.path());
    seed_a_finished_run(root, BASE);

    let release = ledger::project(&read_run_events(root))
        .unwrap()
        .release_ready(ITEM, BASE, || Some(HandOver::PullRequest), || Some(vec![]))
        .unwrap();
    let matter = |is_owners| {
        let commands = release.pr_command.lines().map(str::to_string).collect();
        ready_to_merge(&read_run_events(root), is_owners, commands).json()
    };

    let told = from_needs_you(root);
    assert_eq!(told[0], NOTHING_NEEDS_YOU);
    assert!(!told.contains(&NOT_YOURS_YET.to_string()), "{told:?}");
    assert!(told.ends_with(&release.lines()), "{told:?}");
    assert_eq!(beside_the_agents(root), [] as [Value; 0], "not fetched");

    git_ok_with_identity(root, &["fetch", "-q", "origin"]);
    assert_eq!(beside_the_agents(root), [matter(false)], "fetched");

    backdate_store_file_by(root, "events.db", rigger::watch::DEAD_DRIVER_QUIET_BOUND);
    assert_eq!(beside_the_agents(root), [matter(true)], "his");
    let folded = rigger::console::fold(&read_run_events(root), 3, root).unwrap();
    let line = run_rigger_ok(root, &["status", "--line"]);
    assert_eq!(line, format!("{}\n", folded.statusline));
}

/// GIVEN a run rigger drives, WHEN its agent is at work under its live driver, THEN it has no matter;
/// AND once that driver is dead and its beats are old, the one matter names the agent and the command
/// to run; AND once the operator runs that command, the run is driven to its end and that matter is
/// over, the finished work ready to merge.
#[test]
fn the_command_a_dead_drivers_matter_names_sets_its_run_going() {
    const WORKFLOW: &str =
        "defaults:\n  grounder: nop\nstages:\n  solo:\n    agent: worker\n    on_pass: merge\n";
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_scaffold(root, &[("worker", ISOLATED_WORKER)], WORKFLOW);
    let scratch = tempfile::tempdir().unwrap();
    // Each matter's kind, what it is about and its commands; the dash's own entry has no kind.
    let told = || -> Vec<Value> {
        let entries = beside_the_agents(root).into_iter();
        entries
            .filter(|entry| entry.get("kind").is_some())
            .map(|matter| json!([matter["kind"], matter["about"], matter["commands"]]))
            .collect()
    };
    let ended = a_run_ended_mid_unit(root, scratch.path(), &[], |driver| {
        assert_eq!(told(), [] as [Value; 0], "its driver is there");
        cleanup(driver);
    });
    backdate_store_file_by(root, "progress.db", liveness::SUPERVISED_BEAT_GAP);
    let silent = json!([
        "no_sign_of_life",
        {"agents": ["solo/implementer#0"]},
        ["rigger status"]
    ]);
    assert_eq!(told(), [silent], "its driver is gone");

    let envs = [
        ("PATH", ended.path_env.as_str()),
        (common::RELAUNCH_ENV, ""),
    ];
    let (out, err, ok) = run_rigger_envs(root, &["status"], &envs);
    release_the_unit(ended.fake.path());
    assert!(ok, "stdout: {out}\nstderr: {err}");
    let is_done = || driver_record(root).is_empty() && step_lock_free(root);
    let done = wait_until_for(POLLS_BESIDE_A_RUN, is_done);
    assert!(done, "it is driven to its end; stderr: {err}");
    let kinds: Vec<Value> = told().iter().map(|matter| matter[0].clone()).collect();
    assert_eq!(kinds, ["ready_to_merge"], "stderr: {err}");
}
