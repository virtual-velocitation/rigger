//! A NEW RUN BEGINS ONLY ON A TEXT ITS SEATS HAVE SETTLED OR ITS AUTHOR HAS CLOSED (spec 229) -
//! periphery: the run entries driven as the compiled binary. Given a project whose workflow names a
//! critic, when a command would begin a new run on a spec, then it proceeds only when the meeting on
//! the spec's text is settled, or closed by its author once every seat had spoken on it. Otherwise it
//! refuses on stderr and appends nothing, naming the seats that owe a turn and `rigger critique
//! <spec>`; once every seat has spoken it gives the command that closes the text too, which run as
//! printed lets the run begin; and where a close was recorded too early it says so, naming the seats
//! that had not spoken. A spec outside the repository is refused, since no meeting is held on it. A
//! run that adopts the spec's existing run proceeds whatever its meeting; and under a workflow naming
//! no critic a new run proceeds with one line saying so. Beside spec 105's hold, a run reads the
//! hold ahead of the refusal: a held run names its hold first, a run adopting it waits on the hold,
//! one that would begin a new run on the spec is then refused, and a hold no fold applies to fails
//! the run ahead of any refusal. `--fresh` decides its refusal first, since its mint ends the hold,
//! and then fails on an unreadable hold ahead of its mint.
//!
//! Every workflow here stops at the grounder ([`stopping_at_the_grounder`]), so a run that gets
//! past its run start stops there, before it drives an agent; the hold tests alone keep the `nop`
//! grounder, which a run selects before it reads its hold, and drive a fake host instead.
//!
//! NOT OWNED HERE: the critique verb and its record, and the plan-critique stop on a spec defect.

use crate::common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::cli::{
    assert_stopped_at_the_grounder, clone_at, close_as_printed, emit_decision, emit_unit_proposed,
    hold_meeting, read_run_events, refused_new_run, resolve, run_on_arms_beside_with, run_payloads,
    run_rigger, run_rigger_envs, seed_a_hold_no_fold_applies, seed_critique, seed_on_the_run,
    seed_run_events, seed_turn, settle_spec, stopping_at_the_grounder, temp_repoless_project,
    this_host, widget_unit, write_scaffold, write_spec_project, LiveCall, SeatTurn, Standing,
};
use common::fixtures::{
    git_ok, git_out, hold_naming, run_held_event, stamped, stand_in_launches,
    temp_git_project_with_commit, ASKS_THE_AUTHOR, NOTHING, RECORD_EACH_LAUNCH, REMARK,
};
use common::git::commit_definitions;
use common::repo::{critique_stub_seat, critique_stub_spawns, stub_path, write_critique_stub};
use rigger::eventstore::Event;
use rigger::ledger::TYPE_UNIT_STARTED;
use rigger::review::{critique_hash, critique_unit};
use rigger::run::TYPE_RUN_RELEASED;
use rigger::spawn::{TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT};
use rigger::wave::NO_CRITIC_CLAUSE;
use serde_json::json;

/// A plan, its plan-critique gate naming `skeptic` as its adversary (the critic), and the
/// fan-out implement template the gate releases, whose agent is the planner's persona: a meeting of
/// the two [`SEATS`].
const SKEPTIC_WORKFLOW: &str = "defaults:\n  grounder: nop\nstages:\n  plan:\n    agent: \
     planner\n    produces: dag\n  plan-critique:\n    needs: [plan]\n    adversary: skeptic\n    \
     adjudicator: arbiter\n  implement:\n    needs: [plan-critique]\n    agent: planner\n    \
     strategy: fan-out\n    on_pass: none\n";

/// The seats of [`SKEPTIC_WORKFLOW`]'s meeting, in order.
const SEATS: [&str; 2] = ["skeptic", "planner"];

/// Every persona a workflow here seats.
const EVERY_SEAT: [&str; 3] = ["skeptic", "planner", "doubter"];

/// [`SKEPTIC_WORKFLOW`] with the gate's adversary dropped and no adversary step in
/// `defaults.review`: no critic.
const CRITICLESS_WORKFLOW: &str = "defaults:\n  grounder: nop\nstages:\n  plan:\n    agent: \
     planner\n    produces: dag\n  plan-critique:\n    needs: [plan]\n    adjudicator: arbiter\n  \
     implement:\n    needs: [plan-critique]\n    agent: planner\n    strategy: fan-out\n    \
     on_pass: none\n";

const PLANNER: &str =
    "---\nid: planner\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nSplit the spec.\n";
const SKEPTIC: &str =
    "---\nid: skeptic\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nDoubt the spec.\n";
const ARBITER: &str = "---\nid: arbiter\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\n\
     Rule. End with {\"verdict\":\"approve\"}.\n";

const SPEC_REL: &str = "specs/7-gadget.md";
const SPEC: &str = "# 7 - A gadget spec\n\n## Design\n\nThe gadget spins.\n\n## Done when\n\n\
     - [ ] a test proves the gadget spins\n- [ ] a test proves the gadget stops\n\
     - [ ] a test proves the gadget rests\n";
/// [`SPEC`] with its last criterion deleted.
const SPEC_DROPPED: &str = "# 7 - A gadget spec\n\n## Design\n\nThe gadget spins.\n\n## Done \
     when\n\n- [ ] a test proves the gadget spins\n- [ ] a test proves the gadget stops\n";

/// How the meeting stands on `spec` before anyone has spoken on its text.
fn nothing_said(spec: &str) -> Standing {
    Standing::owing(spec, &SEATS)
}

/// The turn of `seat` at `attempt` on [`SPEC`] at [`SPEC_REL`], in a meeting of [`SEATS`], whose text
/// has the hash `hash`.
fn turn_of<'a>(hash: &'a str, seat: &'a str, attempt: u32) -> SeatTurn<'a> {
    SeatTurn {
        spec: SPEC_REL,
        hash,
        seats: &SEATS,
        seat,
        attempt,
    }
}

/// Seed the turns an ended call left on the current text of `spec` under `root`, in a meeting of
/// `seats`: each a `(seat, attempt, words)`, in order ([`seed_turn`]).
fn seed_turns(root: &Path, spec: &str, seats: &[&str], turns: &[(&str, u32, &str)]) {
    let hash = critique_hash(&std::fs::read_to_string(root.join(spec)).unwrap());
    for (seat, attempt, words) in turns {
        let turn = SeatTurn {
            spec,
            hash: &hash,
            seats,
            seat,
            attempt: *attempt,
        };
        seed_turn(root, turn, words);
    }
}

/// [`seed_turns`] of a meeting of [`SEATS`] an ended call left with a remark open: the skeptic had
/// nothing to add, and the planner then remarked.
fn seed_an_open_remark(root: &Path, spec: &str) {
    let turns = [("skeptic", 0, NOTHING), ("planner", 0, REMARK)];
    seed_turns(root, spec, &SEATS, &turns);
}

