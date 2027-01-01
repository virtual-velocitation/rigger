//! Periphery for spec 323, WHAT IS NEXT IN A RUN: what `console::next` answers, in the form the page
//! and a brief are sent, of the log a real `rigger run` leaves, read up to one record after another as
//! the slider reads it, in the stages the built dash answers of the project's own workflow.
//!
//! NOT OWNED HERE: the table of every place a unit can stand, over records made by hand
//! (`rigger-console`'s `next.rs` tests), and what the rail draws of the answer.

use crate::common;

use common::cli::{
    dash_over, emit_unit_proposed, handed_over, json_at, read_run_events, run_on_arms_beside,
    write_spec_project, ISOLATED_WORKER,
};
use common::fixtures::{commit_definitions, critique_reject, temp_git_project_with_commit};
use rigger::console::next::next;
use rigger::console::theater::DeclaredStage;
use rigger::eventstore::Event;
use serde_json::{json, Value};

const SPEC: &str = "specs/views.md";

/// A plan and its critique, a piece for each proposal, a closing stage, and a gate at the run's end.
const WORKFLOW: &str = r#"defaults:
  grounder: nop
  max_retries: 3
gates:
  ok: { run: "true", kind: core }
  late: { run: "true", kind: deferred }
stages:
  plan:
    agent: planner
    produces: dag
  plan-critique:
    needs: [plan]
    adjudicator: judge
  implement:
    needs: [plan-critique]
    agent: worker
    strategy: fan-out
    gates: [ok, late]
    on_pass: merge
    review: { adjudicator: judge }
  checkin:
    needs: [implement]
    agent: worker
    gates: [ok]
    on_pass: merge
"#;

/// The place in `events` after the first record that is `moment`: its type, then the id it names where
/// it names one.
fn after(events: &[Event], moment: &str) -> usize {
    let is_it = |event: &Event| {
        let said: Value = event.decode().unwrap_or_default();
        let id = said["id"].as_str().unwrap_or_default();
        format!("{} {id}", event.type_).trim_end() == moment
    };
    let at = events.iter().position(is_it);
    at.unwrap_or_else(|| panic!("no record is {moment:?}")) + 1
}

