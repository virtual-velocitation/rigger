//! A run driven through the replay driver, pass after pass over one log: what is recorded replays,
//! what is not parks, and nothing is charged or written twice.

use crate::common;

use common::fixtures::{park, run_isolated, sonnet_worker, test_spawn_host};
use rigger::conductor::{Deps, Error};
use rigger::config::{AgentDef, Config, Stage};
use rigger::driver::replay::ReplayDriver;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Direction, EventStore};
use rigger::gate::ExecRunner;
use rigger::run::STREAM;
use rigger::spawn::{
    self, lens_role, spawn_id, spawn_retry_id, ROLE_ADJUDICATOR, ROLE_IMPLEMENTER,
};
use rigger::spawn_store;

#[test]
fn a_liveness_fault_re_parks_no_charge_across_run_boundaries_then_recovers() {
    // sdet-u3-nocharge-repark-secondstep-and-recovery-untested (follow-up c): drive the
    // no-charge re-park through conductor::run ACROSS the replay boundary (several run()
    // over one store, as successive passes over one log do) AND the recovery - not the
    // isolated single-driver.spawn the other test covers. A liveness fault (as the headless
    // host records for a silent session) must, on EVERY subsequent run, re-park the spawn
    // (a clean unwind) and append NO UnitFailed - a hung agent never charges the unit - and
    // append no duplicate SpawnRequested; then a real result recorded later supersedes it and
    // the unit advances.
    let store = Store::open(":memory:").unwrap();
    let cfg = config_with(vec![stage("u", "worker")]);
    let id = spawn_id("u", ROLE_IMPLEMENTER, 0);

    // Step 1: conductor::run parks the implementer frontier.
    replay_pass(&store, &cfg).expect("a parked frontier is not a run failure");
    assert!(spawn::is_recorded(
        &store.read_stream(STREAM, 0, Direction::Forward).unwrap(),
        &id
    ));

    // A liveness fault is recorded on the hung spawn (a SpawnResult, never a UnitFailed) -
    // what the headless host records for a session silent past `max_wall_clock`.
    spawn_store::record_result(
        &store,
        &spawn::SpawnResult::liveness_fault(&id, "the agent hung", "infra"),
    )
    .unwrap();

    // Steps 2 and 3: each run REPLAYS the fault, re-parks (no UnitFailed, no duplicate
    // SpawnRequested), and the unit never advances past implement to `verified`.
    for _ in 0..2 {
        replay_pass(&store, &cfg).expect("re-parking a liveness fault is a clean unwind");
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert!(
            !events
                .iter()
                .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_FAILED),
            "a hung spawn charges no remediation attempt across the boundary (no UnitFailed)"
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| e.type_ == spawn::TYPE_SPAWN_REQUESTED)
                .count(),
            1,
            "re-parking the same id appends no duplicate SpawnRequested"
        );
        assert!(
            !events.iter().any(|e| {
                e.type_ == rigger::ledger::TYPE_UNIT_STATUS
                    && String::from_utf8_lossy(&e.data).contains("\"status\":\"verified\"")
            }),
            "the unit stays parked at the hung spawn, never advancing while it is hung"
        );
    }

    // Recovery: a real result recorded later (last-write-wins) supersedes the fault.
    spawn_store::record_result(&store, &spawn::SpawnResult::ok(&id, "implemented")).unwrap();
    replay_pass(&store, &cfg).expect("a recovered spawn replays and the run advances");
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    assert!(
        events.iter().any(|e| {
            e.type_ == rigger::ledger::TYPE_UNIT_STATUS
                && String::from_utf8_lossy(&e.data).contains("\"status\":\"verified\"")
        }),
        "the real result supersedes the fault and the unit advances past implement"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_FAILED),
        "no UnitFailed is ever appended - the hung spawn charged nothing, even on recovery"
    );
}