/// The personas every workflow here names: a planner, the `skeptic` critic and the `arbiter`.
const PERSONAS: [(&str, &str); 3] = [
    ("planner", PLANNER),
    ("skeptic", SKEPTIC),
    ("arbiter", ARBITER),
];

/// `rigger <args...> --base HEAD` in `root` with extra environment `envs`: (stdout, stderr,
/// success).
/// It commits the project's definitions first (`commit_definitions`).
fn on_head(root: &Path, args: &[&str], envs: &[(&str, &str)]) -> (String, String, bool) {
    commit_definitions(root);
    let args: Vec<&str> = args.iter().copied().chain(["--base", "HEAD"]).collect();
    run_rigger_envs(root, &args, envs)
}

/// The run entries, each on [`SPEC_REL`] and named by its own command.
const RUN_ENTRIES: [(&[&str], &str); 1] = [(&["run", SPEC_REL], "rigger run")];

/// A stand-in `claude` and the `PATH` that puts it first, so a run entry that gets past its run
/// start never reaches a real agent; the directory holding it must outlive every call.
fn stand_in_claude() -> (tempfile::TempDir, String) {
    let work = tempfile::tempdir().unwrap();
    let path = stub_path(work.path(), "claude", Some("fake-agent.sh"));
    (work, path)
}

/// [`SPEC`] written outside the repository: the directory holding it, which must outlive every
/// call, and the file's absolute path.
fn spec_outside_the_repository() -> (tempfile::TempDir, String) {
    let elsewhere = tempfile::tempdir().unwrap();
    let outside = elsewhere.path().join("7-gadget.md");
    std::fs::write(&outside, SPEC).unwrap();
    let outside = outside.display().to_string();
    (elsewhere, outside)
}

/// The run entry `args` plus `extra` flags, then `--base HEAD`, in `root` with `path` as its
/// `PATH`: (stdout, stderr, success).
fn run_entry(root: &Path, path: &str, args: &[&str], extra: &[&str]) -> (String, String, bool) {
    let args: Vec<&str> = args.iter().chain(extra).copied().collect();
    on_head(root, &args, &[("PATH", path)])
}

/// `rigger run <spec> --base HEAD` in `root`, plus `extra` flags, with the stand-in host CLI first
/// on `PATH` ([`stand_in_claude`]).
fn run(root: &Path, spec: &str, extra: &[&str]) -> (String, String, bool) {
    let (_work, path) = stand_in_claude();
    run_entry(root, &path, &["run", spec], extra)
}

/// [`write_spec_project`] of [`SPEC`] at [`SPEC_REL`] under `root`, with `personas` and
/// `workflow` made to stop at the grounder ([`stopping_at_the_grounder`]): a run that gets past
/// its run start stops there, before it drives an agent.
fn write_project(root: &Path, personas: &[(&str, &str)], workflow: &str) {
    write_spec_project(
        root,
        personas,
        &stopping_at_the_grounder(workflow),
        SPEC_REL,
        SPEC,
    );
}

/// [`write_scaffold`] of `personas` and `workflow` made to stop at the grounder
/// ([`stopping_at_the_grounder`]), over the project [`write_project`] wrote.
fn write_workflow_stopping(root: &Path, personas: &[(&str, &str)], workflow: &str) {
    write_scaffold(root, personas, &stopping_at_the_grounder(workflow));
}

/// The line `command` prints on stderr as it begins a new run, under a workflow naming no critic,
/// on the spec it names `named`.
fn no_critic_line(command: &str, named: &str) -> String {
    format!("{command}: no spec critique for {named}: {NO_CRITIC_CLAUSE}\n")
}

/// `command`'s stderr `err` refused nothing and holds its no-critic line naming `named`
/// ([`no_critic_line`]) `no_critic` times and no other mention of a spec critique.
fn assert_unrefused((command, named): (&str, &str), err: &str, no_critic: usize) {
    assert_eq!(
        (
            err.contains("refusing"),
            err.matches(&no_critic_line(command, named)).count(),
            err.matches("no spec critique").count()
        ),
        (false, no_critic, no_critic),
        "{command} refuses nothing and prints its no-critic line {no_critic} time(s); \
         stderr:\n{err}"
    );
}

/// `command` refused a new run on the spec it names `named`, its meeting standing as `stands`: stderr
/// ends with the refusal, stdout carries no line of it, and the run stream still holds `runs_before`
/// runs.
fn assert_refused(
    root: &Path,
    (out, err, ok): (String, String, bool),
    (command, named, stands): (&str, &str, &Standing),
    runs_before: usize,
) {
    assert!(!ok, "{command} refuses the new run; stdout:\n{out}");
    assert_eq!(
        &refused_new_run(&err, (command, named), &EVERY_SEAT),
        stands,
        "{command} says how the meeting stands; stderr:\n{err}"
    );
    assert!(
        !out.contains("refusing"),
        "the refusal is on stderr only; stdout:\n{out}"
    );
    assert_eq!(
        run_payloads(root, "RunStarted").len(),
        runs_before,
        "a refused command mints no run"
    );
}

/// Each of the [`RUN_ENTRIES`] plus `extra`, in `root` with `path` as its `PATH`, refused a new
/// run on [`SPEC_REL`], its meeting standing as `stands` ([`assert_refused`]), the run stream still holding
/// `runs_before` runs.
fn assert_each_run_entry_refuses(
    root: &Path,
    path: &str,
    extra: &[&str],
    stands: &Standing,
    runs_before: usize,
) {
    assert_each_run_entry_refuses_on(root, (path, SPEC_REL), extra, stands, runs_before);
}

/// Each of the [`RUN_ENTRIES`] given `spec` in place of [`SPEC_REL`], plus `extra`, in `root` with
/// `path` as its `PATH`, refused a new run on `spec`, its meeting standing as `stands` ([`assert_refused`]),
/// the run stream still holding `runs_before` runs.
fn assert_each_run_entry_refuses_on(
    root: &Path,
    (path, spec): (&str, &str),
    extra: &[&str],
    stands: &Standing,
    runs_before: usize,
) {
    for (args, command) in RUN_ENTRIES {
        let args: Vec<&str> = args
            .iter()
            .map(|&arg| if arg == SPEC_REL { spec } else { arg })
            .collect();
        assert_refused(
            root,
            run_entry(root, path, &args, extra),
            (command, spec, stands),
            runs_before,
        );
    }
}

/// The spec's run already in `root`'s store: a `RunStarted` on [`SPEC_REL`] and [`SPEC`]'s
/// criteria, as a run start that minted it records.
fn seed_the_specs_run(root: &Path) {
    let started = json!({"run": "r-spec", "criteria": rigger::spec::extract_criteria(SPEC),
                         "spec": SPEC_REL})
    .to_string();
    seed_run_events(root, &[("RunStarted", started.as_str())]);
}

