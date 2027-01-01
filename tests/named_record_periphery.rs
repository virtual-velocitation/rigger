//! Periphery for spec 215, criterion 4 (THE SHARED LOCAL RECORD): several clones of one project on
//! one machine name one local record, in their `.rigger/store.conn`, through the real compiled
//! binary from each of them.
//!
//! The problem: an embedded record was always the clone's own `.rigger/events.db`, so two clones on
//! one machine could share a record only through a server. A line `sqlite:<path>` in the
//! per-machine file names another one, and everything the record holds is read and written there,
//! its archive beside it, while what is the clone's own (its step lock, its graph, its progress
//! store) stays under its `.rigger`. A line that could name two files, or none, is refused.
//!
//! Beside it, that two clones never work under one scratch root: the second to start is refused,
//! naming both, on whatever record each is (`rigger critique`'s refusal is in
//! `tests/spec_critique_periphery.rs`), and so is a sweep of its caches from the other.
//! And what `rigger reset --runs` cleans up in one clone while another's driver is alive on the
//! record, and what of the record waits on that driver (spec 224).
//! And that a clone finds its own run with nothing before its start read (spec 242).
//!
//! NOT OWNED HERE: the order the store selection reads its sources in (`tests/store_precedence.rs`),
//! which rows a reset moves on a record two clones share (`tests/reset_two_clones_periphery.rs`),
//! and one spec started in two clones at once (`tests/run_stamp_periphery.rs`).

use crate::common;

use common::cli::{
    a_run_ended_mid_units, assert_selected_server, assert_stopped_at_the_grounder, clone_at,
    declare_default, driver_record, emit_decision, failure_line, idle_window_secs, init_event_log,
    live_run_refusal_line, one_registration_reason, pin_identity, poison, provenance_nodes,
    read_run_events, refusal_line, release_the_unit, rigger_file, run_on_arms_beside_with,
    run_payloads, run_rigger, run_rigger_envs, run_rigger_envs_ok, run_rigger_ok, run_starts,
    run_stream_identity, scratch_of_another_clone, scratch_store_fence, seed_derived_duplicates,
    seed_on_the_run, served_state, setup_ok, stamps, stopping_at_the_grounder, temp_rigger_project,
    this_host, two_at_once, unit_started, with_run_store, write_spec_project, write_store_conn,
    HOLDING_WORKER_ARM, REVIEWLESS_GIT_UNIT_WORKFLOW, SPAWN,
};
use common::fixtures::{
    cleanup, closed_unit_line, commit_definitions, ev, git_ok, git_ok_with_identity, git_out,
    item_deleted_line, item_tree, linked_worktree, physical, registry_entries, run_started,
    sorted_dir_names, stamped, temp_git_project_with_commit, types_of,
};
use common::mcp::{peer_listing, peer_surfaces, McpSession};
use rigger::conductor::STREAM;
use rigger::eventstore::{namespace::Namespaced, sqlite::Store, Direction};
use rigger::registry;
use rigger::retention::EPISODE_ARCHIVE;
use rigger::worktree::SHARED_BUILD_CACHE_NAME;
use serde_json::json;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// The spec each of the two clones builds.
const SPECS: [&str; 2] = ["specs/x.md", "specs/y.md"];

/// Two clones of one project on one machine, and the directory of the record they name.
struct Clones {
    clones: [TempDir; 2],
    /// A directory of neither clone, whose `.rigger/events.db` is the record, so what reads a
    /// project's own record reads this one.
    shared: TempDir,
    /// Each clone's scratch root.
    scratch: [TempDir; 2],
}

impl Clones {
    /// The two, each holding both of [`SPECS`] and naming the record, which nothing has written.
    fn naming_one_record() -> Self {
        let shared = temp_rigger_project();
        pin_identity(shared.path(), "one-project");
        let two = Self {
            clones: [(); 2].map(|()| a_clone()),
            shared,
            scratch: [(); 2].map(|()| tempfile::tempdir().unwrap()),
        };
        for clone in &two.clones {
            write_store_conn(clone.path(), &format!("sqlite:{}", two.record().display()));
        }
        two
    }

    fn roots(&self) -> [&Path; 2] {
        self.clones.each_ref().map(TempDir::path)
    }

    /// The record's file, as the clones name it.
    fn record(&self) -> PathBuf {
        rigger_file(self.shared.path(), "events.db")
    }

    /// `rigger run <spec>` in the clone `at`, under its own scratch root.
    fn start(&self, at: usize, spec: &str) -> (String, String, bool) {
        start_under(self.roots()[at], spec, self.scratch[at].path())
    }

    /// Have the clone at `joining` name the record only once it has a graph of its own record,
    /// which holds the decision `d-own`.
    fn join_from_its_own_record(&self, joining: &Path) {
        std::fs::remove_file(rigger_file(joining, "store.conn")).unwrap();
        init_event_log(joining);
        setup_ok(joining, &[]);
        emit_decision(joining, &a_decision("d-own"));
        assert_eq!(provenance_nodes(joining), ["d-own"]);
        write_store_conn(joining, &format!("sqlite:{}", self.record().display()));
    }

    /// What a clone is told of the live run the clone `at` started of its spec, by `orchestrator`, whose
    /// driver is `driver` and whose files are `files` ([`other_live_runs`]).
    fn told_of_the_run_of(
        &self,
        at: usize,
        orchestrator: &str,
        driver: &str,
        files: &str,
    ) -> [String; 4] {
        let (clone, host) = (clone_at(self.roots()[at]).0, this_host());
        let events = read_run_events(self.shared.path()).into_iter();
        let mut starts = events.filter(|e| e.type_ == "RunStarted" && e.meta["clone"] == clone);
        let run = &starts.next().unwrap().meta["run_id"][..12];
        let spec = SPECS[at];
        [
            "live runs of other clones:".to_string(),
            format!("  {orchestrator}: {spec} (run {run} in {clone} on {host})"),
            format!("      driver: {driver}"),
            format!("      files: {files}"),
        ]
    }

    /// Assert neither clone holds a record or an archive of its own.
    fn assert_none_of_their_own(&self) {
        for root in self.roots() {
            for file in ["events.db", EPISODE_ARCHIVE] {
                assert!(!rigger_file(root, file).exists(), "{file} in {root:?}");
            }
        }
    }
}

/// A clone of the project `one-project`: a repository holding both of [`SPECS`] and a workflow
/// that stops each run right after its start.
fn a_clone() -> TempDir {
    let clone = temp_git_project_with_commit();
    let workflow = stopping_at_the_grounder(REVIEWLESS_GIT_UNIT_WORKFLOW.body);
    write_the_specs(clone.path(), &workflow);
    pin_identity(clone.path(), "one-project");
    clone
}

/// Write both of [`SPECS`] and `workflow` in the repository at `root`, its definitions committed.
fn write_the_specs(root: &Path, workflow: &str) {
    let agents = [("worker", REVIEWLESS_GIT_UNIT_WORKFLOW.worker)];
    for spec in SPECS {
        let text = format!("# {spec}\n\n## Done when\n\n- [ ] what {spec} asks works\n");
        write_spec_project(root, &agents, workflow, spec, &text);
    }
    commit_definitions(root);
}

/// The workflow that drives a run of `spec` to its landing.
fn landing(spec: &str) -> String {
    let body = REVIEWLESS_GIT_UNIT_WORKFLOW.body;
    format!("{body}    coverage: what {spec} asks works\n")
}

