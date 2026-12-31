//! Spec 312, A FILE THE PLANNER NAMES IS THE UNIT'S, at the periphery: a real `rigger run` over a
//! git project, its planner recording each proposal through `rigger emit --spawn` and every other
//! spawn answered by the fake host.
//!
//! The conductor's own tests ask one unit's radius, tier and admission of a context they build.
//! What they cannot see is what this file pins: that the files a proposal names after its criterion
//! reach, through the log, the plan review's task, the radius recorded for the unit, the partition
//! and the panel launched to review it; and that the tree the tier reads is the run branch's as it
//! stands when the unit is reviewed, with what an earlier piece landed there, and not the checkout
//! the run was started from.

use crate::common;

use common::cli::{
    emit_unit_proposed, handed_over, read_run_events, run_on_arms_beside, run_payloads,
    write_spec_project, ISOLATED_WORKER,
};
use common::fixtures::{
    commit_definitions, served_task, temp_git_project_with_commit, DAG_DISJOINT_OVERLAP,
    RECORD_EACH_LAUNCH,
};
use serde_json::{json, Value};

const SPEC: &str = "specs/views.md";

/// A plan reviewed by one judge, then a unit for each proposal, partitioned by blast radius, whose
/// full panel has a lens its light one leaves out.
const WORKFLOW: &str = r#"defaults:
  grounder: symbols
  max_parallel_units: 2
gates:
  ok: { run: "true", kind: core }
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
    partition: by-blast-radius
    gates: [ok]
    on_pass: merge
    review:
      lenses: [lens]
      adjudicator: judge
      tiers: { light: { adjudicator: judge }, threshold: 1 }
"#;

/// The unit each proposal is for, and the criterion it serves.
const UNITS: [(&str, &str); 2] = [
    ("u-alpha", "the alpha view is drawn"),
    ("u-beta", "the beta view is drawn"),
];

