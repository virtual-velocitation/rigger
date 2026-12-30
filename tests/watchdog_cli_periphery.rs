//! CLI periphery for spec 69, criterion 2 - `rigger watch`, the driver-independent watchdog
//! (`cmd_watch`, `watch_poll`, `parse_watch_args` in `src/main.rs`; the pure core they compose,
//! `src/watch.rs`, is a separate library module with its own owner below).
//!
//! WHY THIS FILE, DISTINCT FROM THE IMPLEMENTER'S OWN `mod tests`. `cmd_watch`, `watch_poll`,
//! and `parse_watch_args` are PRIVATE, non-`pub` free functions inside the `rigger` BINARY crate
//! (`src/main.rs`), not the `rigger` LIBRARY crate - so an integration-test binary under `tests/`
//! cannot call any of them directly (mirrors `tests/validate_behind_the_tree_periphery.rs`'s
//! identical situation for `cmd_validate`'s advisory helpers). The implementer's own colocated
//! tests already prove `watch_poll`'s composition and `parse_watch_args`'s parsing exhaustively -
//! but every one of those calls the function DIRECTLY, in the SAME compilation unit, against an
//! INJECTED `StoreLocation` it builds by hand. None of them ever calls `cmd_watch` itself (grep
//! confirms exactly one call site in the whole crate: the `"watch" => cmd_watch(...)` dispatch
//! arm) - so nothing proves: real `argv` dispatch through `main()`'s match and its `Result` ->
//! exit-code wiring; `require_store_dir()`'s real cwd walk (a store an operator actually has,
//! not a location a test built by hand); or `cmd_watch`'s OWN control flow - the `--once` branch
//! that must actually terminate the process, and the streaming branch's loop/`sleep`/re-poll
//! against a store that keeps changing while the process runs, which no synchronous single-call
//! unit test can exercise by construction. That is the API-and-integration edge this file owns:
//! the compiled `rigger watch` binary, driven for real, over real time, against a real store.
//! Spec 138's overdue-obligation signal is driven through the same binary: its line printed past a
//! declared age bound, over an obligation older than the current run, and its absence with no
//! bound. So is spec 201's: every open question about the run's spec, from any run, never overdue,
//! printed again by a streaming watch once it is restated, claimed on or an "I don't know" is said to it.
//! So is spec 168's CI reading: the red check of the current run's item, read through a stand-in `gh`.
//!
//! NOT OWNED here: `watch::detect`/`Signal`/`Anomaly`/`WatchInputs`/`Dedup`/the threshold
//! constants (`src/watch.rs`) - the pure domain core, exhaustively covered by the implementer's
//! own inside-out tests there (every signal, every boundary - e.g. the exact 30-minute
//! dead-driver bound, the reject-recurrence cause-reset rule - already pinned, including a
//! completed mutation-testing pass per the run's own decision log). Those items are `pub` only
//! so `main.rs` (a different crate root) can reach them; their real external boundary is
//! reachability from the compiled CLI, which the tests below prove by driving `cmd_watch` end to
//! end rather than re-asserting the same pure-function outputs a second time.

use crate::common;

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use common::assert_names;
use common::cli::now_nanos;
use common::cli::run_rigger;
use common::cli::run_rigger_envs;
use common::cli::run_stream_identity;
use common::cli::seed_order_signature;
use common::cli::seed_run_events;
use common::cli::start_run;
use common::cli::temp_project;
use common::cli::temp_store_project;
use common::fixtures::{git_ok, git_ok_with_identity, git_out};
use common::repo::stub_path;
use rigger::child_tree::line_channel;
use rigger::eventstore::namespace::Namespaced;
use rigger::eventstore::sqlite::Store;

// --- `rigger watch --once`: the composition root, driven through the real binary ---