/// `rigger run <spec>` in `root` under the scratch root `scratch`.
fn start_under(root: &Path, spec: &str, scratch: &Path) -> (String, String, bool) {
    let envs = [("RIGGER_TMPDIR", scratch.to_str().unwrap())];
    run_rigger_envs(root, &["run", spec], &envs)
}

/// The reason a reset gives for the driver of the clone at `root`, another than the one it runs in,
/// registered on the record both name and heartbeating inside the idle window.
fn another_clone_reason(root: &Path) -> String {
    format!(
        "a `rigger run` of another clone, {}, may be advancing its run on this record: its driver \
         registration heartbeat within the last {}s",
        clone_at(root).0,
        idle_window_secs()
    )
}

/// The line a reset gives when it moves no ended run's mechanics for `reasons`.
fn nothing_moved(reasons: &str) -> String {
    format!("reset --runs: moved no episode row, since a run is live: {reasons}")
}

/// The decision `id`, governing `src/<id>.rs`.
fn a_decision(id: &str) -> serde_json::Value {
    json!({"id": id, "summary": format!("chose {id}"), "governs": [format!("src/{id}.rs")]})
}

/// ONE RECORD (criterion 4): given two clones that name one local record, when each starts a run and
/// records a decision, then both runs and both decisions are on that record, each clone lists and
/// shows the decision the other recorded, each clone's status is of its own run and says which record
/// it reads, and neither clone holds a record of its own.
#[test]
fn two_clones_that_name_one_local_record_write_it_and_read_each_others_decisions_from_it() {
    let two = Clones::naming_one_record();
    let roots = two.roots();
    for (at, spec) in SPECS.into_iter().enumerate() {
        assert_stopped_at_the_grounder(&two.start(at, spec), spec);
    }
    let of = |at: usize| (clone_at(roots[at]).0, SPECS[at].to_string());
    assert_eq!(run_starts(two.shared.path()), [of(0), of(1)]);

    let decided = ["d-0", "d-1"].map(a_decision);
    // Each records only after the other's graph has folded the record as far as it stood.
    for (root, decision) in roots.into_iter().zip(&decided) {
        emit_decision(root, decision);
    }
    for (at, root) in roots.into_iter().enumerate() {
        let lines = [
            "decision d-1 | LIVE | chose d-1",
            "decision d-0 | LIVE | chose d-0",
        ];
        assert_eq!(peer_surfaces(root, &[]), peer_listing(&lines), "clone {at}");
        for id in ["d-0", "d-1"] {
            let shown = run_rigger_ok(root, &["graph", "--show", id]);
            assert!(
                shown.contains(&format!("chose {id}")),
                "clone {at} shows {id}: {shown}"
            );
            let mut mcp = McpSession::start(root);
            let told = mcp.graph_tool(json!({"show": id})).to_string();
            mcp.finish_cleanly();
            assert!(
                told.contains(&format!("chose {id}")),
                "the tool of clone {at} shows {id}: {told}"
            );
        }
    }
    for root in roots {
        let line = format!(
            "- . 0/0 units . healthy . record {}",
            two.record().display()
        );
        let polled = run_rigger_ok(root, &["status", "--line"]);
        assert_eq!(polled, format!("{line}\n"));
        let read = run_rigger_ok(root, &["status"]);
        assert_eq!(read.lines().nth(1), Some(&*line), "{read}");
    }
    two.assert_none_of_their_own();
}

/// TWO WHOLE RUNS AT ONCE ON ONE LOCAL RECORD (criterion 4): given two clones that name one record, when
/// each drives its own spec at the same moment, the agent of each, of one name, recording a decision
/// while the other's is at work, then each run is on that record with its own start, decision, result
/// and landing, each saying whose it is, and each clone's item holds what its own agent wrote.
#[test]
fn two_clones_drive_their_runs_to_a_landing_at_once_on_one_local_record() {
    let two = Clones::naming_one_record();
    let roots = two.roots();
    let meeting = tempfile::tempdir().unwrap();
    let meets = meeting.path().display();
    for (root, spec) in roots.into_iter().zip(SPECS) {
        write_the_specs(root, &landing(spec));
    }

    let told = two_at_once(|at| {
        let arm = format!(
            r#"  *"Do the unit."*)
    : > '{meets}/{at}'
    while [ ! -e '{meets}/{other}' ]; do sleep 0.05; done
    '{bin}' emit DecisionMade '{decision}' >&2 || exit 1
    echo "pub fn work_{at}() {{}}" > work.rs
    ;;
"#,
            other = 1 - at,
            bin = common::rigger_bin().display(),
            decision = a_decision(&format!("d-{at}")),
        );
        let (args, scratch) = (["run", SPECS[at]], two.scratch[at].path());
        run_on_arms_beside_with(roots[at], &args, &[], scratch, &arm, |_| {})
    });

    for (at, (out, err, ok, _fake)) in told.iter().enumerate() {
        assert!(
            ok,
            "the run of clone {at} lands; stderr:\n{err}\nstdout:\n{out}"
        );
    }
    let (events, host) = (read_run_events(two.shared.path()), this_host());
    for (at, item) in ["rigger/item/x", "rigger/item/y"].into_iter().enumerate() {
        let (clone, name) = clone_at(roots[at]);
        let of_it = || events.iter().filter(|event| event.meta["clone"] == clone);
        let run = &of_it().next().unwrap().meta["run_id"];
        let whose = [run, &clone, &host, &name].map(|said| Some(&**said));
        for event in of_it() {
            assert_eq!(stamps(event), whose, "clone {at}: the {}", event.type_);
        }
        // Its agent's decision, then the account of its piece.
        let kinds = [
            "RunStarted",
            "DecisionMade",
            "DecisionMade",
            "SpawnResult",
            "UnitIntegrated",
        ];
        let left: Vec<_> = of_it().map(|event| &*event.type_).collect();
        let left: Vec<_> = left.into_iter().filter(|t| kinds.contains(t)).collect();
        assert_eq!(left, kinds, "clone {at}");
        let wrote = common::git::git_out(roots[at], &["show", &format!("{item}:work.rs")]);
        assert_eq!(wrote, format!("pub fn work_{at}() {{}}"));
    }
    two.assert_none_of_their_own();
}

/// WHAT EACH CLONE SHOWS, REGISTERS AND HOLDS ON ONE NAMED RECORD (criterion 4): given two clones that name
/// one record, each with its run live on it, when each serves its dashboard, records a decision and
/// one holds, then each dashboard shows that clone's piece alone, the machine's registry has each clone
/// under its own root and on the named record, and the hold is of the holder's run, the other clone's
/// status saying what it said before.
#[test]
fn each_clone_shows_registers_and_holds_its_own_run_on_the_record_both_name() {
    let two = Clones::naming_one_record();
    let roots = two.roots();
    let host = this_host();
    for (at, spec) in SPECS.into_iter().enumerate() {
        assert_stopped_at_the_grounder(&two.start(at, spec), spec);
        let start = read_run_events(two.shared.path()).pop().unwrap();
        let run = start.meta["run_id"].clone();
        let unit = ev("UnitStarted", &json!({"id": format!("u-{at}")}).to_string());
        let (clone, name) = clone_at(roots[at]);
        seed_on_the_run(
            two.shared.path(),
            stamped(unit, [&run, &clone, &host, &name]),
        );
    }

    let state = tempfile::tempdir().unwrap();
    for (at, root) in roots.into_iter().enumerate() {
        let shown = served_state(root);
        let units = shown["run"]["units"].as_array().unwrap().iter();
        let units: Vec<_> = units.map(|unit| unit["id"].clone()).collect();
        assert_eq!(units, [format!("u-{at}")], "clone {at}");
        let decision = a_decision(&format!("d-{at}")).to_string();
        let envs = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
        run_rigger_envs_ok(root, &["emit", "DecisionMade", &decision], &envs);
    }
    let entries = registry_entries(state.path()).into_iter();
    let mut registered: Vec<_> = entries.map(|(_, at)| (at.root, at.store)).collect();
    registered.sort_by(|a, b| a.0.cmp(&b.0));
    let path = two.record().display().to_string();
    let store = rigger::registry::StoreIdentity::Local { path };
    let mut expected = roots.map(|root| (clone_at(root).0, store.clone()));
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(registered, expected);

    let polled = || run_rigger_ok(roots[0], &["status", "--line"]);
    let before = polled();
    run_rigger_ok(roots[1], &["hold", "--reason", "look"]);
    assert_eq!(polled(), before, "the other clone's status");
    let held = read_run_events(two.shared.path()).pop().unwrap();
    let clone = clone_at(roots[1]).0;
    assert_eq!((&*held.type_, &held.meta["clone"]), ("RunHeld", &clone));
    two.assert_none_of_their_own();
}

