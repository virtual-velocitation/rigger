//! Periphery for spec 218's account of a piece: the built binary drives a piece whose writer hands it
//! back with no account and then with one, over the stand-in session host, and is read for what the
//! writer is told, what its reviewers are given and what a person then reads of the run in `rigger
//! status`; one whose writer never records any, which is not integrated; one whose writer leaves one of the
//! files it changed unanswered (spec 221), and is told which; and one lanes race for,
//! which is told in the winner's words, and as not landed where its stage merges nothing, and which a lane
//! that leaves its file unanswered loses. `rigger emit`
//! and a session's own `rigger_emit` tool are asked to record accounts no writer may, and `rigger status`
//! for a run from before accounts were recorded, one that has none yet, one that follows a run that
//! has, one whose pieces told theirs, landed, not landed or taken back out, and one whose piece was
//! raced for by lanes.

use crate::common;
use common::cli::{
    answer_given, append_whole_events, courier_project, project_of_agents, read_run_events,
    run_on_arms, run_rigger_envs, run_rigger_ok, started_run, told_silent, writers_ask,
};
use common::fixtures::{
    ev_value, git_ok_with_identity, lacked, piece_account, read_text, recorded_task, status_markers,
};
use common::mcp::McpSession;

use rigger::contextgraph::{TYPE_DECISION_MADE, TYPE_UNIT_INTEGRATED};
use rigger::driver::SPAWN_ENV;
use rigger::ledger::{TYPE_UNIT_FAILED, TYPE_UNIT_STATUS};
use rigger::run::TYPE_RUN_STARTED;
use rigger::spawn::{META_SPAWN, META_SPEC_WINNER};
use rigger_conductor::prompt_surface::{MISSED_ACCOUNT, MISSED_ANSWERS, REVIEW_ANSWER};
use rigger_domain::prompt_surface::fill;
use serde_json::{json, Value};
use std::path::Path;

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