#[test]
fn replaying_a_recorded_result_appends_no_duplicate_lifecycle_events() {
    // spec 04, criterion 4: once the implementer's result is recorded, re-running the
    // conductor over that history any number of times appends no UnitStarted / green
    // / verified twice - the unit-lifecycle events are replay-keyed, so the append-
    // only log stays free of the duplicates a naive re-run would manufacture every
    // step (finding adv-replay-dup-lifecycle).
    let store = Store::open(":memory:").unwrap();
    let cfg = config_with(vec![stage("u", "worker")]);
    let id = spawn_id("u", ROLE_IMPLEMENTER, 0);
    // Begin the run BEFORE recording the result, exactly as production does (`run`
    // calls `ensure_started` before any spawn is parked): the run-scoped replay lookup
    // only answers results INSIDE the current run's slice, so a recorded result must
    // sit after the RunStarted boundary - which it always does live.
    rigger::run_store::ensure_started(&store, &[]).unwrap();
    spawn_store::record_result(&store, &spawn::SpawnResult::ok(&id, "implemented")).unwrap();

    // Three consecutive steps replay the SAME recorded history (the implementer is
    // answered from the log every time; the unit reaches `verified` and, on_pass
    // being `none`, stays there without integrating).
    for _ in 0..3 {
        let driver = ReplayDriver::new(&store);
        let deps = Deps {
            store: &store,
            driver: &driver,
            gates: &ExecRunner,
            run_branch: None,
            repo: String::new(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &|_| {},
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: test_spawn_host(),
            code_store: None,
            context: None,
        };
        run_isolated(&cfg, &deps).unwrap();
    }

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    let started = events
        .iter()
        .filter(|e| e.type_ == rigger::ledger::TYPE_UNIT_STARTED)
        .count();
    let count_status = |status: &str| {
        events
            .iter()
            .filter(|e| {
                e.type_ == rigger::ledger::TYPE_UNIT_STATUS
                    && String::from_utf8_lossy(&e.data)
                        .contains(&format!("\"status\":\"{status}\""))
            })
            .count()
    };
    assert_eq!(
        started, 1,
        "UnitStarted is appended once across three replay steps"
    );
    assert_eq!(
        count_status("green"),
        1,
        "green is appended once across three replay steps"
    );
    assert_eq!(
        count_status("verified"),
        1,
        "verified is appended once across three replay steps"
    );
}

#[test]
fn a_replayed_spawn_stamps_the_model_alias_and_resolved_id_on_its_unit_events() {
    // spec 05 line 52: every spawn's recorded events carry the requested model ALIAS
    // and the RESOLVED model id it started on - the latter recorded on the spawn's result and
    // COPIED by the conductor onto the spawn's unit events. Here the implementer's
    // success is recorded together with its resolved id; replaying the recorded spawn
    // must stamp
    // BOTH the requested alias and the resolved id onto the unit events the conductor
    // emits for that spawn.
    use rigger::conductor::{META_MODEL_ALIAS, META_MODEL_RESOLVED};

    let store = Store::open(":memory:").unwrap();
    let cfg = config_with(vec![stage("u", "worker")]);
    let id = spawn_id("u", ROLE_IMPLEMENTER, 0);
    // Begin the run before recording (production ordering): the run-scoped replay lookup
    // answers only results inside the current run's slice - see the sibling replay test.
    rigger::run_store::ensure_started(&store, &[]).unwrap();
    spawn_store::record_result(
        &store,
        &spawn::SpawnResult::ok(&id, "implemented")
            .with_meta(serde_json::json!({ "resolved_model": "claude-opus-4-8-20260101" })),
    )
    .unwrap();

    let driver = ReplayDriver::new(&store);
    let deps = Deps {
        store: &store,
        driver: &driver,
        gates: &ExecRunner,
        run_branch: None,
        repo: String::new(),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &rigger::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    };
    run_isolated(&cfg, &deps).unwrap();

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    let status = |want: &str| {
        events
            .iter()
            .find(|e| {
                e.type_ == rigger::ledger::TYPE_UNIT_STATUS
                    && String::from_utf8_lossy(&e.data).contains(&format!("\"status\":\"{want}\""))
            })
            .unwrap_or_else(|| panic!("the replayed spawn emits a {want} status"))
    };

    // The green status is the implementer spawn's unit event: it carries the requested
    // alias ("sonnet", the worker's configured model) AND the worker-reported resolved id.
    let green = status("green");
    assert_eq!(
        green.meta.get(META_MODEL_ALIAS).map(String::as_str),
        Some("sonnet"),
        "green carries the requested model alias"
    );
    assert_eq!(
        green.meta.get(META_MODEL_RESOLVED).map(String::as_str),
        Some("claude-opus-4-8-20260101"),
        "green carries the resolved model id the worker reported in its result meta"
    );

    // The verified status (emitted after the gates, still for the same spawn) carries
    // both too.
    let verified = status("verified");
    assert_eq!(
        verified.meta.get(META_MODEL_ALIAS).map(String::as_str),
        Some("sonnet")
    );
    assert_eq!(
        verified.meta.get(META_MODEL_RESOLVED).map(String::as_str),
        Some("claude-opus-4-8-20260101")
    );

    // UnitStarted carries the requested alias (known at spawn time, before any result).
    let started = events
        .iter()
        .find(|e| e.type_ == rigger::ledger::TYPE_UNIT_STARTED)
        .expect("the unit started");
    assert_eq!(
        started.meta.get(META_MODEL_ALIAS).map(String::as_str),
        Some("sonnet"),
        "UnitStarted carries the requested model alias"
    );
}

fn stage(name: &str, agent: &str) -> Stage {
    Stage {
        name: name.into(),
        agent: agent.into(),
        // A review-less stage that never merges: it exercises the park/replay of a
        // real conductor spawn without needing a git repo to integrate into.
        on_pass: "none".into(),
        ..Default::default()
    }
}

fn config_with(stages: Vec<Stage>) -> Config {
    let mut cfg = Config::default();
    cfg.agents.insert("worker".into(), sonnet_worker());
    for st in stages {
        cfg.workflow.stages.insert(st.name.clone(), st);
    }
    cfg
}

#[test]
fn a_step_parks_the_first_frontier_and_the_run_ends_cleanly() {
    // Driving conductor::run with the replay driver over an EMPTY log parks the
    // frontier and returns cleanly: the step's whole state is in the log.
    let store = Store::open(":memory:").unwrap();
    let driver = ReplayDriver::new(&store);
    let cfg = config_with(vec![stage("u", "worker")]);
    let deps = Deps {
        store: &store,
        driver: &driver,
        gates: &ExecRunner,
        run_branch: None,
        repo: String::new(),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &rigger::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    };

    let rs = run_isolated(&cfg, &deps).expect("a parked frontier is not a run failure");

    // The unit's implementer spawn was parked under its deterministic id, carrying
    // the labels the conductor threaded through SpawnOpts.
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    let id = spawn_id("u", ROLE_IMPLEMENTER, 0);
    assert!(spawn::is_recorded(&events, &id), "the frontier is parked");
    let parked = spawn::recorded(&events).unwrap();
    assert_eq!(parked[&id].unit, "u");

    // A parked unit is neither integrated nor failed - it is waiting for its result.
    let unit = rs.units.get("u").expect("the unit started");
    assert_ne!(unit.status, rigger::ledger::Status::Integrated);
}

#[test]
fn a_recorded_result_replays_and_the_next_step_advances_past_it() {
    let store = Store::open(":memory:").unwrap();
    let cfg = config_with(vec![stage("u", "worker")]);

    // Step 1: park the implementer frontier.
    {
        let driver = ReplayDriver::new(&store);
        let deps = Deps {
            store: &store,
            driver: &driver,
            gates: &ExecRunner,
            run_branch: None,
            repo: String::new(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &|_| {},
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: test_spawn_host(),
            code_store: None,
            context: None,
        };
        run_isolated(&cfg, &deps).unwrap();
    }
    let id = spawn_id("u", ROLE_IMPLEMENTER, 0);
    assert!(spawn::is_recorded(
        &store.read_stream(STREAM, 0, Direction::Forward).unwrap(),
        &id
    ));

    // The implementer's result is recorded.
    spawn_store::record_result(&store, &spawn::SpawnResult::ok(&id, "implemented")).unwrap();

    // Step 2: the same conductor run REPLAYS the recorded implementer and advances
    // past it (through gates + the empty review) to `verified`.
    {
        let driver = ReplayDriver::new(&store);
        let deps = Deps {
            store: &store,
            driver: &driver,
            gates: &ExecRunner,
            run_branch: None,
            repo: String::new(),
            grounder: None,
            graph: None,
            criteria: Vec::new(),
            log: &|_| {},
            check_emit: &rigger::contextgraph::check_emit,
            clone_is_gone: rigger_os::host::clone_is_gone,
            trees: &rigger_worktree::trees::GitTrees,
            definition: &rigger::config_store::ProjectDefinition,
            spawn_markers: &rigger_os::spawn_files::SpawnFiles,
            spawn_host: test_spawn_host(),
            code_store: None,
            context: None,
        };
        run_isolated(&cfg, &deps).unwrap();
    }

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    // Replaying advanced the unit past implement: it reached `verified`.
    let reached_verified = events.iter().any(|e| {
        e.type_ == rigger::ledger::TYPE_UNIT_STATUS
            && String::from_utf8_lossy(&e.data).contains("\"status\":\"verified\"")
    });
    assert!(
        reached_verified,
        "the recorded spawn was replayed, not re-parked"
    );
    // And the implementer spawn was NOT parked a second time.
    let parks = events
        .iter()
        .filter(|e| e.type_ == spawn::TYPE_SPAWN_REQUESTED)
        .count();
    assert_eq!(parks, 1, "a replayed spawn is never re-parked");
}

#[test]
fn disjoint_ready_units_park_their_spawns_in_one_step() {
    // Two independent units (no dependency between them) are ready in the same wave;
    // both park their spawns in one step, so fan-out falls out of the structure.
    let store = Store::open(":memory:").unwrap();
    let driver = ReplayDriver::new(&store);
    let cfg = config_with(vec![stage("a", "worker"), stage("b", "worker")]);
    let deps = Deps {
        store: &store,
        driver: &driver,
        gates: &ExecRunner,
        run_branch: None,
        repo: String::new(),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &rigger::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    };

    run_isolated(&cfg, &deps).expect("parking a whole wave is not a run failure");

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    assert!(spawn::is_recorded(
        &events,
        &spawn_id("a", ROLE_IMPLEMENTER, 0)
    ));
    assert!(spawn::is_recorded(
        &events,
        &spawn_id("b", ROLE_IMPLEMENTER, 0)
    ));
    assert_eq!(
        spawn::recorded(&events).unwrap().len(),
        2,
        "both disjoint units parked in the same step"
    );
}

/// A read-only reviewer agent with its own id (so its spawn ids are distinct from the
/// implementer's).
fn named(id: &str) -> AgentDef {
    AgentDef {
        id: id.into(),
        model: "sonnet".into(),
        tools: vec!["Read".into()],
        ..Default::default()
    }
}

/// A single-unit config with a lens + adjudicator review panel and `on_pass: none` (so
/// an approved review folds without a git repo to integrate into). The Gap-18 replay
/// tests below drive its reviewers across the park/replay boundary.
fn reviewed_unit_cfg() -> Config {
    let mut cfg = Config::default();
    cfg.agents.insert("worker".into(), sonnet_worker());
    cfg.agents.insert("sdet".into(), named("sdet"));
    cfg.agents.insert("judge".into(), named("judge"));
    cfg.workflow.stages.insert(
        "u".into(),
        Stage {
            name: "u".into(),
            agent: "worker".into(),
            on_pass: "none".into(),
            review: rigger::config::ReviewPanel {
                lenses: vec!["sdet".into()],
                adjudicator: "judge".into(),
                ..Default::default()
            },
            ..Default::default()
        },
    );
    cfg
}

/// One replay pass: a fresh ReplayDriver over `store`, driving `conductor::run` to its
/// parked frontier (or its loud halt).
fn replay_pass(store: &Store, cfg: &Config) -> Result<(), Error> {
    let driver = ReplayDriver::new(store);
    let deps = Deps {
        store,
        driver: &driver,
        gates: &ExecRunner,
        run_branch: None,
        repo: String::new(),
        grounder: None,
        graph: None,
        criteria: Vec::new(),
        log: &|_| {},
        check_emit: &rigger::contextgraph::check_emit,
        clone_is_gone: rigger_os::host::clone_is_gone,
        trees: &rigger_worktree::trees::GitTrees,
        definition: &rigger::config_store::ProjectDefinition,
        spawn_markers: &rigger_os::spawn_files::SpawnFiles,
        spawn_host: test_spawn_host(),
        code_store: None,
        context: None,
    };
    run_isolated(cfg, &deps).map(|_| ())
}

/// A worker answering a parked spawn: record its result. An empty `output` is the
/// degenerate infrastructure answer an empty reviewer leaves.
fn answer_spawn(store: &Store, id: &str, output: &str) {
    spawn_store::record_result(store, &spawn::SpawnResult::ok(id, output)).unwrap();
}

/// Records unit `u`'s implementer and `sdet` lens as answered substantively.
fn u_implemented_and_lens_answered(store: &Store) {
    answer_spawn(store, &spawn_id("u", ROLE_IMPLEMENTER, 0), "implemented");
    answer_spawn(
        store,
        &spawn_id("u", &lens_role("sdet"), 0),
        "lens: no blocker",
    );
}

/// Appends an approve-shaped verdict straight to the store, stamped with `spawn`'s id - the
/// native courier's `rigger emit --spawn <id>`.
fn emit_stamped_approve(store: &Store, spawn: &str) {
    let approve = rigger::eventstore::Event::new(
        rigger::contextgraph::TYPE_DECISION_MADE,
        serde_json::to_vec(&serde_json::json!({"id": "verdict", "verdict": "approve"})).unwrap(),
    )
    .with_meta(rigger::conductor::META_SPAWN, spawn);
    store
        .append(
            STREAM,
            rigger::eventstore::ExpectedRevision::Any,
            std::slice::from_ref(&approve),
        )
        .unwrap();
}

/// Replays the recorded results and asserts the unit HARD-ERRORS as a verdict-channel
/// mismatch (`why` naming the case) carrying the result-channel fix message with the internal
/// recognition sentinel stripped - and is NOT folded as a reject and remediated: the persona
/// fault charges the unit no attempt (no `UnitFailed`) and does not escalate it, exactly like
/// the degenerate halt. Returns the stream afterward.
fn assert_replay_halts_on_a_verdict_channel_mismatch(
    store: &Store,
    cfg: &Config,
    why: &str,
) -> Vec<rigger::eventstore::Event> {
    let err = replay_pass(store, cfg).expect_err(why);
    assert!(
        err.0
            .contains("the gate reads the result channel, not emitted events")
            && err.0.contains("end your output with the verdict line"),
        "the hard error carries the result-channel fix message: {err:?}"
    );
    assert!(
        !err.0.contains('\u{1}'),
        "the internal mismatch marker is stripped from the surfaced message: {err:?}"
    );
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_FAILED),
        "a verdict-channel mismatch must not charge the unit a remediation attempt"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_ESCALATED),
        "a verdict-channel mismatch must not escalate the unit"
    );
    events
}