/// A CLONE'S OWN RUN IS FOUND WITHOUT THE RECORD BEFORE IT (spec 242): given a record an earlier run of a third
/// clone begins, then a run `rigger run` started in each of two clones, the other's the newest, when every
/// record before the first one's start can no longer be read, then in that clone status, a hold at the
/// terminal and a report of an agent its run launched each still answer for its own run. The control is the
/// readable status, which names the runs of other clones, so reads each start, and fails.
#[test]
fn a_clone_finds_its_own_run_with_no_record_before_it_readable() {
    let two = Clones::naming_one_record();
    let (ours, record) = (two.roots()[0], two.shared.path());
    let host = this_host();
    let earlier = ["run-earlier", "/work/gone", &host, "me"];
    seed_on_the_run(record, stamped(run_started("run-earlier", &[]), earlier));
    for (at, spec) in SPECS.into_iter().enumerate() {
        assert_stopped_at_the_grounder(&two.start(at, spec), spec);
    }
    let (clone, name) = clone_at(ours);
    let started = read_run_events(record).into_iter();
    let starts: Vec<_> = started.filter(|e| e.type_ == "RunStarted").collect();
    let clones = starts.iter().map(|start| &*start.meta["clone"]);
    let theirs = clone_at(two.roots()[1]).0;
    assert_eq!(clones.collect::<Vec<_>>(), ["/work/gone", &clone, &theirs]);
    let run = &*starts[1].meta["run_id"];
    let status = || run_rigger_ok(ours, &["status", "--line"]);
    let before = status();

    let unreadable = poison(record, &format!("revision < {}", starts[1].revision));
    assert_eq!(unreadable as i64, starts[1].revision);
    let (_out, _err, ok) = run_rigger(ours, &["status"]);
    assert!(!ok, "a command that reads every start meets one it cannot");

    assert_eq!(status(), before);
    let handed = [
        ("RIGGER_RUN", run),
        ("RIGGER_CLONE", &clone),
        ("RIGGER_HOST", &host),
        ("RIGGER_ORCHESTRATOR", &name),
    ];
    run_rigger_envs_ok(ours, &["progress", SPAWN, "probing"], &handed);
    let progress = Store::open(rigger_file(ours, "progress.db").to_str().unwrap()).unwrap();
    let progress = Namespaced::new(&progress, "one-project");
    let reports = rigger::progress::read_run(&progress, run).unwrap();
    assert_eq!(types_of(&reports), ["AgentProgress"]);

    run_rigger_ok(ours, &["hold", "--reason", "look"]);
    let after = with_run_store(record, |store| {
        store.read_stream(STREAM, starts[1].revision, Direction::Forward)
    });
    let held = after.unwrap().pop().unwrap();
    assert_eq!(held.type_, "RunHeld");
    let whose = [run, &clone, &host, &name].map(Some);
    assert_eq!(stamps(&held), whose);
}

/// The lines the readable `rigger status` of the clone at `root`, no hand-over of its own to make, ends with
/// of the runs other clones have live, its machine's registry under `state`; none where it names none.
fn other_live_runs(root: &Path, state: &Path) -> Vec<String> {
    let envs = [("XDG_STATE_HOME", state.to_str().unwrap())];
    let shown = run_rigger_envs_ok(root, &["status"], &envs);
    let lines = shown.lines();
    let from = lines.skip_while(|line| *line != "live runs of other clones:");
    from.map(String::from).collect()
}

/// WHAT ELSE IS LIVE ON THE RECORD (spec 216): given two clones that name one record, when one drives a
/// run, then the readable status of the other, which has started none, names that run: its
/// orchestrator, its spec, that its driver is alive, and the files its piece names once they are
/// recorded; and nothing of it once the run is done. The driver is alive too where the machine's registry
/// has it on a record spelled another way, or has never heard of it. Its own status names none, and the
/// machine shape and the one line of the other's say nothing of it.
#[test]
fn a_clones_status_names_the_run_another_clone_drives_and_its_files_until_it_is_done() {
    let two = Clones::naming_one_record();
    let [asking, driving] = two.roots();
    write_the_specs(driving, &landing(SPECS[1]));
    let state = tempfile::tempdir().unwrap();
    let [spelled_apart, unheard_of] = [(); 2].map(|()| tempfile::tempdir().unwrap());
    let elsewhere = rigger::registry::Instance {
        project: "one-project".to_string(),
        root: clone_at(driving).0,
        store: rigger::registry::StoreIdentity::Shared {
            endpoint: "kurrentdb://another-spelling:2113".to_string(),
        },
        heartbeat_ms: rigger::registry::now_ms(),
        writer: rigger::registry::Writer::Driver,
    };
    let registry = rigger::registry::instances_dir(spelled_apart.path());
    rigger::registry::write(&registry, &elsewhere).unwrap();
    let mut seen = None;
    let (out, err, ok, _fake) = run_on_arms_beside_with(
        driving,
        &["run", SPECS[1]],
        &[
            ("XDG_STATE_HOME", state.path().to_str().unwrap()),
            ("RIGGER_ORCHESTRATOR", "console"),
        ],
        two.scratch[1].path(),
        HOLDING_WORKER_ARM,
        |fake| {
            if seen.is_none() && unit_started(fake).exists() {
                let others = |root| other_live_runs(root, state.path());
                let unknown = others(asking);
                let begun = read_run_events(two.shared.path());
                let unit = begun.iter().find(|e| e.type_ == "UnitStarted").unwrap();
                let id = unit.decode::<serde_json::Value>().unwrap()["id"].clone();
                let named = ["src/b.rs", "src/a.rs"];
                let radius = json!({"id": id, "precise": named, "safe": ["src/wide.rs"]});
                let radius = ev("BlastRadiusComputed", &radius.to_string());
                let whose = stamps(unit).map(Option::unwrap);
                seed_on_the_run(two.shared.path(), stamped(radius, whose));
                let short = ["--json", "--line"].map(|f| run_rigger_ok(asking, &["status", f]));
                let registries = [&spelled_apart, &unheard_of];
                let whatever = registries.map(|state| other_live_runs(asking, state.path()));
                seen = Some((unknown, others(asking), whatever, others(driving), short));
                release_the_unit(fake);
            }
        },
    );
    assert!(ok, "the run lands; stderr:\n{err}\nstdout:\n{out}");
    let (unknown, known, whatever, own, short) = seen.expect("the agent was at work");
    let told = |files| two.told_of_the_run_of(1, "console", "alive", files);
    assert_eq!(unknown, told("not known yet"));
    assert_eq!(known, told("src/a.rs, src/b.rs"));
    assert_eq!(
        whatever,
        [known.clone(), known],
        "whatever the registry says"
    );
    assert_eq!(own, [""; 0], "a clone's own run is no other's");
    let record = two.record().display().to_string();
    let line = format!("- . 0/0 units . healthy . record {record}\n");
    assert_eq!(short, ["[]\n".to_string(), line]);
    let done = other_live_runs(asking, state.path());
    assert_eq!(done, [""; 0], "a run that is done");
}

