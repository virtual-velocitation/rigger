//! Periphery for spec 104 criterion 1 (THE LAUNCH IS TYPED): the parts of the new surface
//! that the implementer's own in-process tests structurally cannot reach - the
//! `SpawnLaunched` record's WIRE CONTRACT across a real process boundary, the two
//! empty-string field fallbacks on `Driver` that only a caller building the struct
//! directly (not `Driver::default()`) ever exercises, and the OS-level POSTCONDITION of a
//! failed task write - that no child survives it - which only a real, externally-observed pid
//! can prove.
//!
//! WHY THIS FILE, DISTINCT FROM THE IMPLEMENTER'S OWN TESTS. `crates/rigger-agent-host/src/driver/claude_code.rs`'s
//! own `mod tests`, and `src/progress.rs`'s / `src/progress_store.rs`'s own `mod tests`,
//! prove `Driver::launch`, `build_args`, `SpawnLaunched::to_stamped_event` and
//! `progress_store::record_launch` IN PROCESS - every one of them against
//! `Store::open(":memory:")`, a store that lives and dies with the single test function
//! that opened it, and every one of them constructing `Driver` with BOTH `bin` and
//! `rigger_bin` set to a real, non-empty value. Three things follow from that which no
//! implementer test proves:
//!
//! 1. THE ROUND-TRIP + BACK-COMPAT the new `SpawnLaunched` serialized form needs (this
//!    unit's diff adds a fresh `TYPE_SPAWN_LAUNCHED` event type). `src/progress.rs`'s own
//!    module doc names the record's reason to exist: "a fresh process can always tell
//!    whether a spawn's latest launch ever actually started, from the log alone" - and
//!    spec 104's own CONSTRAINTS WALK: "Cold start - the log and the progress store are
//!    the only state." No implementer test opens a SECOND `Store` instance against the
//!    SAME on-disk file after the first is dropped, so none proves that property; and none
//!    proves the JSON shape itself tolerates a field arriving late or a field the reader
//!    has never heard of, the two compatibility directions the type's own
//!    `#[serde(default, skip_serializing_if = "Option::is_none")]` on `resumed_from` and
//!    the absence of `#[serde(deny_unknown_fields)]` are there to buy.
//! 2. `Driver.bin` and `Driver.rigger_bin` are both `pub` fields documented "Empty resolves
//!    to ... on $PATH" - a caller can and does reach that branch directly (a struct
//!    literal with one field left as `String::new()`, `..Default::default()` filling the
//!    rest, or simply an empty string threaded through from an unset config value)
//!    WITHOUT going through `Driver::default()`, which sets both fields to a literal
//!    non-empty value and so never touches either fallback. Every implementer test either
//!    uses `Driver::default()` or sets both fields explicitly.
//! 3. A failed task write ends nothing by itself: the session it was written to ends as any
//!    session with no result does, reaped through the one handle that spawned it, so no child
//!    outlives the spawn. That POSTCONDITION is only checkable from OUTSIDE the process under
//!    test: a reap through the SAME handle that ended the child proves the reap ran but not
//!    that the OS agrees the process is actually gone, and `spawn()` returns no `Child` to
//!    check with. Only a pid read back independently (here: the fixture writes its own pid to
//!    a file before exiting) and checked with `common::is_alive` - a real second observer,
//!    not the handle that did the reaping - closes that gap.
//!
//! NOT OWNED HERE, but for the scratch path rules of spec 313: argv/cwd/env shape (`build_args`, `launch`'s own process plumbing with
//! both fields already set, INCLUDING the new `--fallback-model` flag - one more field of
//! the same already-exempted shape) - `crates/rigger-agent-host/src/driver/claude_code.rs`'s own tests already
//! drive the real fixture binary and assert every one of those; THE STREAM reader, session
//! resume and failure classification - criterion 2 onward, the stream periphery's, past this
//! file's one `spawn()` row on a failed task write; the spawn-bound MCP server,
//! the write guard, the telling hook and the StopFailure hooks - criteria 3, 4 and 5, separate units.

mod common;
use common::fixtures::fixture_script;
use common::fixtures::implementer_opts as opts;
#[cfg(unix)]
use common::fixtures::no_emit;

use std::io::Read;
use std::sync::Mutex;