/// THE LAUNCH CHECK (spec 229): given a spec under a workflow of two seats, when its meeting's
/// record grows step by step, then a new run on its text is refused while a seat owes a turn, naming
/// the seats that owe one and the command that asks them; the refusal gives the command that closes
/// the text exactly once every seat has spoken; a pass a critic recorded before there were turns is
/// no seat's; a close recorded before every seat had spoken does not count, then or later, and the
/// refusal says which had not; and the close command, run as the refusal prints it, lets the run
/// begin, on the spec, whatever the author decides after it.
#[test]
fn a_new_run_is_refused_until_its_text_is_settled_or_closed_by_its_author() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let hash = critique_hash(SPEC);
    let said = |seat, attempt, words: &str| seed_turn(root, turn_of(&hash, seat, attempt), words);
    let old_pass = || {
        let id = format!("{}/adversary#0", critique_unit(&hash));
        let unit = critique_unit(&hash);
        let request = json!({"id": id, "unit": unit, "stage": "critique", "prompt": "p",
                             "title": SPEC_REL});
        let approve = json!({"id": id, "output": "{\"verdict\":\"approve\"}"});
        seed_critique(
            root,
            &[
                (TYPE_SPAWN_REQUESTED, request),
                (TYPE_SPAWN_RESULT, approve),
            ],
        );
    };
    let owing = |owed: &[&str]| Standing::owing(SPEC_REL, owed);
    let closable = |owed: &[&str]| Standing::owing_closable(SPEC_REL, SPEC, owed);
    let early = ["planner"];

    // (what is recorded, recording it, how the refusal then says the meeting stands), in order.
    type Step<'a> = (&'a str, Box<dyn Fn() + 'a>, Standing);
    let steps: Vec<Step> = vec![
        ("nothing", Box::new(|| ()), owing(&SEATS)),
        ("a pass from before", Box::new(old_pass), owing(&SEATS)),
        (
            "the skeptic's first turn",
            Box::new(|| said("skeptic", 0, NOTHING)),
            owing(&["planner"]),
        ),
        (
            "a close before the planner's first turn",
            Box::new(|| resolve(root, "early", SPEC_REL, &[critique_unit(&hash)])),
            owing(&SEATS).after_an_early_close(&early),
        ),
        (
            "the planner's remark",
            Box::new(|| said("planner", 0, REMARK)),
            closable(&SEATS).after_an_early_close(&early),
        ),
        (
            "the skeptic's second turn",
            Box::new(|| said("skeptic", 1, NOTHING)),
            closable(&["planner"]).after_an_early_close(&early),
        ),
    ];
    for (recorded, record, stands) in steps {
        println!("after {recorded}");
        record();
        assert_run_refused(root, (SPEC_REL, &[]), SPEC_REL, &stands, 0);
    }

    let (_out, refused, _ok) = run(root, SPEC_REL, &[]);
    close_as_printed(root, &refused);
    let later = json!({"id": "later", "summary": "a word more", "governs": [SPEC_REL]});
    emit_decision(root, &later);
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
    assert_eq!(
        run_payloads(root, "RunStarted")[0]["spec"],
        SPEC_REL,
        "the run is on the spec"
    );
}

#[test]
fn a_run_adopting_the_specs_run_proceeds_while_one_beginning_a_new_run_refuses() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);

    // A run with no spec is never refused, under a workflow naming a critic.
    let (_work, path) = stand_in_claude();
    let spec_less = run_entry(root, &path, &["run"], &[]);
    assert_stopped_at_the_grounder(&spec_less, "a spec-less run");
    assert_unrefused(("rigger run", SPEC_REL), &spec_less.1, 0);
    assert_eq!(
        run_payloads(root, "RunStarted").len(),
        1,
        "the spec-less run is minted"
    );

    // The spec's run already in the store (no turn recorded on its text): a run adopts it,
    // with or without --rebase-definition, and is not refused.
    seed_the_specs_run(root);
    for extra in [&[][..], &["--rebase-definition"][..]] {
        assert_run_proceeds(root, (SPEC_REL, extra), SPEC_REL, (0, 2));
    }

    // --fresh on the same text begins a new run: refused, as is a new run on dropped criteria.
    assert_refused(
        root,
        run(root, SPEC_REL, &["--fresh"]),
        ("rigger run", SPEC_REL, &nothing_said(SPEC_REL)),
        2,
    );
    std::fs::write(root.join(SPEC_REL), SPEC_DROPPED).unwrap();
    assert_refused(
        root,
        run(root, SPEC_REL, &[]),
        ("rigger run", SPEC_REL, &nothing_said(SPEC_REL)),
        2,
    );
}

/// What a run beside a hold left: its stdout, stderr and success; the operator's release, when it
/// ran - its stdout and whether any agent had launched by then; and the spawn of each launch.
struct BesideAHold {
    output: (String, String, bool),
    released: Option<(String, bool)>,
    launched: Vec<String>,
}

