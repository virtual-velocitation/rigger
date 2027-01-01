//! Periphery for spec 218's closing account of a run: the built binary drives a run whose check-in
//! hands back with no closing account, then with one its review sends back, then with one it approves,
//! over the stand-in session host, and is read for what the check-in and its reviewers are given and
//! what a person then reads in `rigger status`; runs whose closing account was refused, was checked by
//! nobody or never came, or whose one piece's account serves for one; one whose check-in leaves one of its
//! two fixes unanswered (spec 221), and one whose check-in says what the system is for; one whose check-in has one
//! reviewer, or the default panel, that refuses its account; one whose check-in never records any
//! until it is released and driven again; and one whose check-in's stage sets a racing width. One more
//! is watched for the order its check-in works in (spec 310): its gates on the merged tree, then its
//! writer, told each that was red; and more for what follows a writer that changes nothing.
//! `rigger emit` and a session's own `rigger_emit` tool are asked to record closing accounts no session may, and `rigger status` for a run from before accounts were
//! recorded and for runs still at work.

use crate::common;
use common::cli::{
    answer_given, append_whole_events, closers_ask, courier_project, loaded_config,
    project_of_agents, read_run_events, run_on_arms, run_on_arms_beside, run_rigger_envs,
    run_rigger_ok, squash, started_run, told_silent,
};
use common::fixtures::{
    closing_account, ev_value, git_ok, git_out, item_tree, lacked, read_text, recorded_task,
    released_event,
};
use common::mcp::McpSession;

use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_UNIT_INTEGRATED};
use rigger::driver::SPAWN_ENV;
use rigger::ledger::TYPE_UNIT_FAILED;
use rigger::run::{HOLD_BY_OPERATOR, TYPE_RUN_STARTED};
use rigger::spawn::META_SPAWN;
use rigger::wave::{recorded_workflow, unit_slug};
use rigger_conductor::prompt_surface::{
    FILE_ON_RECORD, MISSED_ANSWERS, MISSED_CLOSING_ACCOUNT, PARTS_KNOWN, REVIEW_ANSWERS,
    REVIEW_PART, REVIEW_PARTS,
};
use rigger_domain::prompt_surface::{
    fill, PART_NOT_RECORDED, PART_REPLACED, PART_STANDS, PART_SYSTEM, PART_UNSEEN, PART_WHOLE,
};
use serde_json::{json, Value};
use std::path::Path;

/// A piece for each criterion, which `judge` judges, then a check-in, which `inspector` does.
const CHECKS_IN: &str = r#"defaults:
  grounder: nop
  max_retries: 2
gates:
  ok: { run: "true", kind: core }
  bad: { run: "false", kind: core }
stages:
  implement:
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: judge }
  checkin:
    agent: closer
    needs: [implement]
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: inspector }
"#;

/// The agents of [`CHECKS_IN`], each with its persona, and `tester`, a test author it does not declare.
const AGENTS: [(&str, &str); 6] = [
    ("worker", "Do the unit."),
    ("closer", "Close the run."),
    ("lens", "Review it."),
    ("judge", "Judge it."),
    ("inspector", "Inspect it."),
    ("tester", "Test it."),
];