/// Runs `rigger watch --once` in `root`, asserts it exits 0 (`why`), and returns its non-empty
/// stdout lines.
fn watch_once(root: &Path, why: &str) -> Vec<String> {
    let (out, err, ok) = run_rigger(root, &["watch", "--once"]);
    assert!(ok, "{why}: {err}");
    out.lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// A streaming `rigger watch --interval 1` in `root`, its stdout and stderr piped.
fn spawn_streaming_watch(root: &Path) -> std::process::Child {
    common::rigger_courier()
        .args(["watch", "--interval", "1"])
        .current_dir(root)
        .env("RIGGER_NO_DASH", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn `rigger watch`")
}

/// The headline boundary proof: a project seeded (via a real store, not an injected
/// `StoreLocation`) with an escalated unit and a stalled frontier, watched through the REAL
/// compiled `rigger watch --once` - proving `main()`'s dispatch, `require_store_dir()`'s cwd
/// walk, and `watch_poll`'s I/O all compose to print exactly what an operator would see,
/// naming signal, subject, and response for each anomaly, in Design order, and exiting 0.
#[test]
fn watch_once_reports_anomalies_through_the_real_compiled_binary_naming_signal_subject_and_response(
) {
    let proj = temp_store_project();
    let root = proj.path();
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-esc"}"#),
            ("UnitEscalated", r#"{"id":"u-esc"}"#),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"a"}"#,
            ),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"b"}"#,
            ),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"c"}"#,
            ),
        ],
    );

    let lines = watch_once(root, "rigger watch --once must exit 0 on a healthy store");
    assert_eq!(
        lines.len(),
        2,
        "expected one line per anomaly, in Design order (escalated before frontier-stall): {lines:?}"
    );
    assert_names(
        &lines[0],
        &["escalated blockers", "u-esc", "rigger-handle-an-escalation"],
        "line 1 must name signal, subject, and response",
    );
    assert_names(
        &lines[1],
        &[
            "frontier progress",
            "u-stall/implementer#0",
            "stop the driver and diagnose",
        ],
        "line 2 must name signal, subject, and response",
    );
}

/// The clean-store counterpart: an initialized but otherwise empty store (the shape right
/// after `rigger run` first creates `.rigger/events.db`, before any unit has moved) reports NO
/// anomalies and exits 0 through the real binary - proving the no-anomaly path is not merely a
/// property of the pure `detect()` fold but of the whole composed command.
#[test]
fn watch_once_on_a_freshly_initialized_store_reports_nothing_and_exits_cleanly() {
    let proj = temp_store_project();
    let root = proj.path();

    let (out, err, ok) = run_rigger(root, &["watch", "--once"]);
    assert!(ok, "watch --once must exit 0 on a clean store: {err}");
    assert!(
        out.trim().is_empty(),
        "a clean store must print nothing: {out:?}"
    );
}

/// WATCH READS THE ITEM'S CI (spec 168): over a run started from `specs/x.md`, the compiled
/// `rigger watch --once` names the failed check on the tip of `rigger/item/x` where the
/// repository holds it, on `rigger-run`'s where it holds that alone, and nothing where it holds
/// neither. Each branch has a commit of its own, and `gh` is a stand-in that fails every commit's
/// check, so the commit the line names is the one the watch chose.
#[test]
fn watch_once_reads_ci_at_the_tip_of_the_current_runs_item() {
    for (held, read) in [
        (&["rigger-run", "rigger/item/x"][..], Some("rigger/item/x")),
        (&["rigger/item/x", "rigger/item/y"], Some("rigger/item/x")),
        (&["rigger-run", "rigger/item/y"], Some("rigger-run")),
        (&["rigger/item/y"], None),
    ] {
        let proj = temp_store_project();
        let root = proj.path();
        for branch in held {
            git_ok_with_identity(root, &["commit", "-q", "--allow-empty", "-m", branch]);
            git_ok(root, &["branch", branch]);
        }
        start_run(root, "r", "specs/x.md");
        let bin = tempfile::tempdir().unwrap();
        let path = stub_path(bin.path(), "gh", Some("gh-failed-check.sh"));

        let (out, err, ok) = run_rigger_envs(root, &["watch", "--once"], &[("PATH", &path)]);

        assert!(ok, "{held:?}: {err}");
        let expected = read.map_or(String::new(), |branch| {
            format!(
                "ci checks: {} - 1 check(s) failed on the run tip: build-test (respond: read the \
                 failed logs with gh run view --log-failed and fix at root before the next \
                 landing)\n",
                git_out(root, &["rev-parse", branch])
            )
        });
        assert_eq!(out, expected, "{held:?}: {err}");
    }
}

/// Seed an out-of-order TAIL on the run stream - spec 71's own corruption signature, the shape
/// a stale (pre-append-guard) writer leaves: delete the stream's revision-0 row (recorded before
/// the run's boundary) and reissue it at the newest position, exactly the shape `Store::append`
/// itself refuses, so it can only be reproduced around it with a raw connection. The reissued
/// row now sits after the boundary in the log, so `watch_poll`'s read of the run holds it where
/// the log recorded it (spec 101: a one-shot command reads the run, never the whole log) and the
/// run's legitimate anomalies compose with it in the SAME store.
fn seed_out_of_order_tail(root: &Path) {
    let db = root.join(".rigger").join("events.db");
    // The schema is already laid down by the `seed_run_events`/`seed_store` call this
    // combined scenario always makes first; opening again here is a no-op, kept for the same
    // self-contained-precondition reason `seed_order_signature` opens it.
    Store::open(db.to_str().unwrap()).unwrap();
    let stream = format!("{}run", Namespaced::prefix_for(&run_stream_identity(root)));
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute(
        "DELETE FROM events WHERE stream = ?1 AND revision = 0",
        [&stream],
    )
    .unwrap();
    let ts = now_nanos();
    conn.execute(
        "INSERT INTO events (stream, type, id, data, meta, valid_from, recorded_at, revision)
         VALUES (?1, 'E', 'reissued', X'7b7d', '{}', ?2, ?2, 0)",
        rusqlite::params![stream, ts],
    )
    .unwrap();
}

