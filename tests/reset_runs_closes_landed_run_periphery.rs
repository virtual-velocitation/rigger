//! Integration tests for `rigger reset --runs` closing a run whose driver is dead and whose
//! remaining work is already landed on its run's item.
//!
//! The problem: a run is done only when every unit folds to `UnitIntegrated`, and only the
//! conductor mints that event (`rigger emit` refuses it). A unit the operator lands by hand - its
//! branch merged onto its run's item while no driver of its clone is alive - therefore never receives its terminal
//! event, so `rigger status` reports the run as still working forever and every later verb treats
//! it as the active run. `reset --runs` records the missing `UnitIntegrated` for exactly such a
//! unit: its branch carries work of its own, that work is an ancestor of the run's item, every
//! spawn of the run has ended on a real result (a relaunched driver resumes an unanswered spawn and
//! re-parks one answered only by its liveness fault, whatever its marker says; a dead run's
//! hung spawn is named with its `rigger result` remedy), and nothing is driving the run - no
//! `rigger run` holds the step lock, no in-flight spawn's liveness marker is younger than its
//! wall-clock bound, and no DRIVER registration of this clone's for the store is younger than the idle
//! window (spec 101's liveness; what another clone's driver holds back is
//! `tests/named_record_periphery.rs`'s). A courier's (`emit`, `result`, `progress`)
//! discovery refresh of the registry is not a driver's: the operator's own courier seconds before
//! the reset never keeps a hand-landed unit open.
//!
//! After the close, the same reset reaps the project's items (spec 163). It deletes an item whose
//! last run is done and landed, on the base that run recorded or by a landing recorded by hand that
//! the item gained no commit after (spec 311), together with its tree, under whatever scratch
//! root that run kept it (spec 224), but only when nothing drives a run and the store's owning
//! root is its repository's main checkout. It keeps every other item and names each one. Where it judges, it then names each `rigger-item-` directory
//! under the scratch root that no item names (spec 169), removing an empty one git lists no tree
//! at and leaving every other. Before the items it removes each leftover review tree with its
//! branch, wherever the store lies in the repository, and names each that stays (spec 312).
//!
//! These drive the COMPILED binary against a real git repo and `.rigger/events.db`, because the
//! observable contract is the log the operator's next `rigger status` folds, and the branches and
//! trees git then lists.

use crate::common;

use common::cli::{
    clone_at, configure_workdir, hold_step_lock, init_event_log, liveness_fault_body, plant_marker,
    read_run_events, real_result_body, rigger_file, run_rigger_envs, run_rigger_ok,
    run_rigger_without, seed_on_the_run, seed_run_events, stamps, this_host, with_run_store,
};
use common::fixtures::{
    closed_unit_line, git_answer, git_ok, git_ok_at, git_ok_long_ago, git_ok_with_identity,
    git_out, item_deleted_line, item_kept_line, item_run, landed_by_hand, linked_worktree,
    no_commit_is_the_item, physical, registry_entries, review_tree_named, seed_registry, stamped,
    temp_git_project_with_commit, unnamed_dir_kept_line, unnamed_dir_removed_line,
    unreadable_archive, waiting_shell, OwnedChild, GIT_LISTS_A_TREE, HOLDS_LATER_COMMITS,
    NOT_A_DATABASE, NOT_A_DATABASE_BYTES, STEP_LOCK_REASON,
};
use rigger::eventstore::{Event, ExpectedRevision};
use rigger::registry::{self, Writer};
use std::path::Path;

