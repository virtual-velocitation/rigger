//! Periphery for spec 312, criterion 6 (WHAT BECOMES OF A RE-PLANNER'S FILE CHANGES): the built
//! binary drives a project's plan-critique gate through a reject, a re-plan and the next round over
//! real git trees, the stand-in session host answering each spawn, and is read for what it says on
//! stderr, what the run's log holds, what each spawn was served and what git still holds.
//!
//! The conductor's own test pins the lessons and both prompts over a stub driver inside one
//! process. What this file adds is that a session's own commit and what it leaves uncommitted in
//! the tree it was started in are both named on `rigger run`'s stderr, that a later `rigger run`
//! hands the next round what an earlier process recorded, and that no ref holds the commit after.
//!
//! It drives criterion 7 (THE REMOVAL OF A KEPT REVIEW TREE) over the same gate, on the tree and
//! branch a driver itself made and left when it died.

use crate::common;
use common::cli::{
    a_run_ended_mid_units, emit_unit_proposed, project_of_agents, read_run_events,
    release_the_unit, rigger_file, run_on_arms_beside, run_rigger_envs_ok, short_scratch,
    widget_unit, with_run_store,
};
use common::fixtures::{
    cleanup, commit_definitions, critique_reject, git_out, leavings_lesson, lessons_of, physical,
    review_tree_named, served_task, DAG_PRIOR_REJECT_HEADER, RECORD_EACH_LAUNCH, REPLAN_FILES_RULE,
};

use rigger::run::HOLD_BY_OPERATOR;
use rigger::run_store::release_hold;
use std::time::SystemTime;

/// A plan, the gate that critiques it, and the pieces the gate releases, each of which merges.
const WORKFLOW: &str = "defaults:\n  grounder: nop\n  max_retries: 3\nstages:\n  \
    plan:\n    agent: planner\n    produces: dag\n  \
    plan-critique:\n    needs: [plan]\n    adversary: adversary\n    adjudicator: judge\n  \
    implement:\n    needs: [plan-critique]\n    agent: worker\n    strategy: fan-out\n    \
    on_pass: merge\n";

/// The agents of [`WORKFLOW`], which share one persona: an arm tells them apart by their spawn.
const AGENTS: [(&str, &str); 4] = [
    ("planner", "Do the work."),
    ("adversary", "Do the work."),
    ("judge", "Do the work."),
    ("worker", "Do the work."),
];

/// What a re-planner's session does to files: one it commits, and one in a new directory it leaves.
const WRITES: &str = "    mkdir -p src notes\n    echo committed > src/committed.rs\n    \
    git add src >&2 && git -c user.name=t -c user.email=t@t commit -q -m work >&2 || exit 1\n    \
    echo left > notes/left.md\n";

/// The files [`WRITES`] changes, as a lesson lists them.
const WRITTEN: &str = "notes/left.md, src/committed.rs";

