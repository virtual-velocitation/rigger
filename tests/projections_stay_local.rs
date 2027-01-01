//! Spec 48, criterion 5 - PROJECTIONS STAY LOCAL (the projection boundary).
//!
//! Which event-store backend a project uses is CONFIGURATION resolved by one authority
//! (`resolve_store`), and that authority governs the EVENT LOG only. `graph.db` and
//! `progress.db` are per-machine, rebuildable PROJECTIONS of the log, not the log: they
//! remain embedded sqlite under the local `.rigger/` regardless of the event-store choice.
//! Select the server backend and the shared truth (the log) moves to the server, while each
//! machine keeps projecting it into its OWN local sqlite files. This file pins that boundary
//! at runtime, against a REACHABLE server booted in a container (gracefully skipped when no
//! container runtime is reachable): with ONLY the server configured (`KURRENTDB_CONN`, no
//! flag), the lightest projection-touching commands still land their projection under the
//! local `.rigger/` as sqlite while NO local `events.db` is fabricated (the log is the
//! server's): `graph build` for `graph.db`, and `progress` for `progress.db`.
//!
//! This criterion OWNS the projection boundary. The uniform wiring, the precedence, the secret
//! channel, and verbatim pass-through are pinned by their own criteria; here we only prove that
//! the store choice governs the event LOG and never redirects a local projection.

// =======================================================================================
// Runtime boundary: with ONLY the server configured, the projection lands LOCALLY as sqlite
// while the event LOG goes to the server. Gracefully skipped when no container runtime.
// =======================================================================================

// The compiled `rigger` binary under test is located at RUNTIME by the shared authority in
// `tests/common`: a path baked in at compile time goes stale the moment the target dir moves,
// and every suite that spawns the product then dies with a bare NotFound.
use crate::common;

use common::cli::identified_git_project;
use common::cli::run_stream_identity;
use common::fixtures::with_kurrentdb;

#[test]
fn graph_build_against_the_server_keeps_graph_db_local_and_the_log_on_the_server() {
    use rigger::contextgraph::sqlite::Projector;

    with_kurrentdb(|conn| {
        let project = identified_git_project();
        let root = project.path();
        // A small source file so the build has something to parse.
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("lib.rs"), "pub fn hello() {}\n").unwrap();

        // Build the graph with ONLY the server configured (no `--eventstore` flag) - the surface a
        // server-backed project uses. The event LOG is resolved through `resolve_store` (-> server);
        // the graph PROJECTION is opened directly as local sqlite.
        let out = common::rigger_courier()
            .args(["graph", "build"])
            .current_dir(root)
            .env("KURRENTDB_CONN", conn)
            .env("RIGGER_NO_DASH", "1")
            .output()
            .expect("spawn rigger graph build");
        assert!(
            out.status.success(),
            "graph build must succeed against the server: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // The graph PROJECTION landed LOCALLY under `.rigger/` ...
        let graph_db = root.join(".rigger").join("graph.db");
        assert!(
            graph_db.exists(),
            "graph.db must be created under the LOCAL .rigger/ even when the event store is the \
             server - projections are per-machine and stay local"
        );
        // ... and it is a genuine local sqlite projection (it opens through the sqlite Projector).
        Projector::open(graph_db.to_str().unwrap(), "probe")
            .expect("the local graph.db must be a valid sqlite projection");

        // ... while the EVENT LOG went to the SERVER: no local `events.db` was fabricated. This is
        // exactly the boundary - the store choice governs the log, not the projection.
        assert!(
            !root.join(".rigger").join("events.db").exists(),
            "a server-configured `graph build` must NOT create a local .rigger/events.db - the \
             event log is the server's; only the projection is local"
        );
    });
}

#[test]
fn progress_against_the_server_keeps_progress_db_local_and_the_log_on_the_server() {
    use rigger::eventstore::namespace::Namespaced;
    use rigger::eventstore::sqlite::Store;
    use rigger::eventstore::{Direction, EventStore};

    with_kurrentdb(|conn| {
        let project = identified_git_project();
        let root = project.path();

        // A bare `rigger progress` - no `--eventstore` flag - the exact surface a worker uses. It
        // resolves the run store (-> server, read-only, to scope the report) and appends to the
        // SEPARATE progress store, which must stay LOCAL sqlite. `XDG_STATE_HOME` is redirected
        // to a per-call temp dir (spec 62, "couriers count as activity"): `progress` now
        // refreshes the machine-global instance registry too, so an unredirected call here would
        // otherwise seed a phantom, since-deleted-tempdir entry into the operator's real
        // `~/.local/state/rigger/instances`.
        let state = tempfile::tempdir().expect("create a temp XDG_STATE_HOME");
        let out = common::rigger_courier()
            .args([
                "progress",
                "u5-projections/implementer#0",
                "folded a fixture into the local projection",
            ])
            .current_dir(root)
            .env("KURRENTDB_CONN", conn)
            .env("RIGGER_NO_DASH", "1")
            .env("XDG_STATE_HOME", state.path())
            .output()
            .expect("spawn rigger progress");
        assert!(
            out.status.success(),
            "rigger progress must succeed against the server: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        // The progress PROJECTION landed LOCALLY under `.rigger/` ...
        let progress_db = root.join(".rigger").join("progress.db");
        assert!(
            progress_db.exists(),
            "progress.db must be created under the LOCAL .rigger/ even when the event store is the \
             server - the progress store is a local projection, not the shared log"
        );

        // ... and the report is readable back FROM the LOCAL progress store (it never went to the
        // server), proving the write stayed local.
        let backend = Store::open(progress_db.to_str().unwrap())
            .expect("the local progress.db must be a valid sqlite store");
        let store = Namespaced::new(&backend, &run_stream_identity(root));
        let events = store
            .read_stream(rigger::progress::STREAM, 0, Direction::Forward)
            .expect("read the local progress stream");
        assert!(
            events
                .iter()
                .any(|e| String::from_utf8_lossy(&e.data).contains("folded a fixture")),
            "the progress report must live in the LOCAL progress.db (found {} event(s)); it must \
             NOT be redirected to the server",
            events.len()
        );

        // ... while the run EVENT LOG went to the SERVER: no local `events.db` was fabricated.
        assert!(
            !root.join(".rigger").join("events.db").exists(),
            "a server-configured `rigger progress` must NOT create a local .rigger/events.db - the \
             run log is the server's; only the progress projection is local"
        );
    });
}
