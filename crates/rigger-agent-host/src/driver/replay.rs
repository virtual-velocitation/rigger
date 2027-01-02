//! The replay AgentDriver (§4, spec 04). `conductor::run`'s imperative control flow stays
//! intact, but every `spawn` call is answered from the event log instead of running an agent
//! in-process:
//!
//! - If the log already holds the RESULT for this spawn's deterministic id, return it
//!   immediately (replay) - so a pass re-running the conductor over recorded history
//!   reconstructs the same state without re-running the agent.
//! - If not, PARK the call: persist the spawn request as a [`TYPE_SPAWN_REQUESTED`](rigger_domain::spawn::TYPE_SPAWN_REQUESTED)
//!   event and signal the parked frontier. The conductor unwinds the unit CLEANLY (no
//!   `UnitFailed`, no remediation - see [`parked_spawn`]/[`is_parked`](rigger_domain::agent::is_parked)), so when every
//!   in-flight spawn in the wave is parked the run loop finds no newly-ready unit and
//!   returns: the pass's state is entirely in the log, so the process simply ends.
//!
//! This extends `ledger::RunState::apply`'s pure-fold principle to the conductor's
//! control flow. Parking is IDEMPOTENT: a pass that re-runs the conductor over recorded
//! history appends no duplicate spawn request (it parks only an id that is not already
//! recorded), so the same run stream can be replayed any number of times.
//!
//! The blocking drivers read the [`SpawnOpts`] id, never its unit/stage: `cli` never parks, and
//! the headless host records an unrecorded request through `read_or_park` and then launches
//! it rather than signalling a park.

use serde_json::Value;

use crate::agent::{parked_spawn, spawn_request, AgentDriver, AgentResult, Error, SpawnOpts};
use crate::config::AgentDef;
#[cfg(test)]
use crate::eventstore::Direction;
use crate::eventstore::EventStore;
use crate::run::STREAM;
use crate::spawn;
use crate::spawn_files::{spawn_scratch_path, spawn_scratch_root};
use crate::spawn_store;

/// What the current run's log holds for one spawn, read by [`read_or_park`].
pub(crate) enum Logged {
    /// The run ended the spawn: its standing result, which is no liveness fault
    /// ([`spawn::ended_by`]).
    Ended(spawn::SpawnResult),
    /// No request of the spawn stood in the run, so this read parked one.
    Parked,
    /// The spawn's request stands in the run and nothing ended it.
    Requested,
}

/// Read the CURRENT run's log for spawn `opts.id`, answering an ended spawn and parking one
/// whose request does not stand. The one log read every driver that consults the log before
/// it runs a spawn shares: the replay driver, which never runs one, and the headless host,
/// which launches whatever this does not answer.
///
/// The read is fresh on every call: the whole run's state lives in the log, and a concurrent
/// sibling spawn in the same wave may have appended a park since the call started. It is
/// scoped to the current run (completes Gap 11): spawn ids for the fixed stages (`plan/...`,
/// `plan-critique/adjudicator#N`, `plan/replan#N`) are spec-INDEPENDENT, so without
/// run-scoping a fresh run would answer with a prior run's recorded result for the same id -
/// e.g. a stale plan-critique REJECT - instead of running the new reviewer (observed: a
/// spec-12 run replayed the spec-10 plan-critique reject).
///
/// A recorded result ANSWERS: the agent already ran, so its outcome is returned without
/// running it again, a recorded failure as that failure (never a fabricated success). EXCEPT a
/// LIVENESS fault (spec 10, unit 3): the agent hung or died and its host recorded an infra
/// fault on its id to make that visible, which is not the spawn ending, so it answers nothing
/// and the spawn is run again; a real result recorded later (last-write-wins) is a genuine
/// answer and supersedes it.
///
/// A spawn with no request in the run PARKS: its request is persisted stamped with the run
/// `opts` names and with `marker_root`, the scratch root its liveness marker is stamped under
/// (spec 101; empty records none). IDEMPOTENT (finding adv-park-not-idempotent): a re-read over
/// recorded history appends no duplicate `SpawnRequested`, since only an id not already
/// recorded is parked.
pub(crate) fn read_or_park(
    store: &dyn EventStore,
    agent: &AgentDef,
    prompt: &str,
    opts: &SpawnOpts,
    marker_root: &str,
) -> Result<Logged, Error> {
    let (events, _) =
        crate::run::read::read_current_run(store, STREAM).map_err(|e| Error(e.to_string()))?;
    if let Some(res) = spawn::ended_by(&events, &opts.id).map_err(|e| Error(e.to_string()))? {
        return Ok(Logged::Ended(res));
    }
    if spawn::is_recorded(&events, &opts.id) {
        return Ok(Logged::Requested);
    }
    let req = spawn_request(agent, prompt, opts);
    spawn_store::park_in_run(store, &req, &opts.run_id, marker_root)
        .map_err(|e| Error(e.to_string()))?;
    Ok(Logged::Parked)
}