/// Whether `events` folded a `reviewed` unit status.
fn folded_reviewed(events: &[rigger::eventstore::Event]) -> bool {
    events.iter().any(|e| {
        e.type_ == rigger::ledger::TYPE_UNIT_STATUS
            && String::from_utf8_lossy(&e.data).contains("\"status\":\"reviewed\"")
    })
}

#[test]
fn a_degenerate_adjudicator_halts_across_replay_steps_then_recovers_when_healthy() {
    // Gap 18 / adj-u2gap18 fixes 2+3, driven on the replay driver across the park/replay
    // boundary - the untested wedge the reject named (done-when line 37 requires a test
    // INCLUDING replay):
    //  - the adjudicator's ORIGINAL spawn and both respawns are each answered EMPTY by a
    //    courier (`build_result` records an empty success), so the run replays them to
    //    the respawn bound and HALTS loudly, naming the dead adjudicator;
    //  - the retry ids are DETERMINISTIC across separate passes over the log (each
    //    respawn parks under its `~retry{n}` id and is answered independently);
    //  - the halt charges the unit no attempt and emits no misattributing lesson;
    //  - RECOVERY is real, not the dead "just re-run": results are last-write-wins, so
    //    re-driving the now-healthy adjudicator and recording a SUBSTANTIVE result for a
    //    retry id lets the next step replay it and fold the review normally.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();

    let impl_id = spawn_id("u", ROLE_IMPLEMENTER, 0);
    let lens_id = spawn_id("u", &lens_role("sdet"), 0);
    let adj0 = spawn_retry_id("u", ROLE_ADJUDICATOR, 0, 0);
    let adj1 = spawn_retry_id("u", ROLE_ADJUDICATOR, 0, 1);
    let adj2 = spawn_retry_id("u", ROLE_ADJUDICATOR, 0, 2);

    let parked = |id: &str| {
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        spawn::is_recorded(&events, id)
    };

    // Step 1: the implementer parks; a recorded result answers it.
    replay_pass(&store, &cfg).expect("a parked frontier is not a run failure");
    assert!(parked(&impl_id), "step 1 parks the implementer");
    answer_spawn(&store, &impl_id, "implemented");

    // Step 2: the implementer replays to `verified`, then the LENS parks. A recorded
    // result answers it with a substantive review, so the halt below is provably the
    // ADJUDICATOR's, not the lens's.
    replay_pass(&store, &cfg).unwrap();
    assert!(parked(&lens_id), "step 2 parks the lens");
    answer_spawn(&store, &lens_id, "lens: reviewed, no blocker");

    // Step 3: the adjudicator's ORIGINAL spawn parks; `rigger result` answers it EMPTY.
    replay_pass(&store, &cfg).unwrap();
    assert!(
        parked(&adj0),
        "step 3 parks the adjudicator's original spawn"
    );
    answer_spawn(&store, &adj0, "");

    // Step 4: retry0 replays EMPTY -> degenerate -> the `~retry1` respawn parks.
    replay_pass(&store, &cfg).unwrap();
    assert!(
        parked(&adj1),
        "step 4 parks the deterministic ~retry1 respawn"
    );
    answer_spawn(&store, &adj1, "  \n ");

    // Step 5: retry0+retry1 replay EMPTY -> the `~retry2` respawn parks.
    replay_pass(&store, &cfg).unwrap();
    assert!(
        parked(&adj2),
        "step 5 parks the deterministic ~retry2 respawn"
    );
    answer_spawn(&store, &adj2, "");

    // Step 6: retry0+retry1+retry2 ALL replay EMPTY -> the respawn bound is exhausted
    // and the run HALTS loudly, naming the dead adjudicator.
    let err = replay_pass(&store, &cfg)
        .expect_err("an all-degenerate adjudicator halts the run across replay steps");
    assert!(
        err.0.contains("\"judge\"") && err.0.contains("adjudicator"),
        "the loud halt names the dead reviewer: {}",
        err.0
    );
    // The bound holds WITHIN the run: no fresh retry3 is minted this run.
    assert!(
        !parked(&spawn_retry_id("u", ROLE_ADJUDICATOR, 0, 3)),
        "the respawn bound holds - no retry3 is parked this run"
    );
    // The halt charges the unit no attempt and emits NO misattributing lesson.
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_FAILED),
        "the halt charges the unit no attempt (no UnitFailed)"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::ledger::TYPE_UNIT_ESCALATED),
        "the halt does not escalate the unit (no UnitEscalated)"
    );
    assert!(
        !events
            .iter()
            .any(|e| e.type_ == rigger::contextgraph::TYPE_LESSON_LEARNED),
        "the halt emits no per-unit lesson (no misattribution of the broken reviewer)"
    );

    // RECOVERY: the operator's adjudicator is healthy now. Re-drive it and record a
    // SUBSTANTIVE approve for the latest retry id; results are last-write-wins, so this
    // supersedes the recorded empty - the honest recovery the halt message names.
    answer_spawn(&store, &adj2, r#"{"verdict":"approve"}"#);

    // Step 7: the run replays retry0+retry1 (empty, degenerate) then retry2 (now the
    // SUBSTANTIVE approve) -> the review folds normally, NO halt.
    replay_pass(&store, &cfg).expect("a corrected retry result recovers the run - no halt");
    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    assert!(
        folded_reviewed(&events),
        "the corrected adjudicator verdict folds and the unit reaches reviewed"
    );
}

