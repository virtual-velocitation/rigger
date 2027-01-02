//! Periphery for spec 218's account of a piece: the built binary drives a piece whose writer hands it
//! back with no account and then with one, over the stand-in session host, and is read for what the
//! writer is told, what its reviewers are given and what a person then reads of the run in `rigger
//! status`; one whose writer never records any, which is not integrated; one whose writer leaves one of the
//! files it changed unanswered (spec 221), and is told which; one sent back, whose next attempt is held to
//! its own answers; one a second driver goes on with; one whose writer starts from a file with a disputed
//! account, or from one the owner corrected (spec 249), and one whose writer changes such a file unasked, also on
//! the host that reads a session's records once that has ended, where what it was told decides whether its refused
//! account costs an attempt, and where another piece writes over the correction it was given; one whose
//! check-in is told which of the owner's words its pieces wrote over; and one
//! lanes race for, which is told in the winner's words, and as not landed where its stage
//! merges nothing, which a lane that leaves its file unanswered loses, and which is handed over saying so
//! where every lane loses. `rigger emit`
//! and a session's own `rigger_emit` tool are asked to record accounts no writer may, and `rigger status`
//! for a run from before accounts were recorded, one that has none yet, one that follows a run that
//! has, one whose pieces told theirs, landed, not landed or taken back out, and one whose piece was
//! raced for by lanes.

use crate::common;
use common::cli::{
    answer_given, append_whole_events, courier_project, emit_answers, emit_answers_and_parts,
    fake_claude_env, init_event_log, install_fake_claude, loaded_config, project_of_agents,
    read_run_events, run_on_arms, run_rigger_envs, run_rigger_ok, run_until_refused, squash,
    started_run, told_silent, with_run_store, writers_ask, LiveCall, NO_SPEC_ITEM,
};
use common::fixtures::{
    bare_deps, ev_value, git_ok_with_identity, git_out, lacked, payloads_of_type, piece_account,
    read_text, recorded_task, status_markers, view_of_parts, wait_until_for, ViewedRecords,
    REJECT_FEATURE,
};
use common::mcp::McpSession;
use common::repo::words_in;

use crate::real_gate_run::write_agent_running;
use rigger::conductor::{AgentDriver, AgentResult, Deps, Error, SpawnOpts, META_ESCALATION_REASON};
use rigger::config::AgentDef;
use rigger::contextgraph::sqlite::Projector;
use rigger::contextgraph::{OpenGraph, TYPE_DECISION_MADE, TYPE_UNIT_INTEGRATED};
use rigger::driver::{cli, SPAWN_ENV};
use rigger::eventstore::Event;
use rigger::gate::ExecRunner;
use rigger::grounder::Grep;
use rigger::ledger::{CAUSE_REJECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_STATUS};
use rigger::run::TYPE_RUN_STARTED;
use rigger::run_store::start_fresh;
use rigger::spawn::{META_SPAWN, META_SPEC_WINNER};
use rigger::wave::unit_slug;
use rigger_conductor::prompt_surface::{
    FILE_ANSWERED_BEFORE, FILE_ON_RECORD, MISSED_ACCOUNT, MISSED_ANSWERS, REVIEW_ACCOUNT_ALL_DONE,
    REVIEW_ANSWER, REVIEW_PART, RUN_PLAN, RUN_PLAN_ACCOUNT, RUN_PLAN_PIECE, RUN_PLAN_REVISED,
};
use rigger_domain::prompt_surface::{
    fill, ACCOUNT_NOT_IT, ACCOUNT_REFUSED_UNSEEN, ACCOUNT_UNSEEN, PART_NOT_RECORDED, PART_PENDING,
    PART_REPLACED, PART_STANDS, PART_SYSTEM, PART_WHOLE, PART_WITH,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

/// A worker that builds the one piece, `solo`, which a lens and an adjudicator review.
const REVIEWED_PIECE: &str = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  solo:
    agent: worker
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: judge }
"#;

/// The worker records its own account, and only once it has handed back with none; every launch
/// leaves what it was told in the directory of the stand-in.
const ACCOUNTS_ON_ITS_SECOND_TRY: &str = r#"  *"Do the unit."*)
    own_account=1
    if [ -e "$here/worker-1" ]; then
        printf '%s\n' "$first" > "$here/worker-2"
        "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"Work can be asked for.\nIt could not before.","account":{"of":"piece","unit":"solo","not_done":"The docs.","files":[{"path":"work.rs","account":"Where work is asked for."}]}}' >&2
    else
        printf '%s\n' "$first" > "$here/worker-1"
    fi
    echo "pub fn work() {}" > work.rs
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{"verdict":"approve"}'
    ;;
"#;

/// The worker finishes and hands back at every launch, and never with an account; every launch leaves
/// a line in a file of the directory of the stand-in named for its agent.
const NEVER_ACCOUNTS: &str = r#"  *"Do the unit."*)
    own_account=1
    echo launched >> "$here/worker"
    echo "pub fn work() {}" > work.rs
    ;;
  *"Review it."*)
    echo launched >> "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo launched >> "$here/judge"
    echo '{"verdict":"approve"}'
    ;;
"#;

/// The worker of each lane that races for the piece records an account naming its lane, the second
/// lane's only after the first's, so the last one told is never the first lane's, with an answer about the
/// file it changed but in the lane `SILENT` names; the adjudicator leaves what it was told in the directory
/// of the stand-in.
const EACH_LANE_ACCOUNTS: &str = r#"  *"Do the unit."*)
    own_account=1
    lane=${RIGGER_SPAWN##*#}
    answer='{"path":"work.rs","account":"Where work is asked for."}'
    [ "$lane" != SILENT ] || answer=
    await_first_lane "$here"
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"Lane '"$lane"'.","account":{"of":"piece","unit":"solo","not_done":"","files":['"$answer"']}}' >&2
    first_lane_told "$here"
    echo "pub fn work() {}" > work.rs
    ;;
  *"Review it."*)
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{"verdict":"approve"}'
    ;;
"#;

/// A committed project that declares `workflow` and the three agents of [`REVIEWED_PIECE`].
fn reviewed_piece_project(workflow: &str) -> tempfile::TempDir {
    let agents = [
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    project_of_agents(&agents, workflow)
}

/// The lines `rigger status` prints of what each piece of the run in `root` changed: the heading and
/// the indented lines under it.
fn told_of_pieces(root: &Path) -> Vec<String> {
    let out = run_rigger_ok(root, &["status"]);
    out.lines()
        .skip_while(|line| !line.starts_with("what each piece changed"))
        .enumerate()
        .take_while(|(n, line)| *n == 0 || line.starts_with(' '))
        .map(|(_, line)| line)
        .map(str::to_string)
        .collect()
}

/// GIVEN a piece whose writer finishes and hands it back with no account, WHEN the run is driven, THEN
/// the hand-back is refused saying the account is missing, the same session goes on, told that and how
/// to record one, the piece lands once it did, both its reviewers were given those words beside the
/// change, and `rigger status` tells them to a person, while no list of what agents decided does.
#[test]
fn a_piece_lands_only_with_its_writers_account_and_its_reviewers_and_a_person_read_it() {
    let project = reviewed_piece_project(REVIEWED_PIECE);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let arms = ACCOUNTS_ON_ITS_SECOND_TRY;
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), arms);
    assert!(ok, "the piece lands: {out}\n{err}");
    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));

    let asked = writers_ask("solo");
    assert!(told("worker-1").contains(&asked), "{}", told("worker-1"));
    let again = told("worker-2");
    assert_eq!(told_silent(&again, MISSED_ACCOUNT, &asked), ["work.rs"]);

    let events = read_run_events(root);
    let refused = json!({"line": false, "account": "piece", "files": ["work.rs"]});
    assert_eq!(lacked(&events, "infra-retry"), [refused]);

    let given = "THE WRITER'S ACCOUNT of solo, recorded with the change under review for a person \
                 who does not read code: Work can be asked for. It could not before.\nAsked and \
                 not done, by that account: The docs.\n";
    for reviewer in ["lens", "judge"] {
        assert!(told(reviewer).contains(given), "{}", told(reviewer));
    }

    let lines = told_of_pieces(root);
    let expected = [
        "what each piece changed:",
        "  solo: Work can be asked for. It could not before.",
        "      not done: The docs.",
    ];
    assert_eq!(lines[..3], expected, "{lines:?}");
    for listing in [&["peers"][..], &["prime"]] {
        let listed = run_rigger_ok(root, listing);
        assert!(!listed.contains("Work can be asked for"), "{listing:?}");
    }
}