/// The answer an ended spawn's result gives: a recorded failure as that failure, so the
/// conductor sees the identical outcome the run that recorded it saw; otherwise its output,
/// with the RESOLVED model its run reported ([`spawn::META_RESOLVED_MODEL`], spec 05 line 52)
/// for the conductor to copy onto the spawn's unit events.
pub(crate) fn answered(res: spawn::SpawnResult) -> Result<AgentResult, Error> {
    if res.is_error() {
        return Err(Error(res.error));
    }
    let resolved_model = res.meta_str(spawn::META_RESOLVED_MODEL);
    Ok(AgentResult {
        output: res.output,
        resolved_model,
        ..Default::default()
    })
}

/// A replay driver answers each `spawn` from the run's event log: it replays an
/// already-recorded spawn or parks an unrecorded one.
///
/// It holds the SAME event store the conductor drives (`Deps::store`), so a spawn it
/// parks is visible to a concurrent sibling spawn in the same wave the moment it is appended.
/// It drives `rigger replay`'s offline re-fold, where no worker touches a liveness marker, so
/// it records no marker root on a request it parks.
pub struct ReplayDriver<'a> {
    store: &'a dyn EventStore,
}

impl<'a> ReplayDriver<'a> {
    /// Build a replay driver over `store` - the run's event log, the single source of
    /// truth for whether a spawn is already recorded (replay) or not (park).
    pub fn new(store: &'a dyn EventStore) -> ReplayDriver<'a> {
        ReplayDriver { store }
    }
}

impl AgentDriver for ReplayDriver<'_> {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        // A replayed spawn's decisions were already emitted (and recorded) when the
        // agent ran out-of-process, so this driver never calls `emit`: the events it
        // would replay are already in the log.
        _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        match read_or_park(self.store, agent, prompt, opts, "")? {
            Logged::Ended(res) => return answered(res),
            // ASSIGN this spawn its dedicated scratch dir (spec 34, criterion 1): the moment
            // rigger REQUESTS a spawn it allocates a rigger-owned per-spawn scratch location
            // under the run's scratch root, so a verify/build lands there (not an ad-hoc
            // top-level target) and `rigger result` reclaims exactly it on completion. The
            // scratch root is the PARENT of the assigned worktree (`opts.dir` =
            // `<scratch_root>/rigger-wt-<slug>`, the conductor's `unit_worktree_dir`), so
            // assignment and reclaim resolve the same root; a worktree-less spawn
            // (`isolation: none`, empty `dir`) has no per-spawn scratch to assign. Assigned
            // once (only the call that parked the request reaches here, so it never re-runs
            // after the request lands) and best-effort - a create failure never blocks parking.
            Logged::Parked => {
                if let Some(path) = spawn_scratch_root(opts)
                    .and_then(|root| spawn_scratch_path(&root, &opts.run_id, &opts.id))
                {
                    let _ = std::fs::create_dir_all(path);
                }
            }
            Logged::Requested => {}
        }