/// THE FILES A RUN RECORDS ITSELF (spec 216): given two clones that name one record, when one drives a run
/// that grounds its piece on the code, then the other's status names, while that piece is at work, the
/// file that defines what its criterion names, and neither the one that only calls it nor a file apart
/// from both.
#[test]
fn a_clones_status_names_the_files_another_clones_run_recorded_as_its_piece_began() {
    let two = Clones::naming_one_record();
    let [asking, driving] = two.roots();
    common::cli::write_a_spec_that_names_code(driving, SPECS[1]);
    let state = tempfile::tempdir().unwrap();
    let envs = [
        ("XDG_STATE_HOME", state.path().to_str().unwrap()),
        ("RIGGER_ORCHESTRATOR", "console"),
    ];
    let (args, scratch) = (["run", SPECS[1]], two.scratch[1].path());
    let mut seen = None;
    let (out, err, ok, _fake) =
        run_on_arms_beside_with(driving, &args, &envs, scratch, HOLDING_WORKER_ARM, |fake| {
            if seen.is_none() && unit_started(fake).exists() {
                seen = Some(other_live_runs(asking, state.path()));
                release_the_unit(fake);
            }
        });
    assert!(ok, "the run lands; stderr:\n{err}\nstdout:\n{out}");
    let told = two.told_of_the_run_of(1, "console", "alive", "src/named.rs");
    assert_eq!(seen.expect("the agent was at work"), told);
}

/// A LIVE RUN WHOSE DRIVER ENDED IS STILL NAMED (spec 216): given two clones that name one record, each
/// with a run whose driver has just ended, then the status of each names the other's run and never its
/// own, by the directory name an orchestrator that named itself nothing goes by, and says that its driver
/// is not alive.
#[test]
fn each_clones_status_names_the_others_live_run_whose_driver_has_ended() {
    let two = Clones::naming_one_record();
    let state = tempfile::tempdir().unwrap();
    let registry = ("XDG_STATE_HOME", state.path().to_str().unwrap());
    for (at, root) in two.roots().into_iter().enumerate() {
        let scratch = ("RIGGER_TMPDIR", two.scratch[at].path().to_str().unwrap());
        let started = run_rigger_envs(root, &["run", SPECS[at]], &[registry, scratch]);
        assert_stopped_at_the_grounder(&started, SPECS[at]);
    }
    for (asking, other) in [(0, 1), (1, 0)] {
        let name = clone_at(two.roots()[other]).1;
        let told = two.told_of_the_run_of(other, &name, "not alive", "not known yet");
        assert_eq!(other_live_runs(two.roots()[asking], state.path()), told);
    }
}

/// A DRIVER THAT LEFT ITS RECORD IS NOT ALIVE (spec 216): given two clones that name one record, when the
/// driver of one is killed mid-unit, and again when the driver that takes its run up ends under the
/// operator's hold, each leaving its record in the step lock for a relaunch and its registration fresh,
/// then the other's status says at once that the run's driver is not alive.
#[test]
fn a_clones_status_says_at_once_that_a_killed_or_a_held_runs_driver_is_not_alive() {
    let two = Clones::naming_one_record();
    let [asking, driving] = two.roots();
    write_the_specs(driving, &landing(SPECS[1]));
    let state = tempfile::tempdir().unwrap();
    let envs = [
        ("XDG_STATE_HOME", state.path().to_str().unwrap()),
        ("RIGGER_ORCHESTRATOR", "console"),
    ];
    let scratch = two.scratch[1].path();
    let assert_not_alive = |case: &str| {
        assert_ne!(driver_record(driving), "", "{case}: its record is left");
        assert_eq!(registry_entries(state.path()).len(), 1, "{case}");
        let told = two.told_of_the_run_of(1, "console", "not alive", "not known yet");
        assert_eq!(other_live_runs(asking, state.path()), told, "{case}");
    };

    let killed = a_run_ended_mid_units(
        driving,
        &["run", SPECS[1]],
        scratch,
        &envs,
        HOLDING_WORKER_ARM,
        &["started"],
        cleanup,
    );
    assert_not_alive("killed mid-unit");
    release_the_unit(killed.fake.path());

    run_rigger_ok(driving, &["hold", "--reason", "look"]);
    let run = read_run_events(two.shared.path())[0].meta["run_id"].clone();
    let adopt = ["run", SPECS[1], "--adopt", &run];
    let (out, err, _, _fake) =
        run_on_arms_beside_with(driving, &adopt, &envs, scratch, HOLDING_WORKER_ARM, |_| {});
    let parked = err
        .lines()
        .any(|line| line.contains("parked its next launch and ended"));
    assert!(parked, "stderr:\n{err}\nstdout:\n{out}");
    assert_not_alive("ended under a hold");
}

/// WHAT ANOTHER CLONE RECORDED SINCE IS READ: given a clone whose graph has folded the record to its
/// head, when another clone records a decision, then the first clone's next graph read shows it, over
/// the command and over a session's tool that read once before.
#[test]
fn a_graph_read_shows_what_another_clone_recorded_since_the_last_one() {
    let two = Clones::naming_one_record();
    let [reader, writer] = two.roots();
    assert_stopped_at_the_grounder(&two.start(0, SPECS[0]), "the reader's run");
    emit_decision(reader, &a_decision("d-own"));
    let mut mcp = McpSession::start(reader);
    let mut told = |id: &str| mcp.graph_tool(json!({"show": id})).to_string();
    assert!(told("d-own").contains("chose d-own"));

    emit_decision(writer, &a_decision("d-later"));

    let heard = told("d-later");
    assert!(heard.contains("chose d-later"), "{heard}");
    mcp.finish_cleanly();
    emit_decision(writer, &a_decision("d-last"));
    let shown = run_rigger_ok(reader, &["graph", "--show", "d-last"]);
    assert!(shown.contains("chose d-last"), "{shown}");
}

/// ONE NAME FROM EVERYWHERE IN THE CLONE: given a clone that names a record, when a command records
/// from its root, from a directory below it and from a linked worktree of it, then each decision is on
/// that record and none anywhere else.
#[test]
fn a_named_record_is_the_one_from_every_directory_of_the_clone() {
    let two = Clones::naming_one_record();
    let root = two.roots()[0];
    init_event_log(two.shared.path());
    let below = root.join("src/deep");
    std::fs::create_dir_all(&below).unwrap();
    let apart = tempfile::tempdir().unwrap();
    let worktree = linked_worktree(root, apart.path().join("tree"));
    let from = [
        (root, "d-root"),
        (below.as_path(), "d-below"),
        (&worktree, "d-tree"),
    ];
    for (dir, id) in from {
        emit_decision(dir, &a_decision(id));
    }

    let recorded = run_payloads(two.shared.path(), "DecisionMade");
    let ids: Vec<_> = recorded.iter().map(|d| d["id"].clone()).collect();
    assert_eq!(ids, ["d-root", "d-below", "d-tree"]);
    assert!(!rigger_file(&worktree, "events.db").exists());
    two.assert_none_of_their_own();
}