use rigger::child_tree::ReapedChild;
#[cfg(unix)]
use rigger::conductor::AgentDriver;
use rigger::config::AgentDef;
use rigger::driver::claude_code::Driver;
use rigger::eventstore::sqlite::Store;
#[cfg(unix)]
use rigger::progress::{AgentProgress, TYPE_AGENT_PROGRESS};
use rigger::progress::{SpawnLaunched, TYPE_SPAWN_LAUNCHED};

/// The checked-in fixture `crates/rigger-agent-host/src/driver/claude_code.rs`'s own tests already point `bin` at -
/// see its header comment (`tests/fixtures/claude-code-echo-agent.sh`) for why it is
/// checked in rather than written at test time.
fn fixture_bin() -> String {
    fixture_script("claude-code-echo-agent.sh")
}

// The checked-in fixture that never reads its stdin (`tests/fixtures/claude-code-never-
// reads-stdin-agent.sh`, see its own header comment) has exactly one call site below, in
// `a_failed_task_write_reaps_the_child_and_names_its_error` - resolved there with `fixture_script`
// directly rather than through a second single-line wrapper, which would only restate
// `fixture_bin`'s own shape under a different name (the exact duplicate the project's own
// audit flags a trivial one-argument forwarding function pair as, regardless of which
// literal each passes).

/// Throwaway in-memory stores for a `Driver`: a test that only exercises `launch()` (which
/// takes ITS OWN store as an explicit parameter - see this file's module doc, point 2) still
/// needs real values for `Driver.progress_store`/`.run_store`, read only by
/// `read_stream`/`spawn()`, and the one `spawn()` row reads its launch's records back from
/// the progress store. The caller binds the returned pair to a local so both outlive the
/// `Driver` that borrows them.
fn no_stream_extras() -> (Store, Store) {
    (
        Store::open(":memory:").expect("in-memory progress store"),
        Store::open(":memory:").expect("in-memory run store"),
    )
}

/// Reap a fixture child exactly as the implementer's own `read_fixture_lines` does - the
/// fixture reads one stdin line then exits on its own, so this only drains and waits on
/// the handle rigger's own no-os-kill discipline requires (never a signal, never a pid
/// read back from a marker).
fn reap(child: &mut ReapedChild) {
    child.wait().expect("fixture agent exits on its own");
    let mut out = String::new();
    if let Some(mut stdout) = child.take_stdout() {
        let _ = stdout.read_to_string(&mut out);
    }
}

// ---- SpawnLaunched: round-trip through a REAL on-disk store, across a cold start ----