/// `rigger run` [`SPEC_REL`] plus `extra` then `--base HEAD` in `root`, on a fake host whose
/// every launch is put on record ([`RECORD_EACH_LAUNCH`]) and answers so the run drives to done:
/// the planner proposes the widget unit, the adjudicator approves, and every other agent reports
/// its work done. It runs beside the run ([`run_on_arms_beside_with`]) so a run left waiting is
/// ended and fails its test instead of hanging it. Given `release_after`, the operator runs
/// `rigger release` once that long has passed since the run started its first unit, which it does
/// only once it has read its hold: however slow the machine, no release lands ahead of that read.
/// It commits the project's definitions first (`commit_definitions`).
fn run_beside_a_hold(root: &Path, extra: &[&str], release_after: Option<Duration>) -> BesideAHold {
    let args: Vec<&str> = ["run", SPEC_REL]
        .iter()
        .chain(extra)
        .chain(&["--base", "HEAD"])
        .copied()
        .collect();
    let arms = format!(
        r#"  *)
{RECORD_EACH_LAUNCH}    case "$RIGGER_SPAWN" in
      plan/*)
{propose}    echo "proposed the DAG" ;;
      *adjudicator*) printf '%s' '{{"verdict":"approve"}}' ;;
      *) echo "done" ;;
    esac
    ;;
"#,
        propose = emit_unit_proposed(&widget_unit("planner")),
    );
    let mut unit_started_at = None;
    let mut released = None;
    commit_definitions(root);
    let (out, err, ok, fake) =
        run_on_arms_beside_with(root, &args, &[], &root.join("scratch"), &arms, |fake| {
            let Some(after) = release_after.filter(|_| released.is_none()) else {
                return;
            };
            if unit_started_at.is_none() && !run_payloads(root, TYPE_UNIT_STARTED).is_empty() {
                unit_started_at = Some(Instant::now());
            }
            if unit_started_at.is_some_and(|at| at.elapsed() >= after) {
                let launched = fake.join("bin/launches").exists();
                released = Some((run_rigger(root, &["release"]).0, launched));
            }
        });
    let launches = fake.path().join("bin/launches");
    let launched = if launches.exists() {
        stand_in_launches(&launches)
            .into_iter()
            .map(|launch| launch.spawn)
            .collect()
    } else {
        Vec::new()
    };
    BesideAHold {
        output: (out, err, ok),
        released,
        launched,
    }
}

/// How a run of a held run ends.
enum HeldRun {
    /// It adopts the held run and waits on the hold, launching nothing until the operator
    /// releases it, then drives the run it adopted from its planner, minting no run.
    WaitsOnTheHold,
    /// It refuses the new run ahead of the hold, appending nothing ([`assert_refused`]).
    Refused(Standing),
    /// It mints the new run, which ends the hold, and drives it from its planner.
    BeginsANewRun,
}

/// The spawn of the plan stage's planner, the first agent a run drives.
const PLANNER_SPAWN: &str = "plan/implementer#0";

/// How long the operator lets a run wait on its hold, from its first unit's start, before releasing
/// it: past the time a run that never waits takes to launch that unit's agent.
const WAITED: Duration = Duration::from_secs(2);

/// Spec 105, HELD MEANS NO LAUNCH AND NO CHARGE, beside the refusal: given an operator hold on the
/// spec's run, a plain run names the hold on stderr before anything else it says of the run; when
/// it names the unchanged spec it adopts the held run whatever its meeting and waits on the hold,
/// launching nothing until the operator releases it; when a run would begin a new run on the
/// spec (amended criteria, or `--fresh`) the refusal still stands, and a settled text
/// lets it mint the new run, which ends the hold it replaced. `--fresh` decides its refusal before
/// it reads the hold its mint ends, so it names no hold. The workflow keeps its `nop` grounder,
/// which a run selects before it reads its hold.
#[test]
fn a_run_adopting_a_held_run_waits_on_the_hold_and_one_beginning_a_new_run_keeps_its_refusal() {
    use HeldRun::{BeginsANewRun, Refused, WaitsOnTheHold};
    let unsaid: fn(&Path) = |_| {};
    let settled: fn(&Path) = |root| settle_spec(root, SPEC_REL);
    let remarked: fn(&Path) = |root| seed_an_open_remark(root, SPEC_REL);
    let plain: &[&str] = &[];
    let fresh: &[&str] = &["--fresh"];
    let rows = [
        (
            "the spec unchanged, nothing said",
            SPEC,
            unsaid,
            plain,
            WaitsOnTheHold,
        ),
        (
            "the spec amended, nothing said",
            SPEC_DROPPED,
            unsaid,
            plain,
            Refused(nothing_said(SPEC_REL)),
        ),
        (
            "the spec amended, a remark open",
            SPEC_DROPPED,
            remarked,
            plain,
            Refused(Standing::owing_closable(SPEC_REL, SPEC_DROPPED, &SEATS)),
        ),
        (
            "the spec amended, settled",
            SPEC_DROPPED,
            settled,
            plain,
            BeginsANewRun,
        ),
        (
            "--fresh on the amended spec, nothing said",
            SPEC_DROPPED,
            unsaid,
            fresh,
            Refused(nothing_said(SPEC_REL)),
        ),
        (
            "--fresh on the amended spec, settled",
            SPEC_DROPPED,
            settled,
            fresh,
            BeginsANewRun,
        ),
    ];
    for (name, text, meeting, extra, ends) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_spec_project(root, &PERSONAS, SKEPTIC_WORKFLOW, SPEC_REL, SPEC);
        seed_the_specs_run(root);
        seed_on_the_run(
            root,
            run_held_event(&hold_naming(
                "operator",
                "the quota is being moved",
                rigger::run::HOLD_BY_OPERATOR,
            )),
        );
        std::fs::write(root.join(SPEC_REL), text).unwrap();
        meeting(root);
        let events_before = read_run_events(root).len();

        println!("row: {name}");
        let planned = |launched: &[String]| launched.iter().any(|spawn| spawn == PLANNER_SPAWN);
        let named_the_hold_first = |err: &str| {
            let held = err.find("rigger run: HELD ");
            (
                held.is_some(),
                held.is_some_and(|at| err.find("refusing").is_none_or(|refused| at < refused)),
            )
        };
        let held_first = (extra.is_empty(), extra.is_empty());
        match ends {
            WaitsOnTheHold => {
                let ran = run_beside_a_hold(root, extra, Some(WAITED));
                assert_unrefused(("rigger run", SPEC_REL), &ran.output.1, 0);
                assert_eq!(
                    named_the_hold_first(&ran.output.1),
                    held_first,
                    "{name}: (names the hold, first); stderr:\n{}",
                    ran.output.1
                );
                assert_eq!(
                    (
                        ran.released,
                        planned(&ran.launched),
                        run_payloads(root, "RunStarted").len(),
                        run_payloads(root, TYPE_RUN_RELEASED).len(),
                    ),
                    (
                        Some(("released the current run's hold\n".to_string(), false)),
                        true,
                        1,
                        1
                    ),
                    "{name}: the run waits on the hold, launching nothing until the operator \
                     releases it, then drives the run and mints none; stderr:\n{}",
                    ran.output.1
                );
            }
            Refused(stands) => {
                let ran = run_beside_a_hold(root, extra, None);
                assert_eq!(ran.launched, Vec::<String>::new(), "{name}: no launch");
                assert_eq!(
                    named_the_hold_first(&ran.output.1),
                    held_first,
                    "{name}: (names the hold, first); stderr:\n{}",
                    ran.output.1
                );
                assert_refused(root, ran.output, ("rigger run", SPEC_REL, &stands), 1);
                assert_eq!(
                    read_run_events(root).len(),
                    events_before,
                    "{name}: a refused run appends nothing"
                );
            }
            BeginsANewRun => {
                let ran = run_beside_a_hold(root, extra, None);
                assert_unrefused(("rigger run", SPEC_REL), &ran.output.1, 0);
                assert_eq!(
                    named_the_hold_first(&ran.output.1),
                    held_first,
                    "{name}: (names the hold, first); stderr:\n{}",
                    ran.output.1
                );
                assert_eq!(
                    (
                        planned(&ran.launched),
                        run_payloads(root, "RunStarted").len(),
                        run_payloads(root, TYPE_RUN_RELEASED).len()
                    ),
                    (true, 2, 1),
                    "{name}: the new run is minted, its mint ends the hold, and it is driven; \
                     stderr:\n{}",
                    ran.output.1
                );
            }
        }
    }
}

/// Spec 105, a run not proved unheld launches nothing: given a `RunHeld` no fold applies, when a
/// plain run adopts the spec's run or would begin a new run on an amended text nobody has spoken on, it
/// fails on the hold it cannot read ahead of any refusal; a `--fresh` run decides its refusal
/// first, so it is refused on that text and fails on the hold ahead of its mint once the text is
/// settled. Each launches nothing and appends nothing. The workflow keeps its `nop`
/// grounder, which a run selects before it reads its hold.
#[test]
fn a_run_not_proved_unheld_fails_on_its_hold_ahead_of_any_refusal_and_any_mint() {
    let unread = "rigger: event store: fold the run's hold: expected ident at line 1 column 2\n";
    // (the row, the spec's text, whether it is settled, the flags, whether the run is refused ahead
    // of the hold it cannot read)
    let rows: [(&str, &str, bool, &[&str], bool); 4] = [
        ("the spec unchanged, adopted", SPEC, false, &[], false),
        (
            "the spec amended, nothing said",
            SPEC_DROPPED,
            false,
            &[],
            false,
        ),
        (
            "--fresh on the amended spec, nothing said",
            SPEC_DROPPED,
            false,
            &["--fresh"],
            true,
        ),
        (
            "--fresh on the amended spec, settled",
            SPEC_DROPPED,
            true,
            &["--fresh"],
            false,
        ),
    ];
    for (name, text, settled, extra, refused) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_spec_project(root, &PERSONAS, SKEPTIC_WORKFLOW, SPEC_REL, SPEC);
        seed_the_specs_run(root);
        seed_a_hold_no_fold_applies(root);
        std::fs::write(root.join(SPEC_REL), text).unwrap();
        if settled {
            settle_spec(root, SPEC_REL);
        }
        let events_before = read_run_events(root).len();

        let BesideAHold {
            output: (out, err, ok),
            launched,
            ..
        } = run_beside_a_hold(root, extra, None);

        assert_eq!(
            (
                ok,
                out.contains("refusing"),
                err.ends_with(unread),
                launched.len(),
                read_run_events(root).len()
            ),
            (false, false, !refused, 0, events_before),
            "{name}: the run fails on stderr alone and appends nothing; \
             stdout:\n{out}\nstderr:\n{err}"
        );
        if refused {
            let stands = refused_new_run(&err, ("rigger run", SPEC_REL), &SEATS);
            assert_eq!(stands, nothing_said(SPEC_REL), "{name}; stderr:\n{err}");
        }
    }
}

/// A run its plan-critique gate stopped on a spec defect (an escalation carrying the stop's
/// reason, spec 112 criterion 5) is terminal for adoption by spec: after an amendment that leaves
/// the criteria equal, a run on the spec begins a new run - refused while nobody has spoken on the
/// amended text, appending nothing - and once that text is settled the run begins it.
#[test]
fn a_run_stopped_on_a_spec_defect_is_never_adopted_by_spec_and_its_new_run_is_gated() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    seed_the_specs_run(root);
    seed_run_events(
        root,
        &[(
            "UnitEscalated",
            r#"{"id":"plan-critique","reason":"amend the spec and relaunch: a defect"}"#,
        )],
    );
    let amended = SPEC.replace("The gadget spins.", "The gadget spins once per call.");
    std::fs::write(root.join(SPEC_REL), amended).unwrap();

    assert_run_refused(root, (SPEC_REL, &[]), SPEC_REL, &nothing_said(SPEC_REL), 1);

    settle_spec(root, SPEC_REL);
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 2));
}

#[test]
fn a_meeting_settles_only_its_own_text_and_none_is_held_on_a_spec_outside_the_repository() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    settle_spec(root, SPEC_REL);

    // DROPPED: the edited text inherits nothing of the meeting on the text before it.
    std::fs::write(root.join(SPEC_REL), SPEC_DROPPED).unwrap();
    assert_refused(
        root,
        run(root, SPEC_REL, &[]),
        ("rigger run", SPEC_REL, &nothing_said(SPEC_REL)),
        0,
    );

    // Reverted: the earlier text is settled still.
    std::fs::write(root.join(SPEC_REL), SPEC).unwrap();
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));

    // No meeting can be held on the same bytes outside the repository: a new run on them is refused,
    // named by the spelling given, with nothing to call.
    let (_elsewhere, outside) = spec_outside_the_repository();
    assert_refused(
        root,
        run(root, &outside, &["--fresh"]),
        ("rigger run", &outside, &Standing::settled()),
        1,
    );
}

/// Each run entry refuses a new run on a spec nobody has spoken on under its own command name: on an
/// empty store, and with `--fresh` beside the spec's existing run, which begins a new run though
/// the run it would otherwise adopt is in the store. The workflow stops at the grounder, so an
/// entry that misses its refusal fails here instead of driving.
#[test]
fn every_cli_run_start_refuses_a_new_run_on_a_spec_nobody_spoke_on_under_its_own_name() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let (_work, path) = stand_in_claude();
    assert_each_run_entry_refuses(root, &path, &[], &nothing_said(SPEC_REL), 0);

    seed_the_specs_run(root);
    assert_each_run_entry_refuses(root, &path, &["--fresh"], &nothing_said(SPEC_REL), 1);
}

/// Given the spec's text settled inside the repository, when each run entry begins a new run on the
/// same bytes outside it, then it refuses under its own name and the spelling given, naming no seat
/// and no command: a meeting is held only on a spec inside the repository.
#[test]
fn every_run_entry_refuses_a_new_run_on_a_spec_outside_the_repository() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    settle_spec(root, SPEC_REL);
    let (_work, path) = stand_in_claude();
    let (_elsewhere, outside) = spec_outside_the_repository();

    assert_each_run_entry_refuses_on(root, (&path, &outside), &[], &Standing::settled(), 0);
}

#[test]
fn a_repoless_project_resolves_its_spec_against_the_project_root() {
    let dir = temp_repoless_project();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let (_work, path) = stand_in_claude();
    let run_repoless = || run_rigger_envs(root, &["run", SPEC_REL], &[("PATH", &path)]);
    assert_refused(
        root,
        run_repoless(),
        ("rigger run", SPEC_REL, &nothing_said(SPEC_REL)),
        0,
    );
    settle_spec(root, SPEC_REL);
    assert_stopped_at_the_grounder(&run_repoless(), "the run on the settled text");
    assert_eq!(run_payloads(root, "RunStarted").len(), 1, "one run minted");
}

#[test]
fn a_workflow_naming_no_critic_begins_each_new_run_with_one_line_saying_so() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, CRITICLESS_WORKFLOW);

    // A new run proceeds with the one line, minting the run; a run adopting it names no
    // critique; each further new run says it again.
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (1, 1));
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
    assert_run_proceeds(root, (SPEC_REL, &["--fresh"]), SPEC_REL, (1, 2));
}

/// Given a workflow naming no critic, when a run begins a new run on a spelling that normalizes to
/// the spec, then its one line names the spec repo-relative, as a refusal would; and when it begins
/// one on a spec outside the repository - which a workflow with a critic would refuse - then the
/// run begins, its one line naming the spelling given.
#[test]
fn a_workflow_naming_no_critic_names_each_spec_as_a_refusal_would_and_begins_one_outside_the_repository(
) {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, CRITICLESS_WORKFLOW);
    assert_run_proceeds(root, ("specs/../specs/7-gadget.md", &[]), SPEC_REL, (1, 1));

    let (_elsewhere, outside) = spec_outside_the_repository();
    assert_run_proceeds(root, (&outside, &["--fresh"]), &outside, (1, 2));
}

/// [`CRITICLESS_WORKFLOW`] naming `doubter` as its critic through `defaults.review.adversary`
/// alone: the plan-critique gate still names no adversary.
const DEFAULTS_CRITIC_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    adversary: \
     doubter\n    adjudicator: arbiter\nstages:\n  plan:\n    agent: planner\n    produces: dag\n  \
     plan-critique:\n    needs: [plan]\n    adjudicator: arbiter\n  implement:\n    needs: \
     [plan-critique]\n    agent: planner\n    strategy: fan-out\n    on_pass: none\n";

/// [`DEFAULTS_CRITIC_WORKFLOW`] with `defaults.review` a list: `doubter` is its adversary step.
const LISTED_CRITIC_WORKFLOW: &str = "defaults:\n  grounder: nop\n  review:\n    steps: \
     [{ adversary: doubter }, { adjudicator: arbiter }]\nstages:\n  plan:\n    agent: planner\n    \
     produces: dag\n  plan-critique:\n    needs: [plan]\n    adjudicator: arbiter\n  \
     implement:\n    needs: [plan-critique]\n    agent: planner\n    strategy: fan-out\n    \
     on_pass: none\n";

const DOUBTER: &str =
    "---\nid: doubter\nmodel: sonnet\ntools: [Read]\nisolation: none\n---\nDoubt it again.\n";

/// [`SPEC`] at another path under the root.
const RENAMED_REL: &str = "specs/7-gadget-renamed.md";

/// `rigger run <spec>` plus `extra` refused a new run on the spec it names `named`, its
/// meeting standing as `stands` ([`assert_refused`]), and appended no event of any type to the run stream.
fn assert_run_refused(
    root: &Path,
    (spec, extra): (&str, &[&str]),
    named: &str,
    stands: &Standing,
    runs_before: usize,
) {
    let events_before = read_run_events(root).len();
    assert_refused(
        root,
        run(root, spec, extra),
        ("rigger run", named, stands),
        runs_before,
    );
    assert_eq!(
        read_run_events(root).len(),
        events_before,
        "a refused run appends nothing to the run stream"
    );
}

/// `rigger run <spec>` plus `extra` got past its run start to the grounder
/// ([`assert_stopped_at_the_grounder`]), refusing nothing and printing its no-critic line naming
/// the spec `named` `no_critic` times ([`assert_unrefused`]), and the run stream then holds `runs`
/// runs.
fn assert_run_proceeds(
    root: &Path,
    (spec, extra): (&str, &[&str]),
    named: &str,
    (no_critic, runs): (usize, usize),
) {
    let output = run(root, spec, extra);
    assert_stopped_at_the_grounder(&output, &format!("the run on {spec} {extra:?}"));
    assert_unrefused(("rigger run", named), &output.1, no_critic);
    assert_eq!(
        run_payloads(root, "RunStarted").len(),
        runs,
        "the run stream holds {runs} runs"
    );
}

/// Given a refusal, when the operator runs each command it prints exactly as printed, then the
/// refusal moves from nothing said to a text its author can close, and the run begins. The refusal
/// names the spec repo-relative under every spelling that normalizes to it, so the commands it
/// prints are the ones a later run start reads; a quote in the spec's name survives the shell.
#[test]
fn an_operator_clears_a_refusal_by_running_the_commands_it_prints_as_printed() {
    let quoted = "specs/7-gadget's.md";
    for spec in [SPEC_REL, quoted] {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
        std::fs::write(root.join(spec), SPEC).unwrap();
        let dotted = format!("./{spec}");
        let absolute = root.join(spec).display().to_string();
        for given in [&dotted, &absolute] {
            let said = run(root, given, &[]).1;
            let stands = refused_new_run(&said, ("rigger run", spec), &SEATS);
            assert_eq!(stands, nothing_said(spec), "{given}; stderr:\n{said}");
        }

        seed_an_open_remark(root, spec);
        let (_out, said, _ok) = run(root, &dotted, &[]);
        assert_eq!(
            refused_new_run(&said, ("rigger run", spec), &SEATS),
            Standing::owing_closable(spec, SPEC, &SEATS),
            "stderr:\n{said}"
        );
        close_as_printed(root, &said);
        assert_run_proceeds(root, (&dotted, &[]), spec, (0, 1));
    }
}

/// Given a record chosen by the options typed with the command, when a seat's words wait for the
/// author, then the call that waits and the refusal both say where the project's record is
/// configured, since `rigger emit` takes no such option; given the project's own record they do not.
#[test]
fn a_record_chosen_by_an_option_is_told_with_the_commands_that_act_on_it() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let stub = tempfile::tempdir().unwrap();
    let path = write_critique_stub(stub.path(), &[ASKS_THE_AUTHOR]);
    let flags: &[&str] = &["--eventstore", "sqlite"];
    for (extra, is_told) in [(&[][..], false), (flags, true)] {
        let args = [&["critique", SPEC_REL], extra].concat();
        let mut call = LiveCall::start(root, &args, &[("PATH", path.as_str())]);
        let waiting = call.waiting("");
        // The call waits for its author, and is ended from outside.
        drop(call);
        let (_out, refused, ok) = run(root, SPEC_REL, extra);
        assert!(!ok, "a new run is refused; stderr:\n{refused}");
        for said in [&waiting, &refused] {
            let told = said.matches("KURRENTDB_CONN").count();
            assert_eq!(told, usize::from(is_told), "{extra:?}:\n{said}");
        }
    }
}

/// ONE CALL SETTLES THE TEXT (spec 232): given a spec no seat has spoken on, a new run on it refused,
/// when one call of `rigger critique` holds the conversation in which the planner asks the skeptic by
/// name, the skeptic answers and both then have nothing to add, then a new run begins on the spec.
#[test]
fn a_new_run_begins_once_one_call_has_held_the_conversation_that_settles_the_text() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    assert_run_refused(root, (SPEC_REL, &[]), SPEC_REL, &nothing_said(SPEC_REL), 0);

    let (asked, answer) = ("skeptic, what spins?", "planner, the gadget.");
    let said = hold_meeting(
        root,
        SPEC_REL,
        &[NOTHING],
        &[
            ("planner", &[asked, NOTHING]),
            ("skeptic", &[NOTHING, answer, NOTHING]),
        ],
    );
    let (turns, stands) = Standing::read(&said, "rigger critique: ", &SEATS);
    assert_eq!(stands, Standing::settled(), "{said}");
    let mut turns: Vec<&str> = turns.lines().collect();
    turns.sort_unstable();
    let nothing = [
        ("planner", NOTHING),
        ("skeptic", NOTHING),
        ("skeptic", NOTHING),
    ];
    let mut held = vec![format!("planner: {asked}"), format!("skeptic: {answer}")];
    held.extend(nothing.map(|(seat, words)| format!("{seat}: {words}")));
    held.sort();
    assert_eq!(turns, held, "the conversation of the one call:\n{said}");
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
}

/// A QUESTION FOR THE AUTHOR (spec 232): given a meeting in which the planner's turn holds a question
/// open for the author and the skeptic has nothing to add, when the room is quiet, then no seat is
/// asked again, the call prints the question and waits, and a new run on the spec is refused while it
/// does; and when the author records a decision at a terminal, then each seat is given it in the session
/// it has, the text is settled in that call, and a new run begins on it.
#[test]
fn a_question_for_the_author_is_no_settled_text_until_the_author_has_decided() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let stub = tempfile::tempdir().unwrap();
    let path = write_critique_stub(stub.path(), &[NOTHING]);
    critique_stub_seat(stub.path(), "planner", &[ASKS_THE_AUTHOR, NOTHING]);
    let args = ["critique", SPEC_REL];
    let mut call = LiveCall::start(root, &args, &[("PATH", path.as_str())]);

    let waiting = call.waiting("");
    let (turns, stands) = Standing::read(&waiting, "rigger critique: ", &SEATS);
    let mut turns: Vec<&str> = turns.lines().collect();
    turns.sort_unstable();
    let asks = format!("planner: {ASKS_THE_AUTHOR}");
    let nothing = |seat: &str| format!("{seat}: {NOTHING}");
    assert_eq!(turns, [asks.clone(), nothing("skeptic")], "one turn a seat");
    let closable = Standing::waiting(SPEC_REL, SPEC, &["planner"]);
    assert_eq!(stands, closable, "{waiting}");
    assert!(
        waiting.lines().any(|line| line == format!("  {asks}")),
        "the question is among what waits for the author:\n{waiting}"
    );
    let owing = Standing::owing_closable(SPEC_REL, SPEC, &["planner"]);
    assert_run_refused(root, (SPEC_REL, &[]), SPEC_REL, &owing, 0);

    let ruling = json!({"id": "answer", "summary": "it is so", "governs": [SPEC_REL]});
    emit_decision(root, &ruling);
    let (out, err, ok) = call.ended();
    assert!(ok, "the call exits 0; stderr:\n{err}");
    let after = out.strip_prefix(&*waiting);
    let after = after.expect("the call goes on from what it printed");
    let (turns, stands) = Standing::read(after, "rigger critique: ", &SEATS);
    assert_eq!(stands, Standing::settled(), "{after}");
    let mut turns: Vec<&str> = turns.lines().collect();
    turns.sort_unstable();
    assert_eq!(
        turns,
        [nothing("planner"), nothing("skeptic")],
        "each seat is given the decision, and has nothing to add"
    );
    assert_eq!(
        critique_stub_spawns(stub.path()),
        SEATS.len(),
        "each in the session it had"
    );
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
}

/// DROPPED, a renamed spec (spec 229): a meeting is of the spec at its path, so the same bytes at a
/// new path start a meeting with nothing said, whatever was settled or closed at the old one.
#[test]
fn a_renamed_spec_starts_a_meeting_with_nothing_said() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    settle_spec(root, SPEC_REL);

    std::fs::rename(root.join(SPEC_REL), root.join(RENAMED_REL)).unwrap();
    let stands = nothing_said(RENAMED_REL);
    assert_run_refused(root, (RENAMED_REL, &[]), RENAMED_REL, &stands, 0);

    settle_spec(root, RENAMED_REL);
    assert_run_proceeds(root, (RENAMED_REL, &[]), RENAMED_REL, (0, 1));
    assert_eq!(
        run_payloads(root, "RunStarted")[0]["spec"],
        RENAMED_REL,
        "the run is on the renamed spec"
    );
}

/// THE SEATS ARE THE WORKFLOW'S NOW (spec 229): under a workflow that drops its critic a new run
/// proceeds with the one line whatever the meeting; naming another critic, through either form of
/// `defaults.review`, seats a persona that has not spoken, so a text settled or closed without it is
/// neither, a close recorded before it spoke not counting, and once it has spoken the same close
/// command, run as printed again, counts; and naming the first critic again reads the text as
/// settled still. The critic is the main checkout's workflow's: each rewrite is made and committed
/// there alone, while the item's tree keeps the criticless workflow the first start cut it with, so
/// a start that took its critic from the tree would refuse none of them.
#[test]
fn each_new_run_reads_the_meeting_with_the_seats_the_workflow_names_now() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    let personas = [PERSONAS[0], PERSONAS[1], PERSONAS[2], ("doubter", DOUBTER)];
    write_project(root, &personas, SKEPTIC_WORKFLOW);

    write_workflow_stopping(root, &personas, CRITICLESS_WORKFLOW);
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (1, 1));

    let fresh: (&str, &[&str]) = (SPEC_REL, &["--fresh"]);
    write_workflow_stopping(root, &personas, SKEPTIC_WORKFLOW);
    seed_an_open_remark(root, SPEC_REL);
    close_as_printed(root, &run(root, SPEC_REL, fresh.1).1);
    assert_run_proceeds(root, fresh, SPEC_REL, (0, 2));

    for workflow in [DEFAULTS_CRITIC_WORKFLOW, LISTED_CRITIC_WORKFLOW] {
        write_workflow_stopping(root, &personas, workflow);
        let stands = Standing::owing(SPEC_REL, &["doubter", "planner"]);
        let stands = stands.after_an_early_close(&["doubter"]);
        assert_run_refused(root, fresh, SPEC_REL, &stands, 2);
    }
    let remarks = [("doubter", 0, REMARK), ("planner", 1, REMARK)];
    seed_turns(root, SPEC_REL, &["doubter", "planner"], &remarks);
    close_as_printed(root, &run(root, SPEC_REL, fresh.1).1);
    assert_run_proceeds(root, fresh, SPEC_REL, (0, 3));

    write_workflow_stopping(root, &personas, SKEPTIC_WORKFLOW);
    assert_run_proceeds(root, fresh, SPEC_REL, (0, 4));
}

/// The mint decision: a spec returned to after a later run on other criteria begins a
/// new run - the earlier run on its criteria is never adopted past the later one - so it needs its
/// text settled.
#[test]
fn a_spec_returned_to_after_a_later_run_on_other_criteria_needs_its_text_settled() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    seed_the_specs_run(root);
    let later = json!({"run": "r-other", "criteria": ["another spec's criterion"],
                       "spec": "specs/8-other.md"})
    .to_string();
    seed_run_events(root, &[("RunStarted", later.as_str())]);
    assert_run_refused(root, (SPEC_REL, &[]), SPEC_REL, &nothing_said(SPEC_REL), 2);
    settle_spec(root, SPEC_REL);
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 3));
}

/// A clone's own run of the spec is adopted whatever another has started since (spec 215): given
/// this clone's run of the spec and, after it on the record, another clone's on other criteria,
/// when this clone runs the spec, then it adopts its own run, which needs no meeting.
#[test]
fn a_clone_adopts_its_own_run_of_the_spec_past_a_later_run_of_another_clone() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let ((clone, _), host) = (clone_at(root), this_host());
    let runs = [
        (
            json!({"run": "r-spec", "criteria": rigger::spec::extract_criteria(SPEC),
                   "spec": SPEC_REL}),
            ["r-spec", &clone, &host, "engine"],
        ),
        (
            json!({"run": "r-other", "criteria": ["another spec's criterion"],
                   "spec": "specs/8-other.md"}),
            ["r-other", "/work/b", "host-b", "console"],
        ),
    ];
    for (body, whose) in runs {
        let start = Event::new("RunStarted", body.to_string().into_bytes());
        seed_on_the_run(root, stamped(start, whose));
    }
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 2));
}

/// Existing data, an item holding another copy of the spec. One of another text refuses the start
/// though the desk's text is settled (spec 313), and no run begins. Once the item's copy is that
/// text, in bytes no meeting was held on (its lines end in CRLF), the meeting is read on the bytes
/// the run reads at the desk, so the run begins though the anchor puts the other copy in the
/// item's tree; the desk keeps its copy, so the next start reads the settled bytes again, adopts
/// that run and is refused nothing.
#[test]
fn a_run_branch_holding_another_copy_of_the_spec_cannot_change_the_settled_bytes() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    commit_definitions(root);
    let home = git_out(root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    git_ok(root, &["add", SPEC_REL]);
    git_ok(root, &["commit", "-q", "-m", "the spec"]);
    let item = "rigger/item/7-gadget";
    git_ok(root, &["branch", item]);
    let commit_on_the_item = |text: &str| {
        git_ok(root, &["checkout", "-q", item]);
        std::fs::write(root.join(SPEC_REL), text).unwrap();
        git_ok(root, &["commit", "-q", "-am", "the item's copy"]);
        git_ok(root, &["checkout", "-q", &home]);
    };
    settle_spec(root, SPEC_REL);

    commit_on_the_item(SPEC_DROPPED);
    let (out, err, ok) = run(root, SPEC_REL, &[]);
    let refusal = format!(
        "rigger: rigger run: refusing to start: the copy of {SPEC_REL} committed on the item \
         {item} at {} is not the text this start was given",
        git_out(root, &["rev-parse", item])
    );
    assert_eq!(
        (
            ok,
            err.lines()
                .last()
                .map(|line| line.starts_with(refusal.as_str())),
            run_payloads(root, "RunStarted").len(),
        ),
        (false, Some(true), 0),
        "a start on an item of another text is refused and begins no run; stdout:\n{out}\n\
         stderr:\n{err}"
    );

    let other_bytes = SPEC.replace('\n', "\r\n");
    commit_on_the_item(&other_bytes);
    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
    let tree = common::fixtures::item_tree(root, &common::default_scratch_root(root), item);
    assert_eq!(
        (
            git_out(root, &["rev-parse", "--abbrev-ref", "HEAD"]),
            git_out(&tree, &["rev-parse", "--abbrev-ref", "HEAD"]),
        ),
        (home.clone(), item.to_string()),
        "the run anchored the item in its tree, the desk on its branch"
    );
    assert_eq!(
        (
            std::fs::read_to_string(root.join(SPEC_REL)).unwrap(),
            std::fs::read_to_string(tree.join(SPEC_REL)).unwrap(),
        ),
        (SPEC.to_string(), other_bytes),
        "the anchor put the item's copy in its tree, the desk's copy as it was"
    );
    assert_eq!(
        run_payloads(root, "RunStarted")[0]["criteria"],
        json!(rigger::spec::extract_criteria(SPEC)),
        "the run is on the settled bytes' criteria"
    );

    assert_run_proceeds(root, (SPEC_REL, &[]), SPEC_REL, (0, 1));
}

/// The run entry `(args, command)` plus `extra` in `root`, with `path` as its `PATH`, got past its
/// run start and stopped at the rejected grounder ([`stopping_at_the_grounder`]): it refused
/// nothing, printed the no-critic line naming itself `no_critic` times and no other, and left the
/// run stream holding `runs` runs, the latest on the spec.
fn assert_past_the_run_start(
    root: &Path,
    path: &str,
    (args, command): (&[&str], &str),
    extra: &[&str],
    (no_critic, runs): (usize, usize),
) {
    let output = run_entry(root, path, args, extra);
    assert_stopped_at_the_grounder(&output, &format!("{command} {extra:?}"));
    assert_unrefused((command, SPEC_REL), &output.1, no_critic);
    let started = run_payloads(root, "RunStarted");
    assert_eq!(
        (started.len(), &started[started.len() - 1]["spec"]),
        (runs, &json!(SPEC_REL)),
        "{command} {extra:?} leaves {runs} run(s), the latest on the spec"
    );
}

/// Given a workflow naming no critic, when each run entry begins a new run on a spec that has no
/// critique, then it proceeds - minting the run - after one line on stderr naming its own command;
/// and when it adopts that run, it proceeds naming no critique.
#[test]
fn every_run_entry_under_a_criticless_workflow_names_each_new_run_it_begins_and_no_adopted_one() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, CRITICLESS_WORKFLOW);
    let (_work, path) = stand_in_claude();
    for (minted, entry) in (1..).zip(RUN_ENTRIES) {
        assert_past_the_run_start(root, &path, entry, &["--fresh"], (1, minted));
        assert_past_the_run_start(root, &path, entry, &[], (0, minted));
    }
}

/// Given a workflow naming a critic, when each run entry adopts the spec's existing run, then it
/// proceeds though nobody has spoken on the spec's text; when it begins a new run with `--fresh`,
/// then it reads the meeting on the text it loaded: refused while seats owe a turn, and proceeding
/// to mint once the text is settled.
#[test]
fn every_run_entry_adopts_the_specs_run_whatever_its_meeting_and_begins_one_only_on_a_settled_text()
{
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    write_project(root, &PERSONAS, SKEPTIC_WORKFLOW);
    let (_work, path) = stand_in_claude();
    seed_the_specs_run(root);
    for entry in RUN_ENTRIES {
        assert_past_the_run_start(root, &path, entry, &[], (0, 1));
    }

    seed_an_open_remark(root, SPEC_REL);
    let owing = Standing::owing_closable(SPEC_REL, SPEC, &SEATS);
    assert_each_run_entry_refuses(root, &path, &["--fresh"], &owing, 1);

    settle_spec(root, SPEC_REL);
    for (minted, entry) in (2..).zip(RUN_ENTRIES) {
        assert_past_the_run_start(root, &path, entry, &["--fresh"], (0, minted));
    }
}