/// GIVEN a piece whose writer hands it back with no account every time, WHEN the run is driven, THEN it
/// halts at the bound of three tries saying what is missing, the piece is reviewed by nobody and is
/// not integrated, and `rigger status` tells no account of it.
#[test]
fn a_piece_whose_writer_never_records_an_account_is_not_integrated() {
    let project = reviewed_piece_project(REVIEWED_PIECE);
    let root = project.path();
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), NEVER_ACCOUNTS);
    assert!(!ok, "the run halts: {out}\n{err}");
    let events = read_run_events(root);
    let missing = json!({"line": false, "account": "piece", "files": ["work.rs"]});
    assert_eq!(lacked(&events, "infra-halt"), [missing]);
    let halt = status_markers(&events, "infra-halt").next().unwrap();
    let halt = halt.decode::<Value>().unwrap()["evidence"]["infra-halt"].clone();
    let (_cause, why) = halt.as_str().unwrap().split_once(": ").unwrap();
    assert!(err.contains(why), "{why} in {err}");
    let bin = fake.path().join("bin");
    assert_eq!(read_text(&bin.join("worker")), "launched\n".repeat(3));
    for reviewer in ["lens", "judge"] {
        assert!(!bin.join(reviewer).exists(), "{reviewer} reviewed it");
    }
    let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
    assert_eq!(landed.count(), 0);
    assert_eq!(told_of_pieces(root), [""; 0]);
}

/// A founder lands `old.rs`, whose account it writes. The worker leaves four files changed, `old.rs` under
/// a new name among them, and one it deleted and a test beside them; it answers for three of the four, and
/// for all only once it was run again. Every launch of it, and each reviewer, leaves what it was told in the
/// directory of the stand-in.
const ANSWERS_THREE_OF_FOUR: &str = r#"  *"Found it."*)
    own_account=1
    printf 'pub fn count() {}\npub fn total() {}\n' > old.rs
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-base","summary":"Counts are kept.","account":{"of":"piece","unit":"base","not_done":"","files":[{"path":"old.rs","account":"It keeps the counts."}]}}' >&2
    ;;
  *"Do the unit."*)
    own_account=1
    if [ -e "$here/worker-1" ]; then
        printf '%s\n' "$first" > "$here/worker-2"
        last=',{"path":"there.rs","only":"It adds."}'
    else
        printf '%s\n' "$first" > "$here/worker-1"
        git mv old.rs new.rs
        git rm -q dead.rs
        mkdir -p tests
        for file in work.rs gen.rs there.rs; do echo "pub fn work() {}" >> "$file"; done
        printf '#[test]\nfn works() {}\n' > tests/works.rs
    fi
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"Work can be asked for.","account":{"of":"piece","unit":"solo","not_done":"","files":[{"path":"work.rs","account":"Where work is asked for."},{"path":"new.rs","holds":true},{"path":"gen.rs","generated":"A tool writes it."}'"${last-}"']}}' >&2
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{"verdict":"approve"}'
    ;;
"#;

/// GIVEN a piece that changed four files, renamed one of them, deleted another and wrote a test, WHEN its
/// writer hands it back with an answer for three, THEN the hand-back is refused naming the fourth alone,
/// and the piece lands once it answers for that one too; each of its reviewers is given the four answers,
/// and with the one that the renamed file's account still holds, that account.
#[test]
fn a_piece_lands_only_with_an_answer_for_each_file_it_changed_and_its_reviewers_read_them() {
    let founded = "stages:\n  base:\n    agent: founder\n    gates: [ok]\n    on_pass: merge\n  \
                   solo:\n    needs: [base]\n";
    let workflow = REVIEWED_PIECE.replace("stages:\n  solo:\n", founded);
    let agents = [
        ("founder", "Found it."),
        ("worker", "Do the unit."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, &workflow);
    let root = project.path();
    for file in ["there.rs", "dead.rs"] {
        std::fs::write(root.join(file), "pub fn add() {}\n").unwrap();
    }
    git_ok_with_identity(root, &["add", "there.rs", "dead.rs"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    let scratch = tempfile::tempdir().unwrap();
    let arms = ANSWERS_THREE_OF_FOUR;
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), arms);
    assert!(ok, "the piece lands: {out}\n{err}");
    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));

    let events = read_run_events(root);
    let refused = json!({"line": false, "account": null, "files": ["there.rs"]});
    assert_eq!(lacked(&events, "infra-retry"), [refused]);
    let again = told("worker-2");
    let silent = told_silent(&again, MISSED_ANSWERS, &writers_ask("solo")).to_vec();
    assert_eq!(silent, ["there.rs"]);
    let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
    assert_eq!(landed.count(), 2);

    let held = [
        ("path", "new.rs"),
        ("key", "holds"),
        ("words", ""),
        ("account", ""),
    ];
    let held = fill(REVIEW_ANSWER, &held);
    let others = [
        answer_given("work.rs", "Where work is asked for."),
        answer_given("gen.rs", "A tool writes it.").replace("(account)", "(generated)"),
        answer_given("there.rs", "It adds.").replace("(account)", "(only)"),
    ];
    for reviewer in ["lens", "judge"] {
        let told = told(reviewer);
        for answer in &others {
            assert_eq!(
                told.matches(answer).count(),
                1,
                "{reviewer}: {answer}{told}"
            );
        }
        let (_, account) = told.split_once(&held).expect(&told);
        let account = account.lines().next().unwrap();
        assert!(
            account.contains("It keeps the counts."),
            "{reviewer}: {account}"
        );
    }
}

/// GIVEN a piece two lanes race for, each handing back an account of its own and the first lane's told
/// first, WHEN the run is driven, THEN the adjudicator that approved the first lane that answered for the
/// file it changed read that lane's account alone, a lane that did not having lost, and `rigger status`
/// tells it as the piece's, whether its stage merges or not, saying so where the piece has not landed.
#[test]
fn a_raced_piece_is_told_in_the_words_of_the_lane_that_won_whether_or_not_it_merges() {
    // (what the stage does on a pass, the lane that leaves its file unanswered, the files each lane left so,
    // how many landings the run records, whose account the adjudicator reads, the piece as it is told)
    let answered: [&[&str]; 2] = [&[], &[]];
    for (on_pass, silent, left, landings, read, told) in [
        ("merge", "none", answered, 1, "Lane 0.", "  solo: Lane 0."),
        (
            "none",
            "none",
            answered,
            0,
            "Lane 0.",
            "  solo (not landed): Lane 0.",
        ),
        (
            "merge",
            "0",
            [&["work.rs"], &[]],
            1,
            "Lane 1.",
            "  solo: Lane 1.",
        ),
    ] {
        let case = format!("{on_pass}, {silent} silent");
        let raced = format!("on_pass: {on_pass}\n    speculation_width: 2");
        let project = reviewed_piece_project(&REVIEWED_PIECE.replace("on_pass: merge", &raced));
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let arms = EACH_LANE_ACCOUNTS.replace("SILENT", silent);
        let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
        assert!(ok, "{case}: {out}\n{err}");
        let events = read_run_events(root);
        let told_by: Vec<&str> = (events.iter())
            .filter(|e| e.type_ == TYPE_DECISION_MADE)
            .map(|e| e.meta[META_SPAWN].as_str())
            .collect();
        let lanes = ["solo/implementer#0", "solo/implementer#1"];
        assert_eq!(told_by, lanes, "{case}: premise: the second lane's is last");
        let handed_back = lacked(&events, "lane-hand-back");
        let left = left.map(|files| json!({"line": false, "account": null, "files": files}));
        assert_eq!(handed_back, left, "{case}");
        let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
        assert_eq!(landed.count(), landings, "{case}");

        let judge = read_text(&fake.path().join("bin").join("judge"));
        let said: Vec<&str> = (judge.split("does not read code: ").skip(1))
            .map(|said| said.split("\\n").next().unwrap())
            .collect();
        assert_eq!(said, [read], "{case}: {judge}");
        let told = ["what each piece changed:", told];
        assert_eq!(told_of_pieces(root), told, "{case}");
    }
}

/// The worker answers for the two files it changed and is sent back, changes one of them again and answers
/// for that one, with `SAYS` of the other, and for both once it is asked again. Every launch of it leaves what
/// it was told in the directory of the stand-in.
const SENT_BACK_ONCE: &str = r#"  *"Do the unit."*)
    own_account=1
    echo launched >> "$here/launches"
    n=$(($(wc -l < "$here/launches")))
    printf '%s\n' "$first" > "$here/worker-$n"
    other=',{"path":"b.rs","account":"It sums."}'
    case $n in
        1) echo one > a.rs; echo one > b.rs ;;
        2) echo two >> a.rs; other='SAYS' ;;
    esac
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"It counts.","account":{"of":"piece","unit":"solo","not_done":"","files":[{"path":"a.rs","account":"It adds."}'"$other"']}}' >&2
    ;;
  *"Review it."*)
    echo "no blocker"
    ;;
  *"Judge it."*)
    if [ -e "$here/worker-2" ]; then echo '{"verdict":"approve"}'; else echo 'REJECTS'; fi
    ;;
"#;