#[test]
fn spawn_launched_survives_a_cold_start_a_second_store_instance_reads_the_first_ones_write() {
    let scratch = tempfile::tempdir().expect("throwaway dir for a real on-disk store");
    let db_path = scratch
        .path()
        .join("progress.db")
        .to_str()
        .expect("utf8 scratch path")
        .to_string();

    let (progress_store, run_store) = no_stream_extras();
    let driver = Driver {
        host: fixture_bin().into(),
        rigger_bin: "rigger".to_string(),
        progress_store: &progress_store,
        run_store: &run_store,
        scratch_root: String::new(),
        stop_grace: std::time::Duration::from_secs(30),
        handed_env: Vec::new(),
        beat_source: None,
        hold_sink: None,
        containment: common::session_containment(),
    };

    // First "process": open the store, perform one launch, then DROP the store - the
    // shape of a supervisor that recorded a launch and then exited (crash, restart, or
    // simply a fresh `rigger` invocation).
    let first_session = {
        let store = Store::open(&db_path).expect("open a real on-disk progress store");
        let mut o = opts("u104-launch/implementer#0");
        o.run_id = "run-cold-start".to_string();
        let mut launch = driver
            .launch(&AgentDef::default(), "first launch", &o, &store)
            .expect("first launch records and starts");
        reap(&mut launch.child);
        launch.session_id
    }; // `store` dropped here.

    // Second "process": a FRESH Store instance, same path - proves the write is durable
    // on disk, not merely alive in the first instance's own memory.
    let reopened = Store::open(&db_path).expect("reopen the same on-disk progress store");
    let recorded = rigger::progress::read_run(&reopened, "run-cold-start")
        .expect("read the run's progress stream back after reopening");
    assert_eq!(
        recorded.len(),
        1,
        "the launch the first store instance recorded must survive the reopen"
    );
    assert_eq!(recorded[0].type_, TYPE_SPAWN_LAUNCHED);
    let sl: SpawnLaunched = serde_json::from_slice(&recorded[0].data)
        .expect("the on-disk bytes deserialize as SpawnLaunched");
    assert_eq!(sl.spawn, "u104-launch/implementer#0");
    assert_eq!(sl.launch, 0);
    assert_eq!(
        sl.session_id, first_session,
        "the session id the first process minted is the one durable on disk"
    );
    assert_eq!(sl.resumed_from, None);
    assert!(sl.started > 0, "started: {}", sl.started);

    // A second launch, from the SECOND store instance - proves a fresh process can not
    // only READ the prior launch but keep APPENDING to the same on-disk log, the shape a
    // real relaunch-after-restart takes.
    let mut o2 = opts("u104-launch/implementer#0");
    o2.run_id = "run-cold-start".to_string();
    let mut second = driver
        .launch(&AgentDef::default(), "second launch", &o2, &reopened)
        .expect("second launch, from the reopened store, records and starts");
    reap(&mut second.child);
    assert_eq!(
        second.ordinal, 1,
        "the second launch takes the ordinal after the one the reopened store records"
    );

    let recorded =
        rigger::progress::read_run(&reopened, "run-cold-start").expect("read both launches back");
    assert_eq!(
        recorded.len(),
        2,
        "both launches, across two store instances, land on the one log"
    );
    let launches: Vec<u32> = recorded
        .iter()
        .map(|e| {
            serde_json::from_slice::<SpawnLaunched>(&e.data)
                .unwrap()
                .launch
        })
        .collect();
    assert_eq!(launches, vec![0, 1]);
    assert_ne!(
        second.session_id, first_session,
        "a fresh process mints a fresh session id too"
    );
}

// ---- SpawnLaunched: the JSON wire shape tolerates missing and unknown fields ----

#[test]
fn spawn_launched_json_back_compat_the_minimal_pre_resumed_from_shape_still_parses() {
    // The exact minimal shape every fresh launch spec 104 itself performs actually
    // serializes as (`#[serde(skip_serializing_if = "Option::is_none")]` on
    // `resumed_from`), proven here independently of that serializer: a hand-authored
    // record with no `resumed_from` key at all - what an older or partial writer would
    // leave on disk - still parses, and the missing field defaults to `None` rather than
    // failing to parse.
    let minimal =
        r#"{"spawn":"u9/implementer#0","launch":0,"session_id":"s-1","started":1700000000}"#;
    let sl: SpawnLaunched = serde_json::from_str(minimal)
        .expect("a SpawnLaunched record with no resumed_from key must still parse");
    assert_eq!(sl.spawn, "u9/implementer#0");
    assert_eq!(sl.launch, 0);
    assert_eq!(sl.session_id, "s-1");
    assert_eq!(sl.resumed_from, None);
    assert_eq!(sl.started, 1_700_000_000);
}

#[test]
fn spawn_launched_json_forward_compat_an_unknown_future_field_does_not_break_parsing() {
    // No `#[serde(deny_unknown_fields)]` on SpawnLaunched: a later criterion adding a key
    // to the record (closing it on exit is explicitly left to "whichever later criterion
    // reads the stream") must not break an earlier binary's ability to read the rest of
    // an on-disk record that already carries it. Proven directly against the type.
    let from_the_future = r#"{"spawn":"u9/implementer#0","launch":2,"session_id":"s-2",
        "started":1700000001,"resumed_from":"s-1","a_field_this_criterion_never_heard_of":42}"#;
    let sl: SpawnLaunched = serde_json::from_str(from_the_future)
        .expect("an unknown extra field must not break deserialization");
    assert_eq!(sl.launch, 2);
    assert_eq!(sl.resumed_from.as_deref(), Some("s-1"));
}