/// The run's history up to the hand landing: unit `a` integrated by the conductor, then the
/// `checkin` unit started and failed an attempt before its driver died.
const DEAD_RUN: &[(&str, &str)] = &[
    ("RunStarted", r#"{"run":"r1","criteria":["crit"]}"#),
    ("UnitStarted", r#"{"id":"a","branch":"rigger/u/a"}"#),
    ("UnitIntegrated", r#"{"id":"a","commit":"deadbeef"}"#),
    (
        "UnitStarted",
        r#"{"id":"checkin","branch":"rigger/u/checkin","needs":["a"]}"#,
    ),
    ("UnitFailed", r#"{"id":"checkin","attempts":1}"#),
];

/// A run abandoned before [`DEAD_RUN`] started: its unit `zombie`'s spawn was requested and never
/// answered.
const PRIOR_RUN: &[(&str, &str)] = &[
    ("RunStarted", r#"{"run":"r0","criteria":["an older spec"]}"#),
    (
        "UnitStarted",
        r#"{"id":"zombie","branch":"rigger/u/zombie"}"#,
    ),
    (
        "SpawnRequested",
        r#"{"id":"zombie/implementer#0","unit":"zombie","stage":"implement","prompt":"stale","max_wall_clock":300}"#,
    ),
];

/// The spawn [`IN_FLIGHT_SPAWN`] requests.
const SPAWN_ID: &str = "checkin/implementer#1";

/// A spawn requested for `checkin` with a 300 s wall-clock bound and no result yet: it awaits
/// its result, so the run stays open whatever its worker's liveness marker says.
const IN_FLIGHT_SPAWN: (&str, &str) = (
    "SpawnRequested",
    r#"{"id":"checkin/implementer#1","unit":"checkin","stage":"implement","prompt":"go","max_wall_clock":300}"#,
);

/// The item of [`DEAD_RUN`], whose `RunStarted` names no spec.
const PROJECT_ITEM: &str = "rigger/item/-no-spec";

/// A git project checked out on [`PROJECT_ITEM`] with a `rigger/u/checkin` unit branch cut from
/// it; `commit_work` adds one commit of the unit's own, and `land` (only meaningful with it)
/// fast-forwards the item onto the unit's tip - the operator's hand landing.
fn project(commit_work: bool, land: bool) -> tempfile::TempDir {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    git_ok(root, &["checkout", "-q", "-b", PROJECT_ITEM]);
    git_ok(root, &["branch", "rigger/u/checkin"]);
    if commit_work {
        git_ok(root, &["checkout", "-q", "rigger/u/checkin"]);
        std::fs::write(root.join("work.rs"), "fn work() {}\n").unwrap();
        git_ok(root, &["add", "work.rs"]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "checkin work"]);
        git_ok(root, &["checkout", "-q", PROJECT_ITEM]);
    }
    if land {
        git_ok(root, &["merge", "-q", "--ff-only", "rigger/u/checkin"]);
    }
    init_event_log(root);
    dir
}

/// What stands around the run while `reset --runs` reads its liveness - the three signals spec
/// 101 defines a live run by, each quiet unless a case sets it.
struct Around<'a> {
    /// The scratch root the reset reads, when the case makes it and reads it again after the
    /// reset (`None`: one made for the reset and dropped with it).
    scratch: Option<&'a Path>,
    /// The in-flight spawn's liveness marker, touched this many seconds ago (`None`: no marker).
    marker_secs_ago: Option<u64>,
    /// A `rigger run` holds the step lock for the whole reset.
    step_lock: bool,
    /// The reset runs in a gate, whose store fence is this directory (`None`: no gate).
    fence: Option<&'a Path>,
    /// A DRIVER's registration for this store last heartbeat this many ms ago (`None`: no entry).
    heartbeat_ms_ago: Option<u64>,
    /// The operator's own courier (`rigger emit`) re-stamps this store's registry entry seconds
    /// before the reset, in the same registry the reset reads.
    courier: bool,
    /// The item [`ITEM`] of [`ITEM_SPEC`], cut at the store's HEAD and checked out at its tree
    /// under the scratch root the reset reads, and the run that recorded the spec and a base
    /// (`None`: no item).
    item: Option<ItemRun>,
}

/// The item every item case stands up.
const ITEM: &str = "rigger/item/x";

/// The spec whose item is [`ITEM`].
const ITEM_SPEC: &str = "specs/x.md";

/// A run of another spec started after the item's, its one unit never landed: the log's last run,
/// which names no item a case stands up.
const LATER_RUN: &[(&str, &str)] = &[
    ("RunStarted", r#"{"run":"r2","spec":"specs/y.md"}"#),
    ("UnitStarted", r#"{"id":"u2","agent":"worker"}"#),
];

/// The run [`Around::item`] records for [`ITEM_SPEC`]: started on `base`, its one unit
/// integrated when `done`.
#[derive(Clone, Copy)]
struct ItemRun {
    base: &'static str,
    done: bool,
}

/// No signal at all: nothing is driving the run. Each case sets the one signal it stands up over
/// this.
const QUIET: Around<'static> = Around {
    scratch: None,
    marker_secs_ago: None,
    step_lock: false,
    fence: None,
    heartbeat_ms_ago: None,
    courier: false,
    item: None,
};

/// Stands up the signals `around` names, its item's run first so `events` follow that run,
/// seeds `events` into `root`, runs `rigger reset --runs` over the scratch root `around` names
/// or else one of its own, and returns the run events before and after the reset, and what the
/// reset printed.
fn reset_runs_over(
    root: &Path,
    events: &[(&str, &str)],
    around: Around<'_>,
) -> (Vec<String>, Vec<String>, String) {
    let scratch = tempfile::tempdir().unwrap();
    let scratch_root = around.scratch.unwrap_or(scratch.path()).to_str().unwrap();
    if let Some(item) = around.item {
        stand_up_item(root, scratch_root, item);
    }
    seed_run_events(root, events);
    if let Some(age) = around.marker_secs_ago {
        plant_marker(
            &rigger::liveness::marker_path(scratch_root, "r1", SPAWN_ID).unwrap(),
            age,
        );
    }
    let driver_heartbeat_ms = around.heartbeat_ms_ago.map(|ago| registry::now_ms() - ago);
    let state = driver_heartbeat_ms
        .map(|hb| {
            let toplevel = git_out(root, &["rev-parse", "--show-toplevel"]);
            seed_registry("proj", &toplevel, hb, Writer::Driver).0
        })
        .unwrap_or_else(|| tempfile::tempdir().expect("a test-private XDG_STATE_HOME"));
    let state_home = state.path().to_str().unwrap();
    if around.courier {
        courier_emits(root, state_home, driver_heartbeat_ms);
    }
    let mut envs = vec![
        ("RIGGER_TMPDIR", scratch_root),
        ("XDG_STATE_HOME", state_home),
    ];
    envs.extend((around.fence).map(|dir| (rigger::gate::STORE_FENCE_ENV, dir.to_str().unwrap())));
    let before = run_log(root);
    let lock = around.step_lock.then(|| hold_step_lock(root));
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    drop(lock);
    assert!(ok, "rigger reset --runs must exit 0; stderr:\n{err}");
    (before, run_log(root), out)
}

/// Cuts [`ITEM`] at `root`'s HEAD, checks it out at its tree under `scratch_root` ([`cut_item`]) and
/// records `item`'s run of [`ITEM_SPEC`] in `root`'s store, its base stamped as the conductor stamps
/// it.
fn stand_up_item(root: &Path, scratch_root: &str, item: ItemRun) {
    cut_item(root, scratch_root);
    let run = item_run("r1", ITEM_SPEC, item.base, item.done);
    with_run_store(root, |store| {
        store
            .append(rigger::conductor::STREAM, ExpectedRevision::Any, &run)
            .unwrap()
    });
}

/// Cuts [`ITEM`] at `root`'s HEAD, long ago, and checks it out at its tree under `scratch_root`, named
/// for the main checkout of `root`'s repository, as the reap names it.
fn cut_item(root: &Path, scratch_root: &str) {
    let common = git_out(
        root,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    );
    let desk = physical(Path::new(&common).parent().unwrap());
    let tree = format!(
        "{scratch_root}/{}",
        rigger::spawn::item_tree_name(&desk, ITEM)
    );
    git_ok_long_ago(root, &["branch", ITEM]);
    git_ok(root, &["worktree", "add", "-q", &tree, ITEM]);
}

/// Whether `root`'s repository still has [`ITEM`], and still has a tree checked out on it.
fn item_and_tree(root: &Path) -> (bool, bool) {
    let item = git_answer(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            "refs/heads/rigger/item/x",
        ],
    );
    let trees = git_out(root, &["worktree", "list", "--porcelain"]);
    (
        item.is_some(),
        trees
            .lines()
            .any(|line| line == "branch refs/heads/rigger/item/x"),
    )
}

/// The reap's lines in `out`, what `reset --runs` printed, in order: each of the reset's messages
/// whole, git's words over several lines included, but for the four of the reset's other steps
/// this file's rows make it print - the close's `closed unit` line, the episode move's `moved`
/// line, the vacuum's `the log file holds` line and the graph prune's line - so any other message,
/// the reap's or another step's, is kept, and a reap meant to say nothing reads as no line only
/// when nothing else is said.
fn reap_lines(out: &str) -> Vec<String> {
    let others_say = ["closed unit ", "moved ", "the log file holds ", "pruned "];
    out.split("reset --runs: ")
        .map(|says| says.trim_end_matches('\n'))
        .filter(|says| !says.is_empty() && !others_say.iter().any(|other| says.starts_with(other)))
        .map(str::to_string)
        .collect()
}

/// The operator's own courier seconds before the reset: `rigger emit` against `root`'s store
/// re-stamps its one entry in the registry under `state_home`, the registry the reset then reads,
/// as discovery, carrying forward the stamp of the driver that registered it
/// (`driver_heartbeat_ms`, `None` when none did) and never erasing it.
fn courier_emits(root: &Path, state_home: &str, driver_heartbeat_ms: Option<u64>) {
    let emit = [
        "emit",
        "DecisionMade",
        r#"{"id":"d-hand-landing","summary":"checkin landed by hand"}"#,
    ];
    let (_out, err, ok) = run_rigger_envs(root, &emit, &[("XDG_STATE_HOME", state_home)]);
    assert!(ok, "rigger emit must succeed; stderr: {err}");
    let entries = registry_entries(Path::new(state_home));
    assert_eq!(
        entries.len(),
        1,
        "the courier re-stamped this store's one entry in the registry the reset reads"
    );
    assert_eq!(
        entries[0].1.writer,
        Writer::Courier {
            driver_heartbeat_ms
        },
        "the courier's re-stamp carries the registered driver's stamp forward"
    );
}

/// Every event of `root`'s run stream, oldest first, as `<type> <body>`.
fn run_log(root: &Path) -> Vec<String> {
    read_run_events(root)
        .into_iter()
        .map(|e| format!("{} {}", e.type_, String::from_utf8_lossy(&e.data)))
        .collect()
}

/// Asserts `after` still holds every event of `before`, in order, as its prefix - the reset
/// rewrites nothing, and deletes nothing beyond the earlier runs' episodes its move takes, which
/// `before` leaves out.
fn assert_prefix_kept(before: &[String], after: &[String]) {
    assert_eq!(
        &after[..before.len()],
        before,
        "reset --runs must keep every event of the log its episode move does not take, unaltered"
    );
}

/// The close's lines in `out`, what `reset --runs` printed: one per unit it closed or left open.
fn close_lines(out: &str) -> Vec<&str> {
    out.lines()
        .filter(|line| {
            line.starts_with("reset --runs: closed unit ")
                || line.starts_with("reset --runs: left unit ")
        })
        .collect()
}

/// Asserts the reset over `root` recorded exactly one terminal event after `before`: the landed
/// `checkin` unit's `UnitIntegrated`, naming its landed tip and the operator, and said so in `out`
/// in one line naming `item`.
fn assert_checkin_closed(root: &Path, before: &[String], after: &[String], out: &str, item: &str) {
    let tip = git_out(root, &["rev-parse", "rigger/u/checkin"]);
    assert_eq!(
        close_lines(out),
        vec![closed_unit_line("checkin", &tip, item)],
        "the close names the unit, its tip and the item it landed on; stdout:\n{out}"
    );
    assert_prefix_kept(before, after);
    assert_eq!(
        after.len(),
        before.len() + 1,
        "exactly one terminal event is recorded; got {after:#?}"
    );
    let closed = after.last().unwrap();
    assert!(
        closed.starts_with("UnitIntegrated ")
            && closed.contains(r#""id":"checkin""#)
            && closed.contains(&tip)
            && closed.contains(r#""by":"operator""#),
        "the landed unit's terminal event names it, its landed tip and the operator; got {closed}"
    );
}

#[test]
fn reset_runs_closes_a_dead_run_whose_checkin_is_landed_on_its_item() {
    let dir = project(true, true);
    let root = dir.path();
    let (before, after, out) = reset_runs_over(root, DEAD_RUN, QUIET);
    assert_checkin_closed(root, &before, &after, &out, PROJECT_ITEM);
    assert_eq!(
        run_rigger_ok(root, &["status", "--line"]).trim(),
        "- . 2/2 units . done"
    );
}

/// A RESET CLOSES ITS OWN CLONE'S UNITS AND SAYS WHOSE THEY ARE (spec 215): given the dead run of the
/// clone the reset runs in, alone on the record or its records interleaved with a newer run of
/// another clone whose units have the same names, when its landed unit is closed, then one record
/// closes it, naming this clone's run, its path and host and the orchestrator at the terminal.
#[test]
fn a_reset_closes_the_unit_of_its_own_clones_run_and_says_whose_it_is() {
    const OF_ANOTHER: [&str; 4] = ["r2", "/work/b", "host-b", "console"];
    for beside_another in [false, true] {
        let dir = project(true, true);
        let root = dir.path();
        let ((clone, directory), host) = (clone_at(root), this_host());
        let ours = ["r1", &clone, &host, "engine"];
        for (type_, body) in DEAD_RUN {
            let event = |body: String| Event::new(*type_, body.into_bytes());
            seed_on_the_run(root, stamped(event(body.to_string()), ours));
            if beside_another {
                let theirs = event(body.replace("r1", "r2"));
                seed_on_the_run(root, stamped(theirs, OF_ANOTHER));
            }
        }
        let scratch = tempfile::tempdir().unwrap();
        let envs = [("RIGGER_TMPDIR", scratch.path().to_str().unwrap())];
        let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
        assert!(ok, "beside another: {beside_another}; stderr:\n{err}");
        let tip = git_out(root, &["rev-parse", "rigger/u/checkin"]);
        assert_eq!(
            close_lines(&out),
            [closed_unit_line("checkin", &tip, PROJECT_ITEM)],
            "beside another: {beside_another}"
        );
        let events = read_run_events(root);
        let by_the_operator = |e: &&Event| {
            let body: serde_json::Value = serde_json::from_slice(&e.data).unwrap();
            e.type_ == "UnitIntegrated" && body["by"] == "operator"
        };
        let closed: Vec<_> = events.iter().filter(by_the_operator).map(stamps).collect();
        assert_eq!(
            closed,
            [["r1", &clone, &host, &directory].map(Some)],
            "beside another: {beside_another}"
        );
    }
}

/// Asserts `reset --runs` over [`DEAD_RUN`], with `around` standing, closes the landed
/// `checkin` unit.
fn assert_dead_run_closed(around: Around<'_>) {
    let dir = project(true, true);
    let root = dir.path();
    let (before, after, out) = reset_runs_over(root, DEAD_RUN, around);
    assert_checkin_closed(root, &before, &after, &out, PROJECT_ITEM);
}

rigger::test_cases! {
    /// A registry entry whose heartbeat is a minute past the idle window is what a dead driver's
    /// registration leaves behind: nothing is driving the run, so the landed unit is closed.
    reset_runs_closes_a_dead_run_whose_registry_heartbeat_outlived_the_idle_window:
        assert_dead_run_closed(Around {
            heartbeat_ms_ago: Some(registry::DEFAULT_IDLE_MS + 60_000),
            ..QUIET
        });
    /// A courier's registry refresh is discovery, never a driver: the operator's `rigger emit`
    /// seconds before the reset leaves the landed unit closable.
    reset_runs_closes_a_landed_unit_seconds_after_a_courier_refreshed_the_registry:
        assert_dead_run_closed(Around {
            courier: true,
            ..QUIET
        });
    /// The recorded shape: the driver died, the operator landed the unit by hand and ran a
    /// courier, then reset - the dead driver's stamp stays dead under the courier's re-stamp.
    reset_runs_closes_a_landed_unit_when_a_courier_follows_a_stale_driver_registration:
        assert_dead_run_closed(Around {
            heartbeat_ms_ago: Some(registry::DEFAULT_IDLE_MS + 60_000),
            courier: true,
            ..QUIET
        });
}

/// The negative space of the rule: each case must leave the log exactly as it was. Returns what
/// the reset printed and the unit branch's tip.
fn assert_left_open(
    commit_work: bool,
    land: bool,
    extra: &[(&str, &str)],
    around: Around<'_>,
    why: &str,
) -> (String, String) {
    let dir = project(commit_work, land);
    let root = dir.path();
    let events: Vec<(&str, &str)> = DEAD_RUN.iter().chain(extra).copied().collect();
    let (before, after, out) = reset_runs_over(root, &events, around);
    assert_eq!(after, before, "{why}: the log must be untouched");
    assert_eq!(
        run_rigger_ok(root, &["status", "--line"]).trim(),
        "checkin . 1/2 units . working",
        "{why}: the run must stay open"
    );
    (out, git_out(root, &["rev-parse", "rigger/u/checkin"]))
}

rigger::test_cases! {
    /// A live driver (an in-flight spawn, answered only by the step's liveness fault, whose
    /// resumed worker touched its marker just now) owns the run: even a landed branch is not the
    /// operator's to close.
    reset_runs_leaves_a_live_run_untouched_even_when_its_branch_is_landed: {
        let fault = liveness_fault_body(SPAWN_ID);
        assert_left_open(
            true,
            true,
            &[IN_FLIGHT_SPAWN, ("SpawnResult", &fault)],
            Around {
                marker_secs_ago: Some(0),
                ..QUIET
            },
            "a live run",
        );
    };
    /// A `rigger run` holding the step lock is driving the run: a landed branch stays open.
    reset_runs_leaves_a_landed_run_open_while_the_step_lock_is_held: assert_left_open(
        true,
        true,
        &[],
        Around {
            step_lock: true,
            ..QUIET
        },
        "a held step lock",
    );
    /// A registry heartbeat a minute inside the idle window is a live driver elsewhere on this
    /// machine: a landed branch stays open.
    reset_runs_leaves_a_landed_run_open_while_its_registry_heartbeat_is_inside_the_idle_window:
        assert_left_open(
            true,
            true,
            &[],
            Around {
                heartbeat_ms_ago: Some(registry::DEFAULT_IDLE_MS - 60_000),
                ..QUIET
            },
            "a heartbeat inside the idle window",
        );
    /// A driver registration inside the idle window owns the run even after a courier re-stamps
    /// its entry: the courier carries the driver's stamp, so a landed branch stays open.
    reset_runs_leaves_a_landed_unit_open_while_a_driver_registration_is_live_under_a_courier_refresh:
        assert_left_open(
            true,
            true,
            &[],
            Around {
                heartbeat_ms_ago: Some(registry::DEFAULT_IDLE_MS - 60_000),
                courier: true,
                ..QUIET
            },
            "a live driver registration under a courier's refresh",
        );
    /// Work that never reached the run's item is not landed.
    reset_runs_leaves_a_dead_run_open_while_its_work_is_not_on_its_item: assert_left_open(
        true,
        false,
        &[],
        QUIET,
        "unlanded work",
    );
    /// A unit branch that never moved off its creation point carries no work: its tip is
    /// trivially an ancestor of the run's item, yet nothing was landed.
    reset_runs_leaves_a_dead_run_open_when_its_unit_branch_carries_no_work: assert_left_open(
        false,
        false,
        &[],
        QUIET,
        "a workless branch",
    );
}

/// The close reads a unit's landing on the current run's item alone: a unit landed on another
/// branch, and not on the item, stays open, and so does every unit of a run whose item does not
/// exist and one whose landing a tag of the item's name alone holds. No line names any of them.
#[test]
fn reset_runs_leaves_a_unit_open_that_did_not_land_on_its_runs_item() {
    const LAND: &[&str] = &["merge", "-q", "--ff-only", "rigger/u/checkin"];
    // (row, the git commands that put the unit's work anywhere but on the item)
    let rows: [(&str, &[&[&str]]); 3] = [
        (
            "landed on another branch",
            &[&["checkout", "-q", "-b", "rigger-run"], LAND],
        ),
        (
            "a run whose item does not exist",
            &[&["branch", "-m", "rigger-run"], LAND],
        ),
        (
            "a tag of the item's name at the unit's tip",
            &[&["tag", PROJECT_ITEM, "rigger/u/checkin"]],
        ),
    ];
    for (row, stand_up) in rows {
        let dir = project(true, false);
        let root = dir.path();
        for command in stand_up {
            git_ok(root, command);
        }
        let (before, after, out) = reset_runs_over(root, DEAD_RUN, QUIET);
        assert_eq!(
            (after, out.contains("checkin")),
            (before, false),
            "{row}; stdout:\n{out}"
        );
    }
}

// ---------------------------------------------------------------------------------------
// A spawn that awaits its result keeps the run open, whatever its marker says
// ---------------------------------------------------------------------------------------

/// A driver that died mid-spawn leaves the spawn unanswered, and a relaunched driver resumes
/// every unanswered spawn of the run, so closing its unit would hand that driver a spawn of an
/// integrated unit. Whether its worker never touched a marker or the marker outlived the spawn's
/// 300 s bound, the landed unit stays open until the spawn's result is recorded.
#[test]
fn reset_runs_leaves_a_landed_run_open_while_a_spawn_awaits_its_result() {
    for (marker_secs_ago, why) in [
        (None, "an unanswered spawn with no marker"),
        (
            Some(301),
            "an unanswered spawn whose marker outlived its bound",
        ),
    ] {
        let (out, _) = assert_left_open(
            true,
            true,
            &[IN_FLIGHT_SPAWN],
            Around {
                marker_secs_ago,
                ..QUIET
            },
            why,
        );
        assert!(
            !out.contains("left unit"),
            "{why}: a spawn awaiting its result leaves the unit open silently; stdout: {out}"
        );
    }
}

/// Only a spawn of the CURRENT run awaits a result the close must wait for: a prior run's spawn,
/// left unanswered when that run was abandoned, sits before this run's `RunStarted` and no
/// relaunched driver of this run resumes it, so the dead run's landed unit is closed. That spawn's
/// request, an episode of an earlier run, is the one row the reset's episode move takes.
#[test]
fn reset_runs_closes_a_dead_landed_run_whatever_a_prior_run_left_unanswered() {
    let dir = project(true, true);
    let root = dir.path();
    let events: Vec<(&str, &str)> = PRIOR_RUN.iter().chain(DEAD_RUN).copied().collect();
    let (before, after, out) = reset_runs_over(root, &events, QUIET);
    let moved = format!("{} {}", PRIOR_RUN[2].0, PRIOR_RUN[2].1);
    let kept: Vec<String> = before.into_iter().filter(|row| *row != moved).collect();
    assert_checkin_closed(root, &kept, &after, &out, PROJECT_ITEM);
}

/// The close waits for EVERY spawn of the run, not only the landed unit's own: unit `b`, never
/// landed, has a spawn awaiting its result with no marker and nothing else drives the run, yet a
/// relaunched driver resumes that spawn - so the landed `checkin` is left open and the log is
/// untouched.
#[test]
fn reset_runs_leaves_a_landed_unit_open_while_another_units_spawn_awaits_its_result() {
    let dir = project(true, true);
    let root = dir.path();
    let events: Vec<(&str, &str)> = DEAD_RUN
        .iter()
        .copied()
        .chain([
            ("UnitStarted", r#"{"id":"b","branch":"rigger/u/b"}"#),
            (
                "SpawnRequested",
                r#"{"id":"b/implementer#0","unit":"b","stage":"implement","prompt":"go","max_wall_clock":300}"#,
            ),
        ])
        .collect();
    let (before, after, _) = reset_runs_over(root, &events, QUIET);
    assert_eq!(
        after, before,
        "another unit's spawn awaiting its result keeps the landed unit open: the log must be \
         untouched"
    );
}

/// Seeds [`DEAD_RUN`] then a spawn result the log cannot decode, runs `reset --runs` - with a
/// `rigger run` holding the step lock throughout when `step_lock` - and asserts it fails naming
/// the undecodable result and records nothing.
fn assert_a_malformed_spawn_result_fails_the_close(step_lock: bool) {
    let dir = project(true, true);
    let root = dir.path();
    let events: Vec<(&str, &str)> = DEAD_RUN
        .iter()
        .copied()
        .chain([("SpawnResult", "{}")])
        .collect();
    seed_run_events(root, &events);
    let before = run_log(root);
    let scratch = tempfile::tempdir().unwrap();
    let lock = step_lock.then(|| hold_step_lock(root));
    let (out, err, ok) = run_rigger_envs(
        root,
        &["reset", "--runs"],
        &[("RIGGER_TMPDIR", scratch.path().to_str().unwrap())],
    );
    drop(lock);
    assert!(
        !ok,
        "a malformed spawn result must fail reset --runs, never close the run; stdout: {out:?}"
    );
    assert!(
        err.contains("missing field `id`"),
        "the failure must name the undecodable result; stderr: {err:?}"
    );
    assert_eq!(
        run_log(root),
        before,
        "a reset that cannot read which spawns await their result must record nothing"
    );
}

rigger::test_cases! {
    /// A spawn result the log cannot decode leaves unknown which spawns still await theirs, so
    /// `reset --runs` fails naming the undecodable result and records nothing, rather than reading
    /// it as no spawn awaiting and closing the landed unit.
    reset_runs_fails_on_a_malformed_spawn_result_and_closes_nothing:
        assert_a_malformed_spawn_result_fails_the_close(false);
    /// The close reads which spawns await their result before it asks whether the driver is dead,
    /// so the same undecodable result fails `reset --runs` even while a `rigger run` holds the
    /// step lock - never a success that skipped the read.
    reset_runs_fails_on_a_malformed_spawn_result_even_while_the_step_lock_is_held:
        assert_a_malformed_spawn_result_fails_the_close(true);
}

// ---------------------------------------------------------------------------------------
// A liveness fault is not the spawn's end; a real result is
// ---------------------------------------------------------------------------------------

rigger::test_cases! {
    /// The in-flight spawn's only result is the step's liveness fault, and a worker that resumed
    /// touched its marker a minute ago, inside its 300 s bound: the spawn is still in flight and
    /// drives the run, so even a landed branch stays open - the one live-spawn rule `reset
    /// --derived` refuses on - and the reset never tells the operator to supersede the live
    /// worker's result.
    reset_runs_leaves_a_landed_run_open_while_a_liveness_faulted_spawns_marker_is_inside_its_bound: {
        let fault = liveness_fault_body(SPAWN_ID);
        let (out, _) = assert_left_open(
            true,
            true,
            &[IN_FLIGHT_SPAWN, ("SpawnResult", &fault)],
            Around {
                marker_secs_ago: Some(60),
                ..QUIET
            },
            "a liveness-faulted spawn whose marker is inside its bound",
        );
        assert!(
            !out.contains("left unit"),
            "a live run is left untouched and unnamed; stdout: {out}"
        );
    };
    /// The same fault with the marker a second past its bound: the worker is gone and nothing
    /// drives the run, yet the spawn has not ended - the step halts on it and a relaunched driver
    /// re-parks it - so the landed unit stays open, and the reset names it, the hung spawn and the
    /// `rigger result` that ends it.
    reset_runs_leaves_a_dead_run_open_naming_its_hung_spawn_whose_marker_outlived_its_bound: {
        let fault = liveness_fault_body(SPAWN_ID);
        let (out, tip) = assert_left_open(
            true,
            true,
            &[IN_FLIGHT_SPAWN, ("SpawnResult", &fault)],
            Around {
                marker_secs_ago: Some(301),
                ..QUIET
            },
            "a hung spawn",
        );
        let left = format!(
            "reset --runs: left unit \"checkin\" of run r1 open although its branch tip {tip} is \
             landed on {PROJECT_ITEM}: "
        );
        let lines = close_lines(&out);
        assert!(
            lines.len() == 1
                && lines[0].starts_with(&left)
                && out.contains(SPAWN_ID)
                && out.contains("rigger result <id>"),
            "the reset must name the unit it left open, its hung spawn and the remedy; stdout: \
             {out}"
        );
    };
    /// The fault, then a real result, with the marker touched just now: the real result ended
    /// the spawn whatever its marker says, so nothing drives the run and the landed unit is
    /// closed.
    reset_runs_closes_a_dead_run_once_a_real_result_follows_the_liveness_fault_despite_a_fresh_marker: {
        let (fault, real) = (liveness_fault_body(SPAWN_ID), real_result_body(SPAWN_ID));
        closes_the_landed_checkin(
            &[IN_FLIGHT_SPAWN, ("SpawnResult", &fault), ("SpawnResult", &real)],
            0,
        );
    };
}

/// Asserts `reset --runs` over [`DEAD_RUN`] then `extra`, with the in-flight spawn's marker
/// touched `marker_secs_ago` seconds back and no other signal, closes the landed `checkin` unit.
fn closes_the_landed_checkin(extra: &[(&str, &str)], marker_secs_ago: u64) {
    let dir = project(true, true);
    let root = dir.path();
    let events: Vec<(&str, &str)> = DEAD_RUN.iter().chain(extra).copied().collect();
    let (before, after, out) = reset_runs_over(
        root,
        &events,
        Around {
            marker_secs_ago: Some(marker_secs_ago),
            ..QUIET
        },
    );
    assert_checkin_closed(root, &before, &after, &out, PROJECT_ITEM);
}

// ---------------------------------------------------------------------------------------
// The scratch root is read fail-closed
// ---------------------------------------------------------------------------------------

/// Given a landed run whose in-flight spawn - answered only by the step's liveness fault - had its
/// resumed worker touch that marker just now under the store's configured `defaults.workdir`,
/// where a run stamps it, `reset --runs` reads it there: the run is live, so it is left untouched
/// and its spawn is never named for a superseding `rigger result`. When that `defaults` block
/// turns unparsable (a `max_retries` that is not a number beside the same `workdir`), the scratch
/// root is never degraded to the default root, where the marker would read as absent and the live
/// worker's spawn would be named as hung: `reset --runs` exits non-zero naming the config, and the
/// log is left exactly as it was.
#[test]
fn reset_runs_fails_closed_on_an_unparsable_defaults_block_and_closes_nothing() {
    let dir = project(true, true);
    let root = dir.path();
    let fault = liveness_fault_body(SPAWN_ID);
    let events: Vec<(&str, &str)> = DEAD_RUN
        .iter()
        .copied()
        .chain([IN_FLIGHT_SPAWN, ("SpawnResult", &fault)])
        .collect();
    seed_run_events(root, &events);
    let (_workdir, scratch_root) = configure_workdir(root, "");
    plant_marker(
        &rigger::liveness::marker_path(&scratch_root, "r1", SPAWN_ID).unwrap(),
        0,
    );
    let before = run_log(root);
    let reset = || run_rigger_envs(root, &["reset", "--runs"], &[("RIGGER_TMPDIR", "")]);

    let (out, err, ok) = reset();
    assert!(
        ok,
        "a parsable defaults block resolves the workdir's scratch root; stderr:\n{err}"
    );
    assert_eq!(run_log(root), before, "the landed run is left open");
    assert!(
        !out.contains("left unit"),
        "the fresh marker under the configured workdir is a live worker, never named as hung; \
         stdout: {out}"
    );

    let workflow = rigger_file(root, "workflow.yml");
    let mut defaults = std::fs::read_to_string(&workflow).unwrap();
    defaults.push_str("  max_retries: three\n");
    std::fs::write(&workflow, defaults).unwrap();

    let (out, err, ok) = reset();
    assert!(
        !ok,
        "an unparsable defaults block must fail reset --runs, never close the run; stdout: \
         {out:?}"
    );
    assert!(
        err.contains("parse workflow") && err.contains("max_retries"),
        "the failure must name the unparsable config; stderr: {err:?}"
    );
    assert_eq!(
        run_log(root),
        before,
        "a reset that cannot resolve the scratch root must record nothing"
    );
}

// ---------------------------------------------------------------------------------------
// The reap: an item its done run landed goes with its tree
// ---------------------------------------------------------------------------------------

/// Where a reap case's store lies.
#[derive(Clone, Copy)]
enum StoreAt {
    /// At the top of the repository's main checkout.
    Top,
    /// In a subdirectory of the main checkout.
    Subdirectory,
    /// At the top of a linked worktree of the repository.
    LinkedWorktree,
    /// In a directory holding no repository.
    NoRepository,
}

/// Given an item and its run as each row stands them up, `rigger reset --runs` deletes the item
/// with its tree only where nothing drives a run, the store's owning root is the repository's
/// main checkout and the run reads done, its item on its base, whether or not a later run of another spec
/// follows it in the log; every other row keeps both, and says one line why when an item exists,
/// or git's words alone when git refuses to list the items.
#[test]
fn reset_runs_deletes_an_item_its_done_run_landed_and_keeps_every_other() {
    let landed = ItemRun {
        base: "rigger-run",
        done: true,
    };
    // (row, where the store lies, its item, the step lock held)
    let rows: [(&str, StoreAt, Option<ItemRun>, bool); 11] = [
        (
            "a landed item with no driver",
            StoreAt::Top,
            Some(landed),
            false,
        ),
        (
            "a landed item whose run a later run of another spec follows",
            StoreAt::Top,
            Some(landed),
            false,
        ),
        (
            "an item whose run is not done",
            StoreAt::Top,
            Some(ItemRun {
                done: false,
                ..landed
            }),
            false,
        ),
        (
            "a done run whose recorded base is its own item",
            StoreAt::Top,
            Some(ItemRun {
                base: ITEM,
                ..landed
            }),
            false,
        ),
        (
            "a landed item with the step lock held",
            StoreAt::Top,
            Some(landed),
            true,
        ),
        (
            "a landed item beside a store in a subdirectory",
            StoreAt::Subdirectory,
            Some(landed),
            false,
        ),
        (
            "a landed item beside a store in a linked worktree",
            StoreAt::LinkedWorktree,
            Some(landed),
            false,
        ),
        (
            "a project with no repository",
            StoreAt::NoRepository,
            None,
            false,
        ),
        ("no item with the step lock held", StoreAt::Top, None, true),
        (
            "no item beside a store in a subdirectory",
            StoreAt::Subdirectory,
            None,
            false,
        ),
        (
            "an item listing git refuses with the step lock held",
            StoreAt::Top,
            None,
            true,
        ),
    ];
    for (row, at, item, step_lock) in rows {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        git_ok(repo, &["checkout", "-q", "-b", "rigger-run"]);
        let elsewhere = tempfile::tempdir().unwrap();
        let store = match at {
            StoreAt::Top => repo.to_path_buf(),
            StoreAt::Subdirectory => repo.join("sub"),
            StoreAt::LinkedWorktree => linked_worktree(repo, elsewhere.path().join("linked")),
            StoreAt::NoRepository => elsewhere.path().to_path_buf(),
        };
        init_event_log(&store);
        let packed_refs = repo.join(".git/packed-refs");
        let refused = row == "an item listing git refuses with the step lock held";
        if refused {
            std::fs::write(&packed_refs, "garbage\n").unwrap();
        }
        let events: &[(&str, &str)] = match row {
            "a landed item whose run a later run of another spec follows" => LATER_RUN,
            // The open unit's branch is cut where the item is, with no commit of its own.
            "an item whose run is not done" => {
                git_ok(repo, &["branch", "rigger/u/u1"]);
                &[("UnitStarted", r#"{"id":"u1","branch":"rigger/u/u1"}"#)]
            }
            _ => &[],
        };
        let (_, _, out) = reset_runs_over(
            &store,
            events,
            Around {
                step_lock,
                item,
                ..QUIET
            },
        );
        // git's words for the refused listing, asked again before the refs are mended.
        let refusal = refused.then(|| {
            let words = rigger::worktree::item_branches(repo.to_str().unwrap())
                .unwrap_err()
                .to_string()
                .trim_end_matches('\n')
                .to_string();
            std::fs::remove_file(&packed_refs).unwrap();
            words
        });
        let tip = git_out(repo, &["rev-parse", "rigger-run"]);
        let not_one_path = |owner: &Path, top: &Path| {
            vec![format!(
                "judged no item, since the store's owning root {}, its git top-level {} and the \
                 main checkout {} are not one path, and the reap judges items only where they are",
                physical(owner),
                physical(top),
                physical(repo)
            )]
        };
        let kept = |why: &str| vec![item_kept_line(ITEM, why)];
        // (the reap's lines, the item there, its tree there)
        let expected: (Vec<String>, bool, bool) = match (row, at) {
            _ if refused => (refusal.iter().cloned().collect(), false, false),
            // No item: the reap and both refusals stay silent.
            _ if item.is_none() => (Vec::new(), false, false),
            (_, StoreAt::Subdirectory) => (not_one_path(&store, repo), true, true),
            (_, StoreAt::LinkedWorktree) => (not_one_path(&store, &store), true, true),
            (
                "a landed item with no driver"
                | "a landed item whose run a later run of another spec follows",
                _,
            ) => (vec![item_deleted_line(ITEM, &tip)], false, false),
            ("an item whose run is not done", _) => (kept("run r1 is not done"), true, true),
            ("a done run whose recorded base is its own item", _) => (
                kept(
                    "run r1 recorded the item rigger/item/x as its base, and a base naming an \
                     item lands nothing",
                ),
                true,
                true,
            ),
            _ => (
                vec![format!(
                    "judged no item, since a run is live: {STEP_LOCK_REASON}"
                )],
                true,
                true,
            ),
        };
        let lines = reap_lines(&out);
        let (item_there, tree_there) = item_and_tree(repo);
        assert_eq!(
            (lines, item_there, tree_there),
            expected,
            "{row}; stdout:\n{out}"
        );
        assert_eq!(
            close_lines(&out),
            Vec::<&str>::new(),
            "{row}: the close records nothing"
        );
    }
}

/// A RESET SHEDS LEFTOVER REVIEW TREES (spec 312): given a review tree under the scratch root whose
/// branch carries a commit, when `rigger reset --runs` runs, then the tree goes with its branch,
/// named in one line with the files that differ in it, also where the store lies below the
/// repository's top and no item is judged; it stays with its branch, said with the reason, where git
/// marks it locked, a process works in it, a run is live or the reset runs in a gate, whose own store
/// says nothing of the project's driver, and the process works on. A process' command of several lines
/// is told on the one line.
#[cfg(unix)]
#[test]
fn reset_runs_removes_a_leftover_review_tree_with_its_branch_or_says_why_it_stays() {
    #[derive(Clone, Copy, PartialEq)]
    enum Tree {
        Free,
        Locked,
        Held,
    }
    #[derive(Clone, Copy, PartialEq)]
    enum Beside {
        Nothing,
        StepLock,
        Fence,
    }
    let rows = [
        ("no driver", StoreAt::Top, Tree::Free, Beside::Nothing),
        (
            "a store in a subdirectory",
            StoreAt::Subdirectory,
            Tree::Free,
            Beside::Nothing,
        ),
        ("a locked tree", StoreAt::Top, Tree::Locked, Beside::Nothing),
        (
            "a tree a process works in",
            StoreAt::Top,
            Tree::Held,
            Beside::Nothing,
        ),
        (
            "the step lock held",
            StoreAt::Top,
            Tree::Free,
            Beside::StepLock,
        ),
        (
            "a gate's store fence",
            StoreAt::Top,
            Tree::Free,
            Beside::Fence,
        ),
    ];
    let branch = "rigger/review/plan-0";
    for (row, at, tree, beside) in rows {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        let store = match at {
            StoreAt::Subdirectory => repo.join("sub"),
            _ => repo.to_path_buf(),
        };
        init_event_log(&store);
        let scratch = tempfile::tempdir().unwrap();
        // Inside the repository, where git answers for the fence's directory as for the project's.
        let fence = repo.join("fence").join(".rigger");
        let review = format!("{}/rigger-review-plan-0", physical(scratch.path()));
        git_ok(repo, &["worktree", "add", "-q", "-b", branch, &review]);
        std::fs::write(format!("{review}/plan.md"), "a plan\n").unwrap();
        git_ok(Path::new(&review), &["add", "plan.md"]);
        git_ok_with_identity(Path::new(&review), &["commit", "-q", "-m", "a plan"]);
        let tip = git_out(repo, &["rev-parse", branch]);
        if tree == Tree::Locked {
            git_ok(repo, &["worktree", "lock", &review]);
        }
        let mut child = (tree == Tree::Held)
            .then(|| OwnedChild::new(waiting_shell("true\ntrue", Path::new(&review))));

        let (_, _, out) = reset_runs_over(
            &store,
            &[],
            Around {
                scratch: Some(scratch.path()),
                step_lock: beside == Beside::StepLock,
                fence: (beside == Beside::Fence).then_some(fence.as_path()),
                ..QUIET
            },
        );

        let named = review_tree_named(&review, branch, &tip);
        let line = match (tree, beside) {
            (_, Beside::StepLock) => {
                format!("removed no review tree, since a run is live: {STEP_LOCK_REASON}")
            }
            (_, Beside::Fence) => "removed no review tree, since this store is a gate's own and \
                                   does not tell whether the project's run is live"
                .to_string(),
            (Tree::Free, _) => format!("removed {named}; files that differ in it: plan.md"),
            (Tree::Locked, _) => format!("kept {named}: git marks it `locked`"),
            (Tree::Held, _) => {
                let pid = child.as_ref().unwrap().id();
                let command = rigger::os_process::command(pid).replace('\n', " ");
                format!("kept {named}: it is held by process {pid} ({command})")
            }
        };
        let stays = beside != Beside::Nothing || tree != Tree::Free;
        let there = git_answer(repo, &["rev-parse", "--verify", "-q", branch]);
        assert_eq!(
            (reap_lines(&out), Path::new(&review).exists(), there),
            (vec![line], stays, stays.then_some(tip)),
            "{row}: (the lines, the tree there, its branch's tip); stdout:\n{out}"
        );
        if let Some(child) = &mut child {
            let running = child.child().try_wait().unwrap().is_none();
            assert!(running, "{row}: the process works on");
        }
    }
}

/// A RESET FINDS AN ITEM'S TREE WHERE ITS RUN KEPT IT (spec 224): given a landed item whose tree is
/// under the scratch root its run was started with, when `rigger reset --runs` runs from a shell
/// that names no scratch root, then the item goes with that tree.
#[test]
fn reset_runs_from_a_shell_naming_no_scratch_root_deletes_a_landed_item_with_its_tree() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    git_ok(root, &["checkout", "-q", "-b", "rigger-run"]);
    init_event_log(root);
    let runs_root = tempfile::tempdir().unwrap();
    let landed = ItemRun {
        base: "rigger-run",
        done: true,
    };
    stand_up_item(root, runs_root.path().to_str().unwrap(), landed);
    let tip = git_out(root, &["rev-parse", ITEM]);

    let (out, err, ok) = run_rigger_without(root, &["reset", "--runs"], &["RIGGER_TMPDIR"]);

    assert!(ok, "rigger reset --runs must exit 0; stderr:\n{err}");
    let trees_left = std::fs::read_dir(runs_root.path()).unwrap().count();
    assert_eq!(
        (reap_lines(&out), item_and_tree(root), trees_left),
        (vec![item_deleted_line(ITEM, &tip)], (false, false), 0),
        "stdout:\n{out}"
    );
}

/// A LANDING ON RECORD IS WHAT A RESET GOES BY (spec 311): given a done run whose item holds a commit
/// git does not show on its base, when `rigger reset --runs` runs, then the item goes with its tree
/// where the run's landing was recorded by hand, here or from another clone; it stays where no
/// landing is on record, or one rigger found, which speaks for the run's pieces alone; and where the
/// item gained a commit after its landing was recorded git is asked again, so it goes once the base
/// took that commit and is otherwise kept and named with that reason.
#[test]
fn reset_runs_deletes_an_item_whose_landing_was_recorded_by_hand_and_that_gained_nothing_since() {
    #[derive(Clone, Copy)]
    enum By {
        Nobody,
        Rigger,
        /// `rigger emit` at this clone's terminal.
        Hand,
        AnotherClonesHand,
    }
    let off_base = no_commit_is_the_item("rigger-run");
    // (row, who recorded the landing, the item gains a commit then, its base then takes the item,
    // why the item is kept, none where it goes)
    let rows = [
        (
            "none on record",
            By::Nobody,
            false,
            false,
            Some(off_base.as_str()),
        ),
        (
            "found by rigger",
            By::Rigger,
            false,
            false,
            Some(off_base.as_str()),
        ),
        ("recorded by hand", By::Hand, false, false, None),
        (
            "recorded by hand from another clone",
            By::AnotherClonesHand,
            false,
            false,
            None,
        ),
        (
            "recorded by hand, a commit made since",
            By::Hand,
            true,
            false,
            Some(HOLDS_LATER_COMMITS),
        ),
        (
            "recorded by hand, a commit made since and on the base",
            By::Hand,
            true,
            true,
            None,
        ),
    ];
    for (row, by, gains, taken, kept) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        git_ok(root, &["checkout", "-q", "-b", "rigger-run"]);
        init_event_log(root);
        let scratch = tempfile::tempdir().unwrap();
        let scratch_root = scratch.path().to_str().unwrap();
        let done = ItemRun {
            base: "rigger-run",
            done: true,
        };
        stand_up_item(root, scratch_root, done);
        let tree = scratch
            .path()
            .join(rigger::spawn::item_tree_name(&physical(root), ITEM));
        std::fs::write(tree.join("work.rs"), "fn work() {}\n").unwrap();
        git_ok(&tree, &["add", "work.rs"]);
        git_ok_long_ago(&tree, &["commit", "-q", "-m", "work"]);
        let by_hand = landed_by_hand("r1", "rigger-run");
        match by {
            By::Nobody => {}
            By::Rigger => {
                let start = &read_run_events(root)[0];
                let landed = rigger::run::landing::Landed {
                    run: "r1".to_string(),
                    base: "rigger-run".to_string(),
                    commit: git_out(root, &["rev-parse", "rigger-run"]),
                    pieces: vec![],
                };
                seed_on_the_run(root, rigger::run::landing::entry(start, &landed));
            }
            By::Hand => {
                let said = String::from_utf8(by_hand.data).unwrap();
                run_rigger_ok(root, &["emit", "DecisionMade", &said]);
            }
            By::AnotherClonesHand => seed_on_the_run(
                root,
                stamped(by_hand, ["r2", "/work/b", "host-b", "console"]),
            ),
        }
        if gains {
            std::fs::write(tree.join("later.rs"), "fn later() {}\n").unwrap();
            git_ok(&tree, &["add", "later.rs"]);
            git_ok(&tree, &["commit", "-q", "-m", "later"]);
        }
        if taken {
            git_ok(root, &["merge", "-q", "--squash", ITEM]);
            let made: u64 = git_out(&tree, &["log", "-1", "--format=%ct"])
                .parse()
                .unwrap();
            let after = format!("@{} +0000", made + 1);
            git_ok_at(root, &after, &["commit", "-q", "-m", "squash"]);
        }
        let tip = git_out(root, &["rev-parse", ITEM]);

        let (_, _, out) = reset_runs_over(
            root,
            &[],
            Around {
                scratch: Some(scratch.path()),
                ..QUIET
            },
        );

        let line = match kept {
            Some(why) => item_kept_line(ITEM, why),
            None => item_deleted_line(ITEM, &tip),
        };
        let stays = kept.is_some();
        assert_eq!(
            (reap_lines(&out), item_and_tree(root)),
            (vec![line], (stays, stays)),
            "{row}; stdout:\n{out}"
        );
    }
}

/// A RESET LETS GO THE ITEM A COMMIT OF ITS BASE IS (spec 317): given a done run with no landing on
/// record, when `rigger reset --runs` runs, then its item goes with its tree where the base took it in
/// one squash made after its tip, whatever the base did to its lines since; it stays, with the
/// reason, where the item holds a commit made after that squash: one that only undoes the squashed
/// work, or one of a later run the log does not hold.
#[test]
fn reset_runs_deletes_an_item_squashed_onto_its_base_and_keeps_one_holding_a_later_commit() {
    /// A commit that writes the file named, or takes it out where there is no text.
    #[derive(Clone, Copy)]
    enum Step {
        Item(&'static str, Option<&'static str>),
        Base(&'static str, Option<&'static str>),
        /// The base takes the item as it stands in one commit.
        Squash,
    }
    use Step::{Base, Item, Squash};
    let (work, other) = ("work.rs", "other.rs");
    let (one, two) = (Some("fn one() {}\n"), Some("fn two() {}\n"));
    // (row, the commits made, a second apart, whether the item stays)
    let rows: [(&str, &[Step], bool); 3] = [
        (
            "squashed onto a base that then rewrote its lines",
            &[Item(work, one), Squash, Base(work, two)],
            false,
        ),
        (
            "holding an undo made after its squash",
            &[
                Item(work, one),
                Item(other, one),
                Squash,
                Item(other, None),
                Base("far.rs", one),
            ],
            true,
        ),
        (
            "holding a commit of a later run the log lacks",
            &[Item(work, one), Squash, Item(other, one), Base(work, two)],
            true,
        ),
    ];
    for (row, steps, stays) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        git_ok(root, &["checkout", "-q", "-b", "rigger-run"]);
        init_event_log(root);
        let scratch = tempfile::tempdir().unwrap();
        let done = ItemRun {
            base: "rigger-run",
            done: true,
        };
        stand_up_item(root, scratch.path().to_str().unwrap(), done);
        let tree = scratch
            .path()
            .join(rigger::spawn::item_tree_name(&physical(root), ITEM));
        let first: u64 = git_out(root, &["log", "-1", "--format=%ct"])
            .parse()
            .unwrap();
        for (step, second) in steps.iter().zip(first + 1..) {
            let (at, file, text) = match *step {
                Item(file, text) => (tree.as_path(), file, text),
                Base(file, text) => (root, file, text),
                Squash => {
                    git_ok(root, &["merge", "-q", "--squash", ITEM]);
                    (root, work, one)
                }
            };
            match text {
                Some(text) => std::fs::write(at.join(file), text).unwrap(),
                None => std::fs::remove_file(at.join(file)).unwrap(),
            }
            git_ok(at, &["add", "-A", "--", file]);
            let date = format!("@{second} +0000");
            git_ok_at(at, &date, &["commit", "-q", "-m", "a step"]);
        }
        let tip = git_out(root, &["rev-parse", ITEM]);

        let (_, _, out) = reset_runs_over(
            root,
            &[],
            Around {
                scratch: Some(scratch.path()),
                ..QUIET
            },
        );

        let line = if stays {
            item_kept_line(ITEM, &no_commit_is_the_item("rigger-run"))
        } else {
            item_deleted_line(ITEM, &tip)
        };
        assert_eq!(
            (reap_lines(&out), item_and_tree(root)),
            (vec![line], (stays, stays)),
            "{row}; stdout:\n{out}"
        );
    }
}

/// THE ITEM OF A LIVE RUN STAYS (spec 215): given this clone's run of [`ITEM_SPEC`] and a run of another
/// clone whose unit has the same name, of another spec or of one that names the same item, their
/// records interleaved, whichever started first, when `rigger reset --runs` runs here, then the item
/// goes with its tree only where this clone's own run landed the unit; where the other's alone did,
/// both stay and the line says this run is not done.
#[test]
fn reset_runs_keeps_the_item_of_an_open_run_whose_unit_another_clones_run_landed() {
    const OF_ANOTHER: [&str; 4] = ["r2", "/work/b", "host-b", "console"];
    let their_specs = ["specs/y.md", ITEM_SPEC];
    let orders = [(false, false), (false, true), (true, false), (true, true)];
    let rows = their_specs
        .into_iter()
        .flat_map(|spec| orders.map(|order| (spec, order)));
    for (their_spec, (ours_first, ours_landed)) in rows {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        git_ok(root, &["checkout", "-q", "-b", "rigger-run"]);
        init_event_log(root);
        let scratch = tempfile::tempdir().unwrap();
        cut_item(root, scratch.path().to_str().unwrap());
        let ((clone, directory), host) = (clone_at(root), this_host());
        let ours = ["r1", &clone, &host, &directory];
        let mut mine = item_run("r1", ITEM_SPEC, "rigger-run", ours_landed).into_iter();
        let mut theirs = item_run("r2", their_spec, "rigger-run", !ours_landed).into_iter();
        for _ in 0..3 {
            let mut pair = [(theirs.next(), OF_ANOTHER), (mine.next(), ours)];
            if ours_first {
                pair.reverse();
            }
            for (event, whose) in pair {
                if let Some(event) = event {
                    seed_on_the_run(root, stamped(event, whose));
                }
            }
        }

        let (_, _, out) = reset_runs_over(
            root,
            &[],
            Around {
                scratch: Some(scratch.path()),
                ..QUIET
            },
        );

        let line = if ours_landed {
            item_deleted_line(ITEM, &git_out(root, &["rev-parse", "rigger-run"]))
        } else {
            item_kept_line(ITEM, "run r1 is not done")
        };
        assert_eq!(
            (reap_lines(&out), item_and_tree(root)),
            (vec![line], (!ours_landed, !ours_landed)),
            "theirs of {their_spec}, this clone's run started first: {ours_first}, landed: \
             {ours_landed}; stdout:\n{out}"
        );
    }
}

/// Given a dead run of [`ITEM_SPEC`] whose last unit the operator landed by hand, the spec's item
/// cut at the landed tip with its tree, and a second item no run names, `rigger reset --runs`
/// records the landed unit's `UnitIntegrated` and then reaps over the log that close just wrote:
/// the run reads done there, so its item goes with its tree, while the item no run names is kept
/// and named, the reap going on past it in name order. No unit branch goes.
#[test]
fn reset_runs_deletes_the_item_of_a_run_its_own_close_just_finished_and_keeps_an_item_no_run_names()
{
    let dir = project(true, true);
    let root = dir.path();
    git_ok(root, &["branch", "rigger/item/a"]);
    // The base the item's run records: a plain branch at the landed tip, no item's name.
    git_ok(root, &["branch", "landed"]);
    // The item's run goes on with DEAD_RUN's units, so it reads done only once `checkin` closes.
    let item = ItemRun {
        base: "landed",
        done: true,
    };
    let (before, after, out) = reset_runs_over(
        root,
        &DEAD_RUN[1..],
        Around {
            item: Some(item),
            ..QUIET
        },
    );
    assert_checkin_closed(root, &before, &after, &out, ITEM);
    let tip = git_out(root, &["rev-parse", "landed"]);
    let branches = git_out(
        root,
        &[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads/rigger/",
        ],
    );
    assert_eq!(
        (reap_lines(&out), branches, item_and_tree(root)),
        (
            vec![
                item_kept_line(PROJECT_ITEM, "no run in the log names it"),
                item_kept_line("rigger/item/a", "no run in the log names it"),
                item_deleted_line(ITEM, &tip),
            ],
            "rigger/item/-no-spec\nrigger/item/a\nrigger/u/checkin".to_string(),
            (false, false),
        ),
        "stdout:\n{out}"
    );
}

/// THE ITEM OF A RUN WHOSE END-OF-RUN GATE HAS NOT PASSED STAYS (spec 312): given the dead run of
/// [`ITEM_SPEC`] whose gate passed before the operator landed its last unit by hand, when `rigger reset
/// --runs` closes that unit, then the run's item, on its base, stays with its tree and the line names
/// the gate. It stays so at every later reset, once another run ended it and its record of the gate
/// moved to the archive too.
#[test]
fn reset_runs_keeps_the_item_of_a_run_whose_end_of_run_gate_has_not_passed_since_its_last_landing()
{
    let dir = project(true, true);
    let root = dir.path();
    git_ok(root, &["branch", "landed"]);
    let scratch = tempfile::tempdir().unwrap();
    let around = |item| Around {
        scratch: Some(scratch.path()),
        item,
        ..QUIET
    };
    let item = ItemRun {
        base: "landed",
        done: true,
    };
    stand_up_item(root, scratch.path().to_str().unwrap(), item);
    seed_run_events(
        root,
        &[(
            "DagRecorded",
            r#"{"units":["a","checkin","u1"],"deferred":["late"]}"#,
        )],
    );
    let passed = Event::new("GateVerdict", br#"{"gate":"late","pass":true}"#.to_vec()).with_meta(
        rigger::conductor::META_REPLAY_KEY,
        rigger::ledger::deferred_gate_verdict_key("late"),
    );
    seed_on_the_run(root, passed);

    let (before, after, out) = reset_runs_over(root, &DEAD_RUN[1..], around(None));
    assert_checkin_closed(root, &before, &after, &out, ITEM);
    let resets = [
        ("its last unit just closed", out),
        (
            "another run started",
            reset_runs_over(root, LATER_RUN, around(None)).2,
        ),
        (
            "its episodes moved",
            reset_runs_over(root, &[], around(None)).2,
        ),
    ];
    let defers = |e: &Event| e.type_ == "DagRecorded";
    assert!(!read_run_events(root).iter().any(defers), "moved");
    for (case, out) in resets {
        assert_eq!(
            reap_lines(&out),
            [
                item_kept_line(PROJECT_ITEM, "no run in the log names it"),
                item_kept_line(
                    ITEM,
                    "run r1 is not done: no pass of its end-of-run gate(s) late is recorded since \
                     its last landing"
                ),
            ],
            "{case}; stdout:\n{out}"
        );
    }
    assert_eq!(item_and_tree(root), (true, true));
}

/// AN ITEM IS JUDGED BY NO HALF OF A RUN'S RECORD (spec 312): given a landed item beside an episode
/// archive that is no database, when `rigger reset --runs` runs, then it judges no item, says the
/// archive is why, and the item stays with its tree. The reset ends as a failure, as it does beside
/// every archive it must not touch (spec 315).
#[test]
fn reset_runs_judges_no_item_beside_an_episode_archive_it_cannot_read() {
    let dir = temp_git_project_with_commit();
    let root = dir.path();
    git_ok(root, &["checkout", "-q", "-b", "rigger-run"]);
    init_event_log(root);
    let scratch = tempfile::tempdir().unwrap();
    let landed = ItemRun {
        base: "rigger-run",
        done: true,
    };
    stand_up_item(root, scratch.path().to_str().unwrap(), landed);
    let archive = rigger_file(root, "episodes.db");
    std::fs::write(&archive, NOT_A_DATABASE_BYTES).unwrap();

    let state = tempfile::tempdir().unwrap();
    let envs = [
        ("RIGGER_TMPDIR", scratch.path().to_str().unwrap()),
        ("XDG_STATE_HOME", state.path().to_str().unwrap()),
    ];
    let (out, err, ok) = run_rigger_envs(root, &["reset", "--runs"], &envs);
    assert!(!ok, "the reset ends as a failure; stderr:\n{err}\n{out}");
    let why = unreadable_archive(archive.display(), NOT_A_DATABASE);
    assert_eq!(
        reap_lines(&out),
        [
            format!("moves no episode row: {why}"),
            format!("judged no item, since {why}")
        ],
        "stdout:\n{out}"
    );
    assert_eq!(item_and_tree(root), (true, true));
}

// ---------------------------------------------------------------------------------------
// The reap's last step: a `rigger-item-` directory no item names
// ---------------------------------------------------------------------------------------

/// Given an empty `rigger-item-` directory and a detached tree of the repository under the
/// scratch root, neither named by an item, `rigger reset --runs` removes the empty directory and
/// leaves the tree, printing one line for each, only where its reap judges: with the step lock
/// held, and with the store in a linked worktree of the repository, both stay and no line names
/// either.
#[test]
fn reset_runs_names_each_item_directory_no_item_names_only_where_its_reap_judges() {
    // (row, where the store lies, the step lock held, the reap judges)
    let rows = [
        ("no driver and no item", StoreAt::Top, false, true),
        ("the step lock held", StoreAt::Top, true, false),
        (
            "the store in a linked worktree",
            StoreAt::LinkedWorktree,
            false,
            false,
        ),
    ];
    for (row, at, step_lock, judged) in rows {
        let dir = temp_git_project_with_commit();
        let repo = dir.path();
        let elsewhere = tempfile::tempdir().unwrap();
        let store = match at {
            StoreAt::LinkedWorktree => linked_worktree(repo, elsewhere.path().join("linked")),
            _ => repo.to_path_buf(),
        };
        init_event_log(&store);
        let scratch = tempfile::tempdir().unwrap();
        let under = |name: &str| format!("{}/{name}", scratch.path().to_str().unwrap());
        let (empty, tree) = (under("rigger-item-empty"), under("rigger-item-detached"));
        std::fs::create_dir(&empty).unwrap();
        git_ok(repo, &["worktree", "add", "-q", "--detach", &tree]);

        let (_, _, out) = reset_runs_over(
            &store,
            &[],
            Around {
                scratch: Some(scratch.path()),
                step_lock,
                ..QUIET
            },
        );

        assert_eq!(
            [&empty, &tree].map(|dir| Path::new(dir).exists()),
            [!judged, true],
            "{row}: the empty directory goes only where the reap judges, and the tree stays; \
             stdout:\n{out}"
        );
        let lines = [
            (&empty, unnamed_dir_removed_line(&empty)),
            (&tree, unnamed_dir_kept_line(&tree, GIT_LISTS_A_TREE)),
        ];
        for (dir, line) in lines {
            assert_eq!(
                (
                    out.contains(&format!("reset --runs: {line}\n")),
                    out.contains(dir.as_str())
                ),
                (judged, judged),
                "{row}: the line for {dir} is printed where the reap judges, and nothing names \
                 it elsewhere; stdout:\n{out}"
            );
        }
    }
}
