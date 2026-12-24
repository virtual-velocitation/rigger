//! Spec 120, THE CRITIQUE METHOD IS THE PERSONA'S, at the periphery: a project the real
//! `rigger init` scaffolds, driven through its own plan-critique gate by a real `rigger run`, each
//! spawn answered by the fake host: the planner and its first re-plan each record a proposal through
//! `rigger emit --spawn`, the second re-plan fails, and every other spawn's answer is its session's
//! result.
//!
//! The conductor's and the binary's own tests pin the DAG critique prompt over a stub driver and
//! the scaffold templates as text. What they cannot see is what this file pins: that `rigger init`
//! writes each critiquing persona its method under its critique section, that a run serves each
//! spawn of the gate, byte for byte, that persona composed with the instruction layers as its
//! system prompt and then only the task framing, the output contract and the way to raise a
//! question about the run's spec (spec 201) as its task, closed by any question already asked
//! about that spec and the answer that stands for it, which the planner and its re-plan are shown
//! too - the prompt's "rules in your persona" naming a persona the spawn really carries - and that a
//! consumer's persona with no such section is kept across a re-run of the scaffolding verbs and
//! still critiques over the same task. `rigger critique`'s task is held by
//! `tests/spec_critique_periphery.rs`, which compares it to `spec_critique_prompt`, and that
//! prompt's bytes by the whole-prompt pin in `crates/rigger-domain/src/review.rs`.
//!
//! Spec 121, THE PLANNER PROTOCOL CARRIES NO PLANNING POLICY, over the same gate: the conductor's
//! test pins the plan protocol a stub driver's planner receives, and the binary's the planning
//! policy in the planner persona and its seed as text. What this file adds is that the planner
//! `rigger init` wrote and this repository's committed planner each state the policy, and that a
//! run serves the plan's planner and its re-plan that planner composed, then a task closing with
//! the protocol's framing and contract alone and stating none of the policy.
//!
//! Spec 136, THE PLANNER STATES EACH AGENT'S CHOICE, over the same gate: the conductor's tests fold
//! proposals they append, render the critique prompt over stages they build and look for rules in
//! the task a stub driver's re-plan receives. What this file adds is that a proposal's `run_at`
//! reaches the log through the real record courier as the planner wrote it, that the re-plan's task
//! holds the reject and the whole re-emit contract, `run_at` included, that each round's
//! adversary and adjudicator are served the choices the run took from the proposal and then from
//! the refine the reject drives, and that a second `rigger run` over the same store, the hold the
//! failed re-plan left released, serves the third round the choices the log holds.
//!
//! The critique rows are each round's adversary and adjudicator: the first round's for the prompt
//! no reject precedes, the re-plan round's for the prompt the reject leads. Of the third round's
//! tasks, only the adjudicator's is compared, from the gate's framing on, below the lines the
//! reject leads it with. The first line of every task compared whole names the spec the run records
//! (spec 200), which the start adopting the run was not handed and the project holds no file at.
//! Each task is compared as the headless host frames it ([`framed`]), and each system prompt with
//! its trailing newlines trimmed, as the fake host reads its file. Every run is minted through
//! `run_store::start_fresh` and adopted by `rigger run`. The driven workflow differs from what the
//! verb wrote only in its pinned grounder.

use crate::common;