#[test]
fn a_recorded_empty_lens_result_is_valid_on_replay_not_degenerate() {
    // adj-u2gap18 fix 1 on the replay driver: the misclassification is
    // reachable WITHOUT any broken reviewer. A healthy lens emits its findings to the
    // graph and self-reports an EMPTY success; on the replay driver that empty recorded
    // result must fold as VALID (the graph is the channel), never a degenerate respawn
    // that could eventually halt. Every spawn's result is pre-recorded (as `rigger
    // result` records them across steps): the lens answered EMPTY, the adjudicator
    // approved. The single replay step must reach `reviewed` with NO lens respawn and NO halt.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();
    // Begin the run before any result is recorded (production ordering): the run-scoped
    // replay lookup answers only results inside the current run's slice.
    rigger::run_store::ensure_started(&store, &[]).unwrap();
    answer_spawn(&store, &spawn_id("u", ROLE_IMPLEMENTER, 0), "implemented");
    answer_spawn(&store, &spawn_id("u", &lens_role("sdet"), 0), "");
    answer_spawn(
        &store,
        &spawn_id("u", ROLE_ADJUDICATOR, 0),
        r#"{"verdict":"approve"}"#,
    );

    replay_pass(&store, &cfg)
        .expect("an empty lens result is valid on the replay driver, not a halt");

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    // No lens respawn was parked - the empty stdout was not misread as degenerate.
    assert!(
        !spawn::is_recorded(&events, &spawn_retry_id("u", &lens_role("sdet"), 0, 1)),
        "a healthy empty-stdout lens is not respawned on the replay driver"
    );
    // The review folded and the unit reached `reviewed`.
    assert!(
        folded_reviewed(&events),
        "the review folds and the unit reaches reviewed"
    );
}