/// The shared consolidation's own periphery proof (spec 69 c2 round 2,
/// `d-u69c2r2-consolidate-order-signatures`): `watch::order_signatures` is now the ONE
/// detector both `rigger validate`
/// (`tests/cli.rs::validate_detects_a_stream_whose_position_order_and_revision_order_disagree`)
/// and this command's own store-integrity signal call - reachable from TWO DIFFERENT
/// composition roots. Proving the algorithm through `rigger validate` says nothing about
/// whether `watch_poll`'s OWN wiring (the read of the run it judges, `detect`'s signal-6 fold,
/// `out_of_order_streams`' delegation) still reaches it correctly through THIS command - a
/// regression here (e.g. a read that hands the run back in revision order, hiding the
/// disorder, or `detect` dropping the signal-6 arm) would leave every pure `watch::` unit test green while `rigger watch` itself silently
/// stopped reporting store corruption. Drives the REAL compiled binary against a REAL sqlite
/// store carrying a genuine out-of-order revision (not an injected `WatchInputs`), pinned to
/// the exact reported values like the validate counterpart, not a loose digit match.
#[test]
fn watch_once_reports_a_store_integrity_anomaly_through_the_real_compiled_binary() {
    let proj = temp_project();
    let root = proj.path();
    seed_order_signature(root, &run_stream_identity(root), now_nanos());

    let lines = watch_once(
        root,
        "watch --once must exit 0 even on a store-integrity anomaly (report-only, like every \
         other signal)",
    );
    assert_eq!(
        lines.len(),
        1,
        "a store with exactly one disordered stream must report exactly one anomaly, no \
         spurious extras from an unrealistic recorded_at: {lines:?}"
    );
    assert_names(
        &lines[0],
        &[
            "store integrity",
            "run",
            "2 row(s) where position order and revision order disagree",
            "docs/architecture.md, section 5.1.3",
        ],
        "the store-integrity line must name signal, subject, exact row count, and the repair \
         doc together",
    );
}

/// `require_store_dir()`'s real "no store anywhere" refusal, reached only through `cmd_watch`'s
/// own composition (the implementer's tests always hand `watch_poll` a `StoreLocation` they
/// built by hand, so this refusal path is never exercised there). A project with no `.rigger` at
/// all must exit non-zero and NAME the reason on stderr, never panic or silently fabricate a
/// store (spec 05's own store-opening discipline, which every courier - and now `watch` - must
/// honor identically).
#[test]
fn watch_refuses_a_project_with_no_rigger_store_at_all_through_the_real_binary() {
    let proj = temp_project();
    let root = proj.path();
    // Deliberately no `seed_store`: no `.rigger` dir exists anywhere under `root`.

    let (out, err, ok) = run_rigger(root, &["watch", "--once"]);
    assert!(
        !ok,
        "watch must refuse a project with no rigger store, not silently succeed: stdout={out:?}"
    );
    assert!(
        err.contains("no rigger store found"),
        "the refusal must name the reason: {err}"
    );
}

/// `parse_watch_args`'s error path, surfaced through `main()`'s real `Result` -> exit-code wire
/// (`Err(e) => { eprintln!("rigger: {{e}}"); 1 }`) rather than asserted as a bare `Result::Err` in
/// isolation - proving an operator who fat-fingers a flag gets a clean non-zero exit and a
/// message naming the bad argument, never a panic.
#[test]
fn watch_rejects_an_unknown_flag_through_the_real_binary_with_a_nonzero_exit() {
    let proj = temp_store_project();
    let root = proj.path();

    let (out, err, ok) = run_rigger(root, &["watch", "--bogus"]);
    assert!(
        !ok,
        "an unknown watch flag must exit non-zero: stdout={out}"
    );
    assert!(
        err.contains("watch: unknown argument"),
        "stderr must name the bad flag: {err}"
    );
}

// --- `rigger watch` (streaming, no `--once`): the loop, live, over real time ---