#[test]
fn spawn_launched_json_back_compat_a_pre_criterion_6_record_with_no_ended_or_class_still_reads_as_open(
) {
    // Criterion 6 (THE STOP) added `ended`/`class` to the SAME record criterion 1 already
    // shipped. Every launch record any run wrote before criterion 6 landed - this file's
    // OWN minimal shape above, unchanged - carries neither key, so for a log a criterion-6
    // binary reads that a pre-criterion-6 one wrote, the type must still parse with both new
    // fields defaulting to `None` - an open record, never silently "closed" by the missing
    // key.
    let pre_criterion_6 =
        r#"{"spawn":"u9/implementer#0","launch":0,"session_id":"s-1","started":1700000000}"#;
    let sl: SpawnLaunched = serde_json::from_str(pre_criterion_6)
        .expect("a record with no ended/class keys must still parse");
    assert_eq!(
        sl.ended, None,
        "a missing ended key must default to None, not fail to parse"
    );
    assert_eq!(
        sl.class, None,
        "a missing class key must default to None, not fail to parse"
    );
}

// ---- Driver: the empty-string field fallbacks, reachable only by direct construction ----

#[test]
fn launch_resolves_an_empty_rigger_bin_to_the_literal_rigger_on_path() {
    // `Driver.rigger_bin`'s own doc comment: empty resolves to `"rigger"` on $PATH. Every
    // implementer test sets it explicitly (`"rigger"` or a custom path); this proves the
    // EMPTY-STRING branch itself, reachable because the field is `pub` - a caller can
    // build `Driver { rigger_bin: String::new(), .. }` directly, not only through
    // `Driver::default()`, which sets a literal non-empty value and so never exercises
    // this branch.
    let (progress_store, run_store) = no_stream_extras();
    let driver = Driver {
        host: fixture_bin().into(),
        rigger_bin: String::new(),
        progress_store: &progress_store,
        run_store: &run_store,
        scratch_root: String::new(),
        stop_grace: std::time::Duration::from_secs(30),
        handed_env: Vec::new(),
        beat_source: None,
        hold_sink: None,
        containment: common::session_containment(),
    };
    let store = Store::open(":memory:").expect("in-memory store for a pure-argv assertion");
    let mut launch = driver
        .launch(
            &AgentDef::default(),
            "task",
            &opts("u/implementer#0"),
            &store,
        )
        .expect("an empty rigger_bin must not fail the launch");
    reap(&mut launch.child);

    let i = launch
        .args
        .iter()
        .position(|x| x == "--mcp-config")
        .expect("--mcp-config is always present");
    let cfg: serde_json::Value =
        serde_json::from_str(&launch.args[i + 1]).expect("mcp-config is valid JSON");
    assert_eq!(
        cfg["mcpServers"]["rigger"]["command"], "rigger",
        "an empty rigger_bin resolves to the literal on $PATH, never an empty argv token"
    );
}

// ---- spec 313: the session is allowed to write in its own scratch and no other folder ----

#[test]
#[cfg(unix)]
fn a_launch_allows_writes_in_the_spawns_own_scratch_and_names_no_other_folder() {
    let dir = tempfile::tempdir().expect("a folder outside the project");
    let base = dir
        .path()
        .canonicalize()
        .expect("the folder's resolved path");
    std::fs::create_dir(base.join("real")).expect("a scratch root");
    std::os::unix::fs::symlink(base.join("real"), base.join("link")).expect("a link to it");
    let root = |name: &str| base.join(name).to_string_lossy().into_owned();
    let id = "u313/implementer#0";
    let rule = |name: &str| {
        format!(
            "Edit(/{}/agent-scratch/r313/u313_2fimplementer_230/**)",
            root(name)
        )
    };
    // (scratch root, persona, session resumed, the path rules the launch allows)
    let rows = [
        (root("real"), "persona", "", vec![rule("real")]),
        (root("real"), "persona", "s-earlier", vec![rule("real")]),
        (String::new(), "persona", "", Vec::new()),
        // A rule covers a linked path only beside one for where the link leads, and with no
        // persona file the container does not exist yet.
        (root("link"), "", "", vec![rule("link"), rule("real")]),
        // The host reads a rule's path as a pattern: what a folder is named is no pattern.
        (
            root(r"a[b]*c\d"),
            "persona",
            "",
            vec![rule(r"a\[b\]\*c\\\\d")],
        ),
    ];
    for (scratch_root, persona, resumed_from, allowed) in rows {
        let (progress_store, run_store) = no_stream_extras();
        let driver = Driver {
            host: fixture_bin().into(),
            rigger_bin: "rigger".to_string(),
            progress_store: &progress_store,
            run_store: &run_store,
            scratch_root: scratch_root.clone(),
            stop_grace: std::time::Duration::from_secs(30),
            handed_env: Vec::new(),
            beat_source: None,
            hold_sink: None,
            containment: common::session_containment(),
        };
        let store = Store::open(":memory:").expect("in-memory progress store");
        let mut o = opts(id);
        o.run_id = "r313".to_string();
        o.system_prompt = persona.to_string();
        o.resumed_from = resumed_from.to_string();
        let mut launch = driver
            .launch(&AgentDef::default(), "task", &o, &store)
            .expect("the launch starts");
        reap(&mut launch.child);

        let row = format!(
            "scratch root {scratch_root:?}, persona {persona:?}, resumed from {resumed_from:?}"
        );
        let flag = launch.args.iter().position(|x| x == "--allowed-tools");
        let tools = &launch.args[flag.expect("--allowed-tools is always present") + 1];
        let rules: Vec<&str> = tools.split(',').filter(|t| t.contains('(')).collect();
        assert_eq!(rules, allowed, "{row}");
        assert!(!launch.args.iter().any(|x| x == "--add-dir"), "{row}");
    }
}