#[test]
fn an_emit_only_approve_gating_persona_hard_errors_on_the_replay_driver() {
    // Spec 18, unit 3 done-when (line 43) on the replay driver -
    // the REAL failure path the in-process Stub fixtures cannot reach (the reject the
    // prior attempt earned: the backstop was captured SOLELY from the in-process emit
    // callback, so it was RUNTIME-DEAD here). A gating adjudicator that ran OUT OF
    // PROCESS recorded its approve-shaped verdict via rigger_emit straight to the STORE
    // (never the callback the replay driver leaves `_emit` unused) and reported a
    // substantive result carrying NO parseable verdict line. Replaying that recorded
    // result, the conductor must HARD-ERROR the unit with the result-channel fix
    // message - sourcing the emitted approve from the store, correlated to this spawn by
    // its [`META_SPAWN`] stamp (the native courier's `rigger emit --spawn <id>` records it
    // at emit time) - instead of folding the empty verdict as a reject and remediating.
    // The couriers seed the store EXACTLY as a run records it: each spawn parked then
    // answered, the adjudicator's STAMPED emit landing between its own SpawnRequested and
    // SpawnResult.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();
    // Production ordering: the run starts before any result is recorded (the run-scoped
    // replay lookup answers only results inside the current run's slice).
    rigger::run_store::ensure_started(&store, &[]).unwrap();

    // The implementer and the lens ran and were answered substantively.
    u_implemented_and_lens_answered(&store);

    // The adjudicator was PARKED, then - while it ran out-of-process - it emitted an
    // approve-shaped verdict straight to the store STAMPED with its own spawn id (the
    // native courier's `rigger emit --spawn <id>`), then reported a substantive result
    // with NO verdict line. Seeded in that exact order (park < emit < result).
    let adj_id = spawn_id("u", ROLE_ADJUDICATOR, 0);
    park(&store, "u", ROLE_ADJUDICATOR, "adjudicate");
    emit_stamped_approve(&store, &adj_id);
    answer_spawn(
        &store,
        &adj_id,
        "I have reviewed the unit and it looks good to me.",
    );

    // Replaying the recorded adjudicator result HARD-ERRORS with the result-channel fix.
    let events = assert_replay_halts_on_a_verdict_channel_mismatch(
        &store,
        &cfg,
        "an emit-only-approve gating persona must hard-error on the replay driver, \
         not fold as a silent reject",
    );
    assert!(
        !folded_reviewed(&events),
        "nothing was approved on the result channel, so no `reviewed` status is folded"
    );
}