/// GIVEN a piece whose first attempt answered for the two files it changed and was sent back, WHEN its second
/// answers for one of them, or confirms of the other an account the first alone wrote, THEN that hand-back is
/// refused naming the other and saying that a rejected attempt's answers do not count, and the piece lands
/// once it answers, charged for the reject alone.
#[test]
fn what_a_rejected_attempt_answered_does_not_count_for_the_next() {
    for says in ["", r#",{"path":"b.rs","holds":true}"#] {
        let project = reviewed_piece_project(REVIEWED_PIECE);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let arms = SENT_BACK_ONCE
            .replace("SAYS", says)
            .replace("REJECTS", REJECT_FEATURE);
        let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
        assert!(ok, "{says:?}: {out}\n{err}");
        let events = read_run_events(root);
        let refused = json!({"line": false, "account": null, "files": ["b.rs"]});
        assert_eq!(lacked(&events, "infra-retry"), [refused], "{says:?}");
        let bin = fake.path().join("bin");
        let again = recorded_task(&bin.join("worker-3"));
        let silent = told_silent(&again, MISSED_ANSWERS, &writers_ask("solo"));
        assert_eq!(silent, ["b.rs"], "{says:?}");
        assert!(again.contains(FILE_ANSWERED_BEFORE), "{says:?}: {again}");
        assert_eq!(read_text(&bin.join("launches")), "launched\n".repeat(3));
        let ended = [TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED]
            .map(|of| events.iter().filter(|e| e.type_ == of).count());
        assert_eq!(ended, [1, 1], "{says:?}: charged once, and landed");
    }
}

/// Each lane that races for the piece changes a file of its own and answers for none, or crashes where its
/// number is `CRASHES`.
const NO_LANE_ANSWERS: &str = r#"  *"Do the unit."*)
    own_account=1
    lane=${RIGGER_SPAWN##*#}
    echo launched >> "$here/lane$lane"
    case $lane in CRASHES) exit 1 ;; esac
    echo "pub fn work() {}" > "lane$lane.rs"
    "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"It works.","account":{"of":"piece","unit":"solo","not_done":"","files":[]}}' >&2
    ;;
"#;

/// GIVEN a piece each of whose two lanes loses, for a file it left unanswered or by a crash, WHEN the run
/// escalates it, at once or once a second driver met the lanes again, THEN nothing lands, and the reason the
/// operator reads names each file left unanswered and no other, and is not the one given where every lane
/// crashed; the second driver runs no lane that handed back again and gives the same reason.
#[test]
fn a_piece_whose_every_lane_loses_is_handed_over_with_the_files_left_unanswered() {
    // (the lanes that crash, the files the others left unanswered)
    let rows = [
        ("*", &[][..]),
        ("none", &["lane0.rs", "lane1.rs"]),
        ("1", &["lane0.rs"]),
    ];
    let mut reasons = Vec::new();
    for (crashes, left) in rows {
        let arms = NO_LANE_ANSWERS.replace("CRASHES", crashes);
        let reason = [false, true].map(|stops| {
            let case = format!("lanes {crashes} crash, stopped first: {stops}");
            let raced = "on_pass: merge\n    speculation_width: 2";
            let project = reviewed_piece_project(&REVIEWED_PIECE.replace("on_pass: merge", raced));
            let root = project.path();
            let scratch = tempfile::tempdir().unwrap();
            let (fake, path) = install_fake_claude(&arms);
            let envs = fake_claude_env(&path, scratch.path());
            if stops {
                init_event_log(root);
                let escalates = format!("NEW.type = '{TYPE_UNIT_ESCALATED}'");
                run_until_refused(root, &escalates, &envs);
            }
            let (out, err, _) = run_rigger_envs(root, &["run"], &envs);
            let events = read_run_events(root);
            let of = |kind: &str| {
                events
                    .iter()
                    .filter(|e| e.type_ == kind)
                    .collect::<Vec<_>>()
            };
            assert_eq!(of(TYPE_UNIT_INTEGRATED).len(), 0, "{case}: {out}\n{err}");
            let escalated = of(TYPE_UNIT_ESCALATED);
            assert_eq!(escalated.len(), 1, "{case}: {out}\n{err}");
            for lane in ["0", "1"]
                .iter()
                .filter(|lane| left.contains(&&*format!("lane{lane}.rs")))
            {
                let launched = read_text(&fake.path().join("bin").join(format!("lane{lane}")));
                assert_eq!(launched, "launched\n", "{case}: lane {lane} ran once");
            }
            escalated[0].meta[META_ESCALATION_REASON].clone()
        });
        assert_eq!(reason[0], reason[1], "lanes {crashes} crash");
        for file in ["lane0.rs", "lane1.rs"] {
            assert_eq!(
                reason[0].contains(file),
                left.contains(&file),
                "{}",
                reason[0]
            );
        }
        reasons.push(reason[0].clone());
    }
    let every_lane_crashed = &reasons[0];
    for reason in &reasons[1..] {
        assert!(!reason.contains(every_lane_crashed), "{reason}");
    }
}

/// The worker answers for the file it changed in the launches `ANSWERS` matches; a second piece's hands back
/// what the stand-in says for it. Each of those two, its work
/// done, stays at work while its `hold-` file stands. The test author leaves a file that no writer answers for.
const ANSWERS_IN_SOME: &str = r#"  *"Do the unit."*)
    own_account=1
    echo launched >> "$here/launches"
    echo "pub fn work() {}" > work.rs
    case $(($(wc -l < "$here/launches"))) in
        ANSWERS) "$RIGGER_TEST_BIN" emit DecisionMade '{"id":"account-solo","summary":"It works.","account":{"of":"piece","unit":"solo","not_done":"","files":[{"path":"work.rs","account":"Where work is asked for."}]}}' >&2 ;;
    esac
    : > "$here/worker"
    while [ -e "$here/hold-worker" ]; do sleep 0.05; done
    ;;
  *"Found it."*)
    echo "pub fn next() {}" > next.rs
    ;;
  *"Test it."*)
    echo "pub fn late() {}" > late.rs
    : > "$here/tester"
    while [ -e "$here/hold-tester" ]; do sleep 0.05; done
    ;;
  *"Review it."*)
    echo "no blocker"
    ;;
  *"Judge it."*)
    echo '{"verdict":"approve"}'
    ;;
"#;