        // Signal the parked frontier. The conductor unwinds this unit cleanly (no
        // UnitFailed) and the pass ends once every in-flight spawn is parked.
        Err(parked_spawn(&opts.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::is_parked;
    use crate::eventstore::sqlite::Store;
    use crate::spawn::ROLE_IMPLEMENTER;
    use crate::test_support::{no_emit, park, sonnet_worker, test_spawn_host};

    fn opts_for(id: &str) -> SpawnOpts {
        SpawnOpts {
            id: id.to_string(),
            unit: "u".into(),
            stage: "u".into(),
            ..SpawnOpts::new(test_spawn_host())
        }
    }

    #[test]
    fn parking_a_spawn_assigns_its_dedicated_scratch_dir() {
        // Spec 34, criterion 1: rigger ASSIGNS each spawn a dedicated scratch dir under the
        // run's scratch root the moment it requests (parks) the spawn - so a verify/build
        // lands in a rigger-owned per-spawn location that `rigger result` reclaims on
        // completion, not an ad-hoc top-level target the reclaim can never find.
        let store = Store::open(":memory:").unwrap();
        let driver = ReplayDriver::new(&store);
        let scratch = tempfile::tempdir().unwrap();
        // The conductor assigns an isolated spawn a worktree `<scratch_root>/rigger-wt-<slug>`
        // (`unit_worktree_dir`); its parent is the run's scratch root.
        let worktree = scratch.path().join("rigger-wt-u");
        let opts = SpawnOpts {
            id: "u/implementer#0".into(),
            unit: "u".into(),
            stage: "u".into(),
            dir: worktree.to_string_lossy().into_owned(),
            run_id: "r1".into(),
            ..SpawnOpts::new(test_spawn_host())
        };
        // An unrecorded spawn parks (and signals the parked frontier)...
        let err = driver
            .spawn(&sonnet_worker(), "do it", &opts, &no_emit)
            .unwrap_err();
        assert!(is_parked(&err), "an unrecorded spawn must park");
        // ...and rigger has assigned (created) its dedicated per-spawn scratch dir at the
        // single-authority path `rigger result`'s reclaim later removes, run-scoped under
        // `agent-scratch` and keyed by the filesystem-safe spawn id.
        let assigned =
            spawn_scratch_path(&scratch.path().to_string_lossy(), "r1", "u/implementer#0")
                .expect("a well-formed spawn id must never map to a degenerate scratch path");
        assert!(
            assigned.is_dir(),
            "parking must assign (create) the spawn's dedicated scratch dir at {}",
            assigned.display()
        );
        assert_eq!(
            assigned,
            scratch
                .path()
                .join("agent-scratch")
                .join("r1")
                .join("u_2fimplementer_230"),
            "the assigned scratch is run-scoped under agent-scratch, keyed by the encoded id"
        );
    }

    #[test]
    fn a_worktree_less_spawn_parks_without_assigning_scratch() {
        // An `isolation: none` spawn runs in the run's checkout and gets no worktree (empty
        // `dir`), so there is no run scratch root to key a per-spawn dir on: parking must
        // still succeed and must not panic deriving a parent of the empty path.
        let store = Store::open(":memory:").unwrap();
        let driver = ReplayDriver::new(&store);
        let opts = SpawnOpts {
            run_id: "r1".into(),
            ..opts_for("u/implementer#0")
        };
        assert!(
            opts.dir.is_empty(),
            "an isolation:none spawn has an empty dir"
        );
        let err = driver
            .spawn(&sonnet_worker(), "do it", &opts, &no_emit)
            .unwrap_err();
        assert!(
            is_parked(&err),
            "a worktree-less spawn must still park cleanly"
        );
    }

    #[test]
    fn a_parked_spawn_carries_the_model_ladder_rung_for_its_attempt() {
        // Spec 10 unit 4: the ACTUAL model a spawn runs on is the cascade rung its attempt
        // resolves, so the parked SpawnRequest names that rung - not a fixed `model`. A
        // laddered agent parked at attempt 0 carries rung 0; parked at a later remediation
        // attempt it carries the higher rung it escalated to, clamped at the last.
        let agent = AgentDef {
            id: "worker".into(),
            model_ladder: vec!["haiku".into(), "sonnet".into(), "opus".into()],
            ..Default::default()
        };
        let parked_model = |attempt: u32, id: &str| -> String {
            let store = Store::open(":memory:").unwrap();
            let driver = ReplayDriver::new(&store);
            let opts = SpawnOpts {
                id: id.to_string(),
                unit: "u".into(),
                stage: "u".into(),
                attempt,
                ..SpawnOpts::new(test_spawn_host())
            };
            // An unrecorded spawn parks (and signals the parked frontier).
            let err = driver.spawn(&agent, "do it", &opts, &no_emit).unwrap_err();
            assert!(is_parked(&err), "an unrecorded spawn must park");
            let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
            spawn::recorded(&events).unwrap()[id].model.clone()
        };
        assert_eq!(
            parked_model(0, "u/implementer#0"),
            "haiku",
            "attempt 0 parks on the cheap first rung"
        );
        assert_eq!(
            parked_model(1, "u/implementer#1"),
            "sonnet",
            "the first remediation parks one rung higher"
        );
        assert_eq!(
            parked_model(9, "u/implementer#9"),
            "opus",
            "past the top clamps at the strongest rung"
        );
    }

    #[test]
    fn answers_an_already_recorded_success_from_the_log() {
        let store = Store::open(":memory:").unwrap();
        spawn_store::record_result(
            &store,
            &spawn::SpawnResult::ok("u/implementer#0", "the diff"),
        )
        .unwrap();

        let driver = ReplayDriver::new(&store);
        let got = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect("a recorded success is answered, not parked");
        assert_eq!(got.output, "the diff");

        // Answering must NOT append anything: no new spawn request is parked.
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert!(
            spawn::recorded(&events).unwrap().is_empty(),
            "a replayed spawn parks nothing"
        );
    }

    #[test]
    fn answers_a_recorded_failure_as_an_error_not_a_fake_success() {
        let store = Store::open(":memory:").unwrap();
        spawn_store::record_result(
            &store,
            &spawn::SpawnResult::failed("u/implementer#0", "agent crashed: non-zero exit"),
        )
        .unwrap();

        let driver = ReplayDriver::new(&store);
        let err = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect_err("a recorded failure replays AS a failure");
        assert_eq!(err.0, "agent crashed: non-zero exit");
        // A recorded failure is a real failure, NOT a park - so the conductor remediates
        // it exactly as it did live.
        assert!(!is_parked(&err));
    }

    #[test]
    fn re_parks_a_liveness_fault_instead_of_charging_it_as_a_failure() {
        // The host recorded a liveness fault on a hung spawn (spec 10, unit 3). Unlike a
        // worker-reported failure, this must NOT replay as a charged error - the agent's
        // process hung, not the unit's code. The driver RE-PARKS it (a clean unwind, no
        // remediation), and appends no duplicate request.
        let store = Store::open(":memory:").unwrap();
        // The spawn was parked, then a liveness fault was recorded on it.
        park(&store, "u", ROLE_IMPLEMENTER, "task");
        spawn_store::record_result(
            &store,
            &spawn::SpawnResult::liveness_fault("u/implementer#0", "the agent hung", "infra"),
        )
        .unwrap();

        let driver = ReplayDriver::new(&store);
        let err = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect_err("a liveness fault re-parks (a clean unwind), never a charged error");
        assert!(
            is_parked(&err),
            "it re-parks, so the conductor charges no attempt"
        );

        // Re-parking is idempotent: no DUPLICATE spawn request is appended (the request
        // was already recorded when it first parked).
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let requested = spawn::recorded(&events).unwrap();
        assert_eq!(requested.len(), 1, "no duplicate spawn request is parked");

        // A real result recorded LATER (last-write-wins) IS a terminal answer again.
        spawn_store::record_result(
            &store,
            &spawn::SpawnResult::ok("u/implementer#0", "recovered output"),
        )
        .unwrap();
        let got = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect("a real result superseding the liveness fault is answered normally");
        assert_eq!(got.output, "recovered output");
    }

    #[test]
    fn a_non_infra_labeled_liveness_fault_is_still_re_parked_no_charge() {
        // Follow-up (b) / sdet-u3-classify-hung-reclassification-cosmetic: the taxonomy class
        // on a liveness fault is a DISPLAY LABEL only; the no-charge re-park is UNIFORM. A
        // liveness fault carrying a non-infra label (here "product", not the infra class the
        // host records) must STILL re-park (a clean unwind), never replay as a charged error - a
        // hung agent PROCESS is infrastructure regardless of the label, so the unit is never
        // charged. This pins the corrected module doc (class is a label, treatment is uniform).
        let store = Store::open(":memory:").unwrap();
        park(&store, "u", ROLE_IMPLEMENTER, "task");
        spawn_store::record_result(
            &store,
            &spawn::SpawnResult::liveness_fault("u/implementer#0", "the agent hung", "product"),
        )
        .unwrap();

        let driver = ReplayDriver::new(&store);
        let err = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect_err("a liveness fault re-parks whatever class labels it, never a charge");
        assert!(
            is_parked(&err),
            "a 'product'-labeled liveness fault re-parks no-charge, exactly like infra"
        );
        // The label still rides the recorded fault for the operator (display/audit).
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        assert_eq!(
            spawn::result_of(&events, "u/implementer#0")
                .unwrap()
                .unwrap()
                .meta_str(crate::spawn::META_LIVENESS_CLASS),
            "product",
            "the class rides the fault as a display label even though treatment ignores it"
        );
    }

    #[test]
    fn parks_an_unrecorded_spawn_and_signals_the_frontier() {
        let store = Store::open(":memory:").unwrap();
        let driver = ReplayDriver::new(&store);

        let err = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect_err("an unrecorded spawn parks and signals the frontier");
        assert!(is_parked(&err), "the park signal is recognizable as a park");

        // The request became a durable fact a later pass reads back, carrying everything a
        // host needs to launch it.
        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let parked = spawn::recorded(&events).unwrap();
        assert_eq!(parked.len(), 1);
        let req = &parked["u/implementer#0"];
        assert_eq!(req.unit, "u");
        assert_eq!(req.stage, "u");
        assert_eq!(req.prompt, "do it");
        assert_eq!(req.model, "sonnet");
        assert_eq!(req.tools, ["Read", "Edit"]);
    }

    #[test]
    fn parking_is_idempotent_across_replayed_steps() {
        // A step re-running the conductor over recorded history must append no duplicate
        // SpawnRequested for the same id (finding adv-park-not-idempotent).
        let store = Store::open(":memory:").unwrap();
        let driver = ReplayDriver::new(&store);

        for _ in 0..3 {
            let err = driver
                .spawn(
                    &sonnet_worker(),
                    "do it",
                    &opts_for("u/implementer#0"),
                    &no_emit,
                )
                .expect_err("still parked until a result is recorded");
            assert!(is_parked(&err));
        }

        let events = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let spawn_requests = events
            .iter()
            .filter(|e| e.type_ == spawn::TYPE_SPAWN_REQUESTED)
            .count();
        assert_eq!(
            spawn_requests, 1,
            "re-parking the same id writes no duplicate"
        );
    }

    #[test]
    fn recording_a_result_flips_a_parked_spawn_to_replayed() {
        let store = Store::open(":memory:").unwrap();
        let driver = ReplayDriver::new(&store);

        // First: parked (no result yet).
        let first = driver.spawn(
            &sonnet_worker(),
            "do it",
            &opts_for("u/implementer#0"),
            &no_emit,
        );
        assert!(is_parked(&first.unwrap_err()));

        // `rigger result` records the outcome; now the same spawn is answered from the log.
        spawn_store::record_result(&store, &spawn::SpawnResult::ok("u/implementer#0", "done"))
            .unwrap();
        let answered = driver
            .spawn(
                &sonnet_worker(),
                "do it",
                &opts_for("u/implementer#0"),
                &no_emit,
            )
            .expect("a recorded result replays instead of parking again");
        assert_eq!(answered.output, "done");
    }

    #[test]
    fn a_prior_runs_recorded_result_never_answers_a_fresh_runs_same_id_spawn() {
        // Gap 11 completion: the fixed-stage spawn ids (`plan/...`, `plan-critique/
        // adjudicator#N`, `plan/replan#N`) are spec-INDEPENDENT, so the SAME id recurs
        // across runs over one store. The replay lookup is scoped to the CURRENT run, so a
        // fresh run NEVER replays a prior run's recorded result for that id - the observed
        // bug was a spec-12 run answering its plan-critique adjudicator with a spec-10 run's
        // stale REJECT, escalating the gate on an old verdict instead of running the new
        // reviewer. Scoping keeps the prior decision OVERTURNABLE: the new adjudicator must
        // actually run (park) and emit a NEW verdict event, not be short-circuited by the
        // old answer. (Cross-run decision CONTEXT is unaffected - it flows whole-stream
        // through grounding/peers; only this execution-replay lookup is run-scoped.)
        let store = Store::open(":memory:").unwrap();
        let id = "plan-critique/adjudicator#1";

        // Run 1 recorded a REJECT for the spec-independent adjudicator id.
        rigger_persistence::run_store::ensure_started(&store, &["spec-10-crit".into()]).unwrap();
        spawn_store::record_result(&store, &spawn::SpawnResult::ok(id, "reject")).unwrap();

        // A FRESH run begins over the SAME store (distinct criteria => a new RunStarted
        // boundary, so the prior REJECT falls before the current run's slice).
        rigger_persistence::run_store::ensure_started(&store, &["spec-12-crit".into()]).unwrap();

        // The same-id adjudicator spawn in the new run PARKS (runs its new reviewer), it
        // does NOT replay run 1's stale "reject".
        let driver = ReplayDriver::new(&store);
        let err = driver
            .spawn(
                &sonnet_worker(),
                "critique the dag",
                &opts_for(id),
                &no_emit,
            )
            .expect_err("a prior run's result must not answer a fresh run's same-id spawn");
        assert!(
            is_parked(&err),
            "the fresh run's adjudicator parks (runs anew), never replays the prior verdict"
        );

        // And once the fresh run records its OWN verdict, THAT answers within the run: the
        // new event overturns the old, and within-run replay is unbroken by the scoping.
        spawn_store::record_result(&store, &spawn::SpawnResult::ok(id, "approve")).unwrap();
        let answered = driver
            .spawn(
                &sonnet_worker(),
                "critique the dag",
                &opts_for(id),
                &no_emit,
            )
            .expect("the fresh run's own recorded verdict answers within the run");
        assert_eq!(
            answered.output, "approve",
            "the new run is answered by its OWN verdict, never the prior run's"
        );
    }
}