use common::cli::{
    emit, emit_unit_proposed, init_event_log, loaded_config, question_lines, read_run_events,
    rigger_file, run_on_arms_beside, run_rigger_envs_ok, run_rigger_ok, temp_repoless_project,
    told_lines, widget_unit, with_run_store,
};
use common::fixtures::{
    already_asked, answering, asking_about, assert_holds_its_critique_method,
    critique_method_by_persona, critique_reject, dag_critique_prompt_stating, markdown_section,
    not_knowing, payloads_of_type, persona, physical, plan_protocol_text, policy_counts,
    question_ask_about, read_text, scaffolded_operator_layer, served_task, shown_as_asked,
    stand_in_launches, told_line, BREAKS_AND_CONTROLS, DAG_DISJOINT_OVERLAP,
    DAG_PRIOR_REJECT_HEADER, NO_CHOICE_STATED, RECORD_EACH_LAUNCH, REPLAN_CHOICE_RULES,
    WHEN_YOU_CRITIQUE_HEADING, WIDGET_CRITERION, WIDGET_UNIT,
};
use common::repo::repo_text;
use rigger::conductor::TYPE_UNIT_PROPOSED;
use rigger::driver::claude_code::framed;
use rigger::run::HOLD_BY_OPERATOR;
use rigger::run_store::{release_hold, start_fresh};
use serde_json::{json, Value};
use std::path::Path;
use std::time::SystemTime;

/// The agent the scaffolded workflow's implement template fans out to.
const WORKER: &str = "implementer";

/// The spec each run records; no file is there, and `rigger run` is handed none.
const SPEC: &str = "specs/widget.md";

/// The blast radius a unit of a project with no grounded source lists.
const NONE_GROUNDED: &str = "(none grounded)";

/// What an adversary's result says: its findings go to the graph, never through this line.
const REVIEWED: &str = "reviewed the DAG";

/// The findings protocol that closes the adversary's task, spelled whole: an oracle reading the
/// production text would pass over a method sentence added to it.
const ADVERSARY_FINDINGS_PROTOCOL: &str = "Record each review finding you raise by calling the \
    rigger_emit tool with type \"ReviewFinding\" and data:\n\
    {\"id\":\"<short-id>\",\"by\":\"adversary\",\"summary\":\"<one line>\",\
    \"about\":[\"<file>\"]}\n\
    The `by` field ATTRIBUTES the finding to you - keep it EXACTLY as \"adversary\" so the \
    review-quality metrics can measure your findings' survival even when you run out-of-process \
    (where the conductor stamps no actor for you). This writes the finding to the shared context \
    graph live, so the adversary, the adjudicator, and your fellow reviewers see it immediately \
    (via grounding and rigger_peers). Never write to this unit's own \
    worktree - it is the tree being judged, not yours to edit. Leave the unit's worktree exactly \
    as you found it.";

/// A repo-less project `rigger init` scaffolded, its fleet and workflow exactly as the verb wrote
/// them.
fn scaffolded_project() -> tempfile::TempDir {
    let dir = temp_repoless_project();
    run_rigger_ok(dir.path(), &["init"]);
    dir
}

/// The text of `root`'s agent definition `file`.
fn agent_text(root: &Path, file: &str) -> String {
    read_text(&rigger_file(root, &format!("agents/{file}")))
}

/// The system prompt a spawn of the agent defined by `agent_file` receives in a project `rigger
/// init` scaffolded: the persona it parses to, composed with the built-in layer and the operator
/// layer the verb wrote.
fn scaffolded_system_prompt(agent_file: &str) -> String {
    rigger::instructions::compose(&persona(agent_file), &scaffolded_operator_layer())
}

/// Rewrite the first `from` in `root`'s workflow as `to`; the workflow `rigger init` wrote holds
/// `from`.
fn rewrite_the_workflow(root: &Path, from: &str, to: &str) {
    let path = rigger_file(root, "workflow.yml");
    let workflow = read_text(&path);
    let rewritten = workflow.replacen(from, to, 1);
    assert_ne!(
        rewritten, workflow,
        "premise: the scaffolded workflow holds {from:?}"
    );
    std::fs::write(path, rewritten).unwrap();
}

/// Pin `root`'s scaffolded workflow to the `nop` grounder: the scaffold selects `symbols`, which a
/// binary built without that feature refuses to run over, and `nop` lists the same empty blast
/// radius on both lanes.
fn pin_the_nop_grounder(root: &Path) {
    rewrite_the_workflow(root, "  grounder: symbols", "  grounder: nop");
}