#[test]
fn a_concurrent_sibling_approve_does_not_hard_error_a_units_genuine_empty_verdict_reject() {
    // Reject-fix guard (spec 18, unit 3): the store-sourced backstop must correlate the
    // emitted approve to THIS spawn's OWN emit by its [`META_SPAWN`] stamp, NEVER to a
    // shared-stream position window a CONCURRENT sibling can fall inside. `run_wave` runs
    // sibling units in parallel, all emitting to the ONE store, so a
    // sibling adjudicator's approve can be recorded BETWEEN this unit's own adjudicator park
    // and result. This promotes the differential repro the adversary proved
    // (adv-u18-3r-cross-unit-approve-pollutes-window): a unit `u` whose adjudicator returned
    // a GENUINE empty-verdict reject (a non-degenerate result with NO verdict line, having
    // emitted NO approve of its own) must NOT be hard-errored as a verdict-channel mismatch
    // just because a concurrent sibling unit `v` emitted an approve whose position lands
    // between `u`'s park and result. The sibling's native emit is STAMPED with the SIBLING's
    // spawn id, so it is UNAMBIGUOUSLY the sibling's - it can never be attributed to `u`,
    // whatever their positions. `u`'s verdict-less result takes the verdict-less re-drive (a
    // fresh attempt of the same review re-parks, the unit charged nothing), never the
    // run-halting mismatch halt that would blame the innocent unit.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();
    rigger::run_store::ensure_started(&store, &[]).unwrap();

    // Unit `u`'s implementer and lens ran and were answered substantively.
    u_implemented_and_lens_answered(&store);

    // `u`'s adjudicator PARKS - the LOWER bracket of its window.
    let u_adj = spawn_id("u", ROLE_ADJUDICATOR, 0);
    park(&store, "u", ROLE_ADJUDICATOR, "adjudicate");

    // A CONCURRENT SIBLING unit `v`'s adjudicator (a DIFFERENT spawn id) runs INSIDE `u`'s
    // position span: it parks, emits an approve-shaped verdict straight to the store STAMPED
    // with its OWN spawn id, then results - the sibling's approve positioned within (u_adj
    // park, u_adj result]. This is exactly the interleaving the shared store produces under
    // the parallel fan-out; the stamp is what keeps it the sibling's, not the position.
    let v_adj = spawn_id("v", ROLE_ADJUDICATOR, 0);
    park(&store, "v", ROLE_ADJUDICATOR, "adjudicate");
    emit_stamped_approve(&store, &v_adj);
    spawn_store::record_result(&store, &spawn::SpawnResult::ok(&v_adj, "sibling approved"))
        .unwrap();

    // `u`'s adjudicator reports a substantive result with NO verdict line, having emitted
    // NO approve of its own - a GENUINE verdict-less result. The sibling's approve lands at
    // a position within `u`'s (park, result] span, so a position window WOULD misattribute
    // it; the stamp is what keeps it the sibling's.
    answer_spawn(
        &store,
        &u_adj,
        "I reviewed the unit; it is not acceptable as-is.",
    );

    // Replaying `u`'s recorded result must NOT hard-error: the sibling's approve is stamped
    // with the SIBLING's id, so it is never attributed to `u`, whose verdict-less result
    // re-parks its review, not the verdict-channel-mismatch halt.
    replay_pass(&store, &cfg).expect(
        "a concurrent sibling's approve must not turn a unit's genuine verdict-less \
         result into a run-halting verdict-channel mismatch",
    );

    let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
    // The verdict-less re-drive, the opposite of the mismatch halt (which returns an Err
    // and never re-drives): a fresh attempt of `u`'s review is parked.
    assert!(
        spawn::is_recorded(&events, &spawn_retry_id("u", ROLE_ADJUDICATOR, 0, 1)),
        "the verdict-less result re-parks a fresh attempt of the same review"
    );
    // Nothing was approved on `u`'s result channel, so no `reviewed` status is folded - the
    // sibling's approve never leaked into `u`'s gate.
    assert!(
        !folded_reviewed(&events),
        "a sibling's approve must not approve this unit"
    );
}