/// Guards every test in this file that reads or writes the real process `PATH` - `cargo
/// test` runs the functions in one binary as concurrent threads by default, and a
/// concurrent env read racing a concurrent env write is a hazard at the POSIX
/// `setenv`/`getenv` level regardless of which keys either side touches (same discipline
/// `tests/common/mod.rs`'s `env_test_lock` documents). Only one
/// test in this file touches `PATH` today; the lock stays so a future addition here does
/// not have to rediscover the hazard.
static PATH_TEST_LOCK: Mutex<()> = Mutex::new(());

#[test]
#[cfg(unix)]
fn launch_resolves_an_empty_bin_to_the_literal_claude_found_on_path() {
    // Same fallback convention as `crate::driver::cli::Driver` (`cli.rs:40`), extended
    // here to this driver's own `bin` field - and, unlike that sibling copy (which no
    // test in cli.rs's own suite exercises either), closed end-to-end here: a real PATH
    // entry named `claude` (the checked-in fixture, staged under that name in a
    // throwaway dir and PREPENDED to the real PATH so the fixture's own `#!/bin/sh`
    // shebang and the coreutils it calls keep resolving) proves an empty `bin` resolves
    // to the literal `"claude"` and is actually found and run - not merely that the
    // private fallback method returns a string nobody ever spawns.
    let _guard = PATH_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());

    let bindir = tempfile::tempdir().expect("throwaway PATH dir");
    let claude_path = bindir.path().join("claude");
    std::fs::copy(fixture_bin(), &claude_path).expect("stage the fixture as `claude`");
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perm = std::fs::metadata(&claude_path).unwrap().permissions();
        perm.set_mode(0o755);
        std::fs::set_permissions(&claude_path, perm).expect("chmod staged claude");
    }

    let orig_path = std::env::var_os("PATH").unwrap_or_default();
    let new_path = std::env::join_paths(
        std::iter::once(bindir.path().to_path_buf()).chain(std::env::split_paths(&orig_path)),
    )
    .expect("join synthetic PATH");
    std::env::set_var("PATH", new_path);

    let (progress_store, run_store) = no_stream_extras();
    let driver = Driver {
        host: rigger::claude_auth::SessionHost::default(),
        rigger_bin: "rigger".to_string(),
        progress_store: &progress_store,
        run_store: &run_store,
        scratch_root: String::new(),
        stop_grace: std::time::Duration::from_secs(30),
        handed_env: Vec::new(),
        beat_source: None,
        hold_sink: None,
        containment: common::session_containment(),
    };
    let store = Store::open(":memory:").expect("in-memory store");
    let result = driver.launch(
        &AgentDef::default(),
        "task",
        &opts("u/implementer#0"),
        &store,
    );

    std::env::set_var("PATH", orig_path);

    let mut launch = result.expect("an empty bin resolves to `claude` and is found on PATH");
    reap(&mut launch.child);
}

// ---- spawn(): a failed task write ends the launch through its reaper ----