/// The one thing no synchronous, single-call unit test can prove: that STREAMING mode (no
/// `--once`) is not one-shot - it stays alive, re-polls a store that keeps changing while the
/// process runs, prints a NEWLY appearing anomaly on a later poll, and (in-process `Dedup`,
/// exercised across REAL loop iterations, not one hand-fed `Vec` at a time) suppresses that same
/// anomaly again once it has already been printed once. `cmd_watch`'s loop, its `--interval`
/// wiring, and `watch::Dedup`'s composition into it are called from exactly one production site
/// and zero prior tests; this drives all three together, live.
#[test]
fn watch_without_once_streams_and_re_polls_a_live_mutating_store_until_killed() {
    let proj = temp_store_project();
    let root = proj.path();

    let mut child = spawn_streaming_watch(root);
    let stdout = child.stdout.take().expect("watch stdout is piped");

    let (rx, _reader) = line_channel(stdout);

    // Phase 1: the store is clean. The first poll (immediate, before any sleep) must print
    // nothing, and the process must still be running afterward - streaming mode does not exit
    // just because one poll found nothing to report.
    assert!(
        rx.recv_timeout(Duration::from_millis(700)).is_err(),
        "a clean first poll must print nothing"
    );
    assert!(
        child.try_wait().expect("try_wait").is_none(),
        "streaming `rigger watch` must not exit on its own after a clean poll"
    );

    // Phase 2: mutate the store WHILE the child is alive - the shape no injected, one-shot
    // `WatchInputs` can stand in for.
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-live"}"#),
            ("UnitEscalated", r#"{"id":"u-live"}"#),
        ],
    );

    // Phase 3: within a few 1s poll cycles, the new anomaly must appear on stdout.
    let line = rx
        .recv_timeout(Duration::from_secs(8))
        .ok()
        .and_then(Result::ok)
        .expect("streaming watch never re-polled the live store and printed the new anomaly");
    assert_names(
        &line,
        &[
            "escalated blockers",
            "u-live",
            "rigger-handle-an-escalation",
        ],
        "the re-polled line must name signal, subject, and response",
    );

    // Phase 4: the SAME anomaly, still present at the same magnitude on the next poll(s), must
    // be suppressed - `Dedup` composed into the real loop, not asserted as a bare struct.
    assert!(
        rx.recv_timeout(Duration::from_millis(1500)).is_err(),
        "a persisting anomaly at the same magnitude must be deduped on the next real poll"
    );

    let _ = child.kill();
    let _ = child.wait();
}