#[test]
fn a_parked_unanswered_sibling_does_not_suppress_this_units_own_approve_backstop() {
    // Reject-fix guard (spec 18, unit 3, adv-u18-3r3-parked-sibling-open-window-suppresses-
    // backstop-on-replay): the emit-only-approve backstop must STILL fire when a concurrent
    // sibling spawn is parked-but-UNANSWERED (no recorded result) below this adjudicator's
    // own approve. `run_wave` runs units in parallel, so an earlier-parked sibling with no
    // result yet is the COMMON case under fan-out, not a corner. This unit `u`'s adjudicator
    // emitted its OWN approve-shaped verdict STAMPED with its spawn id and reported a
    // substantive result with NO verdict line - the exact emit-only-approve persona the
    // backstop exists to catch. A sibling `v`'s implementer merely PARKED below that approve
    // and emitted NOTHING. Because attribution is by the stamp, no sibling window - open or
    // closed - can suppress `u`'s own stamped approve; the backstop fires regardless.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();
    rigger::run_store::ensure_started(&store, &[]).unwrap();

    // `u`'s implementer and lens ran and were answered substantively.
    u_implemented_and_lens_answered(&store);

    // `u`'s adjudicator PARKS.
    let u_adj = spawn_id("u", ROLE_ADJUDICATOR, 0);
    park(&store, "u", ROLE_ADJUDICATOR, "adjudicate");

    // A CONCURRENT SIBLING unit `v`'s implementer PARKS below the approve and is never
    // answered (result=None) - it emitted NOTHING. This is the parked-unanswered sibling
    // the adversary proved suppressed the backstop under the old is_none_or bracket; under
    // stamp attribution its window is simply irrelevant.
    park(&store, "v", ROLE_IMPLEMENTER, "implement");

    // `u`'s adjudicator emits its OWN approve-shaped verdict straight to the store STAMPED
    // with its own spawn id (the native courier's `rigger emit --spawn <id>`), ABOVE the
    // sibling's park.
    emit_stamped_approve(&store, &u_adj);

    // `u`'s adjudicator reports a substantive result with NO verdict line - the emit-only
    // persona.
    answer_spawn(
        &store,
        &u_adj,
        "I have reviewed the unit and it looks good to me.",
    );

    // Replaying `u`'s recorded result must STILL HARD-ERROR: `u`'s approve is stamped with
    // `u`'s own id, so the parked-unanswered sibling's window cannot suppress it.
    assert_replay_halts_on_a_verdict_channel_mismatch(
        &store,
        &cfg,
        "a parked-unanswered sibling must not suppress this unit's own emit-only-approve \
         backstop on the replay driver",
    );
}