/// A FILE NOT YET WRITTEN IS THE UNIT'S (spec 312): given a plan of two units, each naming after its
/// criterion a file no tree holds, when `rigger run` drives it, then each unit's recorded radius is
/// that file, recorded as named by its planner and not as seeded in its prompt. Where both name the same file the plan review is told that they share it, the second
/// starts only once the first has landed, and the first is reviewed in full, since the run branch
/// holds none of its files, and the second by the light panel, since the first landed the file by
/// then, which the checkout the run was started from does not hold. Where they name
/// different files the plan review is told of no pair and that every unit's blast radius is
/// disjoint, both are at work at once, and both are reviewed in full.
#[test]
fn units_naming_a_file_not_yet_written_share_it_run_apart_and_are_reviewed_by_what_has_landed() {
    let shared = "- units `u-alpha` and `u-beta` both touch 1 file(s): src/new.rs";
    let full = ["full", "1", "true"];
    let light = ["light", "1", "false"];
    // (the file each unit names, the pairs the plan review is told of, whether the units are at work
    // at once, each unit's tier, files counted and whether the run branch held none of them)
    let rows = [
        (["src/new.rs"; 2], vec![shared], false, [full, light]),
        (["src/new.rs", "src/other.rs"], vec![], true, [full, full]),
    ];
    for (files, pairs, at_once, reviewed) in rows {
        let agent = |id: &str, tools: &str| {
            format!(
                "---\nid: {id}\nmodel: sonnet\ntools: [{tools}]\nisolation: none\n---\nDo the unit.\n"
            )
        };
        let [planner, lens, judge] = ["planner", "lens", "judge"].map(|id| agent(id, "Read"));
        let agents = [
            ("planner", &*planner),
            ("worker", ISOLATED_WORKER),
            ("lens", &*lens),
            ("judge", &*judge),
        ];
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        let [alpha, beta] = UNITS.map(|(_, criterion)| criterion);
        let spec = format!("# Views\n\n## Done when\n\n- [ ] {alpha}\n- [ ] {beta}\n");
        write_spec_project(root, &agents, WORKFLOW, SPEC, &spec);
        commit_definitions(root);

        let mut proposals = String::new();
        let mut builders = String::new();
        for (at, (unit, criterion)) in UNITS.into_iter().enumerate() {
            let file = files[at];
            proposals += &emit_unit_proposed(&json!({
                "id": unit,
                "agent": "worker",
                "criterion": format!("{criterion} OWNS `{file}`."),
                "needs": [],
            }));
            // Units at work at once meet here, so that never rests on timing: one run alone would
            // wait past the run's bound, which fails the test.
            let meet = if at_once {
                let other = UNITS[1 - at].0;
                format!(
                    ": > \"$here/{unit}\"; while [ ! -e \"$here/{other}\" ]; do sleep 0.05; done; "
                )
            } else {
                String::new()
            };
            builders += &format!(
                "      {unit}/implementer#0) {meet}mkdir -p src; echo '// {unit}' >> {file}; \
                 echo '{}' ;;\n",
                handed_over("done")
            );
        }
        let arms = format!(
            r#"  *"Do the unit."*)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
      plan/implementer#0)
{proposals}    echo '{planned}' ;;
{builders}      */adjudicator#0) echo '{{"verdict":"approve"}}' ;;
      */lens:lens#0) echo reviewed ;;
      *) exit 1 ;;
    esac
    ;;
"#,
            planned = handed_over("planned"),
        );
        let scratch = tempfile::tempdir().unwrap();
        let (out, err, ok, fake) =
            run_on_arms_beside(root, &["run", SPEC], scratch.path(), &arms, |_| {});
        assert!(
            ok && out.contains("done: every unit integrated\n"),
            "{files:?}: the run lands; stderr:\n{err}\nstdout:\n{out}"
        );

        let launches = fake.path().join("bin/launches");
        let critique = served_task(&launches, "plan-critique/adjudicator#0");
        let told: Vec<&str> = critique
            .lines()
            .filter(|line| line.starts_with("- units `"))
            .collect();
        assert_eq!(told, pairs, "{files:?}: the plan review's pairs");
        assert_eq!(
            critique.matches(DAG_DISJOINT_OVERLAP).count(),
            usize::from(pairs.is_empty()),
            "{files:?}: the plan review is told the units are disjoint only where no two share"
        );

        let of_unit = |unit: &str, type_: &str| -> Vec<Value> {
            let mut payloads = run_payloads(root, type_);
            payloads.retain(|payload| payload["id"] == unit);
            payloads
        };
        for (at, (unit, _)) in UNITS.into_iter().enumerate() {
            // What its prompt was seeded on, which no file that stands nowhere is, the files its
            // planner named for it, by which two clones are told that their pieces meet, and its radius.
            let radii: Vec<Value> = of_unit(unit, "BlastRadiusComputed")
                .into_iter()
                .map(|radius| json!([radius["precise"], radius["named"], radius["safe"]]))
                .collect();
            let recorded = json!([[], [files[at]], [files[at]]]);
            assert_eq!(radii, [recorded], "{files:?}: {unit}'s radius");

            let routed: Vec<Value> = of_unit(unit, "UnitStatus")
                .into_iter()
                .filter(|status| status["status"] == "review-tier")
                .map(|status| {
                    let of = |key: &str| status["evidence"][key].clone();
                    json!([of("review-tier"), of("blast-radius"), of("empty-radius")])
                })
                .collect();
            assert_eq!(routed, [json!(reviewed[at])], "{files:?}: {unit}'s tier");
            let lenses = of_unit(&format!("{unit}/lens:lens#0"), "SpawnRequested").len();
            let expected = usize::from(reviewed[at] == full);
            assert_eq!(lenses, expected, "{files:?}: {unit}'s lens");
        }

        let mut order: Vec<(String, String)> = Vec::new();
        for event in read_run_events(root) {
            let body: Value = serde_json::from_slice(&event.data).unwrap();
            let id = body["id"].as_str().unwrap_or_default();
            let step = ["UnitStarted", "UnitIntegrated"].contains(&&*event.type_);
            if step && UNITS.iter().any(|(unit, _)| *unit == id) {
                order.push((event.type_, id.to_string()));
            }
        }
        let steps: Vec<&str> = order.iter().map(|(type_, _)| &**type_).collect();
        let (started, landed) = ("UnitStarted", "UnitIntegrated");
        if at_once {
            assert_eq!(steps, [started, started, landed, landed], "{order:?}");
        } else {
            assert_eq!(steps, [started, landed, started, landed], "{order:?}");
            let who: Vec<&str> = order.iter().map(|(_, unit)| &**unit).collect();
            assert_eq!(who, ["u-alpha", "u-alpha", "u-beta", "u-beta"]);
        }
        assert!(
            !root.join("src/new.rs").exists(),
            "{files:?}: the checkout the run was started from holds no landed file"
        );
    }
}