/// The fault-tolerance boundary streaming mode exists for (spec 69 Design: "it must work with
/// the driver dead" - the watchdog reads only store, process table, and status, NEVER the
/// driver, exactly the process that may be dead). A transient store-read failure - a torn or
/// corrupted read racing a concurrent writer - must be reported and RETRIED on the next poll,
/// never treated as fatal: a watchdog armed unattended under a background monitor that dies on
/// the very first store hiccup recreates, one level up, the exact "a monitor that quietly
/// stops monitoring" failure this whole command exists to catch. No synchronous single-call
/// unit test can prove this (it needs a real process surviving a real fault over real time),
/// mirroring `watch_without_once_streams_and_re_polls_a_live_mutating_store_until_killed`'s own
/// live-process shape.
#[test]
fn watch_streaming_survives_a_transient_store_read_failure_and_recovers() {
    let proj = temp_store_project();
    let root = proj.path();
    let db_path = root.join(".rigger").join("events.db");
    let good_bytes = std::fs::read(&db_path).expect("read the seeded store");

    let mut child = spawn_streaming_watch(root);
    let stdout = child.stdout.take().expect("watch stdout is piped");
    let stderr = child.stderr.take().expect("watch stderr is piped");

    let (out_rx, _out_reader) = line_channel(stdout);
    let (err_rx, _err_reader) = line_channel(stderr);

    // Phase 1: a clean first poll prints nothing and the process stays alive.
    assert!(
        out_rx.recv_timeout(Duration::from_millis(700)).is_err(),
        "a clean first poll must print nothing"
    );
    assert!(child.try_wait().expect("try_wait").is_none());

    // Phase 2: corrupt the store mid-stream (the exact fault a torn or racing write can leave
    // behind) - a store-read failure squarely inside `watch_poll`'s own fallible operations.
    std::fs::write(&db_path, b"not a database, deliberately corrupted mid-poll")
        .expect("corrupt the store");

    // Phase 3: the process must survive the failing poll(s), reporting the failure on stderr
    // rather than dying silently or propagating it out of the process.
    let err_line = err_rx
        .recv_timeout(Duration::from_secs(5))
        .ok()
        .and_then(Result::ok)
        .expect(
            "a transient store-read failure must be reported on stderr, not silently swallowed",
        );
    assert!(
        err_line.contains("watch") && err_line.contains("poll"),
        "stderr must name the poll failure: {err_line}"
    );
    assert!(
        child.try_wait().expect("try_wait").is_none(),
        "a transient store-read failure must not kill the streaming watchdog"
    );

    // Phase 4: repair the store - the watchdog must resume reporting on its own, on a LATER
    // poll, never requiring a restart.
    std::fs::write(&db_path, &good_bytes).expect("restore the store");
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-recovered"}"#),
            ("UnitEscalated", r#"{"id":"u-recovered"}"#),
        ],
    );
    let line = out_rx
        .recv_timeout(Duration::from_secs(8))
        .ok()
        .and_then(Result::ok)
        .expect("streaming watch never recovered and resumed reporting after the store healed");
    assert!(
        line.contains("escalated blockers") && line.contains("u-recovered"),
        "the recovered poll must report the new anomaly: {line}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

// --- The criterion's own literal combination, and streaming's other dedup half ---
//
// The two tests below close the only sub-clauses of spec 69's own Done-when text for THE
// WATCHDOG left proven exclusively inside-out (`src/watch.rs::a_store_seeded_with_a_multi_
// result_spawn_an_escalated_unit_reject_recurrence_three_and_an_out_of_order_tail_prints_
// one_line_each` calls `detect()` directly with a hand-built `WatchInputs`; `src/watch.rs::
// dedup_re_alerts_when_the_magnitude_increments` calls `Dedup::step` directly with bare
// `Anomaly` values) - neither has ever been driven through the compiled `rigger watch`
// binary, the composition this file exists to own (module doc above). The pure core is
// already correct and mutation-tested (peer decision `d-u69c3-mutation-accounting`:
// `watch.rs:296 reject_recurrence_streak` fully caught); what was missing is proof that
// `main()`'s dispatch, `watch_poll`'s real store read, and the streaming loop's real
// `Dedup` actually WIRE that correct core to an operator's terminal for these two shapes.

/// The criterion's own combined scenario, verbatim (spec 69 Done-when): "a store seeded with
/// a multi-result spawn, an escalated unit, a unit at reject-recurrence three, and an
/// out-of-order tail prints one line per anomaly naming signal, subject, and response skill",
/// all FOUR anomalies in ONE store, through the real compiled `rigger watch --once`, in
/// Design order. Every other test in this file drives at most two signals in one store (the
/// headline test above: escalated + frontier-stall; the store-integrity test: that signal
/// alone); this is the one place the whole combination is proven end to end rather than
/// piecewise, closing the gap the module doc's own reasoning implies - a regression that
/// narrowed `watch_poll`'s real read (e.g. dropping a signal arm) could leave every piecewise CLI test above green while the
/// combined shape a real operator's store actually presents silently lost a line.
#[test]
fn watch_once_reports_the_criterions_own_multi_anomaly_scenario_through_the_real_compiled_binary() {
    let proj = temp_store_project();
    let root = proj.path();
    seed_run_events(
        root,
        &[
            // Revision 0, recorded before the run and reissued below; then the run's boundary.
            ("E", "{}"),
            ("RunStarted", r#"{"run":"watch-run"}"#),
            ("UnitStarted", r#"{"id":"u-esc"}"#),
            ("UnitEscalated", r#"{"id":"u-esc"}"#),
            ("UnitStarted", r#"{"id":"u-fail"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-fail","attempts":1,"cause":"gate:fmt"}"#,
            ),
            ("UnitStarted", r#"{"id":"u-fail"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-fail","attempts":2,"cause":"gate:fmt"}"#,
            ),
            ("UnitStarted", r#"{"id":"u-fail"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-fail","attempts":3,"cause":"gate:fmt"}"#,
            ),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"a"}"#,
            ),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"b"}"#,
            ),
            (
                "SpawnResult",
                r#"{"id":"u-stall/implementer#0","output":"c"}"#,
            ),
        ],
    );
    seed_out_of_order_tail(root);

    let lines = watch_once(
        root,
        "rigger watch --once must exit 0 even with every anomaly firing at once",
    );
    assert_eq!(
        lines.len(),
        4,
        "one line per anomaly, four anomalies seeded together, in Design order: {lines:?}"
    );
    assert_names(
        &lines[0],
        &["escalated blockers", "u-esc", "rigger-handle-an-escalation"],
        "line 1 (Design order: escalated blockers first)",
    );
    assert_names(
        &lines[1],
        &[
            "reject-recurrence trend",
            "u-fail",
            "reject-recurrence #3",
            "gate:fmt",
            "rigger-diagnose-churn",
        ],
        "line 2 (the unit at reject-recurrence three, its cause named)",
    );
    assert_names(
        &lines[2],
        &[
            "frontier progress",
            "u-stall/implementer#0",
            "stop the driver and diagnose",
        ],
        "line 3 (the multi-result spawn)",
    );
    assert_names(
        &lines[3],
        &[
            "store integrity",
            "run",
            "1 row(s) where position order and revision order disagree",
        ],
        "line 4 (the out-of-order tail, store integrity sorts last)",
    );
}