/// THE ARCHIVE STAYS BESIDE ITS RECORD: given two clones that name one record holding a run that ended,
/// when either resets it, then the run's mechanics are in the archive beside the record, which the
/// moved line names, none is under either clone, and every clone counts that run as it did before.
#[test]
fn a_reset_in_either_clone_leaves_the_archive_beside_the_record_both_read() {
    for from in [0, 1] {
        let two = Clones::naming_one_record();
        let roots = two.roots();
        let shared = two.shared.path();
        init_event_log(shared);
        let (clone, host) = (clone_at(roots[0]).0, this_host());
        let request = json!({"id": SPAWN, "unit": "a", "stage": "implement", "prompt": "go"});
        for (run, event) in [
            ("r-1", run_started("r-1", &[])),
            ("r-1", ev("SpawnRequested", &request.to_string())),
            (
                "r-1",
                ev("GateVerdict", r#"{"gate":"test","unit":"a","pass":true}"#),
            ),
            ("r-2", run_started("r-2", &[])),
        ] {
            seed_on_the_run(shared, stamped(event, [run, &clone, &host, "orchestrator"]));
        }
        let counted = || roots.map(|root| run_rigger_ok(root, &["stats", "--all"]));
        let before = counted();

        let out = run_rigger_ok(roots[from], &["reset", "--runs"]);

        let archive = rigger_file(shared, EPISODE_ARCHIVE);
        let moved = format!(
            "reset --runs: moved 2 of 2 episode row(s) of ended runs to {}",
            archive.display()
        );
        assert_eq!(out.lines().next(), Some(&*moved), "from clone {from}");
        assert_eq!(counted(), before, "from clone {from}");
        two.assert_none_of_their_own();
        std::fs::remove_file(archive).unwrap();
        assert_ne!(
            counted(),
            before,
            "the archive beside the record is the one read"
        );
    }
}

/// A CLONE THAT JOINS A RECORD: given a clone with a graph of its own record, when it names the record
/// another clone writes and `rigger setup` runs, then its graph holds the decisions of that record and
/// none of its own old one's, which stands unread; and a clone with no project id is given one there.
#[test]
fn setup_builds_the_graph_of_a_clone_from_the_record_it_now_names() {
    let two = Clones::naming_one_record();
    let [joining, writer] = two.roots();
    init_event_log(two.shared.path());
    emit_decision(writer, &a_decision("d-shared"));
    two.join_from_its_own_record(joining);
    setup_ok(joining, &[]);

    assert_eq!(provenance_nodes(joining), ["d-shared"]);
    let own: Vec<_> = run_payloads(joining, "DecisionMade")
        .iter()
        .map(|d| d["id"].clone())
        .collect();
    assert_eq!(own, ["d-own"], "the clone's old record stands");

    std::fs::remove_file(rigger_file(joining, "project.id")).unwrap();
    setup_ok(joining, &[]);
    assert_ne!(run_stream_identity(joining), clone_at(joining).1);
}

/// WHOSE DRIVER HOLDS A JOIN BACK: given a clone with a graph of its own record that now names the
/// record another clone writes, when `rigger setup` runs there while the clones a row names each have
/// a driver registered live on that record, then another clone's alone does not hold it back: its
/// graph holds that record's decision and none of its own old one's, and what would rewrite the
/// record, the delete of the derived events it holds and the move of ended runs' mechanics, waits for
/// that driver, in setup and in both resets, the move's line naming that clone; and its own driver, the only one named, refuses it, the graph standing as it stood.
#[test]
fn setup_joins_a_record_beside_another_clones_live_driver_and_waits_for_its_own() {
    const DRIVING: usize = 0;
    const JOINING: usize = 1;
    let live = one_registration_reason();
    for (drivers, joins) in [
        (vec![DRIVING], true),
        (vec![JOINING], false),
        (vec![DRIVING, JOINING], false),
    ] {
        let two = Clones::naming_one_record();
        let joining = two.roots()[JOINING];
        init_event_log(two.shared.path());
        seed_derived_duplicates(two.shared.path());
        two.join_from_its_own_record(joining);
        commit_definitions(joining); // Those setup wrote: a run starts from committed ones.
        let state = tempfile::tempdir().unwrap();
        let registry = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
        for &at in &drivers {
            let scratch = ("RIGGER_TMPDIR", two.scratch[at].path().to_str().unwrap());
            let run = ["run", SPECS[at]];
            let started = run_rigger_envs(two.roots()[at], &run, &[registry[0], scratch]);
            assert_stopped_at_the_grounder(&started, SPECS[at]);
        }
        emit_decision(two.roots()[DRIVING], &a_decision("d-shared"));

        let (out, err, ok) = run_rigger_envs(joining, &["setup"], &registry);

        let refused = (!joins).then(|| live_run_refusal_line(&live));
        assert_eq!(failure_line(ok, &err), refused, "drivers {drivers:?}");
        let graph = if joins { "d-shared" } else { "d-own" };
        assert_eq!(provenance_nodes(joining), [graph], "drivers {drivers:?}");
        if joins {
            let kept = format!(
                "rigger setup: deleted no derived event from the event log - the run is live \
                 ({live}); run `rigger reset --derived` to delete them"
            );
            assert!(out.lines().any(|line| line == kept), "{out}");
            let (_, err, ok) = run_rigger_envs(joining, &["reset", "--derived"], &registry);
            assert!(!ok && err.contains(&live), "{err}");
            let out = run_rigger_envs_ok(joining, &["reset", "--runs"], &registry);
            let kept = nothing_moved(&another_clone_reason(two.roots()[DRIVING]));
            assert_eq!(out.lines().next(), Some(&*kept), "{out}");
        }
    }
}

/// The item of the resetting clone's run that landed, the second of [`SPECS`]'.
const LANDED_ITEM: &str = "rigger/item/y";

/// What a reset in the clone at `root` has to clean up: its ended run `r0`, whose mechanics are due,
/// and then `r1`, whose unit was landed by hand on [`LANDED_ITEM`], the item on the base with its
/// tree standing under `scratch`, both on `record`; with `beside`, the run `r2` of the clone there
/// started among them, the newest on the record. Answers the tree and the tip the item stands at.
fn a_unit_landed_by_hand(
    root: &Path,
    record: &Path,
    scratch: &Path,
    beside: Option<&Path>,
) -> (PathBuf, String) {
    let base = git_out(root, &["rev-parse", "--abbrev-ref", "HEAD"]);
    git_ok(root, &["checkout", "-q", "-b", "rigger/u/u1"]);
    git_ok_with_identity(root, &["commit", "-q", "--allow-empty", "-m", "the work"]);
    git_ok(root, &["checkout", "-q", &base]);
    git_ok(root, &["merge", "-q", "--ff-only", "rigger/u/u1"]);
    git_ok(root, &["branch", LANDED_ITEM]);
    let tree = item_tree(root, scratch, LANDED_ITEM);
    let at_tree = tree.to_str().unwrap();
    git_ok(root, &["worktree", "add", "-q", at_tree, LANDED_ITEM]);
    let tip = git_out(root, &["rev-parse", LANDED_ITEM]);
    let request = json!({"id": SPAWN, "unit": "a", "stage": "implement", "prompt": "go"});
    let start = rigger::run::RunStarted {
        run: "r1".to_string(),
        spec: SPECS[1].to_string(),
        base,
        ..Default::default()
    };
    let unit = r#"{"id":"u1","branch":"rigger/u/u1"}"#;
    let verdict = r#"{"gate":"test","unit":"a","pass":true}"#;
    let rows = [
        Some((root, "r0", run_started("r0", &[]))),
        Some((root, "r0", ev("SpawnRequested", &request.to_string()))),
        Some((root, "r0", ev("GateVerdict", verdict))),
        Some((root, "r1", start.to_event().unwrap())),
        beside.map(|other| (other, "r2", run_started("r2", &[]))),
        Some((root, "r1", ev("UnitStarted", unit))),
        beside.map(|other| (other, "r2", ev("UnitStarted", unit))),
    ];
    for (at, run, event) in rows.into_iter().flatten() {
        let (clone, host) = (clone_at(at).0, this_host());
        seed_on_the_run(record, stamped(event, [run, &clone, &host, "orchestrator"]));
    }
    (tree, tip)
}

/// WHAT A RESET WAITS FOR (spec 224): given two clones that name one record, the resetting one's last
/// run landed, one unit of it by hand, its item on the base with its tree standing, and an ended run
/// of its own before that whose mechanics are due, while the other's run is the newest on the record,
/// when `rigger reset --runs` runs beside the live drivers a row names, then its own driver alone
/// keeps the unit open and the item with its tree, and any driver keeps every run's mechanics on the
/// record, the line naming the other clone where that one's driver is alive.
#[test]
fn a_reset_cleans_up_its_own_clone_beside_another_clones_driver_and_moves_no_runs_mechanics() {
    const RESETTING: usize = 0;
    const OTHER: usize = 1;
    for drivers in [vec![OTHER], vec![RESETTING], vec![RESETTING, OTHER], vec![]] {
        let two = Clones::naming_one_record();
        let [root, other] = two.roots();
        let (record, scratch) = (two.shared.path(), two.scratch[RESETTING].path());
        init_event_log(record);
        let (tree, tip) = a_unit_landed_by_hand(root, record, scratch, Some(other));
        let state = tempfile::tempdir().unwrap();
        for &at in &drivers {
            let driver = registry::Instance {
                project: "one-project".to_string(),
                root: two.roots()[at].to_str().unwrap().to_string(),
                store: registry::StoreIdentity::Local {
                    path: physical(two.record()),
                },
                heartbeat_ms: registry::now_ms(),
                writer: registry::Writer::Driver,
            };
            registry::write(&registry::instances_dir(state.path()), &driver).unwrap();
        }
        let envs = [
            ("XDG_STATE_HOME", state.path().to_str().unwrap()),
            ("RIGGER_TMPDIR", scratch.to_str().unwrap()),
        ];

        let out = run_rigger_envs_ok(root, &["reset", "--runs"], &envs);

        let own_is_live = drivers.contains(&RESETTING);
        let own = own_is_live.then(one_registration_reason);
        let others = drivers.contains(&OTHER);
        let reasons: Vec<String> = own
            .iter()
            .cloned()
            .chain(others.then(|| another_clone_reason(other)))
            .collect();
        let archive = rigger_file(record, EPISODE_ARCHIVE);
        let cleaned = match &own {
            None => vec![
                closed_unit_line("u1", &tip, LANDED_ITEM),
                format!("reset --runs: {}", item_deleted_line(LANDED_ITEM, &tip)),
            ],
            Some(live) => vec![format!(
                "reset --runs: judged no item, since a run is live: {live}"
            )],
        };
        let moved = match reasons.is_empty() {
            true => format!(
                "reset --runs: moved 2 of 2 episode row(s) of ended runs to {}",
                archive.display()
            ),
            false => nothing_moved(&reasons.join("; ")),
        };
        let expected: Vec<String> = cleaned.into_iter().chain([moved]).collect();
        let said: Vec<&str> = out.lines().take(expected.len()).collect();
        assert_eq!(said, expected, "drivers {drivers:?}; stdout:\n{out}");
        let item = git_out(
            root,
            &["for-each-ref", &format!("refs/heads/{LANDED_ITEM}")],
        );
        assert_eq!(
            (!item.is_empty(), tree.exists(), archive.exists()),
            (own_is_live, own_is_live, drivers.is_empty()),
            "drivers {drivers:?}: the item, its tree and the archive"
        );
        let mut rows = vec!["r0 RunStarted"];
        if !drivers.is_empty() {
            rows.extend(["r0 SpawnRequested", "r0 GateVerdict"]);
        }
        rows.extend(["r1 RunStarted", "r2 RunStarted"]);
        rows.extend(["r1 UnitStarted", "r2 UnitStarted"]);
        if !own_is_live {
            rows.push("r1 UnitIntegrated");
        }
        let recorded: Vec<String> = read_run_events(record)
            .iter()
            .map(|e| format!("{} {}", e.meta["run_id"], e.type_))
            .collect();
        assert_eq!(recorded, rows, "drivers {drivers:?}: the record");
    }
}

/// A RESET BESIDE A REAL RUN OF ANOTHER CLONE (spec 224): given two clones that name one record, one
/// whose own last run has a unit landed by hand, when `rigger reset --runs` runs there while the
/// other's `rigger run` has its agent at work, known by what that driver itself registered, then the
/// unit is closed and the item goes with its tree, no run's mechanics move, the line naming the other
/// clone alone, and the other's run goes on to land its unit.
#[test]
fn a_reset_beside_another_clones_running_driver_names_it_and_cleans_up_its_own_clone() {
    let two = Clones::naming_one_record();
    let [root, other] = two.roots();
    let record = two.shared.path();
    write_the_specs(other, &landing(SPECS[0]));
    init_event_log(record);
    let (tree, tip) = a_unit_landed_by_hand(root, record, two.scratch[0].path(), None);
    let state = tempfile::tempdir().unwrap();
    let registry = ("XDG_STATE_HOME", state.path().to_str().unwrap());
    let scratch = two.scratch[0].path().to_str().unwrap();
    let envs = [registry, ("RIGGER_TMPDIR", scratch)];
    let mut said = None;

    let (out, err, ok, _fake) = run_on_arms_beside_with(
        other,
        &["run", SPECS[0]],
        &[registry],
        two.scratch[1].path(),
        HOLDING_WORKER_ARM,
        |fake| {
            if said.is_none() && unit_started(fake).exists() {
                said = Some(run_rigger_envs_ok(root, &["reset", "--runs"], &envs));
                release_the_unit(fake);
            }
        },
    );

    let said = said.expect("the other clone's agent was at work");
    let expected = [
        closed_unit_line("u1", &tip, LANDED_ITEM),
        format!("reset --runs: {}", item_deleted_line(LANDED_ITEM, &tip)),
        nothing_moved(&another_clone_reason(other)),
    ];
    let lines: Vec<&str> = said.lines().take(expected.len()).collect();
    assert_eq!(lines, expected, "stdout:\n{said}");
    let item = git_out(
        root,
        &["for-each-ref", &format!("refs/heads/{LANDED_ITEM}")],
    );
    let archive = rigger_file(record, EPISODE_ARCHIVE);
    assert_eq!(
        (!item.is_empty(), tree.exists(), archive.exists()),
        (false, false, false),
        "the item, its tree and the archive"
    );
    assert!(ok, "the other run lands; stderr:\n{err}\nstdout:\n{out}");
    let other_clone = clone_at(other).0;
    let landed: Vec<String> = read_run_events(record)
        .into_iter()
        .filter(|e| e.type_ == "UnitIntegrated")
        .map(|e| e.meta["clone"].clone())
        .collect();
    let closed = clone_at(root).0;
    assert_eq!(
        landed,
        [closed, other_clone],
        "each unit, once, by its own clone"
    );
}

/// A JOIN WHILE ANOTHER CLONE'S AGENT IS AT WORK: given a clone's `rigger run` with its agent at work on
/// the record and a decision made during that run, when another clone, with a graph of its own record,
/// names that record and runs `rigger setup`, then its graph is built from it there and then; the run
/// goes on to land its unit, neither held nor failed; and what the joined clone records next is folded
/// beside what it joined.
#[test]
fn a_clone_joins_the_record_while_another_clones_agent_is_at_work_and_that_run_still_lands() {
    let two = Clones::naming_one_record();
    let [driving, joining] = two.roots();
    write_the_specs(driving, &landing(SPECS[0]));
    init_event_log(two.shared.path());
    two.join_from_its_own_record(joining);
    let state = tempfile::tempdir().unwrap();
    let registry = [("XDG_STATE_HOME", state.path().to_str().unwrap())];
    let (args, scratch) = (["run", SPECS[0]], two.scratch[0].path());
    let mut joined = None;

    let (out, err, ok, _fake) = run_on_arms_beside_with(
        driving,
        &args,
        &registry,
        scratch,
        HOLDING_WORKER_ARM,
        |fake| {
            if joined.is_none() && unit_started(fake).exists() {
                emit_decision(driving, &a_decision("d-shared"));
                let told = run_rigger_envs(joining, &["setup"], &registry);
                joined = Some((told, provenance_nodes(joining)));
                release_the_unit(fake);
            }
        },
    );

    let ((_, told, set_up), nodes) = joined.expect("the agent was at work");
    assert!(set_up, "the join beside the live run; stderr:\n{told}");
    assert_eq!(nodes, ["d-shared"]);
    assert!(ok, "the run lands; stderr:\n{err}\nstdout:\n{out}");
    let kinds = [
        "RunStarted",
        "SpawnResult",
        "UnitIntegrated",
        "UnitFailed",
        "RunHeld",
    ];
    let events = read_run_events(two.shared.path());
    let left: Vec<_> = events.iter().map(|event| &*event.type_).collect();
    let left: Vec<_> = left.into_iter().filter(|t| kinds.contains(t)).collect();
    assert_eq!(left, kinds[..3]);
    emit_decision(joining, &a_decision("d-since"));
    let landed = ["account-solo", "d-shared", "d-since"];
    assert_eq!(provenance_nodes(joining), landed);
}

/// A NAME THAT IS NOT ONE FILE IS REFUSED: given a line that is not a whole path, one whose directory is
/// not there, one of a directory's other files, or one in a clone whose project has no name of its own,
/// when a command records, then it is refused, saying what is wrong with the line, and no store is made.
#[test]
fn a_line_that_does_not_name_one_record_is_refused_and_makes_no_store() {
    /// What the refusal says after naming the file and the record, given the shared directory.
    type Says = fn(&Path) -> String;
    let not_whole: Says = |_| {
        ", which is not a whole path: name it from the root of its disk, as every command reads \
         this line whatever directory it runs in"
            .to_string()
    };
    let rows: [(&str, bool, Says); 6] = [
        ("events.db", true, not_whole),
        ("~/events.db", true, not_whole),
        ("", true, not_whole),
        ("{shared}/gone/events.db", true, |shared| {
            format!(
                ", whose directory {} is not there: make it, or mount the disk it is on; no \
                 command makes it",
                shared.join("gone").display()
            )
        }),
        ("{shared}/other.db", true, |_| {
            ", whose file is not events.db: a record's archive, episodes.db, lies beside it, so \
             one directory holds one record, under that name"
                .to_string()
        }),
        ("{shared}/events.db", false, |_| {
            ", which the clones of a project share by its .rigger/project.id, and this clone has \
             none: copy the one another clone has here, or, in the project's first clone, run \
             `rigger setup`, which makes one"
                .to_string()
        }),
    ];
    for (named, identified, says) in rows {
        let shared = tempfile::tempdir().unwrap();
        let project = temp_rigger_project();
        let root = project.path();
        if identified {
            pin_identity(root, "one-project");
        } else {
            init_event_log(shared.path());
            let made = rigger_file(shared.path(), "events.db");
            std::fs::rename(made, shared.path().join("events.db")).unwrap();
        }
        let named = named.replace("{shared}", shared.path().to_str().unwrap());
        write_store_conn(root, &format!("sqlite:{named}"));
        let before = sorted_dir_names(shared.path());

        let decision = a_decision("d").to_string();
        let (_, err, ok) = run_rigger(root, &["emit", "DecisionMade", &decision]);

        let line = Path::new(&clone_at(root).0).join(".rigger/store.conn");
        let refusal = format!(
            "{} names the local record {named:?}{}",
            line.display(),
            says(shared.path())
        );
        assert_eq!(
            failure_line(ok, &err),
            Some(refusal_line(&refusal)),
            "{err}"
        );
        assert!(!rigger_file(root, "events.db").exists(), "{named}");
        assert_eq!(sorted_dir_names(shared.path()), before);
    }
}

/// A RECORD NOTHING HAS WRITTEN YET: given a clone that names one, beside a record of its own from
/// before, when a command would add to it, then it is refused, naming the record, and the clone's own
/// is left alone; and the status says no run is recorded, and on which record.
#[test]
fn a_named_record_no_run_has_written_is_said_to_be_that_and_the_clones_own_is_not_read() {
    let two = Clones::naming_one_record();
    let root = two.roots()[0];
    init_event_log(root);
    seed_on_the_run(root, run_started("r-old", &[]));

    let decision = a_decision("d").to_string();
    let (_, err, ok) = run_rigger(root, &["emit", "DecisionMade", &decision]);

    let refusal = format!(
        "no rigger store found: {} names the local record {:?}, and no run has written it yet: \
         `rigger run <spec>` starts one there; refusing to make an empty one",
        Path::new(&clone_at(root).0)
            .join(".rigger/store.conn")
            .display(),
        two.record()
    );
    assert_eq!(
        failure_line(ok, &err),
        Some(refusal_line(&refusal)),
        "{err}"
    );
    let none = format!(
        "no run recorded; start one with `rigger run <spec>` . record {}\n",
        two.record().display()
    );
    for asked in [&["status"][..], &["status", "--line"]] {
        assert_eq!(run_rigger_ok(root, asked), none, "{asked:?}");
    }
    assert_eq!(read_run_events(root).len(), 1, "the clone's own record");
    assert!(!two.record().exists());
}

/// WHAT WINS OVER A NAMED RECORD: given a clone that names one, when a gate's own process records under
/// its store fence, then the record is not touched; when the environment names a server, that server is
/// the one reached; and when a start asks for the embedded store, the named record is the one it opens.
#[test]
fn a_fence_and_a_server_in_the_environment_win_over_a_named_record() {
    let two = Clones::naming_one_record();
    let root = two.roots()[0];
    init_event_log(two.shared.path());
    let (_fenced, fence) = scratch_store_fence();
    std::fs::create_dir_all(&fence).unwrap();
    std::fs::copy(two.record(), Path::new(&fence).join("events.db")).unwrap();
    let decision = a_decision("d").to_string();
    let emitted = ["emit", "DecisionMade", &decision];
    let envs = [(rigger::gate::STORE_FENCE_ENV, fence.as_str())];
    run_rigger_envs_ok(root, &emitted, &envs);
    assert_eq!(read_run_events(two.shared.path()).len(), 0);

    let state = tempfile::tempdir().unwrap();
    let out = common::rigger_courier()
        .args(emitted)
        .current_dir(root)
        .env("XDG_STATE_HOME", state.path())
        .env("KURRENTDB_CONN", "kurrentdb://127.0.0.1:65533?tls=false")
        .output()
        .unwrap();
    assert_selected_server(&out, root, "the environment's server");

    let envs = [("RIGGER_TMPDIR", two.scratch[0].path().to_str().unwrap())];
    let asked = ["run", SPECS[0], "--eventstore", "sqlite"];
    assert_stopped_at_the_grounder(&run_rigger_envs(root, &asked, &envs), "an embedded start");
    let started = (clone_at(root).0, SPECS[0].to_string());
    assert_eq!(run_starts(two.shared.path()), [started]);
    two.assert_none_of_their_own();
}

/// ONE CLONE TO A SCRATCH ROOT (criterion 4): given two clones, each on its own record, whose scratch
/// root is one directory, when the second starts after the first, then it is refused, naming both, and
/// wrote nothing: no store, no branch, nothing in the root; the first starts again; and once the first
/// is gone the second starts.
#[test]
fn a_second_clone_on_a_scratch_root_is_refused_naming_both_until_the_first_is_gone() {
    let [first, second] = [(); 2].map(|()| a_clone());
    let scratch = tempfile::tempdir().unwrap();
    let names = || sorted_dir_names(scratch.path());
    let started = start_under(first.path(), SPECS[0], scratch.path());
    assert_stopped_at_the_grounder(&started, "the first clone's start");
    let before = names();

    let (_, err, ok) = start_under(second.path(), SPECS[1], scratch.path());

    let there = clone_at(first.path()).0;
    let refusal = scratch_of_another_clone("rigger run", second.path(), &there, scratch.path());
    assert_eq!(failure_line(ok, &err), Some(refusal), "{err}");
    assert_eq!(names(), before, "nothing was written in the root");
    assert!(!rigger_file(second.path(), "events.db").exists());
    let items = ["branch", "--list", "rigger/*"];
    assert_eq!(common::git::git_out(second.path(), &items), "");

    let again = start_under(first.path(), SPECS[0], scratch.path());
    assert_stopped_at_the_grounder(&again, "the first clone's next start");
    first.close().unwrap();
    let since = start_under(second.path(), SPECS[1], scratch.path());
    assert_stopped_at_the_grounder(&since, "the second clone's start once the first is gone");
}

/// A SCRATCH ROOT IS SWEPT BY THE CLONE THAT WORKS UNDER IT: given a scratch root one clone works under,
/// holding a build cache, when `rigger reset --build-cache` runs with that root in another clone, then
/// it is refused, naming both, and the cache stands; and in the clone that works there it goes. A root
/// no clone has started under is nobody's, and stays so.
#[test]
fn a_reset_of_the_build_cache_leaves_a_scratch_root_another_clone_works_under() {
    let [first, second] = [(); 2].map(|()| a_clone());
    for clone in [&first, &second] {
        init_event_log(clone.path());
    }
    let scratch = tempfile::tempdir().unwrap();
    let envs = [("RIGGER_TMPDIR", scratch.path().to_str().unwrap())];
    let reset = |clone: &TempDir| {
        let args = ["reset", "--build-cache"];
        let (_, err, ok) = run_rigger_envs(clone.path(), &args, &envs);
        failure_line(ok, &err)
    };
    assert_eq!(reset(&second), None, "nobody's");
    assert!(
        !scratch.path().join("clone.lock").exists(),
        "nobody's still"
    );
    let started = start_under(first.path(), SPECS[0], scratch.path());
    assert_stopped_at_the_grounder(&started, "the first clone's start");
    let cache = scratch.path().join(SHARED_BUILD_CACHE_NAME);
    std::fs::create_dir_all(cache.join("debug")).unwrap();

    let there = clone_at(first.path()).0;
    let command = "rigger reset --build-cache";
    let refusal = scratch_of_another_clone(command, second.path(), &there, scratch.path());
    assert_eq!(reset(&second), Some(refusal));
    assert!(cache.join("debug").exists());
    assert_eq!(reset(&first), None);
    assert!(!cache.exists());
}

/// TWO CLONES THAT START UNDER ONE SCRATCH ROOT AT ONCE: given two clones on one record, when both start
/// at the same moment under one scratch root, then one starts and the other is refused, naming both.
#[test]
fn of_two_clones_starting_under_one_scratch_root_at_once_one_is_refused() {
    let two = Clones::naming_one_record();
    let roots = two.roots();
    let scratch = tempfile::tempdir().unwrap();
    let told = two_at_once(|at| start_under(roots[at], SPECS[at], scratch.path()));

    let began = run_starts(two.shared.path());
    assert_eq!(began.len(), 1, "one start; told: {told:?}");
    let first = usize::from(began[0].0 == clone_at(roots[1]).0);
    let second = 1 - first;
    assert_stopped_at_the_grounder(&told[first], "the start that has the root");
    let there = clone_at(roots[first]).0;
    let refusal = scratch_of_another_clone("rigger run", roots[second], &there, scratch.path());
    let (_, err, ok) = &told[second];
    assert_eq!(failure_line(*ok, err), Some(refusal), "{err}");
}

/// THE SCRATCH ROOT A COMMITTED WORKFLOW NAMES (criterion 4): given two clones of one repository side by
/// side, whose one committed workflow names a scratch root by its whole path, or by a path from the
/// clone that is one directory for both, or names none, when each starts with no root in its
/// environment, then the second is refused, naming both, where the root is one, and starts where each
/// clone has its own.
#[test]
fn clones_whose_committed_workflow_names_one_scratch_root_do_not_both_start_under_it() {
    let rows = [
        (Some("{beside}/scratch"), "{beside}/scratch"),
        (Some("../scratch"), "{second}/../scratch"),
        (None, ""),
    ];
    for (workdir, resolved) in rows {
        let origin = a_clone();
        let beside = tempfile::tempdir().unwrap();
        let [first, second] = ["first", "second"].map(|name| beside.path().join(name));
        let written = |text: &str| {
            text.replace("{beside}", beside.path().to_str().unwrap())
                .replace("{second}", second.to_str().unwrap())
        };
        if let Some(workdir) = workdir {
            let named = format!("workdir: \"{}\"", written(workdir));
            declare_default(origin.path(), &named);
        }
        git_ok(origin.path(), &["add", "-f", "-A"]);
        git_ok_with_identity(origin.path(), &["commit", "-q", "-m", "the project"]);
        let from = origin.path().to_str().unwrap();
        for clone in [&first, &second] {
            git_ok(
                beside.path(),
                &["clone", "-q", from, clone.to_str().unwrap()],
            );
        }

        let started = run_rigger(&first, &["run", SPECS[0]]);
        assert_stopped_at_the_grounder(&started, "the first clone's start");
        let answer = run_rigger(&second, &["run", SPECS[1]]);

        if workdir.is_none() {
            assert_stopped_at_the_grounder(&answer, "the second clone's start under its own root");
            continue;
        }
        let (_, err, ok) = answer;
        let (there, root) = (clone_at(&first).0, PathBuf::from(written(resolved)));
        let refusal = scratch_of_another_clone("rigger run", &second, &there, &root);
        assert_eq!(failure_line(ok, &err), Some(refusal), "{workdir:?}: {err}");
        assert!(!rigger_file(&second, "events.db").exists(), "{workdir:?}");
    }
}