/// What a spawn was served: its system prompt, then its task.
type Served = (String, String);

/// The gate's spawns, in the order the run launches them: each round's adversary, then its
/// adjudicator.
const GATE_SPAWNS: [&str; 4] = [
    "adversary#0",
    "adjudicator#0",
    "adversary#1",
    "adjudicator#1",
];

/// The arm answering every spawn of a gate that rejects each round on `reject`, each launch on
/// record ([`RECORD_EACH_LAUNCH`]): the planner spawn each of `proposals` names records its unit,
/// each adversary reviews, and each round's adjudicator answers `reject`. Any other spawn, a
/// planner's that `proposals` does not name among them, fails.
fn gate_arm(proposals: &[(&str, &Value)], reject: &str) -> String {
    let planners: String = proposals
        .iter()
        .map(|(spawn, unit)| {
            let propose = emit_unit_proposed(unit);
            format!("      {spawn})\n{propose}    echo \"proposed the DAG\" ;;\n")
        })
        .collect();
    format!(
        r#"  *)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
{planners}      plan-critique/adversary#*) echo "{REVIEWED}" ;;
      plan-critique/adjudicator#*) printf '%s' '{reject}' ;;
      *) exit 1 ;;
    esac
    ;;
"#
    )
}

/// Drive `root`'s run with one `rigger run` answered by `arm`, bounded so a run left waiting on a
/// hold fails its test rather than hanging the suite: the spawns it launched, in order of their
/// ids, and the reader of what each was served.
fn run_answered_by(root: &Path, arm: &str) -> (Vec<String>, impl Fn(&str) -> Served) {
    let (out, err, _ok, fake) =
        run_on_arms_beside(root, &["run"], &root.join("scratch"), arm, |_| {});
    let launched = stand_in_launches(&fake.path().join("bin/launches"))
        .into_iter()
        .map(|launch| launch.spawn)
        .collect();
    let served = move |spawn: &str| -> Served {
        let launches = fake.path().join("bin/launches");
        let system = stand_in_launches(&launches)
            .into_iter()
            .find(|launch| launch.spawn == spawn)
            .and_then(|launch| launch.system_prompt)
            .unwrap_or_else(|| panic!("{spawn} was launched; stdout:\n{out}\nstderr:\n{err}"));
        (system, served_task(&launches, spawn))
    };
    (launched, served)
}

/// Drive `root`'s gate with `rigger run` through the first-round reject line `reject`, the
/// re-plan it feeds and the second round ([`gate_arm`]), the plan's planner recording `proposed`
/// and its re-plan `refined`, returning what the planner and its re-plan were served, then what
/// each of [`GATE_SPAWNS`] was served. The run is minted through `run_store::start_fresh` and
/// adopted by `rigger run`; it ends held at the second re-plan, which fails, so whether it succeeds
/// is no part of what this pins.
fn served_over_a_proposal_and_its_refine(
    root: &Path,
    reject: &str,
    proposed: &Value,
    refined: &Value,
) -> ([Served; 2], [Served; 4]) {
    pin_the_nop_grounder(root);
    with_run_store(root, |store| {
        start_fresh(store, &[], "", "", "", SPEC).unwrap();
    });
    let planners = ["plan/implementer#0", "plan/replan#1"];
    let arm = gate_arm(&[(planners[0], proposed), (planners[1], refined)], reject);
    let (_, served) = run_answered_by(root, &arm);
    (
        planners.map(&served),
        GATE_SPAWNS.map(|spawn| served(&format!("plan-critique/{spawn}"))),
    )
}

/// [`served_over_a_proposal_and_its_refine`], each proposing the widget unit with no choices.
fn served_over_a_reject_and_its_re_plan(root: &Path, reject: &str) -> ([Served; 2], [Served; 4]) {
    let widget = widget_unit(WORKER);
    served_over_a_proposal_and_its_refine(root, reject, &widget, &widget)
}