/// The criterion's other still-inside-out-only half, verbatim (spec 69 Done-when):
/// "streaming mode dedupes a persisting anomaly until it clears and re-alerts a churn count
/// on each increment". `watch_without_once_streams_and_re_polls_a_live_mutating_store_
/// until_killed` above already proves live dedup SUPPRESSION through the real binary, but
/// only for `Escalated`, a magnitude-0 signal that can never climb - it cannot exercise
/// re-alert-on-increment by construction. This test drives the one signal that DOES carry a
/// climbing magnitude (`RejectRecurrence`, spec 69 Design: "counted and re-alerted PER
/// FAILURE CAUSE") through a real streaming process, live: below threshold (silent) -> the
/// streak crosses 3 (first alert) -> holds at 3 (deduped) -> climbs to 4 (RE-alerts under the
/// same signal+subject key, not suppressed as a repeat of the magnitude-3 line already
/// printed) - the one behavior no synchronous single-call unit test can exercise, since it
/// needs a real process re-polling a store that keeps changing while it runs.
#[test]
fn watch_streaming_re_alerts_a_reject_recurrence_churn_count_on_each_increment() {
    let proj = temp_store_project();
    let root = proj.path();
    // Two same-cause failures: below the diagnose threshold of three, must stay silent.
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-churn"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-churn","attempts":1,"cause":"gate:fmt"}"#,
            ),
            ("UnitStarted", r#"{"id":"u-churn"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-churn","attempts":2,"cause":"gate:fmt"}"#,
            ),
        ],
    );

    let mut child = spawn_streaming_watch(root);
    let stdout = child.stdout.take().expect("watch stdout is piped");

    let (rx, _reader) = line_channel(stdout);

    // Phase 1: two same-cause failures is below threshold - the first (immediate) poll must
    // print nothing, and the process must still be running.
    assert!(
        rx.recv_timeout(Duration::from_millis(700)).is_err(),
        "two same-cause failures is below the reject-recurrence threshold: must be silent"
    );
    assert!(child.try_wait().expect("try_wait").is_none());

    // Phase 2: a third same-cause failure crosses the threshold, live - the churn count's
    // FIRST alert, magnitude 3.
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-churn"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-churn","attempts":3,"cause":"gate:fmt"}"#,
            ),
        ],
    );
    let first = rx
        .recv_timeout(Duration::from_secs(8))
        .ok()
        .and_then(Result::ok)
        .expect("crossing the reject-recurrence threshold live must alert");
    assert!(
        first.contains("reject-recurrence trend")
            && first.contains("u-churn")
            && first.contains("reject-recurrence #3"),
        "the first churn alert must name the streak at 3: {first}"
    );

    // Phase 3: the SAME streak, unchanged, on the next real poll(s): deduped.
    assert!(
        rx.recv_timeout(Duration::from_millis(1500)).is_err(),
        "a persisting churn count at the SAME magnitude must stay deduped"
    );

    // Phase 4: the churn count CLIMBS to 4, live - re-alerts under the same signal+subject
    // key (Done-when: "re-alerts a churn count on each increment"), never suppressed as a
    // repeat of the magnitude-3 alert already printed.
    seed_run_events(
        root,
        &[
            ("UnitStarted", r#"{"id":"u-churn"}"#),
            (
                "UnitFailed",
                r#"{"id":"u-churn","attempts":4,"cause":"gate:fmt"}"#,
            ),
        ],
    );
    let second = rx
        .recv_timeout(Duration::from_secs(8))
        .ok()
        .and_then(Result::ok)
        .expect("the churn count climbing from 3 to 4 must re-alert live, not stay deduped");
    assert!(
        second.contains("reject-recurrence trend")
            && second.contains("u-churn")
            && second.contains("reject-recurrence #4"),
        "the second churn alert must name the climbed streak at 4: {second}"
    );

    let _ = child.kill();
    let _ = child.wait();
}