// Unix only: it reads or signals a process through the unix signal helpers.
#[cfg(unix)]
#[test]
fn a_failed_task_write_reaps_the_child_and_names_its_error() {
    // The host writes the first message on a thread of its own, so a write that fails ends
    // nothing by itself: the session ends as any session with no result does, reaped through
    // the one handle that spawned it, and the write's error lands as a progress line. No
    // implementer test drives this branch at all (every one of them uses
    // `claude-code-echo-agent.sh`, which always reads the first stdin line) - this closes that
    // gap, and proves from OUTSIDE the host's own `Child` handle that no child survives the
    // spawn, the only vantage that can (see this file's module doc, point 3).
    //
    // DETERMINISM, NOT A RACE: the fixture never reads its stdin at all and exits almost
    // immediately. A write of a task bigger than the pipe's kernel buffer (Linux default
    // 64 KiB, never resized by this driver) cannot fully complete while ANY reader
    // remains, so it necessarily blocks until the fixture's exit closes the read end - at
    // which point it fails with a broken pipe. That holds regardless of how the write and
    // the fixture's exit interleave in time, so - unlike racing a write against a process
    // that might close stdin fast - there is no flake window here.
    let (progress_store, run_store) = no_stream_extras();
    let driver = Driver {
        host: fixture_script("claude-code-never-reads-stdin-agent.sh").into(),
        rigger_bin: "rigger".to_string(),
        progress_store: &progress_store,
        run_store: &run_store,
        scratch_root: String::new(),
        stop_grace: std::time::Duration::from_secs(30),
        handed_env: Vec::new(),
        beat_source: None,
        hold_sink: None,
        containment: common::session_containment(),
    };
    let pid_dir = tempfile::tempdir().expect("throwaway dir for the fixture's pid file");
    let pid_file = pid_dir.path().join("child.pid");

    let mut o = opts("u104-launch/implementer#0");
    o.run_id = "run-stdin-failure".to_string();
    o.env = vec![(
        "RIGGER_TEST_NEVER_READ_PID_FILE".to_string(),
        pid_file.to_string_lossy().into_owned(),
    )];
    let oversized_task = "x".repeat(8 * 1024 * 1024); // 8 MiB: far past any pipe buffer.

    let err = driver
        .spawn(&AgentDef::default(), &oversized_task, &o, &no_emit)
        .expect_err("a session that ended with no result must not report success");
    assert!(err.0.contains("u104-launch/implementer#0"), "{}", err.0);
    assert!(err.0.contains("ended with no result"), "{}", err.0);

    // The durable claim landed before the child started, and the launch's close names the
    // fault it ended as.
    let recorded = rigger::progress::read_run(&progress_store, "run-stdin-failure")
        .expect("read the run's progress stream");
    let launches: Vec<SpawnLaunched> = recorded
        .iter()
        .filter(|e| e.type_ == TYPE_SPAWN_LAUNCHED)
        .map(|e| serde_json::from_slice(&e.data).expect("a SpawnLaunched body"))
        .collect();
    let closes: Vec<(Option<&str>, Option<&str>)> = launches
        .iter()
        .map(|record| (record.ended.as_deref(), record.class.as_deref()))
        .collect();
    assert_eq!(closes, vec![(None, None), (Some("fault"), Some("unknown"))]);

    // The write's error, named on the spawn's progress.
    let activities: Vec<String> = recorded
        .iter()
        .filter(|e| e.type_ == TYPE_AGENT_PROGRESS)
        .map(|e| {
            serde_json::from_slice::<AgentProgress>(&e.data)
                .expect("an AgentProgress body")
                .activity
        })
        .collect();
    assert!(
        activities
            .iter()
            .any(|line| line == "stream (task write failed): Broken pipe (os error 32)"),
        "{activities:?}"
    );

    // The postcondition itself: a REAL pid, read back independently of the `Child` handle
    // the host already reaped, is no longer alive. The fixture only ever gets to write this
    // file if it actually ran - so its presence also proves the process existed at all, not
    // merely that `Command::spawn` was attempted.
    let pid_text =
        std::fs::read_to_string(&pid_file).expect("the fixture wrote its own pid before exiting");
    let pid: u32 = pid_text
        .trim()
        .parse()
        .unwrap_or_else(|e| panic!("pid file {pid_text:?} did not parse: {e}"));
    assert!(
        !common::is_alive(pid),
        "child pid {pid} must not survive a failed write - it must be reaped, not leaked"
    );
}