/// GIVEN a run whose driver ended, WHEN a second driver goes on from the record,
/// THEN it asks nothing again of a hand-back that was taken, whether the test author was still at work on it or it had
/// landed; and where it ends with the writer still at work, the answers that session gave are not those of the
/// session that follows, which is asked for its own.
#[test]
fn a_hand_back_taken_is_not_judged_again_and_a_new_session_gives_its_own_answers() {
    let marking = |key: &str| format!("instr(NEW.meta, '\"{key}')");
    let none = json!({"line": false, "account": "piece", "files": ["work.rs"]});
    /// What ends the first driver.
    #[derive(Debug)]
    enum Ends {
        /// Its death with this agent at work, which has done what it does.
        AtWork(&'static str),
        /// The log's refusal of an event.
        Refused(String),
    }
    // (what ends the first driver, the launches of the writer that answer, what each refused hand-back lacked,
    // the launches)
    let rows = [
        (Ends::AtWork("tester"), "1", vec![], 1),
        (Ends::Refused(marking("next/")), "1", vec![], 1),
        (Ends::AtWork("worker"), "1|3", vec![none], 3),
    ];
    for (ends, answers, refusals, launches) in rows {
        let next =
            "  next:\n    needs: [solo]\n    agent: founder\n    gates: [ok]\n    on_pass: merge\n";
        let agents = [
            ("founder", "Found it."),
            ("tester", "Test it."),
            ("worker", "Do the unit."),
            ("lens", "Review it."),
            ("judge", "Judge it."),
        ];
        let tested = "grounder: nop\n  test_author: tester";
        let workflow = REVIEWED_PIECE.replace("grounder: nop", tested) + next;
        let project = project_of_agents(&agents, &workflow);
        let root = project.path();
        let scratch = tempfile::tempdir().unwrap();
        let (fake, path) = install_fake_claude(&ANSWERS_IN_SOME.replace("ANSWERS", answers));
        let envs = fake_claude_env(&path, scratch.path());
        init_event_log(root);
        let bin = fake.path().join("bin");
        match &ends {
            Ends::Refused(refused) => run_until_refused(root, refused, &envs),
            Ends::AtWork(agent) => {
                let hold = bin.join(format!("hold-{agent}"));
                std::fs::write(&hold, "").unwrap();
                let driver = LiveCall::start(root, &["run"], &envs);
                let is_at_work = wait_until_for(2400, || bin.join(agent).exists());
                assert!(is_at_work, "{agent} is at work");
                drop(driver);
                std::fs::remove_file(hold).unwrap();
            }
        }
        let (out, err, ok) = run_rigger_envs(root, &["run"], &envs);
        assert!(ok, "{ends:?}: {out}\n{err}");
        let events = read_run_events(root);
        assert_eq!(lacked(&events, "infra-retry"), refusals, "{ends:?}");
        let launched = read_text(&bin.join("launches"));
        assert_eq!(launched, "launched\n".repeat(launches), "{ends:?}");
        let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
        assert_eq!(landed.count(), 2, "{ends:?}");
    }
}

/// GIVEN two files whose accounts one piece of the run wrote and another disputed, WHEN a third piece that the
/// project's grounder grounds on the first file alone is launched, THEN it is given that file's account and
/// dispute and nothing of the other's; and WHEN it changes the other and leaves it unanswered, THEN the refusal
/// gives it the other's.
#[test]
fn a_writer_is_given_the_disputed_account_of_a_file_it_starts_from_and_of_one_it_left_silent() {
    let said = |near: Value, far: Value, own: &str| {
        let own = json!({"path": own, "account": "Its own."});
        let (mut near, mut far) = (near, far);
        (near["path"], far["path"]) = (json!("near.rs"), json!("far.rs"));
        json!([near, far, own])
    };
    let wrote = json!({"account": "It counts."});
    let told = said(wrote, json!({"account": "It sums."}), "told.rs");
    let moved = json!({"no_longer": "It adds now."});
    let disputed = said(moved, json!({"no_longer": "It halves now."}), "disputed.rs");
    let answered = json!([{"path": "far.rs", "account": "It halves."}]);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    case "$RIGGER_SPAWN" in
    tells/*) echo told > told.rs; {told} ;;
    disputes/*) echo disputed > disputed.rs; {disputed} ;;
    *)
        n=1; [ ! -e "$here/worker-1" ] || n=2
        printf '%s\n' "$first" > "$here/worker-$n"
        echo halved >> far.rs
        if [ $n = 1 ]; then {nothing}; else {answered}; fi ;;
    esac
    ;;
"#,
        told = emit_answers("tells", &told),
        disputed = emit_answers("disputes", &disputed),
        nothing = emit_answers("solo", &json!([])),
        answered = emit_answers("solo", &answered),
    );
    let stage = |name: &str, needs: &str| {
        format!("  {name}:\n    needs: [{needs}]\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n")
    };
    let stages = [("tells", ""), ("disputes", "tells"), ("solo", "disputes")];
    let workflow = format!(
        "defaults:\n  grounder: grep\ngates:\n  ok: {{ run: \"true\", kind: core }}\nstages:\n{}",
        stages.map(|(name, needs)| stage(name, needs)).concat()
    );
    let project = project_of_agents(&[("worker", "Do the unit.")], &workflow);
    let root = project.path();
    for (file, holds) in [("near.rs", "// solo\n"), ("far.rs", "// apart\n")] {
        std::fs::write(root.join(file), holds).unwrap();
    }
    git_ok_with_identity(root, &["add", "near.rs", "far.rs"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the pieces land: {out}\n{err}");

    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));
    let (launched, again) = (told("worker-1"), told("worker-2"));
    let (_, launched) = launched.split_once(&writers_ask("solo")).unwrap();
    let silent = told_silent(&again, MISSED_ANSWERS, &writers_ask("solo"));
    assert_eq!(silent, ["far.rs"]);
    let (refused, _) = again.split_once(&writers_ask("solo")).unwrap();
    let known = ["It counts.", "It adds now.", "It sums.", "It halves now."];
    // (what the writer is told of files, the account and the dispute it is given there, in order)
    for (given, words) in [(launched, &known[..2]), (refused, &known[2..])] {
        assert_eq!(words_in(given, &known), words, "{given}");
    }
}

/// What `rigger graph --show` reads the file or the part `path` of `root` as being for, line by line.
fn read_of(root: &Path, path: &str) -> Vec<String> {
    let shown = run_rigger_ok(root, &["graph", "--show", path]);
    let account = shown
        .lines()
        .skip_while(|line| !line.starts_with(PART_STANDS));
    account.map(str::to_string).collect()
}

/// The owner says that `path` is for `words`: what it then reads as, and the id of his correction.
fn owner_corrects(root: &Path, path: &str, words: &str) -> (Vec<String>, String) {
    run_rigger_ok(root, &["correct", path, words]);
    let record: Value = read_run_events(root).pop().unwrap().decode().unwrap();
    (
        read_of(root, path),
        record["id"].as_str().unwrap().to_string(),
    )
}

/// The host that reads what a session recorded once that has ended, the real `driver::cli::Driver`, with what
/// happens while a session works: `meanwhile` runs after what the session is started with is settled, and before
/// anything it records is read.
struct RecordsAtTheEnd<'a> {
    host: cli::Driver,
    meanwhile: &'a (dyn Fn(&SpawnOpts) + Sync),
    /// The unit and the attempt of each session, and what that was started with.
    started: Mutex<Vec<(String, u32, String)>>,
}

impl AgentDriver for RecordsAtTheEnd<'_> {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let task = match &*opts.resumed_from {
            "" => prompt,
            _ => &opts.resume_task,
        };
        let started = (opts.unit.clone(), opts.attempt, task.to_string());
        self.started.lock().unwrap().push(started);
        (self.meanwhile)(opts);
        self.host.spawn(agent, prompt, opts, emit)
    }
}

/// A session on that host: its piece, its attempt and what it was started with.
type Started = (String, u32, String);

/// A workflow that grounds by text and merges each piece of `stages` once it passes, by its name and the piece
/// it needs, if any; nobody reviews them.
fn merging(stages: &[(&str, &str)]) -> String {
    let stage = |(name, needs): &(&str, &str)| {
        format!(
            "  {name}:\n    needs: [{needs}]\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n"
        )
    };
    format!(
        "defaults:\n  grounder: grep\ngates:\n  ok: {{ run: \"true\", kind: core }}\nstages:\n{}",
        stages.iter().map(stage).collect::<String>()
    )
}

/// Drive a run of `root`, whose pieces read the parts of the project from `context`, to its end on that host
/// ([`RecordsAtTheEnd`]): each session adds a line to the file called after its piece and records the account
/// `tells` has of it, which is asked once what the session is started with is settled. Answers each session, as
/// it was started.
fn run_read_at_the_end(
    root: &Path,
    context: Option<&dyn OpenGraph>,
    tells: &(dyn Fn(&SpawnOpts) -> Value + Sync),
) -> Vec<Started> {
    git_ok_with_identity(root, &["checkout", "-q", "-b", "rigger-run"]);
    let host = tempfile::tempdir().unwrap();
    let says = |piece: &str| host.path().join(format!("says-{piece}"));
    let body = format!(
        r#"piece="${{RIGGER_SPAWN%%/*}}"; echo more >> "$piece.rs"; cat '{}'"$piece""#,
        says("").display()
    );
    let agent = write_agent_running(host.path(), &body);
    let meanwhile = |opts: &SpawnOpts| {
        let record = json!({"type": TYPE_DECISION_MADE, "data": tells(opts)});
        std::fs::write(says(&opts.unit), format!("{record}\n")).unwrap();
    };
    let driver = RecordsAtTheEnd {
        host: cli::Driver {
            host: agent.to_string_lossy().into_owned().into(),
            ..cli::Driver::default()
        },
        meanwhile: &meanwhile,
        started: Mutex::new(Vec::new()),
    };
    let grounder = Grep {
        root: root.to_str().unwrap().to_string(),
    };
    with_run_store(root, |store| {
        let base = git_out(root, &["rev-parse", "main"]);
        start_fresh(store, &[], "", "main", &base, "").unwrap();
        let deps = Deps {
            grounder: Some(&grounder),
            context,
            ..bare_deps(store, &driver, &ExecRunner, root.to_str().unwrap())
        };
        rigger::conductor::run(&loaded_config(root), &deps).expect("every piece lands");
    });
    driver.started.into_inner().unwrap()
}

/// The sessions of `piece` among `started`, in order: the attempt each ran at, and what it was started with.
fn sessions_of<'s>(started: &'s [Started], piece: &str) -> (Vec<u32>, Vec<&'s String>) {
    let its = started.iter().filter(|(unit, ..)| unit == piece);
    its.map(|(_, attempt, task)| (attempt, task)).unzip()
}

/// Each attempt `events` charge: its piece, how many that has been charged by then and the cause.
fn charged_in(events: &[Event]) -> Vec<[Value; 3]> {
    let charged = payloads_of_type(events, TYPE_UNIT_FAILED).into_iter();
    let charged = charged.map(|failed| ["id", "attempts", "cause"].map(|key| failed[key].clone()));
    charged.collect()
}

/// What the owner does about the file a piece changes while its first session works.
#[derive(Clone, Copy)]
enum Meanwhile {
    Nothing,
    Accepts,
    Corrects(&'static str),
}

/// GIVEN a host that reads what a session recorded once that has ended, and a file the owner corrected for each
/// piece, WHEN the first session of a piece gives an account that the emit guard refuses for not naming what
/// exists for it, THEN that session is charged an attempt where what it was started with told it so, or where
/// the id it names was never a correction of that file; and where neither holds the writer is run again at the same
/// attempt, on the tree it left, with what now exists in its prompt, and lands.
fn a_host_that_reads_records_at_the_end_charges_a_writer_for_what_it_was_told() {
    use Meanwhile::{Accepts, Corrects, Nothing};
    // (the piece, whether it starts from his correction of its file, what he does while its first session works,
    // the piece whose correction that one names, the attempts its two sessions run at)
    let rows = [
        ("strays", false, Nothing, None, [0, 0]),
        ("omits", true, Nothing, None, [0, 1]),
        (
            "corrected",
            true,
            Corrects("It sums twice."),
            Some("corrected"),
            [0, 0],
        ),
        ("accepted", true, Accepts, Some("accepted"), [0, 0]),
        ("invents", false, Nothing, Some("strays"), [0, 1]),
    ];
    let pieces = rows.map(|(piece, ..)| piece);
    let before = [""].into_iter().chain(pieces);
    let in_turn: Vec<(&str, &str)> = pieces.into_iter().zip(before).collect();
    let project = project_of_agents(&[("worker", "Do the unit.")], &merging(&in_turn));
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    let file = |piece: &str| format!("{piece}.rs");
    for (piece, is_given, ..) in rows {
        let holds = if is_given { piece } else { "apart" };
        std::fs::write(root.join(file(piece)), format!("// {holds}\n")).unwrap();
        git_ok_with_identity(root, &["add", &file(piece)]);
    }
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    init_event_log(root);

    // What a writer is told of his correction that stands, and its id; none once he accepted the account beside it.
    type Exists = (Vec<String>, Option<String>);
    let corrects = |piece: &str, words: &str| -> Exists {
        let (mut told, id) = owner_corrects(root, &file(piece), words);
        told.truncate(3);
        (told, Some(id))
    };
    let first = pieces.map(|piece| (piece, corrects(piece, &format!("It is of {piece}."))));
    let first: HashMap<&str, Exists> = HashMap::from(first);
    let exists = Mutex::new(first.clone());

    let sessions = Mutex::new(Vec::new());
    let tells = |opts: &SpawnOpts| {
        let (piece, _, does, names, _) = *rows.iter().find(|row| row.0 == opts.unit).unwrap();
        let is_first = !sessions.lock().unwrap().contains(&piece);
        sessions.lock().unwrap().push(piece);
        let now = match does {
            Accepts if is_first => {
                run_rigger_ok(root, &["correct", &file(piece), "--accept"]);
                Some((vec![PART_NOT_RECORDED.to_string()], None))
            }
            Corrects(words) if is_first => Some(corrects(piece, words)),
            _ => None,
        };
        let mut exists = exists.lock().unwrap();
        exists.extend(now.map(|now| (piece, now)));
        let named = match is_first {
            true => names.and_then(|of| first[of].1.clone()),
            false => exists[piece].1.clone(),
        };
        let mut answer = json!({"path": file(piece), "account": "It halves."});
        if let Some(named) = named {
            answer["correction"] = json!(named);
        }
        let mut account = piece_account(piece, "The system behaves as before.", "");
        account["account"]["files"] = json!([answer]);
        account
    };
    let started = run_read_at_the_end(root, None, &tells);

    let exists = exists.into_inner().unwrap();
    for (piece, is_given, _, names, attempts) in rows {
        let (ran_at, tasks) = sessions_of(&started, piece);
        assert_eq!(ran_at, attempts, "{piece}");
        let given = first[piece].0.iter().all(|line| tasks[0].contains(line));
        assert_eq!(given, is_given, "{piece}: premise: {}", tasks[0]);

        let (told, id) = &exists[piece];
        let path = file(piece);
        let told = told.join("\n");
        let slots = |correction| {
            [
                ("part", &*path),
                ("correction", correction),
                ("told", &*told),
            ]
        };
        let entry = match id {
            Some(id) => fill(ACCOUNT_UNSEEN, &slots(id)),
            None => {
                let named = first[names.unwrap()].1.as_deref();
                fill(ACCOUNT_NOT_IT, &slots(named.unwrap()))
            }
        };
        let id = format!("account-{piece}");
        let refusal = fill(ACCOUNT_REFUSED_UNSEEN, &[("id", &id), ("entries", &entry)]);
        assert!(
            tasks[1].contains(&refusal),
            "{piece}: {refusal}\nin\n{}",
            tasks[1]
        );
        let left = git_out(root, &["show", &format!("rigger-run:{path}")]);
        let edits = left.lines().filter(|line| *line == "more").count();
        assert_eq!(
            edits, 2,
            "{piece}: it went on from the tree it left: {left}"
        );
    }
    let events = read_run_events(root);
    let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
    assert_eq!(landed.count(), rows.len());
    let expected = ["omits", "invents"].map(|piece| [json!(piece), json!(1), json!(CAUSE_REJECT)]);
    assert_eq!(charged_in(&events), expected);
}

/// GIVEN two pieces at work side by side on a host that reads what a session recorded once that has ended, each
/// started with the owner's corrections of a file, of the group that is in and of the system, WHEN one leaves
/// out the ids of all three, THEN its attempt is charged, and it lands once it names them; and WHEN the other, at
/// work since before that landed, names the same three, THEN it is run again with no attempt charged, given the
/// accounts that landed over them, and lands.
#[test]
fn a_writer_is_not_charged_for_naming_a_correction_another_piece_wrote_over_since_its_launch() {
    let (writes, waits) = ("writes", "waits");
    let workflow = merging(&[(writes, ""), (waits, "")]);
    let project = project_of_agents(&[("worker", "Do the unit.")], &workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    std::fs::write(root.join("shared.rs"), "// writes waits\n").unwrap();
    git_ok_with_identity(root, &["add", "shared.rs"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    init_event_log(root);

    let group: &[&str] = &["shared.rs", "shared.rs::f"];
    let of_group = json!({"of": "group", "member": group[0]});
    let (_, file_id) = owner_corrects(root, "shared.rs", "His file.");
    let (_, system_id) = owner_corrects(root, ".", "His system.");
    let mut his = of_group.clone();
    (his["account"], his["members"]) = (json!("His group."), json!(group));
    let his = json!({"of": "correction", "parts": [his]});
    let his = json!({"id": "his-group", "summary": "s", "account": his});
    append_whole_events(root, &[ev_value(TYPE_DECISION_MADE, his)]);

    // (the key of its entry, the entry, how it is called in a refusal, his words, those of the piece that writes
    // over them, the id of his correction)
    let group_called = fill(PART_WITH, &[("of", "group"), ("member", group[0])]);
    let corrected = [
        (
            "files",
            json!({"path": "shared.rs"}),
            "shared.rs",
            "His file.",
            "The file anew.",
            &*file_id,
        ),
        (
            "parts",
            of_group,
            &*group_called,
            "His group.",
            "The group anew.",
            "his-group",
        ),
        (
            "parts",
            json!({"of": "system"}),
            PART_SYSTEM,
            "His system.",
            "The system anew.",
            &*system_id,
        ),
    ];

    // How many sessions each piece has had so far.
    let sessions = Mutex::new(HashMap::<String, usize>::new());
    let tells = |opts: &SpawnOpts| {
        let piece = &*opts.unit;
        let is_first = {
            let mut sessions = sessions.lock().unwrap();
            let had = sessions.entry(piece.to_string()).or_default();
            *had += 1;
            *had == 1
        };
        if is_first {
            let other_got_there = || match piece == writes {
                true => sessions.lock().unwrap().contains_key(waits),
                false => payloads_of_type(&read_run_events(root), TYPE_UNIT_INTEGRATED)
                    .iter()
                    .any(|landed| landed["id"] == writes),
            };
            assert!(wait_until_for(2400, other_got_there), "premise: {piece}");
        }
        let names_his = (piece == waits) == is_first;
        let mut account = piece_account(piece, "The system behaves as before.", "");
        let own = json!({"path": format!("{piece}.rs"), "account": "Its own."});
        (account["account"]["files"], account["account"]["parts"]) = (json!([own]), json!([]));
        for (key, entry, _, _, anew, id) in &corrected {
            let mut entry = entry.clone();
            entry["account"] = json!(anew);
            if names_his {
                entry["correction"] = json!(id);
            }
            let entries = account["account"][key].as_array_mut().unwrap();
            entries.push(entry);
        }
        account
    };
    let records = Projector::open(":memory:", "test").unwrap();
    let context = ViewedRecords {
        records: &records,
        view: view_of_parts(&[group], &[], &[], &[]),
    };
    let started = run_read_at_the_end(root, Some(&context), &tells);

    let stands = |words: &str| fill(PART_WHOLE, &[("account", PART_STANDS), ("words", words)]);
    let (writes_at, told) = sessions_of(&started, writes);
    let (waits_at, outdated) = sessions_of(&started, waits);
    assert_eq!((writes_at, waits_at), (vec![0, 1], vec![0, 0]));
    for (_, _, called, owners, anew, id) in &corrected {
        for launched in [told[0], outdated[0]] {
            assert!(launched.contains(&stands(owners)), "{called}: {launched}");
            assert!(!launched.contains(&stands(anew)), "{called}: {launched}");
        }
        let entry = |text: &str, words: &str| {
            let slots = [("part", *called), ("correction", *id), ("told", words)];
            fill(text, &slots)
        };
        let unseen = entry(ACCOUNT_UNSEEN, &stands(owners));
        assert!(told[1].contains(&unseen), "{unseen}\nin\n{}", told[1]);
        let not_it = entry(ACCOUNT_NOT_IT, &stands(anew));
        let again = outdated[1];
        assert!(again.contains(&not_it), "{not_it}\nin\n{again}");
    }
    let charged = [[json!(writes), json!(1), json!(CAUSE_REJECT)]];
    let events = read_run_events(root);
    assert_eq!(charged_in(&events), charged);
    let landed = payloads_of_type(&events, TYPE_UNIT_INTEGRATED).into_iter();
    let landed: Vec<Value> = landed.map(|of| of["id"].clone()).collect();
    assert_eq!(landed, [writes, waits]);
}

/// GIVEN two files the owner corrected, of which the project's grounder grounds one piece on the first alone,
/// WHEN the writer of that piece is launched, THEN it is given his words; WHEN that of another piece changes the
/// second file and records what that is for, THEN it is refused with his words and the id of his correction and,
/// once it names that, lands with no attempt charged, each account given to its reviewers with his words beneath
/// it. So for what the system is for, which he corrected and the first piece wrote over. A later piece of the run
/// is given the account the first wrote, and not his words, while `--show` still reads those; and once the run is
/// on the main line that reads the account, and his words as replaced. So on a host that reads what a
/// session recorded once that has ended
/// ([`a_host_that_reads_records_at_the_end_charges_a_writer_for_what_it_was_told`]). And a run's check-in is told
/// which of his words the run wrote over
/// ([`a_runs_check_in_and_its_reviewers_are_given_which_of_the_owners_words_it_wrote_over`]).
#[test]
fn a_writer_answers_for_a_corrected_file_with_the_owners_words_in_front_of_it() {
    let (starts, strays, later) = ("starts", "strays", "later");
    let stage = |name: &str, needs: &str| {
        format!(
            "  {name}:\n    needs: [{needs}]\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n    \
             review: {{ lenses: [lens], adjudicator: judge }}\n"
        )
    };
    let stages = [(starts, ""), (strays, starts), (later, strays)];
    let workflow = format!(
        "defaults:\n  grounder: grep\ngates:\n  ok: {{ run: \"true\", kind: core }}\nstages:\n{}",
        stages.map(|(name, needs)| stage(name, needs)).concat()
    );
    let project = reviewed_piece_project(&workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    for (file, holds) in [("near.rs", "// starts later\n"), ("far.rs", "// apart\n")] {
        std::fs::write(root.join(file), holds).unwrap();
    }
    git_ok_with_identity(root, &["add", "near.rs", "far.rs"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    init_event_log(root);

    let read = |path: &str| read_of(root, path);
    let corrects = |path: &str, words: &str| owner_corrects(root, path, words);
    let (of_near, near) = corrects("near.rs", "It counts sheep.");
    let (of_far, far) = corrects("far.rs", "It sums prices.");
    let (of_system, system) = corrects(".", "It is for farmers.");

    let named = |path: &str, words: &str, correction: &str| json!([{"path": path, "account": words, "correction": correction}]);
    let unnamed = json!([{"path": "far.rs", "account": "It halves prices."}]);
    let for_shepherds =
        json!([{"of": "system", "account": "It is for shepherds.", "correction": system}]);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    unit=${{RIGGER_SPAWN%%/*}}
    echo launched >> "$here/launches-$unit"
    printf '%s\n' "$first" > "$here/worker-$unit"
    case "$unit" in
    starts) echo more >> near.rs; {starts} ;;
    strays)
        echo more >> far.rs
        {unnamed} 2> "$here/refused"
        {strays} ;;
    *) echo later > later.rs; {later} ;;
    esac
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens-${{RIGGER_SPAWN%%/*}}"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge-${{RIGGER_SPAWN%%/*}}"
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        starts = emit_answers_and_parts(
            starts,
            &named("near.rs", "It counts sheep twice.", &near),
            &for_shepherds,
        ),
        unnamed = emit_answers(strays, &unnamed),
        strays = emit_answers(strays, &named("far.rs", "It halves prices.", &far)),
        later = emit_answers(later, &json!([{"path": "later.rs", "account": "Its own."}])),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the pieces land: {out}\n{err}");
    let bin = fake.path().join("bin");
    let task = |launch: &str| recorded_task(&bin.join(launch));

    let set_in =
        |lines: &[String]| -> String { lines.iter().map(|line| format!("  {line}\n")).collect() };
    let on_record = |path: &str, told: &[String]| {
        fill(FILE_ON_RECORD, &[("path", path), ("told", &set_in(told))])
    };
    let launched = task("worker-starts");
    for (path, owners) in [("near.rs", &of_near), (PART_SYSTEM, &of_system)] {
        assert!(
            launched.contains(&on_record(path, owners)),
            "{path}: {launched}"
        );
    }
    let strayed = task("worker-strays");
    assert!(!strayed.contains("It sums prices."), "premise: {strayed}");

    let slots = [
        ("part", "far.rs"),
        ("correction", &*far),
        ("told", &of_far.join("\n")),
    ];
    let entry = fill(ACCOUNT_UNSEEN, &slots);
    let slots = [("id", "account-strays"), ("entries", &*entry)];
    let (refused, refusal) = (
        read_text(&bin.join("refused")),
        fill(ACCOUNT_REFUSED_UNSEEN, &slots),
    );
    assert!(refused.contains(&refusal), "{refusal}\nin\n{refused}");
    let events = read_run_events(root);
    let of_type = |type_: &str| events.iter().filter(|e| e.type_ == type_).count();
    assert_eq!(
        [TYPE_UNIT_INTEGRATED, TYPE_UNIT_FAILED].map(of_type),
        [3, 0]
    );
    assert!(lacked(&events, "infra-retry").is_empty());
    for (unit, _) in stages {
        let launches = read_text(&bin.join(format!("launches-{unit}")));
        assert_eq!(launches, "launched\n", "{unit}");
    }

    let of_part = [
        ("unit", starts),
        ("part", PART_SYSTEM),
        ("words", "It is for shepherds."),
    ];
    let reviewed = [
        (
            starts,
            answer_given("near.rs", "It counts sheep twice."),
            &of_near,
        ),
        (starts, fill(REVIEW_PART, &of_part), &of_system),
        (strays, answer_given("far.rs", "It halves prices."), &of_far),
    ];
    for (unit, answer, owners) in reviewed {
        let given = answer + &set_in(owners);
        for reviewer in ["lens", "judge"] {
            let told = task(&format!("{reviewer}-{unit}"));
            assert!(
                told.contains(&given),
                "{reviewer} of {unit}: {given}\nin\n{told}"
            );
        }
    }

    let head =
        |called: &str, words: &str| fill(PART_WHOLE, &[("account", called), ("words", words)]);
    let last = task("worker-later");
    // (what the owner corrected, by its name and by what it is asked for, the account the first piece wrote over
    // his words, those)
    let replaced = [
        (
            "near.rs",
            "near.rs",
            "It counts sheep twice.",
            "It counts sheep.",
        ),
        (
            PART_SYSTEM,
            ".",
            "It is for shepherds.",
            "It is for farmers.",
        ),
    ];
    for (path, _, wrote, owners) in replaced {
        let given = on_record(path, &[]) + &format!("  {}\n", head(PART_STANDS, wrote));
        assert!(last.contains(&given), "{given}\nin\n{last}");
        assert!(!last.contains(&head(PART_STANDS, owners)), "{last}");
    }

    let heads = |path: &str| {
        let mut lines = read(path);
        let called = [PART_STANDS, PART_PENDING, PART_REPLACED];
        lines.retain(|line| {
            called
                .iter()
                .any(|called| line.starts_with(&head(called, "")))
        });
        lines
    };
    for (_, path, wrote, owners) in replaced {
        let expected = [head(PART_STANDS, owners), head(PART_PENDING, wrote)];
        assert_eq!(heads(path), expected, "{path}");
    }
    squash(root, NO_SPEC_ITEM);
    for (_, path, wrote, owners) in replaced {
        let expected = [head(PART_STANDS, wrote), head(PART_REPLACED, owners)];
        assert_eq!(heads(path), expected, "{path}");
    }

    a_host_that_reads_records_at_the_end_charges_a_writer_for_what_it_was_told();
    a_runs_check_in_and_its_reviewers_are_given_which_of_the_owners_words_it_wrote_over();
}

/// GIVEN a run whose first piece wrote over the owner's correction of three files and of the system and confirmed a
/// fourth file's, and whose second wrote one of these accounts anew, WHEN he corrects another of them again and
/// accepts what lies beside his words on the third while the last piece is at work, THEN the run's check-in and each
/// of its reviewers are given, beside the piece whose account now exists for the run, that it wrote over his words
/// on the first file and on the system, with his and with its own, and nothing of the others.
fn a_runs_check_in_and_its_reviewers_are_given_which_of_the_owners_words_it_wrote_over() {
    let criterion = "work can be asked for";
    let last = unit_slug(1, criterion);
    let workflow = r#"defaults:
  grounder: nop
gates:
  ok: { run: "true", kind: core }
stages:
  writes:
    agent: worker
    gates: [ok]
    on_pass: merge
  rewrites:
    needs: [writes]
    agent: worker
    gates: [ok]
    on_pass: merge
  implement:
    needs: [rewrites]
    agent: worker
    strategy: fan-out
    gates: [ok]
    on_pass: merge
  checkin:
    needs: [implement]
    agent: closer
    gates: [ok]
    on_pass: merge
    review: { lenses: [lens], adjudicator: judge }
"#;
    let agents = [
        ("worker", "Do the unit."),
        ("closer", "Close the run."),
        ("lens", "Review it."),
        ("judge", "Judge it."),
    ];
    let project = project_of_agents(&agents, workflow);
    let root = project.path();
    git_ok_with_identity(root, &["branch", "-M", "main"]);
    let files = ["twice.rs", "again.rs", "accepted.rs", "held.rs"];
    for file in files {
        std::fs::write(root.join(file), "// what was there\n").unwrap();
        git_ok_with_identity(root, &["add", file]);
    }
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    std::fs::write(
        root.join("spec.md"),
        format!("# Spec\n\n## Done when\n\n- [ ] {criterion}\n"),
    )
    .unwrap();
    init_event_log(root);

    let ids = files.map(|file| owner_corrects(root, file, &format!("His {file}.")).1);
    let (_, system) = owner_corrects(root, ".", "It is for farmers.");
    let [twice, again, accepted, held] = &ids;
    let anew = |path: &str, words: &str, id: &str| json!({"path": path, "account": words, "correction": id});
    let written = json!([
        anew("twice.rs", "It counts.", twice),
        anew("again.rs", "It sums.", again),
        anew("accepted.rs", "It halves.", accepted),
        {"path": "held.rs", "holds": true, "correction": held},
    ]);
    let of_system =
        json!([{"of": "system", "account": "It is for shepherds.", "correction": system}]);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    case "$RIGGER_SPAWN" in
    writes/*) for file in {files}; do echo more >> "$file"; done; {writes} ;;
    rewrites/*) echo anew >> twice.rs; {rewrites} ;;
    *)
        : > "$here/last"
        while [ ! -e "$here/spoken" ]; do sleep 0.05; done
        echo "pub fn work() {{}}" > work.rs
        {last} ;;
    esac
    ;;
  *"Close the run."*)
    own_account=1
    run=$(account_asked "$first" run run)
    "$RIGGER_TEST_BIN" emit DecisionMade '{{"id":"closing","summary":"Done.","account":{{"of":"run","run":"'"$run"'","planned":"What was asked.","delivered":"All of it.","changed":"Nothing."}}}}' >&2
    printf '%s\n' "$first" > "$here/closer"
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        files = files.join(" "),
        writes = emit_answers_and_parts("writes", &written, &of_system),
        rewrites = emit_answers(
            "rewrites",
            &json!([{"path": "twice.rs", "account": "It counts twice."}])
        ),
        last = emit_answers(
            &last,
            &json!([{"path": "work.rs", "account": "Where work is asked for."}])
        ),
    );
    let scratch = tempfile::tempdir().unwrap();
    let (fake, path) = install_fake_claude(&arms);
    let bin = fake.path().join("bin");
    let envs = fake_claude_env(&path, scratch.path());
    let driver = LiveCall::start(root, &["run", "spec.md"], &envs);
    let is_at_work = wait_until_for(2400, || bin.join("last").exists());
    assert!(is_at_work, "the last piece is at work");
    run_rigger_ok(root, &["correct", "again.rs", "It multiplies."]);
    run_rigger_ok(root, &["correct", "accepted.rs", "--accept"]);
    std::fs::write(bin.join("spoken"), "").unwrap();
    let (out, err, ok) = driver.ended();
    assert!(ok, "the run lands: {out}\n{err}");

    let as_before = ("summary", "The system behaves as before.");
    let account = fill(
        RUN_PLAN_ACCOUNT,
        &[as_before, ("not_done", REVIEW_ACCOUNT_ALL_DONE)],
    );
    let piece = |unit: &str, serves: &str| {
        let slots = [
            ("unit", unit),
            ("stands", "landed"),
            ("serves", serves),
            ("account", &*account),
        ];
        fill(RUN_PLAN_PIECE, &slots)
    };
    let over_his = |unit, part, owners, words| {
        let slots = [
            ("unit", unit),
            ("part", part),
            ("owners", owners),
            ("words", words),
        ];
        fill(RUN_PLAN_REVISED, &slots)
    };
    let pieces = [
        piece("rewrites", ""),
        over_his("rewrites", "twice.rs", "His twice.rs.", "It counts twice."),
        piece(&last, criterion),
        piece("writes", ""),
        over_his(
            "writes",
            PART_SYSTEM,
            "It is for farmers.",
            "It is for shepherds.",
        ),
    ];
    let criteria = format!("- {criterion}\n");
    let slots = [("criteria", &*criteria), ("pieces", &pieces.concat())];
    let plan = fill(RUN_PLAN, &slots);
    for who in ["closer", "lens", "judge"] {
        let told = recorded_task(&bin.join(who));
        assert!(told.contains(&plan), "{who}: {plan}\nin\n{told}");
    }
}

/// GIVEN two files whose accounts a piece of a run wrote, WHEN the driver ends, the owner corrects both and a second
/// driver goes on, THEN the writer of the next piece is given his words of the one it starts from, and not that
/// piece's; WHEN it says of the other, as of his correction, what alone it knows of it, THEN its hand-back is
/// refused naming that file, with his words; and once it says that they hold no longer, the piece lands, and its
/// reviewers are given his words beneath each answer.
#[test]
fn a_writer_launched_after_the_owner_corrected_answers_for_his_words_and_not_its_runs() {
    let stages = "  tells:\n    agent: worker\n    gates: [ok]\n    on_pass: merge\n  \
                  solo:\n    needs: [tells]\n";
    let workflow = REVIEWED_PIECE
        .replace("grounder: nop", "grounder: grep")
        .replace("  solo:\n", stages);
    let project = reviewed_piece_project(&workflow);
    let root = project.path();
    for (file, holds) in [("near.rs", "// solo\n"), ("far.rs", "// apart\n")] {
        std::fs::write(root.join(file), holds).unwrap();
    }
    git_ok_with_identity(root, &["add", "near.rs", "far.rs"]);
    git_ok_with_identity(root, &["commit", "-q", "-m", "what was there"]);
    init_event_log(root);
    let scratch = tempfile::tempdir().unwrap();
    let wrote = json!([
        {"path": "near.rs", "account": "It counts."},
        {"path": "far.rs", "account": "It sums."},
    ]);
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    echo more >> near.rs
    echo more >> far.rs
    {tells}
    ;;
"#,
        tells = emit_answers("tells", &wrote)
    );
    let (_fake, path) = install_fake_claude(&arms);
    let envs = fake_claude_env(&path, scratch.path());
    run_until_refused(root, "instr(NEW.meta, '\"solo/')", &envs);
    let landed = |events: &[rigger::eventstore::Event]| {
        let landed = events.iter().filter(|e| e.type_ == TYPE_UNIT_INTEGRATED);
        landed.count()
    };
    assert_eq!(landed(&read_run_events(root)), 1, "premise: `tells` landed");

    // The owner corrects `path`: what is told of his words, set in, and the id of his correction.
    let corrects = |path: &str, words: &str| {
        run_rigger_ok(root, &["correct", path, words]);
        let record: Value = read_run_events(root).pop().unwrap().decode().unwrap();
        let id = record["id"].as_str().unwrap().to_string();
        let shown = run_rigger_ok(root, &["graph", "--show", path]);
        let his = shown
            .lines()
            .skip_while(|line| !line.starts_with(PART_STANDS));
        // His words, when he said them and that nobody reviewed them; what comes after is beside them.
        let his: String = his.take(3).map(|line| format!("  {line}\n")).collect();
        assert!(his.contains(words) && his.contains(&id), "{his}");
        (his, id)
    };
    let (of_near, near) = corrects("near.rs", "It counts sheep.");
    let (of_far, far) = corrects("far.rs", "It sums prices.");

    let answers = |of_far: (&str, Value)| {
        let mut files = json!([
            {"path": "near.rs", "holds": true, "correction": near},
            {"path": "far.rs", "correction": far},
        ]);
        files[1][of_far.0] = of_far.1;
        emit_answers("solo", &files)
    };
    // A refused emit does not end the session, which the host would run again without end.
    let arms = format!(
        r#"  *"Do the unit."*)
    own_account=1
    n=1; [ ! -e "$here/worker-1" ] || n=2
    printf '%s\n' "$first" > "$here/worker-$n"
    if [ $n = 1 ]; then
        echo solo >> near.rs
        echo solo >> far.rs
        {only} || :
    else
        {disputes} || :
    fi
    ;;
  *"Review it."*)
    printf '%s\n' "$first" > "$here/lens"
    echo "no blocker"
    ;;
  *"Judge it."*)
    printf '%s\n' "$first" > "$here/judge"
    echo '{{"verdict":"approve"}}'
    ;;
"#,
        only = answers(("only", json!("It adds."))),
        disputes = answers(("no_longer", json!("It halves now."))),
    );
    let (out, err, ok, fake) = run_on_arms(root, &["run"], scratch.path(), &arms);
    assert!(ok, "the piece lands: {out}\n{err}");
    let told = |launch: &str| recorded_task(&fake.path().join("bin").join(launch));

    let on_record =
        |path: &str, told: &str| fill(FILE_ON_RECORD, &[("path", path), ("told", told)]);
    let launched = told("worker-1");
    let given = on_record("near.rs", &of_near);
    assert!(launched.contains(&given), "{given}\nin\n{launched}");
    let of_the_run = ["It counts.", "It sums."];
    assert_eq!(words_in(&launched, &of_the_run), [""; 0], "{launched}");

    let events = read_run_events(root);
    let refused = json!({"line": false, "account": null, "files": ["far.rs"]});
    assert_eq!(lacked(&events, "infra-retry"), [refused]);
    let failed = events.iter().filter(|e| e.type_ == TYPE_UNIT_FAILED);
    assert_eq!((landed(&events), failed.count()), (2, 0));
    let again = told("worker-2");
    let silent = told_silent(&again, MISSED_ANSWERS, &writers_ask("solo"));
    assert_eq!(silent, ["far.rs"]);
    let given = on_record("far.rs", &of_far);
    assert!(again.contains(&given), "{given}\nin\n{again}");

    let answer = |path: &str, key: &str, words: &str, his: &str| {
        let slots = [
            ("path", path),
            ("key", key),
            ("words", words),
            ("account", his),
        ];
        fill(REVIEW_ANSWER, &slots)
    };
    let beneath_each = answer("near.rs", "holds", "", &of_near)
        + &answer("far.rs", "no_longer", ": It halves now.", &of_far);
    for reviewer in ["lens", "judge"] {
        let told = told(reviewer);
        assert!(told.contains(&beneath_each), "{beneath_each}\nin\n{told}");
    }
}

/// GIVEN a session's own server, bound to it, WHEN its `rigger_emit` tool is given an account of
/// `solo`, THEN a reviewer's is refused, saying why, and the writer's is recorded and read by `rigger
/// status`.
#[test]
fn a_sessions_emit_tool_records_the_account_of_the_piece_it_writes_alone() {
    let project = courier_project();
    let root = project.path();
    append_whole_events(root, &[started_run("new", "")]);
    let refused = "rigger_emit: refusing to emit DecisionMade \"account-solo\": its `account` is \
                   of the piece \"solo\", and a piece's account is recorded by the session that \
                   writes that piece alone";
    let told: &[&str] = &[
        "what each piece changed:",
        "  solo (not landed): It reads faster.",
    ];
    // (the session, why its tool refuses, what `rigger status` then tells)
    let cases = [
        ("solo/lens:lens#0", Some(refused), &[][..]),
        ("solo/implementer#0", None, told),
    ];
    for (spawn, refused, told) in cases {
        let mut mcp = McpSession::start_with(root, &["mcp", "--spawn", spawn]);
        let account = piece_account("solo", "It reads faster.", "");
        let record = json!({"type": TYPE_DECISION_MADE, "data": account});
        let answer = mcp.tool_call("rigger_emit", record);
        mcp.finish_cleanly();
        assert_eq!(answer["error"]["message"].as_str(), refused, "{answer}");
        assert_eq!(told_of_pieces(root), told, "{spawn}");
    }
}

/// GIVEN a project with a run, WHEN `rigger emit` is given an account by anyone but the writer of its
/// piece, or one that is no account, THEN it refuses, saying why, and records nothing; the writer's own
/// is recorded.
#[test]
fn rigger_emit_records_an_account_from_the_writer_of_its_piece_alone() {
    let project = courier_project();
    let root = project.path();
    append_whole_events(root, &[started_run("new", "")]);
    let whole = || piece_account("solo", "It reads faster.", "");
    let writer =
        "its `account` is of the piece \"solo\", and a piece's account is recorded by the \
                  session that writes that piece alone";
    let mut nothing_undone = whole();
    let account = nothing_undone["account"].as_object_mut().unwrap();
    account.remove("not_done");
    // (the case, the spawn that emits, the record, why it is refused)
    let cases = [
        ("made at a terminal", None, whole(), Some(writer)),
        ("a reviewer's", Some("solo/lens:lens#0"), whole(), Some(writer)),
        (
            "another piece's writer's",
            Some("other/implementer#0"),
            whole(),
            Some(writer),
        ),
        (
            "with no not_done",
            Some("solo/implementer#0"),
            nothing_undone,
            Some("says what was asked and not done, or is empty where all of it was: missing field `not_done`"),
        ),
        (
            "with no words",
            Some("solo/implementer#0"),
            piece_account("solo", " ", ""),
            Some("it carries an `account` and its summary is empty"),
        ),
        ("the writer's", Some("solo/implementer#0"), whole(), None),
    ];
    for (case, spawn, record, refused) in cases {
        let before = read_run_events(root).len();
        let envs: Vec<(&str, &str)> = spawn.map(|spawn| (SPAWN_ENV, spawn)).into_iter().collect();
        let record = record.to_string();
        let (_, err, ok) = run_rigger_envs(root, &["emit", TYPE_DECISION_MADE, &record], &envs);
        assert_eq!(ok, refused.is_none(), "{case}: {err}");
        assert!(err.contains(refused.unwrap_or_default()), "{case}: {err}");
        let recorded = usize::from(refused.is_none());
        assert_eq!(read_run_events(root).len(), before + recorded, "{case}");
    }
}

/// GIVEN a run from before accounts were recorded, one of this build with none yet and one whose
/// pieces told theirs, WHEN a person asks `rigger status`, THEN the first says each piece's change is
/// not recorded, whatever a resume of it recorded since, the second says nothing of it, nor of what the
/// run before it did, and the third tells each piece's newest words, with what was not done where
/// anything was and that the piece is not in where it has not landed or was taken back out; of a piece
/// lanes raced for, the words of the lane that won, though the record of its landing names none.
#[test]
fn rigger_status_tells_what_each_piece_changed_or_that_it_is_not_recorded() {
    let account = |attempt: u32, unit: &str, says: &str, not_done: &str| {
        let spawn = format!("{unit}/implementer#{attempt}");
        let account = piece_account(unit, says, not_done);
        ev_value(TYPE_DECISION_MADE, account).with_meta(META_SPAWN, spawn)
    };
    let old = || ev_value(TYPE_RUN_STARTED, json!({"run": "old"}));
    let new = || started_run("new", "");
    let not_recorded: &[&str] = &["what each piece changed: not recorded"];
    // (the case, the run's records, the lines `rigger status` tells of its pieces)
    let cases = [
        ("from before", vec![old()], not_recorded),
        (
            "from before, resumed since",
            vec![old(), account(0, "a", "It reads faster.", "")],
            not_recorded,
        ),
        ("none yet", vec![new()], &[]),
        (
            "none yet, after a run that told its own",
            vec![
                new(),
                account(0, "a", "It reads faster.", ""),
                started_run("next", ""),
            ],
            &[],
        ),
        (
            "raced for by lanes, the first won and a relaunch landed it",
            vec![
                new(),
                account(0, "a", "Lane 0.", ""),
                account(1, "a", "Lane 1.", "The docs."),
                ev_value(TYPE_UNIT_STATUS, json!({"id": "a", "status": "green"}))
                    .with_meta(META_SPEC_WINNER, "a/implementer#0"),
                ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "a"})),
            ],
            &["what each piece changed:", "  a: Lane 0."],
        ),
        (
            "raced for by lanes, the first landed",
            vec![
                new(),
                account(0, "a", "Lane 0.", ""),
                account(1, "a", "Lane 1.", "The docs."),
                ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "a"}))
                    .with_meta(META_SPEC_WINNER, "a/implementer#0"),
            ],
            &["what each piece changed:", "  a: Lane 0."],
        ),
        (
            "two pieces, one handed back twice",
            vec![
                new(),
                account(0, "a", "It reads.", "The docs."),
                account(0, "b", "The system behaves\nas before.", "Speed,\nmostly."),
                account(1, "a", "It reads faster.", ""),
            ],
            &[
                "what each piece changed:",
                "  b (not landed): The system behaves as before.",
                "      not done: Speed, mostly.",
                "  a (not landed): It reads faster.",
            ],
        ),
        (
            "two pieces landed, one taken back out",
            vec![
                new(),
                account(0, "a", "It reads.", ""),
                ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "a"})),
                account(0, "b", "It writes.", ""),
                ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "b"})),
                ev_value(TYPE_UNIT_FAILED, json!({"id": "a", "attempts": 1})),
            ],
            &[
                "what each piece changed:",
                "  a (not landed): It reads.",
                "  b: It writes.",
            ],
        ),
    ];
    for (case, records, lines) in cases {
        let project = courier_project();
        append_whole_events(project.path(), &records);
        assert_eq!(told_of_pieces(project.path()), lines, "{case}");
    }
}