/// The DAG critique prompt of a round no reject precedes over `root`'s scaffolded workflow, the
/// widget unit's line stating `choices` and the check-in's none.
fn critique_prompt_stating(root: &Path, choices: &str) -> String {
    let config = loaded_config(root);
    let checkin = config.workflow.stages["checkin"].coverage.as_str();
    dag_critique_prompt_stating(
        &[
            [
                "checkin",
                checkin,
                "implement",
                NONE_GROUNDED,
                NO_CHOICE_STATED,
            ],
            [
                WIDGET_UNIT,
                WIDGET_CRITERION,
                "plan-critique",
                NONE_GROUNDED,
                choices,
            ],
        ],
        DAG_DISJOINT_OVERLAP,
    )
}

/// The line each task of a run in `root` opens with: [`SPEC`] by its absolute path from `root`, as
/// the project holds no file there.
fn spec_line(root: &Path) -> String {
    format!("SPEC: {}/{SPEC}\n", physical(root))
}

/// The task each round's adversary and adjudicator must be served over `root`'s scaffolded
/// workflow after the reject line `reject`, each with the agent file its persona comes from: the
/// [`spec_line`], the framing, the unit list, its widget line stating its round's `choices`, the
/// verdict paragraph, the re-plan round led by the reject and the adversary's closed by its
/// findings protocol, each then closed by the way to raise a question about [`SPEC`], and nothing
/// else.
fn expected_tasks(root: &Path, reject: &str, choices: [&str; 2]) -> [(&'static str, String); 4] {
    let [first_round, second_round] = choices.map(|choices| critique_prompt_stating(root, choices));
    let spec = spec_line(root);
    let ask = question_ask_about(SPEC);
    let first_round = format!("{spec}{first_round}");
    let second_round = format!(
        "{spec}{DAG_PRIOR_REJECT_HEADER}{reject}\n\nThe planner has since revised the DAG; re-review it \
         below.\n\n{second_round}"
    );
    [
        (
            "adversary.md",
            format!("{first_round}{ADVERSARY_FINDINGS_PROTOCOL}{ask}"),
        ),
        ("adjudicator.md", format!("{first_round}{ask}")),
        (
            "adversary.md",
            format!("{second_round}{ADVERSARY_FINDINGS_PROTOCOL}{ask}"),
        ),
        ("adjudicator.md", format!("{second_round}{ask}")),
    ]
}

/// What a re-plan's task in `root` opens with after the reject line `reject`, ahead of the
/// planner's own task: the [`spec_line`], the reject, the revise sentence and what a re-emit does
/// to the unit under its own id or a new one, its choices with it ([`REPLAN_CHOICE_RULES`]).
fn expected_re_plan_opening(root: &Path, reject: &str) -> String {
    let [own_id, new_id] = REPLAN_CHOICE_RULES;
    let spec = spec_line(root);
    format!(
        "{spec}The plan-critique gate REJECTED your previous decomposition:\n{reject}\n\nRevise the unit \
         DAG to resolve it, then re-emit your UnitProposed refinements. To REFINE an existing unit, \
         re-emit it under its EXACT existing unit-id - the refinement UPDATES that unit in place: \
         its criterion text, when given, becomes the unit's text, {own_id} The unit keeps the \
         criterion it serves, so a re-emit naming a DIFFERENT criterion keeps the unit's text; use \
         a NEW unit-id ONLY for a genuinely new or split unit. A NEW id serving a criterion \
         replaces every unit an earlier pass proposed for it that this pass does not re-emit, so \
         re-emitting a refinement under a NEW id drops the unit it meant to refine instead of \
         refining it. {new_id}"
    )
}

/// What a given does to a freshly scaffolded project before the verbs re-run.
type Arrange = fn(&Path);

/// Strike the critique section out of each critiquing persona of `root`, leaving the text a
/// consumer scaffolded before the method moved.
fn strike_the_critique_sections(root: &Path) {
    for (file, _, _) in critique_method_by_persona() {
        let text = agent_text(root, file);
        let section = markdown_section(&text, WHEN_YOU_CRITIQUE_HEADING);
        std::fs::write(
            rigger_file(root, &format!("agents/{file}")),
            text.replace(section, ""),
        )
        .unwrap();
        assert_eq!(
            agent_text(root, file)
                .matches(WHEN_YOU_CRITIQUE_HEADING)
                .count(),
            0,
            "premise: {file} has no critique section"
        );
    }
}

/// Replace the planner `rigger init` wrote into `root` with this repository's committed planner.
fn copy_in_the_committed_planner(root: &Path) {
    std::fs::write(
        rigger_file(root, "agents/planner.md"),
        repo_text(".rigger/agents/planner.md"),
    )
    .unwrap();
}

/// How many times `text`, its whitespace normalized, states each sentence of the
/// [`PLANNING_POLICY`], in its order.
fn planning_counts(text: &str) -> [usize; 6] {
    policy_counts(&rigger::wave::normalize_ws(text))
}

/// Given a project `rigger init` scaffolded, its planner the one the verb wrote or this
/// repository's committed planner, which states each planning-policy sentence once, when the gate
/// rejects and re-plans, `rigger run` serves the plan's planner and its re-plan that planner
/// composed with the layers, then a task that closes with the plan protocol's framing and contract
/// alone and states none of the planning policy.
#[test]
fn each_planner_spawn_is_served_the_planning_policy_by_its_persona_and_none_by_its_task() {
    let givens: [(&str, Arrange); 2] = [
        ("the planner rigger init wrote", |_| {}),
        (
            "this repository's committed planner",
            copy_in_the_committed_planner,
        ),
    ];
    for (given, arrange) in givens {
        let dir = scaffolded_project();
        let root = dir.path();
        arrange(root);
        let protocol = framed(&plan_protocol_text(
            WORKER,
            &[
                WORKER,
                "architecture-reviewer",
                "sdet",
                "adversary",
                "adjudicator",
                "sdet-author",
            ],
            "(no enumerated acceptance criteria)",
        ));
        let planner = agent_text(root, "planner.md");
        assert_eq!(
            planning_counts(&planner),
            [1; 6],
            "{given}: the planner states each planning-policy sentence once:\n{planner}"
        );
        let system = scaffolded_system_prompt(&planner);
        let reject = critique_reject("decomposition-conflict", &["adv-1"]);
        let (served, _) = served_over_a_reject_and_its_re_plan(root, &reject);
        for (spawn, (served_system, task)) in ["plan/implementer#0", "plan/replan#1"]
            .into_iter()
            .zip(served)
        {
            assert_eq!(
                served_system.trim_end(),
                system.trim_end(),
                "{given}: {spawn} is served the planner composed with the layers"
            );
            assert_eq!(
                (
                    task.get(task.len().saturating_sub(protocol.len())..),
                    planning_counts(&task)
                ),
                (Some(protocol.as_str()), [0; 6]),
                "{given}: {spawn} is served the planner composed, then a task closing with the \
                 plan protocol alone and stating no planning policy:\n{task}"
            );
        }
    }
}

/// Given a project `rigger init` scaffolded, its adversary and adjudicator personas hold their
/// share of the critique method under the critique section and none of the other role's.
#[test]
fn rigger_init_writes_each_critiquing_persona_its_method_under_the_critique_section() {
    let dir = scaffolded_project();
    for (file, holds, leaves) in critique_method_by_persona() {
        assert_holds_its_critique_method(
            &format!("the {file} rigger init wrote"),
            &agent_text(dir.path(), file),
            &holds,
            leaves,
        );
    }
}

/// Given a project with the personas `rigger init` wrote, or a consumer's with no critique
/// section, when the scaffolding verbs re-run, the personas stay, and when the gate rejects and
/// re-plans, `rigger run` serves each gate spawn that persona composed with the layers and then
/// the same task: the framing, the output contract and the way to raise a question, byte for
/// byte. Given a question already asked about the spec before the run, each gate spawn's task then
/// closes with it (spec 201), and the planner and its re-plan are shown it too; given one answered
/// before the run, each of them is given with it the answer that stands, the later one, on one line
/// though its words hold each kind of line break, and an "I don't know" said after it displaces
/// nothing.
#[test]
fn each_gate_spawn_is_served_its_own_persona_then_only_the_framing_and_its_contracts() {
    // (given, what it does to the project, the questions asked about the spec before the run,
    // the words of the answer then standing for them, as they were written)
    let broken = format!("neither:{BREAKS_AND_CONTROLS}split it");
    let givens: [(&str, Arrange, &[&str], Option<&str>); 4] = [
        ("the personas rigger init wrote", |_| {}, &[], None),
        (
            "a consumer's personas with no critique section",
            strike_the_critique_sections,
            &[],
            None,
        ),
        ("a question already asked", |_| {}, &["q-before"], None),
        (
            "a question already answered",
            |_| {},
            &["q-before"],
            Some(&broken),
        ),
    ];
    for (given, arrange, asked, answered) in givens {
        let dir = scaffolded_project();
        let root = dir.path();
        arrange(root);
        let files = critique_method_by_persona().map(|(file, _, _)| file);
        let before = files.map(|file| agent_text(root, file));
        for (verb, envs) in [("init", &[][..]), ("setup", &[][..])] {
            run_rigger_envs_ok(root, &[verb], envs);
            assert_eq!(
                files.map(|file| agent_text(root, file)),
                before,
                "{given}: rigger {verb} never rewrites a persona"
            );
        }
        init_event_log(root);
        let record = |payload: Value| emit(root, "DecisionMade", &payload.to_string());
        for id in asked {
            record(asking_about(id, SPEC));
            if let Some(says) = answered {
                record(answering("a-first", id, "wait"));
                record(answering("a-later", id, says));
                record(not_knowing("a-unsure", id));
            }
        }
        let lines = match answered {
            None => {
                let lines = question_lines(root, asked);
                lines.iter().map(|line| told_line(line, None)).collect()
            }
            Some(says) => {
                let stands = says.replace(|c| BREAKS_AND_CONTROLS.contains(c), " ");
                let settled: Vec<_> = asked.iter().map(|id| (*id, Some(&*stands))).collect();
                told_lines(root, &settled)
            }
        };
        let (told, shown) = if lines.is_empty() {
            (String::new(), vec![])
        } else {
            (format!("\n\n{}", already_asked(&lines)), vec![lines])
        };
        let reject = critique_reject("decomposition-conflict", &["adv-1"]);
        let (planners, served) = served_over_a_reject_and_its_re_plan(root, &reject);
        assert_eq!(
            planners.map(|(_, task)| shown_as_asked(&task)),
            [shown.clone(), shown],
            "{given}: each list of questions the planner, then its re-plan, is shown"
        );
        let tasks = expected_tasks(root, &reject, [NO_CHOICE_STATED; 2]);
        for (((file, task), served), spawn) in tasks.into_iter().zip(served).zip(GATE_SPAWNS) {
            let system = scaffolded_system_prompt(&agent_text(root, file));
            assert_eq!(
                (served.0.trim_end(), served.1),
                (system.trim_end(), framed(&format!("{task}{told}"))),
                "{given}: plan-critique/{spawn} is served {file} composed, then only its task"
            );
        }
    }
}

/// Given a project `rigger init` scaffolded whose planner proposes the widget unit with a `run_at`
/// and whose re-plan refines it with its own or none, when the gate rejects and re-plans, the log
/// holds both proposals as they were recorded, the re-plan's task opens with the spec, the reject
/// and what a re-emit does to the unit's choices, and `rigger run` serves each round's adversary
/// and adjudicator the unit's choices: the planner's, then the refine's laid over them per agent
/// id, a malformed entry dropped. When the hold the failed second re-plan left is released and a
/// later `rigger run` enters the gate with no planner to answer it, the round it launches is served
/// the choices the log holds.
#[test]
fn each_round_is_served_the_choices_the_planner_stated_and_a_later_run_refolds_them() {
    // (given, the planner's `run_at`, its re-plan's, the choices each round is served)
    let rows = [
        (
            "a refine restating one agent id without its effort",
            json!({
                "sdet": {"models": ["sonnet"], "effort": "low", "why": "a small diff"},
                "implementer": {
                    "models": ["opus", "sonnet"],
                    "effort": "high",
                    "why": "it moves the \"fold\" seam",
                },
            }),
            Some(json!({"implementer": {"models": ["haiku"], "why": "the seam is one line"}})),
            [
                r#"implementer: opus, sonnet at high ("it moves the \"fold\" seam"); sdet: sonnet at low ("a small diff")"#,
                r#"implementer: haiku at none stated ("the seam is one line"); sdet: sonnet at low ("a small diff")"#,
            ],
        ),
        (
            "a refine with no run_at",
            json!({"implementer": {"models": ["opus"], "effort": "high", "why": "a new seam"}}),
            None,
            [r#"implementer: opus at high ("a new seam")"#; 2],
        ),
        (
            "a malformed entry beside a well-formed one",
            json!({
                "implementer": {"models": ["opus"], "effort": "high", "why": "a new seam"},
                "sdet": "sonnet",
            }),
            Some(json!({
                "implementer": {"models": "haiku", "why": "its models are no list"},
                "adversary": {"effort": "max"},
            })),
            [
                r#"implementer: opus at high ("a new seam")"#,
                r#"adversary: none stated at max ("none stated"); implementer: opus at high ("a new seam")"#,
            ],
        ),
    ];
    for (given, proposed, refined, choices) in rows {
        let dir = scaffolded_project();
        let root = dir.path();
        let reject = critique_reject("decomposition-conflict", &["adv-1"]);
        let [proposed, refined] = [Some(proposed), refined].map(|run_at| {
            let mut unit = widget_unit(WORKER);
            if let Some(run_at) = run_at {
                unit["run_at"] = run_at;
            }
            unit
        });
        let ([_, (_, re_plan)], served) =
            served_over_a_proposal_and_its_refine(root, &reject, &proposed, &refined);
        let opening = expected_re_plan_opening(root, &reject);
        assert_eq!(
            re_plan.get(..opening.len()),
            Some(opening.as_str()),
            "{given}: the re-plan is told what its re-emit does to the unit's choices:\n{re_plan}"
        );
        assert_eq!(
            served.map(|(_, task)| task),
            expected_tasks(root, &reject, choices).map(|(_, task)| framed(&task)),
            "{given}: {GATE_SPAWNS:?} are each served its round's choices"
        );
        assert!(
            with_run_store(root, |store| {
                release_hold(store, HOLD_BY_OPERATOR, SystemTime::now()).unwrap()
            }),
            "{given}: premise: the second re-plan's failure held the run"
        );
        let (launched, served) = run_answered_by(root, &gate_arm(&[], &reject));
        assert_eq!(
            launched,
            ["plan-critique/adjudicator#2", "plan-critique/adversary#2"],
            "{given}: a later run enters the third round and no planner re-plans it"
        );
        let critique = critique_prompt_stating(root, choices[1]);
        let resumed = framed(&format!("{critique}{}", question_ask_about(SPEC)));
        let (_, task) = served("plan-critique/adjudicator#2");
        assert_eq!(
            task.get(task.len().saturating_sub(resumed.len())..),
            Some(resumed.as_str()),
            "{given}: the third round is served the choices the log holds:\n{task}"
        );
        assert_eq!(
            payloads_of_type(&read_run_events(root), TYPE_UNIT_PROPOSED),
            [proposed, refined],
            "{given}: the log holds both proposals as they were recorded, and no other"
        );
    }
}