/// WATCH RAISES AN OVERDUE OBLIGATION (spec 138), each line whole, through the real binary:
/// `rigger watch --once` prints `obligation overdue: <id> - <obligations::line> (respond: ...)` for
/// each obligation seeded past a declared `defaults.obligation_age_bound` of an hour, ordered by
/// id; its age is the whole seconds between the folds just before and just after the call. It
/// prints none for one a minute old within that bound or for one two hours old with the key
/// absent. The poll folds the whole run read, so an obligation seeded before a later `RunStarted`
/// is still raised, and over a bound the workflow states as no number it watches with no bound,
/// prints no such line and exits 0.
#[test]
fn watch_once_prints_each_overdue_obligation_line_whole_across_a_later_run_and_none_unbounded() {
    let hour = Some(Duration::from_secs(3600));
    let bounded = "defaults:\n  obligation_age_bound: 3600\n";
    // (the case, each obligation seeded with its age in seconds, whether a RunStarted follows
    // them, the workflow, the bound the lines are rendered under, the ids raised in print order)
    type Case<'a> = (
        &'a str,
        &'a [(&'a str, u64)],
        bool,
        &'a str,
        Option<Duration>,
        &'a [&'a str],
    );
    let cases: [Case; 5] = [
        (
            "two past a declared bound with no RunStarted, listed by id",
            &[("o-2", 7200), ("o-1", 5400)],
            false,
            bounded,
            hour,
            &["o-1", "o-2"],
        ),
        (
            "one a minute old within a declared bound",
            &[("o-1", 60)],
            false,
            bounded,
            hour,
            &[],
        ),
        (
            "one two hours old with the key absent",
            &[("o-1", 7200)],
            false,
            "defaults:\n  max_retries: 3\n",
            None,
            &[],
        ),
        (
            "one past a declared bound before a later RunStarted",
            &[("o-1", 7200)],
            true,
            bounded,
            hour,
            &["o-1"],
        ),
        (
            "one two hours old under a bound that is not a number",
            &[("o-1", 7200)],
            false,
            "defaults:\n  obligation_age_bound: soon\n",
            None,
            &[],
        ),
    ];
    for (case, seeds, run_follows, workflow, bound, raised) in cases {
        let dir = temp_project();
        let root = dir.path();
        common::cli::init_event_log(root);
        for (id, age) in seeds {
            common::cli::seed_aged_obligation(
                root,
                id,
                "renew the certificate",
                Duration::from_secs(*age),
            );
        }
        if run_follows {
            seed_run_events(root, &[(rigger::run::TYPE_RUN_STARTED, r#"{"run":"r2"}"#)]);
        }
        common::workflow_probe::write_workflow(&root.join(rigger::config::RIGGER_DIR), workflow);

        let early = std::time::SystemTime::now();
        let lines = watch_once(root, case);
        let late = std::time::SystemTime::now();
        let printed: Vec<&str> = lines
            .iter()
            .filter(|l| l.starts_with("obligation overdue: "))
            .map(String::as_str)
            .collect();
        let (first, last) = (
            common::cli::open_obligations_at(root, early),
            common::cli::open_obligations_at(root, late),
        );
        let folded = |at: &[rigger::obligations::Obligation], id: &str| {
            at.iter().find(|o| o.id == id).unwrap().clone()
        };
        let expected: Vec<String> = raised
            .iter()
            .enumerate()
            .map(|(at, id)| {
                let head = format!("obligation overdue: {id} - ");
                let detail = common::cli::obligation_line_at_printed_age(
                    case,
                    &folded(&first, id),
                    &folded(&last, id),
                    printed.get(at).and_then(|l| l.strip_prefix(head.as_str())),
                    bound,
                );
                format!(
                    "{head}{detail} (respond: do what it owes, then emit a `DecisionMade` whose \
                     `supersedes` names it, or answer an ask by the command its `closes` gives)"
                )
            })
            .collect();
        assert_eq!(printed, expected, "{case}");
    }
}

/// The line `rigger watch` prints of the open question `id`, which reads as `line`.
fn question_signal(id: &str, line: &str) -> String {
    format!(
        "open question: {id} - {line} (respond: read what each choice leads to, then emit a \
         `DecisionMade` whose `answer` gives its id as `question` and a choice or your own words \
         as `says`; it holds a piece only where its line says so)"
    )
}

/// WHAT CHANGES ON A QUESTION IS PRINTED AGAIN (spec 201), through a real streaming process: given
/// an open question about the run's spec, a watch left running prints its line once and nothing more
/// of it while nothing changes; once it is restated the watch prints it with its new words, and once
/// an "I don't know" is said to it, with that.
#[test]
fn watch_streaming_prints_an_open_question_again_once_restated_and_once_unsure() {
    let proj = temp_store_project();
    let root = proj.path();
    common::cli::start_run(root, "r1", "specs/x.md");
    let quoting = |quote: &str| {
        let mut question = common::fixtures::asking_about("q-1", "specs/x.md");
        question["question"]["quote"] = serde_json::json!(quote);
        question
    };
    // The first record lands before the watch starts, each later one while it runs.
    common::cli::emit_decision(root, &quoting("first words"));
    let mut child = spawn_streaming_watch(root);
    let (rx, _reader) = line_channel(child.stdout.take().expect("watch stdout is piped"));
    // The next line of a question within `wait`, past any other signal's.
    let next_question = |wait: Duration| {
        let until = std::time::Instant::now() + wait;
        loop {
            let left = until.saturating_duration_since(std::time::Instant::now());
            let line = rx.recv_timeout(left).ok()?.ok()?;
            if line.starts_with("open question: ") {
                return Some(line);
            }
        }
    };
    // (the record made while the watch runs, the words the question then quotes, the "I don't
    // know" said to it)
    let steps = [
        (None, "first words", None),
        (Some(quoting("second words")), "second words", None),
        (
            Some(common::fixtures::not_knowing("a-1", "q-1")),
            "second words",
            Some("a-1"),
        ),
    ];
    let mut observed = Vec::new();
    let mut expected = Vec::new();
    for (record, quote, unsure) in steps {
        if let Some(record) = record {
            common::cli::emit_decision(root, &record);
        }
        let printed = next_question(Duration::from_secs(8));
        observed.push((printed, next_question(Duration::from_millis(1500))));
        let said = unsure.map_or(String::new(), |id| {
            common::cli::unsure_text(root, id, "no name given")
        });
        let line = common::cli::question_line(root, "q-1", "no name given", quote) + &said;
        expected.push((Some(question_signal("q-1", &line)), None));
    }
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(observed, expected);
}

/// WATCH SHOWS EVERY OPEN QUESTION ABOUT ITS RUN'S SPEC (spec 201), each line whole, through the
/// real binary. Given questions raised at the terminal before any run, in an earlier run on another
/// spec and in the current run, two of them on the same words, two hours old where the workflow
/// declares an age bound of an hour, `rigger watch --once` prints one `open question` line for each
/// about the current run's spec, ordered by id, however either path of it is written and from a
/// directory below the project root as from the root, and none about another spec; it raises none as overdue. It prints none for a run started with no spec, and
/// none where no run has started.
#[test]
fn watch_once_prints_each_open_question_about_the_runs_spec_from_any_run_and_none_overdue() {
    let two_hours = Duration::from_secs(7200);
    // (the case, the spec the current run started with, `None` with no run at all, the ids printed)
    let cases: [(&str, Option<&str>, &[&str]); 4] = [
        (
            "a run about the spec three ask about",
            Some("./specs/x.md"),
            &["q-1", "q-2", "q-3"],
        ),
        (
            "a run about the spec one asks about",
            Some("specs/y.md"),
            &["q-0"],
        ),
        ("a run with no spec", Some(""), &[]),
        ("no run", None, &[]),
    ];
    for (case, spec, raised) in cases {
        let dir = temp_project();
        let root = dir.path();
        common::cli::init_event_log(root);
        common::workflow_probe::write_workflow(
            &root.join(rigger::config::RIGGER_DIR),
            "defaults:\n  obligation_age_bound: 3600\n",
        );
        let ask = |id: &str, about: &str| {
            let question = common::fixtures::asking_about(id, about);
            common::cli::seed_aged_decision(root, &question, two_hours);
        };
        let start = |run: &str, spec: &str| common::cli::start_run(root, run, spec);
        ask("q-3", "specs/x.md");
        ask("q-0", "specs/y.md");
        if let Some(spec) = spec {
            start("r1", "specs/z.md");
            ask("q-1", root.join("specs/x.md").to_str().unwrap());
            start("r2", spec);
        }
        ask("q-2", "specs/x.md");
        let below = root.join("below");
        std::fs::create_dir(&below).unwrap();

        let is_question = |line: &String| line.starts_with("open question: ");
        let (questions, others): (Vec<String>, Vec<String>) =
            watch_once(root, case).into_iter().partition(is_question);
        let mut from_below = watch_once(&below, case);
        from_below.retain(is_question);
        let expected: Vec<String> = (raised.iter())
            .zip(common::cli::question_lines(root, raised))
            .map(|(id, line)| question_signal(id, &line))
            .collect();
        assert_eq!(questions, expected, "{case}");
        assert_eq!(from_below, expected, "{case}: from below the root");
        assert_eq!(
            others
                .iter()
                .filter(|line| line.contains("overdue"))
                .count(),
            0,
            "{case}: no question is overdue: {others:?}"
        );
    }
}