/// The arms of every agent of [`CHECKS_IN`] but the closer, the inspector sending back the first
/// `sent_back` hand-backs of the check-in and the judge the first review of a stage `reaudit` or of a piece asked for twice; the
/// check-in's two reviewers leave what they were told in the directory of the stand-in, named for each
/// and its attempt.
fn reviewing(sent_back: u32) -> String {
    let reject = r#"{"verdict":"reject","required":[{"finding":"say what was dropped","path":"work.rs","correctness":true}]}"#;
    format!(
        r#"  *"Do the unit."*)
    echo "pub fn work() {{}}" > "$(printf '%s' "$RIGGER_SPAWN" | tr -c 'a-z0-9' _).rs"
    ;;
  *"Review it."*)
    case "$RIGGER_SPAWN" in
        checkin/*) attempt=${{RIGGER_SPAWN##*#}}; printf '%s\n' "$first" > "$here/lens-${{attempt%%~*}}" ;;
    esac
    echo "no blocker"
    ;;
  *"Judge it."*)
    case "$RIGGER_SPAWN" in
        reaudit/*'#0' | *-asked-for-twice/*'#0') echo '{reject}' ;;
        *) echo '{{"verdict":"approve"}}' ;;
    esac
    ;;
  *"Inspect it."*)
    attempt=${{RIGGER_SPAWN##*#}}
    attempt=${{attempt%%~*}}
    printf '%s\n' "$first" > "$here/inspector-$attempt"
    if [ "$attempt" -lt {sent_back} ]; then
        echo '{reject}'
    else
        echo '{{"verdict":"approve"}}'
    fi
    ;;
"#
    )
}

/// The closer changes nothing. It records a closing account at every launch but its first, which hands
/// back none; each launch leaves what it was told in the directory of the stand-in.
const CLOSES_ON_ITS_SECOND_TRY: &str = r#"  *"Close the run."*)
    own_account=1
    try=1
    while [ -e "$here/closer-$try" ]; do try=$((try + 1)); done
    printf '%s\n' "$first" > "$here/closer-$try"
    run=$(account_asked "$first" run run)
    [ "$try" = 1 ] || "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"closing-account-'"$run"'","summary":"Work can be\nasked for, told '"$try"'.","account":{"of":"run","run":"'"$run"'","planned":"To let\nwork in.","delivered":"All of it.","changed":"The docs\nwere dropped."}}' >&2 || :
    ;;
"#;

/// The closer changes nothing, and records the closing account it is asked for as every stand-in does.
const CLOSES: &str = r#"  *"Close the run."*)
    echo "nothing to change"
    ;;
"#;

/// The closer hands back at every launch, and never with a closing account; every launch leaves a line in
/// a file of the directory of the stand-in.
const NEVER_CLOSES: &str = r#"  *"Close the run."*)
    own_account=1
    echo launched >> "$here/closer"
    ;;
"#;

/// The closer records at each try a closing account naming it.
const EACH_TRY_CLOSES: &str = r#"  *"Close the run."*)
    own_account=1
    try=${RIGGER_SPAWN##*#}
    run=$(account_asked "$first" run run)
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"closing-account-'"$run"'","summary":"Try '"$try"'.","account":{"of":"run","run":"'"$run"'","planned":"What was asked.","delivered":"All of it.","changed":"Nothing."}}' >&2
    ;;
"#;

/// The shell that notes in the directory `$marks` that `$1` started, then waits there until a person
/// beside the run has read what stands of it.
const STARTS: &str = r#"starts() {
    echo "$1" >> "$marks/started"
    n=$(($(wc -l < "$marks/started")))
    while [ ! -e "$marks/read-$n" ]; do sleep 0.05; done
}
"#;

/// A gate of the check-in, `$2`, which notes its start in the directory `$1`: `tidy` is green, and each
/// other red until the tree holds a file named for it, printing how many pieces the tree holds.
const GATE: &str = r#"marks=$1
starts "$2"
[ "$2" = tidy ] || [ -e "$2.txt" ] && exit 0
echo "error: $(ls unit_*.rs | wc -l) pieces lack $2.txt"
exit 1
"#;

/// A committed project that declares `workflow` and [`AGENTS`], with a spec, `spec.md`, of `criteria`.
fn project(workflow: &str, criteria: &[&str]) -> tempfile::TempDir {
    let project = project_of_agents(&AGENTS, workflow);
    let done_when: String = criteria.iter().map(|c| format!("- [ ] {c}\n")).collect();
    let text = format!("# Spec\n\n## Done when\n\n{done_when}");
    std::fs::write(project.path().join("spec.md"), text).unwrap();
    project
}

/// [`CHECKS_IN`] as the start of a run it drives records it.
fn recorded() -> String {
    let declared = project_of_agents(&AGENTS, CHECKS_IN);
    recorded_workflow(&loaded_config(declared.path()).workflow)
}

/// What `rigger status` says of the closing account of the run in `root`: its line and the indented
/// lines under it.
fn told_of_the_run(root: &Path) -> Vec<String> {
    let out = run_rigger_ok(root, &["status"]);
    out.lines()
        .skip_while(|line| !line.starts_with("the run's closing account"))
        .enumerate()
        .take_while(|(n, line)| *n == 0 || line.starts_with(' '))
        .map(|(_, line)| line.to_string())
        .collect()
}

/// GIVEN a run whose pieces have landed and whose check-in finds nothing to change, WHEN it hands back
/// with no closing account, THEN the hand-back is refused saying so and the same session goes on, told
/// that and how to record one; WHEN its review sends the account back, THEN it is asked for another; and
/// once that is approved the run lands and `rigger status` tells the newest and who checked it. The
/// check-in, and each time both its reviewers, were given what the run set out to do and every piece's
/// account, and the reviewers the closing account of that hand-back alone.
#[test]
fn a_check_in_lands_only_with_a_closing_account_its_reviewers_read_and_a_person_is_told() {
    let criteria = ["work can be asked for", "work is answered"];
    let project = project(CHECKS_IN, &criteria);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let arms = reviewing(1) + CLOSES_ON_ITS_SECOND_TRY;
    let (out, err, ok, fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
    assert!(ok, "the run lands: {out}\n{err}");
    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));
    let events = read_run_events(root);
    let start = events.iter().find(|e| e.type_ == TYPE_RUN_STARTED).unwrap();
    let run = start.decode::<Value>().unwrap()["run"].clone();
    let run = run.as_str().unwrap();

    let pieces: String = [1, 2]
        .map(|n| {
            let serves = criteria[n - 1];
            let unit = unit_slug(n, serves);
            format!(
                "- {unit} (landed), for: {serves}\n  The system behaves as before. Asked and not \
                 done: nothing.\n"
            )
        })
        .concat();
    let given = format!(
        "\n\nTHIS RUN, which its closing account is of, set out to do:\n- work can be asked for\n- \
         work is answered\nIts plan's pieces, each with its writer's account:\n{pieces}"
    );
    let asked = closers_ask(run);
    let first = told("closer-1");
    assert!(first.contains(&(given.clone() + &asked)), "{first}");
    // Its session goes on, which still holds what the run set out to do.
    let sent_back = told("closer-3");
    assert!(sent_back.contains(&asked), "{sent_back}");
    let again = told("closer-2");
    let silent = told_silent(&again, MISSED_CLOSING_ACCOUNT, &asked);
    assert_eq!(silent, [""; 0], "{again}");
    assert!(!fake.path().join("bin").join("closer-4").exists());

    let refused = json!({"line": false, "account": "run", "files": []});
    assert_eq!(lacked(&events, "infra-retry"), [refused]);

    for (attempt, telling) in [(0, 2), (1, 3)] {
        let account = format!(
            "THE RUN'S CLOSING ACCOUNT, recorded by the check-in under review for a person who does \
             not read code: Work can be asked for, told {telling}.\nPlanned: To let work in.\n\
             Delivered: All of it.\nChanged or dropped: The docs were dropped.\n"
        );
        for reviewer in ["lens", "inspector"] {
            let told = told(&format!("{reviewer}-{attempt}"));
            assert!(told.contains(&account), "{reviewer}-{attempt}: {told}");
            assert!(told.contains(&given), "{reviewer}-{attempt}: {told}");
            let tellings = told.matches(", told ").count();
            assert_eq!(tellings, 1, "{reviewer}-{attempt}: {told}");
        }
    }

    let expected = [
        "the run's closing account, checked by inspector:",
        "  Work can be asked for, told 3.",
        "      planned: To let work in.",
        "      delivered: All of it.",
        "      changed: The docs were dropped.",
    ];
    assert_eq!(told_of_the_run(root), expected);
    for listing in [&["peers"][..], &["prime"]] {
        let listed = run_rigger_ok(root, listing);
        assert!(!listed.contains("Work can be"), "{listing:?}");
    }
}

/// The closer changes two files. It answers for the first at its first launch, and for both at its second;
/// each launch leaves what it was told in the directory of the stand-in.
const ANSWERS_FOR_ONE_FIX_OF_TWO: &str = r#"  *"Close the run."*)
    own_account=1
    if [ -e "$here/closer-1" ]; then
        printf '%s\n' "$first" > "$here/closer-2"
        last=',{"path":"wide.md","account":"What the limit is."}'
    else
        printf '%s\n' "$first" > "$here/closer-1"
        echo "It reads." > reads.md
        echo "It is bounded." > wide.md
    fi
    run=$(account_asked "$first" run run)
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"closing-account-'"$run"'","summary":"It is written down.","account":{"of":"run","run":"'"$run"'","planned":"What was asked.","delivered":"All of it.","changed":"Nothing.","files":[{"path":"reads.md","account":"How it reads."}'"${last-}"']}}' >&2
    ;;
"#;

/// GIVEN a run whose piece landed and whose check-in changes two files, WHEN it hands back with an answer
/// for one, THEN the hand-back is refused naming the other alone, and no file of the piece, and the run
/// lands once it answers for both; each of its reviewers is given those two answers and no other.
#[test]
fn a_check_in_answers_for_each_of_its_own_fixes_and_for_no_file_of_the_pieces() {
    let project = project(CHECKS_IN, &["work can be asked for"]);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let arms = reviewing(0) + ANSWERS_FOR_ONE_FIX_OF_TWO;
    let (out, err, ok, fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
    assert!(ok, "the run lands: {out}\n{err}");
    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));
    let events = read_run_events(root);
    let refused = json!({"line": false, "account": null, "files": ["wide.md"]});
    assert_eq!(lacked(&events, "infra-retry"), [refused]);
    let start = events.iter().find(|e| e.type_ == TYPE_RUN_STARTED).unwrap();
    let run = start.decode::<Value>().unwrap()["run"].clone();
    let again = told("closer-2");
    let silent = told_silent(&again, MISSED_ANSWERS, &closers_ask(run.as_str().unwrap()));
    assert_eq!(silent, ["wide.md"]);

    let answers = [
        answer_given("reads.md", "How it reads."),
        answer_given("wide.md", "What the limit is."),
    ];
    let given = fill(
        REVIEW_ANSWERS,
        &[("unit", "checkin"), ("answers", &answers.concat())],
    );
    for reviewer in ["lens-0", "inspector-0"] {
        let told = told(reviewer);
        assert!(told.contains(&given), "{reviewer}: {told}");
    }
    let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
    assert_eq!(landed.count(), 2);
}

/// The worker says what its file is for, and what the system is.
const TELLS_OF_THE_SYSTEM: &str = r#"  *"Do the unit."*)
    own_account=1
    unit=${RIGGER_SPAWN%%/*}
    echo "pub fn work() {}" > work.rs
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-'"$unit"'","summary":"Work is let in.","account":{"of":"piece","unit":"'"$unit"'","not_done":"","files":[{"path":"work.rs","account":"Work."}],"parts":[{"of":"system","account":"It lets work in."}]}}' >&2
    ;;
"#;

/// The closer leaves what it was told in the directory of the stand-in, does `FIXES` and says anew in its
/// closing account, which answers `FILES`, what the system is.
const CLOSES_TELLING_OF_THE_SYSTEM: &str = r#"  *"Close the run."*)
    own_account=1
    printf '%s\n' "$first" > "$here/closer"
    FIXES
    run=$(account_asked "$first" run run)
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"closing-account-'"$run"'","summary":"Done.","account":{"of":"run","run":"'"$run"'","planned":"What was asked.","delivered":"All of it.","changed":"Nothing.","files":FILES,"parts":[{"of":"system","account":"It lets work in and closes it."}]}}' >&2
    ;;
"#;

/// GIVEN a run whose piece said what the system is, WHEN its check-in, which changes nothing or a file, says so
/// anew in its closing account, THEN the check-in was given the piece's as it was launched, and its reviewers are
/// given what it wrote beside that; and once the run's branch is merged `rigger graph --show .` reads the
/// closing account's, which replaced the piece's in sight of it.
#[test]
fn a_closing_account_says_what_the_system_is_for() {
    // (what the check-in does, what it answers about the files that left changed)
    let cases = [
        (":", "[]"),
        (
            "echo fixed > fix.txt",
            r#"[{"path":"fix.txt","account":"A fix."}]"#,
        ),
    ];
    for (fixes, files) in cases {
        let closes = CLOSES_TELLING_OF_THE_SYSTEM
            .replace("FIXES", fixes)
            .replace("FILES", files);
        let project = project(CHECKS_IN, &["work can be asked for"]);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        git_ok(root, &["branch", "-M", "main"]);
        let arms = TELLS_OF_THE_SYSTEM.to_string() + &closes + &reviewing(0);
        let (out, err, ok, fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
        assert!(ok, "the run lands: {out}\n{err}");

        let whole =
            |called: &str, words: &str| fill(PART_WHOLE, &[("account", called), ("words", words)]);
        let (of_piece, of_run) = ("It lets work in.", "It lets work in and closes it.");
        let told = format!("  {}\n", whole(PART_STANDS, of_piece));
        let on_record = fill(FILE_ON_RECORD, &[("path", PART_SYSTEM), ("told", &told)]);
        let written = [
            ("unit", "checkin"),
            ("part", PART_SYSTEM),
            ("words", of_run),
        ];
        let written = fill(REVIEW_PART, &written);
        let reviewed = fill(
            REVIEW_PARTS,
            &[("written", &written), ("parts", &on_record)],
        );
        let known = fill(PARTS_KNOWN, &[("parts", &on_record)]);
        for (who, given) in [
            ("closer", &known),
            ("lens-0", &reviewed),
            ("inspector-0", &reviewed),
        ] {
            let told = recorded_task(&fake.path().join("bin").join(who));
            assert!(told.contains(given), "{who}: {given}\nin\n{told}");
        }

        let called = || -> Vec<String> {
            let printed = run_rigger_ok(root, &["graph", "--show", "."]);
            let lines = printed.lines().filter(|line| !line.starts_with(' '));
            let lines = lines.skip_while(|line| !line.starts_with(PART_STANDS));
            lines.map(str::to_string).collect()
        };
        assert_eq!(
            called()[0],
            PART_NOT_RECORDED,
            "{fixes}: not on the main line"
        );
        squash(root, "rigger/item/spec");
        let expected = [whole(PART_STANDS, of_run), whole(PART_REPLACED, of_piece)];
        assert_eq!(called(), expected, "the check-in did {fixes:?}");
        let printed = run_rigger_ok(root, &["graph", "--show", "."]);
        let (unseen, _) = PART_UNSEEN.split_once('{').unwrap();
        assert!(!printed.contains(unseen), "{printed}");
    }
}

/// GIVEN a check-in that changes nothing and whose closing account is refused by an item marked no
/// correctness defect and about no file, WHEN the run is driven, THEN that refusal holds the check-in
/// back in its first round and in a later one over the unchanged tree, and `rigger status` names who
/// refused the account or, once it is approved, who checked it. A check-in that declares one reviewer
/// is reviewed by that one alone, given in its first round every piece's change; one that declares
/// none is reviewed by the default panel.
#[test]
fn a_refused_closing_account_holds_back_a_check_in_of_one_reviewer_or_of_the_default_panel() {
    let own = "    review: { lenses: [lens], adjudicator: inspector }\n";
    let marked = r#""path":"work.rs","correctness":true"#;
    assert!(CHECKS_IN.contains(own), "premise: the check-in's panel");
    assert!(reviewing(0).contains(marked), "premise: the reject's item");
    let alone = CHECKS_IN.replace(own, "    review: { adjudicator: inspector }\n");
    let default_panel = CHECKS_IN.replace(own, "").replacen(
        "defaults:\n",
        "defaults:\n  review: { lenses: [lens], adjudicator: inspector }\n",
        1,
    );
    let criteria = ["work can be asked for", "work is answered"];
    // (the panel, the workflow, whether a lens reviews, how many hand-backs are refused, whether the
    // check-in lands, how `rigger status` heads the closing account)
    let refused = "the run's closing account, refused by inspector:";
    let checked = "the run's closing account, checked by inspector:";
    let cases = [
        ("one reviewer", &alone, false, 1, true, checked),
        ("one reviewer", &alone, false, 2, false, refused),
        ("the default panel", &default_panel, true, 2, false, refused),
    ];
    for (panel, workflow, lens, sent_back, lands, heading) in cases {
        let case = format!("{panel}, {sent_back} refused");
        let project = project(workflow, &criteria);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let arms =
            reviewing(sent_back).replace(marked, r#""path":"","correctness":false"#) + CLOSES;
        let (out, err, ok, fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
        assert!(ok, "{case}: {out}\n{err}");
        let bin = fake.path().join("bin");
        let ran = [
            "lens-0",
            "inspector-0",
            "lens-1",
            "inspector-1",
            "inspector-2",
        ]
        .map(|reviewer| bin.join(reviewer).exists());
        assert_eq!(ran, [lens, true, lens, true, false], "{case}");
        let events = read_run_events(root);
        let landed = (events.iter())
            .filter(|e| e.type_ == TYPE_UNIT_INTEGRATED)
            .any(|e| e.decode::<Value>().unwrap()["id"] == "checkin");
        assert_eq!(landed, lands, "{case}");
        assert_eq!(told_of_the_run(root)[0], heading, "{case}");

        let first = recorded_task(&bin.join("inspector-0"));
        for (n, serves) in (1..).zip(criteria) {
            let spawn = format!("{}/implementer#0", unit_slug(n, serves));
            let written = spawn.replace(|c: char| !matches!(c, 'a'..='z' | '0'..='9'), "_");
            let change = format!("{written}.rs");
            assert!(first.contains(&change), "{case}: {change} in {first}");
        }
    }
}

/// GIVEN a check-in that hands back with no closing account every time, WHEN the run is driven, THEN it
/// halts at the bound of three tries saying what is missing, the check-in is reviewed by nobody and is
/// not integrated, and `rigger status` tells no closing account of a run that can still go on; WHEN the
/// hold that halt left is released, the run is driven again and its check-in records one, THEN it lands, told as checked.
#[test]
fn a_check_in_that_never_records_a_closing_account_is_not_integrated_until_it_does() {
    let project = project(CHECKS_IN, &["work can be asked for"]);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let drive = |closer: &str| {
        let arms = reviewing(0) + closer;
        run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms)
    };
    let landed = || -> Vec<String> {
        let events = read_run_events(root);
        let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
        landed
            .map(|e| {
                e.decode::<Value>().unwrap()["id"]
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect()
    };
    let piece = unit_slug(1, "work can be asked for");

    let (out, err, ok, fake) = drive(NEVER_CLOSES);
    assert!(!ok, "the run halts: {out}\n{err}");
    let missing = json!({"line": false, "account": "run", "files": []});
    assert_eq!(lacked(&read_run_events(root), "infra-halt"), [missing]);
    let bin = fake.path().join("bin");
    assert_eq!(read_text(&bin.join("closer")), "launched\n".repeat(3));
    for reviewer in ["lens-0", "inspector-0"] {
        assert!(!bin.join(reviewer).exists(), "{reviewer} reviewed it");
    }
    assert_eq!(landed(), [piece.as_str()]);
    assert_eq!(told_of_the_run(root), [""; 0]);

    append_whole_events(root, &[released_event(HOLD_BY_OPERATOR, 0)]);
    let (out, err, ok, _fake) = drive(CLOSES);
    assert!(ok, "the run lands: {out}\n{err}");
    assert_eq!(landed(), [piece.as_str(), "checkin"]);
    let heading = "the run's closing account, checked by inspector:";
    assert_eq!(told_of_the_run(root)[0], heading);
}

/// GIVEN a check-in whose stage sets a racing width, WHEN the run is driven, THEN one writer closes it,
/// a second only once the first was sent back (spec 310), and `rigger status` tells the closing account
/// of the one that was approved and who approved it, whether the check-in merges or not.
#[test]
fn a_check_in_with_a_racing_width_is_told_in_the_words_of_its_one_writer_and_who_checked_it() {
    let merges = "    on_pass: merge\n    review: { lenses: [lens], adjudicator: inspector }";
    assert!(CHECKS_IN.contains(merges), "premise: the check-in's stage");
    // (what the check-in does on a pass, how many tries are sent back, each try's writer)
    let (first, second) = ("checkin/implementer#0", "checkin/implementer#1");
    for (on_pass, sent_back, writers) in [
        ("merge", 0, vec![first]),
        ("none", 0, vec![first]),
        ("merge", 1, vec![first, second]),
    ] {
        let case = format!("{on_pass}, {sent_back} sent back");
        let raced = merges.replace("merge", &format!("{on_pass}\n    speculation_width: 2"));
        let project = project(
            &CHECKS_IN.replace(merges, &raced),
            &["work can be asked for"],
        );
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let arms = reviewing(sent_back) + EACH_TRY_CLOSES;
        let (out, err, ok, _fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
        assert!(ok, "{case}: {out}\n{err}");
        let events = read_run_events(root);
        let told_by: Vec<&str> = (events.iter())
            .filter(|e| e.type_ == TYPE_DECISION_MADE)
            .filter_map(|e| e.meta.get(META_SPAWN).map(String::as_str))
            .filter(|by| by.starts_with("checkin/"))
            .collect();
        assert_eq!(told_by, writers, "{case}");
        let told = [
            "the run's closing account, checked by inspector:".to_string(),
            format!("  Try {sent_back}."),
            "      planned: What was asked.".to_string(),
            "      delivered: All of it.".to_string(),
            "      changed: Nothing.".to_string(),
        ];
        assert_eq!(told_of_the_run(root), told, "{case}");
    }
}

/// GIVEN a run of two pieces, the review of each upholding a note, whose check-in names a green gate
/// between two that are red on the merged tree, WHEN it is driven, THEN once both pieces are in all
/// three gates run on the tree that holds them before any agent of the check-in starts, while `rigger
/// status` shows it in its checks; its writer starts next, told each red gate by its name with what it
/// printed, and no green one, between the run's notes and the ask for the closing account; and once it
/// put them right its gates run again, its review follows and the run lands (spec 310).
#[test]
fn a_check_in_runs_its_gates_on_the_merged_tree_first_and_its_writer_is_told_each_that_was_red() {
    let marks = tempfile::tempdir().unwrap();
    let at = marks.path().to_str().unwrap();
    std::fs::write(marks.path().join("gate.sh"), format!("{STARTS}{GATE}")).unwrap();
    let gate = |id: &str| format!("  {id}: {{ run: \"sh {at}/gate.sh {at} {id}\", kind: core }}\n");
    let declared = ["sweep", "tidy", "lint"].map(gate).concat();
    let (pieces, check_in) = CHECKS_IN.split_once("  checkin:").unwrap();
    let workflow = format!(
        "{}  checkin:{}",
        pieces.replace("gates:\n  ok:", &format!("gates:\n{declared}  ok:")),
        check_in.replace("gates: [ok]", "gates: [sweep, tidy, lint]")
    );
    let criteria = ["work can be asked for", "work is answered"];
    let project = project(&workflow, &criteria);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let arms = format!(
        r#"  *"Review it."*)
    case "$RIGGER_SPAWN" in
        checkin/*) echo lens >> "{at}/started" ;;
        *) "$RIGGER_TEST_BIN" emit ReviewFinding '{{"id":"note-'"${{RIGGER_SPAWN%%/*}}"'","summary":"name the bound","about":["work.rs"]}}' >&2 ;;
    esac
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{{"verdict":"approve","upheld":["note-'"${{RIGGER_SPAWN%%/*}}"'"]}}'
    ;;
  *"Close the run."*)
    marks={at}
    printf '%s\n' "$first" > "$here/closer"
    {STARTS}
    starts closer
    echo done > sweep.txt
    echo done > lint.txt
    ;;
{}"#,
        reviewing(0)
    );
    let mut shown = Vec::new();
    let started = || -> Vec<String> {
        let started = std::fs::read_to_string(marks.path().join("started")).unwrap_or_default();
        started.lines().map(String::from).collect()
    };
    let read = |_: &Path| {
        if let Some(what) = started().get(shown.len()) {
            let status = run_rigger_ok(root, &["status"]);
            let of_the_check_in: Vec<&str> = (status.lines())
                .filter(|line| line.trim_start().starts_with("checkin: "))
                .map(str::trim_start)
                .collect();
            shown.push((what.clone(), of_the_check_in.join("\n")));
            std::fs::write(marks.path().join(format!("read-{}", shown.len())), "").unwrap();
        }
    };
    let (out, err, ok, fake) =
        run_on_arms_beside(root, &["run", "spec.md"], scratch.path(), &arms, read);
    assert!(ok, "the run lands: {out}\n{err}");

    let order = [
        "sweep", "tidy", "lint", "closer", "sweep", "tidy", "lint", "lens",
    ];
    assert_eq!(started(), order);
    let checking = "checkin: checking the merged tree (its gates run before its writer starts)";
    let building = "checkin: building (attempt 1)";
    let states = [
        checking, checking, checking, building, building, building, building,
    ];
    let seen = order.iter().map(|what| what.to_string());
    let seen: Vec<_> = seen.zip(states.map(String::from)).collect();
    assert_eq!(shown[..states.len()], seen);

    let told = recorded_task(&fake.path().join("bin").join("closer"));
    let notes = criteria.iter().enumerate().map(|(n, serves)| {
        let piece = unit_slug(n + 1, serves);
        format!("- note-{piece} (work.rs): name the bound\n")
    });
    let red = "\n\nRED GATES: this check-in's gates ran on the merged tree before you started, and \
               these were red:\n\
               - sweep: FAIL\nerror: 2 pieces lack sweep.txt\n\
               - lint: FAIL\nerror: 2 pieces lack lint.txt\n\
               Put right what each of them found, where it still stands; they run again once you hand \
               your work over.\n";
    let (before, after) = told.split_once(red).unwrap_or_else(|| panic!("{told}"));
    for note in notes {
        assert_eq!(before.matches(&note).count(), 1, "{note}{told}");
    }
    let ask = "Before you hand your work over, record the run's closing account";
    assert_eq!(after.matches(ask).count(), 1, "{told}");
    let landed = read_run_events(root).iter().any(|e| {
        e.type_ == TYPE_UNIT_INTEGRATED && e.decode::<Value>().unwrap()["id"] == "checkin"
    });
    assert!(landed, "the check-in lands");
}

/// GIVEN a check-in of two gates whose workflow declares a test author, WHEN its writer hands back the
/// tree those gates last judged, THEN no test author starts, a gate green there does not run again and
/// the run lands on that verdict, while a gate red there runs again and, still red, sends the writer
/// back before any review; WHEN the writer changed a file, THEN the test author and both gates follow;
/// and WHEN the run branch moved on during the review, THEN a check-in with nothing to land runs both
/// gates on its new tip, a red there sending the writer back to work from that tip (spec 310).
#[test]
fn a_check_in_whose_writer_changes_nothing_keeps_its_green_gates_and_ends_on_the_run_branchs_tip() {
    const ITEM: &str = "rigger/item/spec";
    let own = "    needs: [implement]\n    gates: [ok]\n";
    assert!(CHECKS_IN.contains(own), "premise: the check-in's gates");
    // (the case, which runs of `lint` are red, what the writer does, whether the run branch moves
    // during the first review, what starts in the check-in, in order)
    let cases = [
        (
            "both green",
            "",
            ":",
            false,
            "sweep lint closer lens inspector",
        ),
        (
            "one red, then green",
            "1",
            ":",
            false,
            "sweep lint closer lint lens inspector",
        ),
        (
            "one that stays red",
            "1 2",
            ":",
            false,
            "sweep lint closer lint closer lint lens inspector",
        ),
        (
            "a file changed",
            "",
            "echo done > note.txt",
            false,
            "sweep lint closer tester sweep lint lens inspector",
        ),
        (
            "the run branch moves",
            "",
            ":",
            true,
            "sweep lint closer lens inspector sweep@tip lint@tip",
        ),
        (
            "the run branch moves, one red there",
            "2",
            ":",
            true,
            "sweep lint closer lens inspector sweep@tip lint@tip closer@tip lint@tip lens@tip \
             inspector@tip",
        ),
    ];
    for (case, reds, writer, moves, order) in cases {
        let marks = tempfile::tempdir().unwrap();
        let at = marks.path().to_str().unwrap();
        // Each start is noted, `@tip` where the tree it works in holds what moved the run branch.
        let notes = format!(
            r#"notes() {{ if [ -e moved.txt ]; then set -- "$1@tip"; fi; echo "$1" >> "{at}/started"; }}"#
        );
        let gate = format!(
            r#"{notes}
notes "$1"
[ "$1" = lint ] || exit 0
echo >> "{at}/lints"
run=$(($(wc -l < "{at}/lints")))
for red in {reds}; do [ "$red" != "$run" ] || exit 1; done
"#
        );
        std::fs::write(marks.path().join("gate.sh"), gate).unwrap();
        let gates = ["sweep", "lint"]
            .map(|id| format!("  {id}: {{ run: \"sh {at}/gate.sh {id}\", kind: core }}\n"))
            .concat();
        let workflow = CHECKS_IN
            .replace(own, &own.replace("[ok]", "[sweep, lint]"))
            .replace("gates:\n  ok:", &format!("gates:\n{gates}  ok:"))
            .replace("defaults:\n", "defaults:\n  test_author: tester\n");
        let project = project(&workflow, &["work can be asked for"]);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let item = item_tree(root, scratch.path(), ITEM);
        let item = item.to_str().unwrap();
        let arms = format!(
            r#"  *"Test it."*)
    {notes}
    case "$RIGGER_SPAWN" in checkin/*) notes tester ;; esac
    ;;
  *"Close the run."*)
    {notes}
    notes closer
    {writer}
    ;;
  *"Review it."*)
    {notes}
    case "$RIGGER_SPAWN" in checkin/*) notes lens ;; esac
    echo "no blocker"
    ;;
  *"Inspect it."*)
    {notes}
    notes inspector
    if {moves} && [ ! -e "{item}/moved.txt" ]; then
        echo moved > "{item}/moved.txt"
        git -C "{item}" add moved.txt >&2
        git -C "{item}" -c user.name=t -c user.email=t@t commit -q -m moved >&2
    fi
    echo '{{"verdict":"approve"}}'
    ;;
{}"#,
            reviewing(0)
        );
        let (out, err, ok, _fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
        assert!(ok, "{case}: {out}\n{err}");
        let started = read_text(&marks.path().join("started"));
        let started: Vec<&str> = started.lines().collect();
        assert_eq!(started, order.split(' ').collect::<Vec<_>>(), "{case}");
        let landed: Vec<Value> = (read_run_events(root).iter())
            .filter(|e| e.type_ == TYPE_UNIT_INTEGRATED)
            .map(|e| e.decode::<Value>().unwrap()["id"].clone())
            .collect();
        let piece = unit_slug(1, "work can be asked for");
        assert_eq!(landed, [piece.as_str(), "checkin"], "{case}");
        let tip = git_out(root, &["log", "-1", "--format=%s", ITEM]);
        assert_eq!(tip == "moved", moves, "{case}: {tip}");
    }
}

/// GIVEN runs that ended, WHEN a person asks `rigger status`, THEN it tells the closing account with who
/// refused it or that nobody checked it, says that none was written where the run never reached its
/// check-in or declares none, and names the reviewed account of the one piece that serves for one,
/// merged or not, and whether or not a stage that only reviews and never merges stands beside it, each
/// sent back once or not.
#[test]
fn rigger_status_tells_how_a_run_that_ended_was_accounted_for() {
    let written = |checked: &'static str| {
        let account = [
            checked,
            "  The system behaves as before.",
            "      planned: What was asked.",
            "      delivered: All of it.",
            "      changed: Nothing.",
        ];
        account.to_vec()
    };
    let reviewed_by = "    review: { lenses: [lens], adjudicator: inspector }\n";
    let unreviewed = CHECKS_IN.replace(reviewed_by, "");
    let breaking = CHECKS_IN.replacen("gates: [ok]", "gates: [bad]", 1);
    let (no_check_in, _) = CHECKS_IN.split_once("  checkin:").unwrap();
    let nobody_reads =
        no_check_in.replace("    review: { lenses: [lens], adjudicator: judge }\n", "");
    let audited = format!(
        "{no_check_in}  audit:\n    agents: [lens]\n    needs: [implement]\n    adjudicator: judge\n    \
         gates: [ok]\n    on_pass: none\n"
    );
    let reaudited = audited.replace("  audit:", "  reaudit:");
    let unmerged = no_check_in.replace("on_pass: merge", "on_pass: none");
    let twice = &["work can be asked for twice"][..];
    let two = &["work can be asked for", "work is answered"][..];
    let none = "the run's closing account: no closing account was written";
    let piece = unit_slug(1, "work can be asked for");
    let serves =
        format!("the run's closing account: that of its one piece, {piece}, checked by judge");
    let serves_unmerged = serves.replace(&piece, &unit_slug(1, twice[0]));
    let one = &["work can be asked for"][..];
    // (the case, the workflow, the spec's criteria, what `rigger status` tells)
    let cases = [
        (
            "refused at its last try",
            CHECKS_IN,
            one,
            written("the run's closing account, refused by inspector:"),
        ),
        (
            "reviewed by nobody",
            &unreviewed,
            one,
            written("the run's closing account, checked by nobody:"),
        ),
        ("its piece never landed", &breaking, one, vec![none]),
        ("one piece, reviewed", no_check_in, one, vec![&*serves]),
        ("one piece, not reviewed", &nobody_reads, one, vec![none]),
        ("two pieces and no check-in", no_check_in, two, vec![none]),
        (
            "one piece that never merges, sent back once",
            &unmerged,
            twice,
            vec![&*serves_unmerged],
        ),
        (
            "one piece beside a review that never merges",
            &audited,
            one,
            vec![&*serves],
        ),
        (
            "one piece beside a review that never merges, sent back once",
            &reaudited,
            one,
            vec![&*serves],
        ),
        (
            "two pieces beside a review that never merges",
            &audited,
            two,
            vec![none],
        ),
    ];
    for (case, workflow, criteria, told) in cases {
        let project = project(workflow, criteria);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let arms = reviewing(2) + CLOSES;
        let (out, err, ok, _fake) = run_on_arms(root, &["run", "spec.md"], scratch.path(), &arms);
        assert!(ok, "{case}: {out}\n{err}");
        if case.ends_with("sent back once") {
            let events = read_run_events(root);
            let failed = events.iter().filter(|e| e.type_ == TYPE_UNIT_FAILED);
            assert_eq!(failed.count(), 1, "{case}: premise");
        }
        assert_eq!(told_of_the_run(root), told, "{case}");
    }
}

/// GIVEN a run from before accounts were recorded and runs of this build still at work, WHEN a person
/// asks `rigger status`, THEN the first says its closing account is not recorded, a run whose check-in
/// has not told one yet says nothing of it, nor tells that of the run before it, and one whose check-in
/// has says it, checked by nobody yet.
#[test]
fn rigger_status_tells_the_closing_account_of_a_run_from_before_or_still_at_work() {
    let workflow = recorded();
    let new = |run: &str| started_run(run, &workflow);
    let closes = |run: &str| {
        ev_value(
            TYPE_DECISION_MADE,
            closing_account(run, "It reads\nfaster."),
        )
        .with_meta(META_SPAWN, "checkin/implementer#0")
    };
    let landed = || ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "u-1"}));
    let status = |id: &str| ev_value("UnitStarted", json!({"id": id}));
    let old = ev_value(TYPE_RUN_STARTED, json!({"run": "old"}));
    let told = &[
        "the run's closing account, checked by nobody:",
        "  It reads faster.",
        "      planned: What was asked.",
        "      delivered: All of it.",
        "      changed: Nothing.",
    ][..];
    // (the case, the run's records, what `rigger status` tells)
    let cases = [
        (
            "from before",
            vec![old],
            &["the run's closing account: not recorded"][..],
        ),
        (
            "its check-in at work",
            vec![new("r"), landed(), status("checkin")],
            &[],
        ),
        (
            "its check-in told it",
            vec![new("r"), landed(), status("checkin"), closes("r")],
            told,
        ),
        (
            "after a run that told its own",
            vec![new("r"), closes("r"), new("next"), status("u-1")],
            &[],
        ),
    ];
    for (case, records, lines) in cases {
        let project = courier_project();
        append_whole_events(project.path(), &records);
        assert_eq!(told_of_the_run(project.path()), lines, "{case}");
    }
}

/// GIVEN a run with a check-in, WHEN `rigger emit`, or a session's own `rigger_emit` tool, is given a
/// closing account by anyone but the writer of that check-in, of another run, or one that leaves out
/// what it owes, THEN it refuses, saying why, and records nothing; the check-in's own is recorded.
#[test]
fn a_closing_account_is_recorded_from_its_runs_own_check_in_alone() {
    let workflow = recorded();
    let project = courier_project();
    let root = project.path();
    append_whole_events(root, &[started_run("r", &workflow)]);
    let refused = "refusing to emit DecisionMade \"closing-account-";
    let closer = |run: &str| {
        format!(
            "{refused}{run}\": its `account` is of the run \"{run}\", and a run's closing account is \
             recorded within that run by the session that writes its check-in alone"
        )
    };
    let shape = |why: &str| {
        format!(
            "{refused}r\": its `account` is not a run's closing account, an object whose of is \
             \"run\", whose run is the run's id and whose planned, delivered and changed each say in \
             words what the run set out to do, what of it is done and what was changed or dropped, \
             or that nothing was: {why}"
        )
    };
    let whole = |run: &str| closing_account(run, "It reads faster.");
    let mut dropped_unsaid = whole("r");
    let account = dropped_unsaid["account"].as_object_mut().unwrap();
    account.remove("changed");
    let mut nothing_planned = whole("r");
    nothing_planned["account"]["planned"] = json!(" ");
    let check_in = Some("checkin/implementer#0");
    // (the case, the spawn that emits, the record, why it is refused)
    let cases = [
        ("made at a terminal", None, whole("r"), Some(closer("r"))),
        (
            "a piece's writer's",
            Some("u-1/implementer#0"),
            whole("r"),
            Some(closer("r")),
        ),
        (
            "its reviewer's",
            Some("checkin/adjudicator#0"),
            whole("r"),
            Some(closer("r")),
        ),
        ("of another run", check_in, whole("q"), Some(closer("q"))),
        (
            "saying nothing of what was dropped",
            check_in,
            dropped_unsaid,
            Some(shape("missing field `changed`")),
        ),
        (
            "planning nothing",
            check_in,
            nothing_planned,
            Some(shape("`planned` is empty")),
        ),
        ("the check-in's", check_in, whole("r"), None),
    ];
    for (case, spawn, record, refused) in &cases {
        let before = read_run_events(root).len();
        let envs: Vec<(&str, &str)> = spawn.map(|spawn| (SPAWN_ENV, spawn)).into_iter().collect();
        let emitted = record.to_string();
        let (_, err, ok) = run_rigger_envs(root, &["emit", TYPE_DECISION_MADE, &emitted], &envs);
        assert_eq!(ok, refused.is_none(), "{case}: {err}");
        assert!(
            err.contains(refused.as_deref().unwrap_or_default()),
            "{case}: {err}"
        );
        if let Some(spawn) = spawn {
            let mut mcp = McpSession::start_with(root, &["mcp", "--spawn", spawn]);
            let data = json!({"type": TYPE_DECISION_MADE, "data": record});
            let answer = mcp.tool_call("rigger_emit", data);
            mcp.finish_cleanly();
            let said = answer["error"]["message"].as_str().map(String::from);
            let expected = refused
                .as_ref()
                .map(|refused| format!("rigger_emit: {refused}"));
            assert_eq!(said, expected, "{case}: {answer}");
        }
        let recorded = 2 * usize::from(refused.is_none());
        assert_eq!(read_run_events(root).len(), before + recorded, "{case}");
    }
}