/// WHAT IS NEXT AT EACH STEP OF A RUN RIGGER DROVE: given a plan its critique rejects once, two
/// pieces, the second of which needs the first, the first rejected once in review, a hold placed and
/// released while the second is built, a closing stage and a gate at the run's end, when the log is
/// read up to each step, then `next` answers that step: who is at work and at which attempt, the
/// critique giving way to a re-plan, what goes back, what waits and for which, how many pieces landed,
/// the merge, the gate to pass, and the hold and the end of the run as its state.
#[test]
fn next_answers_each_step_of_a_run_rigger_drove() {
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
    let text = format!(
        "# Views\n\n## Done when\n\n- [ ] {}\n- [ ] {}\n",
        criteria[0], criteria[1]
    );
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_spec_project(root, &agents, WORKFLOW, SPEC, &text);
    commit_definitions(root);

    let propose = |id: &str, criterion: &str, needs: Value| {
        emit_unit_proposed(
            &json!({"id": id, "agent": "worker", "criterion": criterion, "needs": needs}),
        )
    };
    let arms = format!(
        r#"  *"Do the unit."*)
    case "$RIGGER_SPAWN" in
      plan/*)
{alpha}{beta}    echo '{done}' ;;
      plan-critique/adjudicator#0) printf '%s' '{reject}' ;;
      u-alpha/adjudicator#0) printf '%s' '{reject}' ;;
      */adjudicator#*) echo '{{"verdict":"approve"}}' ;;
      u-beta/implementer#0)
        '{bin}' hold --reason look >&2 && '{bin}' release >&2 || exit 1
        echo beta > beta.txt; echo '{done}' ;;
      */implementer#*) echo "$RIGGER_SPAWN" >> "${{RIGGER_SPAWN%%/*}}.txt"; echo '{done}' ;;
      *) exit 1 ;;
    esac
    ;;
"#,
        alpha = propose("u-alpha", criteria[0], json!([])),
        beta = propose("u-beta", criteria[1], json!(["u-alpha"])),
        done = handed_over("done"),
        reject = critique_reject("decomposition-conflict", &["f-1"]),
        bin = common::rigger_bin().display(),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, _fake) =
        run_on_arms_beside(root, &["run", SPEC], scratch.path(), &arms, |_| {});
    assert!(ok, "the run ends well; stderr:\n{err}\nstdout:\n{out}");

    let state = tempfile::tempdir().unwrap();
    let (_dash, served) = dash_over(root, state.path());
    let declared = json_at(&served, "/api/console/workflow");
    let declared: Vec<DeclaredStage> = serde_json::from_value(declared["stages"].clone()).unwrap();

    let at_work = |role: &str, unit: &str, attempt: u32| json!({"kind": "at-work", "role": role, "unit": unit, "attempt": attempt});
    let judge =
        |unit: &str, attempt: u32| json!({"kind": "judge-rules", "unit": unit, "attempt": attempt});
    let back =
        |unit: &str, attempt: u32| json!({"kind": "goes-back", "unit": unit, "attempt": attempt});
    let merge =
        |unit: &str, attempt: u32| json!({"kind": "merge-next", "unit": unit, "attempt": attempt});
    let waits = |unit: &str, needs: &[&str]| json!({"kind": "waits", "unit": unit, "needs": needs});
    let ready = |unit: &str| json!({"kind": "ready-to-build", "unit": unit});
    let close = |pieces: Value| json!({"kind": "once-every-piece-lands", "unit": "checkin", "pieces": pieces});
    let of_two = |landed: u32| close(json!({"landed": landed, "planned": 2}));
    let to_pass = || json!({"kind": "gates-to-pass", "gates": ["late"]});
    let goes_on =
        |entries: Value| json!({"states": [], "entries": entries, "at_hand": 0, "standing": []});
    let held = json!([{"state": "held", "by": "operator"}]);
    let with_state = |states: &Value, mut answer: Value| {
        answer["states"] = states.clone();
        answer
    };
    let builds_beta = || goes_on(json!([at_work("implementer", "u-beta", 1), of_two(1)]));

    // (the record the log is read up to, what is next there)
    let rows = [
        (
            "SpawnRequested plan/implementer#0",
            goes_on(json!([
                at_work("implementer", "plan", 1),
                waits("plan-critique", &["plan"]),
                close(Value::Null)
            ])),
        ),
        (
            "SpawnRequested plan-critique/adjudicator#0",
            goes_on(json!([judge("plan-critique", 1), close(Value::Null)])),
        ),
        (
            "UnitFailed plan-critique",
            goes_on(json!([back("plan-critique", 2), close(Value::Null)])),
        ),
        (
            "SpawnRequested plan/replan#1",
            goes_on(json!([at_work("replan", "plan", 1), close(Value::Null)])),
        ),
        (
            "UnitIntegrated plan-critique",
            goes_on(json!([
                ready("u-alpha"),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/implementer#0",
            goes_on(json!([
                at_work("implementer", "u-alpha", 1),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/adjudicator#0",
            goes_on(json!([
                judge("u-alpha", 1),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "UnitFailed u-alpha",
            goes_on(json!([
                back("u-alpha", 2),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "SpawnRequested u-alpha/implementer#1",
            goes_on(json!([
                at_work("implementer", "u-alpha", 2),
                waits("u-beta", &["u-alpha"]),
                of_two(0)
            ])),
        ),
        (
            "UnitIntegrated u-alpha",
            goes_on(json!([ready("u-beta"), of_two(1)])),
        ),
        ("SpawnRequested u-beta/implementer#0", builds_beta()),
        ("RunHeld", with_state(&held, builds_beta())),
        ("RunReleased", builds_beta()),
        (
            "UnitIntegrated u-beta",
            goes_on(json!([ready("checkin"), to_pass()])),
        ),
        (
            "SpawnRequested checkin/implementer#0",
            goes_on(json!([at_work("implementer", "checkin", 1), to_pass()])),
        ),
        ("UnitIntegrated checkin", goes_on(json!([to_pass()]))),
    ];
    let events = read_run_events(root);
    let answered = |read: &[Event]| json!(next(read, 3, declared.clone()).expect("the log folds"));
    for (moment, want) in rows {
        assert_eq!(
            answered(&events[..after(&events, moment)]),
            want,
            "{moment}"
        );
    }

    // The piece approved at its second attempt, the record of its merge not there yet.
    let merged = after(&events, "UnitIntegrated u-alpha") - 1;
    let approved = goes_on(json!([
        merge("u-alpha", 2),
        waits("u-beta", &["u-alpha"]),
        of_two(0)
    ]));
    assert_eq!(answered(&events[..merged]), approved, "before its merge");

    let done =
        json!({"states": [{"state": "done"}], "entries": [], "at_hand": null, "standing": []});
    assert_eq!(answered(&events), done, "the whole run");
}