#[test]
fn a_closed_sibling_window_overlapping_this_units_own_approve_still_hard_errors() {
    // Reject-fix guard (spec 18, unit 3, adj-u18-3r4 + sdet-u18-3r4-closed-sibling-window-
    // overlap-suppresses-own-approve-on-replay): the emit-only-approve backstop must STILL
    // fire when a WELL-BEHAVED concurrent sibling RECORDED a result - a CLOSED (park, result]
    // window - whose span merely OVERLAPS this adjudicator's own approve position. Under the
    // retired position-window logic this was the COMMON fan-out false-NEGATIVE (a sibling
    // that parks before `u`'s adjudicator emits and finishes after made other_window_brackets
    // TRUE, silently EXCLUDING `u`'s own emit-only approve). With attribution by the
    // [`META_SPAWN`] stamp, `u`'s approve carries `u`'s id and is matched EXACTLY, so the
    // overlapping sibling window is irrelevant and the backstop fires. Seeds the exact
    // interleaving the prior fix missed: v_impl park < u approve < v_impl result < u result.
    let store = Store::open(":memory:").unwrap();
    let cfg = reviewed_unit_cfg();
    rigger::run_store::ensure_started(&store, &[]).unwrap();

    // `u`'s implementer and lens ran and were answered substantively.
    u_implemented_and_lens_answered(&store);

    // `u`'s adjudicator PARKS.
    let u_adj = spawn_id("u", ROLE_ADJUDICATOR, 0);
    park(&store, "u", ROLE_ADJUDICATOR, "adjudicate");

    // A CONCURRENT SIBLING unit `v`'s implementer PARKS below `u`'s coming approve (the LOWER
    // edge of a window that will OVERLAP it).
    let v_impl = spawn_id("v", ROLE_IMPLEMENTER, 0);
    park(&store, "v", ROLE_IMPLEMENTER, "implement");

    // `u`'s adjudicator emits its OWN approve-shaped verdict STAMPED with its spawn id,
    // positioned INSIDE the sibling's (soon-to-close) window.
    emit_stamped_approve(&store, &u_adj);

    // The sibling RECORDS its result ABOVE `u`'s approve - CLOSING its window so (v_impl
    // park, v_impl result] brackets `u`'s approve position. This is the overlap the retired
    // bracket rule turned into a silent false-negative.
    spawn_store::record_result(&store, &spawn::SpawnResult::ok(&v_impl, "implemented")).unwrap();

    // `u`'s adjudicator reports a substantive result with NO verdict line - the emit-only
    // persona.
    answer_spawn(
        &store,
        &u_adj,
        "I have reviewed the unit and it looks good to me.",
    );

    // Replaying `u`'s recorded result must STILL HARD-ERROR: the overlapping CLOSED sibling
    // window does not suppress `u`'s own STAMPED approve.
    assert_replay_halts_on_a_verdict_channel_mismatch(
        &store,
        &cfg,
        "a closed sibling window overlapping this unit's own approve must not suppress the \
         emit-only-approve backstop on the replay driver",
    );
}