/// The arm of every agent: the planner and the re-planner propose the widget unit, the re-planner
/// after it did `work` and ending its session with `status`; the first round is rejected with
/// `reject` and the next approved; the worker, of the unit or of the
/// template itself, which a run with no criteria runs too, writes `work.rs`.
fn arm(work: &str, status: u8, reject: &str) -> String {
    let propose = emit_unit_proposed(&widget_unit("worker"));
    format!(
        r#"  *"Do the work."*)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
      plan/implementer#0)
{propose}    echo "proposed the DAG" ;;
      plan/replan#1)
{work}{propose}    [ {status} = 0 ] || exit {status}
    echo "revised the DAG" ;;
      plan-critique/adversary#*) echo "reviewed the DAG" ;;
      plan-critique/adjudicator#0) printf '%s' '{reject}' ;;
      plan-critique/adjudicator#1) echo '{{"verdict":"approve"}}' ;;
      u-widget/* | implement/*) echo "pub fn work() {{}}" > work.rs ;;
      *) exit 1 ;;
    esac
    ;;
"#
    )
}

/// Given a gate whose first round rejects the plan, when a re-planner proposes again, then
/// `rigger run` says each file it changed in the gate's review tree in one line of stderr and one
/// lesson, both critics of the next round are served that lesson, or the rule alone where it changed
/// none, also when its session failed and a later `rigger run` enters that round, and no ref of the
/// repository holds the files once the run is done. Where the planner works in the run's checkout
/// neither it nor the critics are told anything of the kind.
#[test]
fn a_re_planners_files_are_named_and_the_next_round_is_told_they_do_not_land() {
    let named = leavings_lesson("plan/replan#1", WRITTEN);
    // (case, whether the planner is isolated, what its re-plan does, the status its session ends
    // with, the lesson, what the next round is told)
    let rows = [
        (
            "a session that ended well",
            true,
            WRITES,
            0,
            Some(&named),
            format!("{named}\n\n"),
        ),
        (
            "a session that failed after it wrote",
            true,
            WRITES,
            1,
            Some(&named),
            format!("{named}\n\n"),
        ),
        (
            "a session that failed having changed no file",
            true,
            "",
            1,
            None,
            format!("{REPLAN_FILES_RULE}\n\n"),
        ),
        (
            "a planner that works in the run's checkout",
            false,
            "",
            0,
            None,
            String::new(),
        ),
    ];
    for (case, isolated, work, status, lesson, told) in rows {
        let project = project_of_agents(&AGENTS, WORKFLOW);
        let root = project.path();
        if !isolated {
            let planner = rigger_file(root, "agents/planner.md");
            let shared = std::fs::read_to_string(&planner).unwrap().replacen(
                "id: planner\n",
                "id: planner\nisolation: none\n",
                1,
            );
            std::fs::write(&planner, shared).unwrap();
            commit_definitions(root);
        }
        let scratch = short_scratch();
        let reject = critique_reject("decomposition-conflict", &["adv-1"]);
        let arm = arm(work, status, &reject);
        let drive = || run_on_arms_beside(root, &["run"], scratch.path(), &arm, |_| {});
        let of_files = |lines: Vec<String>| -> Vec<String> {
            let of_files = |line: &String| line.contains(REPLAN_FILES_RULE);
            lines.into_iter().filter(of_files).collect()
        };
        let lessons: Vec<String> = lesson.into_iter().cloned().collect();

        let (out, err, ok, fake) = drive();
        assert_eq!(
            (
                of_files(err.lines().map(String::from).collect()),
                of_files(lessons_of(&read_run_events(root))),
            ),
            (lessons.clone(), lessons.clone()),
            "{case}: the lines of stderr, then the lessons; stdout:\n{out}\nstderr:\n{err}"
        );
        let task = served_task(&fake.path().join("bin/launches"), "plan/replan#1");
        assert_eq!(
            task.matches(REPLAN_FILES_RULE).count(),
            usize::from(isolated),
            "{case}: how often the re-planner's own task says the rule:\n{task}"
        );

        let (out, err, ok, fake) = if status == 0 {
            (out, err, ok, fake)
        } else {
            assert!(
                with_run_store(root, |store| {
                    release_hold(store, HOLD_BY_OPERATOR, SystemTime::now()).unwrap()
                }),
                "{case}: premise: the failed re-plan held the run; stderr:\n{err}"
            );
            drive()
        };
        assert!(
            ok,
            "{case}: the run is done; stdout:\n{out}\nstderr:\n{err}"
        );
        let opens = format!(
            "{DAG_PRIOR_REJECT_HEADER}{reject}\n\nThe planner has since revised the DAG; re-review \
             it below.\n\n{told}You are the plan-critique gate."
        );
        for critic in ["adversary", "adjudicator"] {
            let spawn = format!("plan-critique/{critic}#1");
            let task = served_task(&fake.path().join("bin/launches"), &spawn);
            assert!(
                task.contains(&opens),
                "{case}: {spawn} is served:\n{opens}\n\ngot:\n{task}"
            );
        }
        assert_eq!(
            of_files(lessons_of(&read_run_events(root))),
            lessons,
            "{case}: the lessons once the run is done"
        );
        let held = git_out(root, &["log", "--all", "--format=", "--name-only"]);
        let held = |file: &str| held.lines().any(|line| line == file);
        assert_eq!(
            ["work.rs", "src/committed.rs", "notes/left.md"].map(held),
            [true, false, false],
            "{case}: which files a commit of some ref holds"
        );
    }
}

/// Given a driver at work on a re-plan whose session committed one file in the gate's review tree
/// and left another, when `rigger reset --runs` runs beside it, then that tree stays with its
/// branch, said in one line; and when the driver has died there, then the next `rigger run` names
/// the tree, its branch and both files in one line, removes both and drives the gate to its end.
#[test]
fn a_dead_drivers_review_tree_goes_at_the_next_start_and_a_live_drivers_stays() {
    let project = project_of_agents(&AGENTS, WORKFLOW);
    let root = project.path();
    let scratch = short_scratch();
    let work = format!(
        "{WRITES}    : > \"$here/started\"\n    \
         while [ ! -e \"$here/release\" ]; do sleep 0.05; done\n"
    );
    let reject = critique_reject("decomposition-conflict", &["adv-1"]);
    let arm = arm(&work, 0, &reject);
    let listed = || git_out(root, &["worktree", "list", "--porcelain"]);
    let of_review = |text: &str| -> Vec<String> {
        let says = |line: &&str| {
            line.starts_with("rigger run: removed ") || line.starts_with("reset --runs: removed ")
        };
        text.lines().filter(says).map(String::from).collect()
    };
    let (mut branch, mut tree, mut tip) = Default::default();

    let died = a_run_ended_mid_units(
        root,
        &["run"],
        scratch.path(),
        &[],
        &arm,
        &["started"],
        |driver| {
            let review = "--format=%(refname:short)";
            branch = git_out(root, &["for-each-ref", review, "refs/heads/rigger/review/"]);
            let slug = branch.strip_prefix("rigger/review/").unwrap();
            tree = format!("{}/rigger-review-{slug}", physical(scratch.path()));
            tip = git_out(root, &["rev-parse", &branch]);
            let registered = format!("worktree {tree}\nHEAD {tip}\nbranch refs/heads/{branch}");
            assert!(listed().contains(&registered), "premise: {}", listed());
            let envs = [("RIGGER_TMPDIR", scratch.path().to_str().unwrap())];

            let out = run_rigger_envs_ok(root, &["reset", "--runs"], &envs);

            let said = of_review(&out);
            let none = "reset --runs: removed no review tree, since a run is live: ";
            assert!(
                said.len() == 1 && said[0].starts_with(none),
                "the reset's lines of review trees: {said:?}"
            );
            assert!(
                listed().contains(&registered),
                "the live driver's tree stays"
            );
            cleanup(driver);
        },
    );
    let (out, err, ok, _fake) =
        run_on_arms_beside(root, &["run"], scratch.path(), &arm, release_the_unit);
    release_the_unit(died.fake.path());

    let named = review_tree_named(&tree, &branch, &tip);
    assert_eq!(
        of_review(&err),
        [format!(
            "rigger run: removed {named}; files that differ in it: {WRITTEN}"
        )],
        "stderr:\n{err}"
    );
    assert!(ok, "the run is done; stdout:\n{out}\nstderr:\n{err}");
    let left = git_out(root, &["for-each-ref", "refs/heads/rigger/review/"]);
    assert_eq!(
        (left.as_str(), std::path::Path::new(&tree).exists()),
        ("", false),
        "the review branches and the tree once the run is done"
    );
}
