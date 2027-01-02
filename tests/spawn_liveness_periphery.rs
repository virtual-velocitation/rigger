//! Periphery for a spawn's liveness: which spawns of a run recorded in a real store are live, halted,
//! hung or unended, read from that record and from markers laid down on disk.
//!
//! NOT OWNED HERE: the rules over records and marker times alone (`rigger-domain`'s `liveness.rs`
//! tests), and what each of a spawn's files is named (`rigger-os`'s `spawn_files.rs` tests).

use std::time::{Duration, SystemTime};

use crate::common;

use common::fixtures::{at, run_log, test_request};
use rigger::driver::replay::reclaim_spawn_registered_scratch;
use rigger::eventstore::sqlite::Store;
use rigger::eventstore::{Error, Event};
use rigger::liveness::{
    hung_spawns, live_spawns, marker_ages, marker_path, marker_touches, spawn_is_halted,
    unended_spawns, LiveSpawn, MarkerRoots, Span,
};
use rigger::spawn::{self, SpawnRequest, SpawnResult, ROLE_IMPLEMENTER};
use rigger::spawn_store::{self, park_in_run};

// --- Hung-spawns tests (a synthetic stale marker, the done-when pin) ---

/// Park a spawn carrying a wall-clock bound, so the host's liveness rule applies to it.
fn park_bounded(store: &Store, unit: &str, secs: u64) -> SpawnRequest {
    park_bounded_attempt(store, unit, 0, secs)
}

/// Like [`park_bounded`], but at an explicit attempt so a test can park two DISTINCT
/// spawns of the same unit (same `ROLE_IMPLEMENTER`, different attempts never collide
/// on the deterministic id, unlike two calls at attempt 0).
fn park_bounded_attempt(store: &Store, unit: &str, attempt: u32, secs: u64) -> SpawnRequest {
    let mut req = test_request(unit, unit, ROLE_IMPLEMENTER, attempt, "task");
    req.max_wall_clock = Some(secs);
    park_in_run(store, &req, "", "").unwrap();
    req
}

/// GIVEN a marker and a scratch directory laid down by hand at the paths a rigger of any version gives
/// them, WHEN the run's spawns are read and the spawn's scratch reclaimed, THEN the marker proves the
/// spawn live and the directory is gone.
#[test]
fn a_marker_and_a_scratch_directory_laid_down_by_hand_are_found_and_reclaimed() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let id = park(&store, "u", Some(300));
    let markers = scratch.path().join("agent-live/r1");
    std::fs::create_dir_all(&markers).unwrap();
    std::fs::write(markers.join("u_2fimplementer_230"), b"").unwrap();
    let leaf = scratch.path().join("agent-scratch/r1/u_2fimplementer_230");
    std::fs::create_dir_all(leaf.join("target")).unwrap();

    let live = live_spawns(&run_log(&store), root, "r1", SystemTime::now()).unwrap();
    reclaim_spawn_registered_scratch(root, "r1", &id);

    assert_eq!(live.into_iter().map(|s| s.id).collect::<Vec<_>>(), [id]);
    assert!(!leaf.exists());
}

/// The run id every hung-spawns test scopes its markers under (the run-identity subdir).
const TEST_RUN: &str = "r1";

/// Plant a synthetic liveness marker (under the test run's subdir) touched "now" - its
/// mtime is the wall-clock at creation. A test's `now` argument is advanced past the
/// bound to make it stale, so no mtime manipulation is needed.
fn plant_marker(root: &str, id: &str) {
    let path = marker_path(root, TEST_RUN, id).expect("test ids are never degenerate");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, b"heartbeat").unwrap();
}

#[test]
fn hung_spawns_surfaces_the_fault_until_a_real_result_supersedes_it() {
    let store = Store::open(":memory:").unwrap();
    let hung = park_bounded(&store, "u", 300);

    // Record a liveness fault directly (as the host does).
    let fault = SpawnResult::liveness_fault(&hung.id, "hung", "infra");
    spawn_store::record_result(&store, &fault).unwrap();
    let surfaced = hung_spawns(&run_log(&store)).unwrap();
    assert_eq!(surfaced.len(), 1);
    assert_eq!(surfaced[0].id, hung.id);
    assert_eq!(surfaced[0].unit, "u");
    assert_eq!(surfaced[0].class, "infra");

    // A real result recorded LATER (last-write-wins) supersedes the fault - recovered.
    spawn_store::record_result(&store, &SpawnResult::ok(&hung.id, "recovered output")).unwrap();
    assert!(
        hung_spawns(&run_log(&store)).unwrap().is_empty(),
        "a real result supersedes the liveness fault; the spawn is no longer hung"
    );
}

/// A spawn with no result is pending and one answered only by the liveness fault is hung:
/// neither has ended, so the run still has unended spawns until each ends on a real result.
#[test]
fn unended_spawns_hold_the_pending_and_the_hung_until_each_ends_on_a_real_result() {
    let store = Store::open(":memory:").unwrap();
    let pending = park_bounded(&store, "p", 300);
    let hung = park_bounded(&store, "h", 300);
    spawn_store::record_result(
        &store,
        &SpawnResult::liveness_fault(&hung.id, "hung", "infra"),
    )
    .unwrap();
    let unended = unended_spawns(&run_log(&store)).unwrap();
    assert_eq!(unended.pending, vec![pending.id.clone()]);
    assert_eq!(
        unended
            .hung
            .iter()
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>(),
        vec![hung.id.as_str()]
    );
    assert!(!unended.is_empty());

    for id in [&pending.id, &hung.id] {
        spawn_store::record_result(&store, &SpawnResult::ok(id, "done")).unwrap();
    }
    assert!(
        unended_spawns(&run_log(&store)).unwrap().is_empty(),
        "every spawn ended on a real result"
    );
}

// --- spawn_is_halted tests (spec 103, THE HALTED-SPAWN CHECKPOINT) ---

#[test]
fn spawn_is_halted_is_false_when_the_named_spawn_was_never_requested() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let events = run_log(&store);
    // The store is empty: the named spawn has no SpawnRequested at all - nothing has
    // halted, so the checkpoint must not fire.
    assert!(!spawn_is_halted(
        &events,
        root,
        TEST_RUN,
        "u",
        &spawn::spawn_id("u", ROLE_IMPLEMENTER, 0),
        SystemTime::now(),
    )
    .unwrap());
}

#[test]
fn spawn_is_halted_is_true_for_a_requested_spawn_with_no_result_and_no_live_marker() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let req = park_bounded(&store, "u", 300);
    // No marker was ever planted for this spawn - genuinely silent, the classic halt.
    let events = run_log(&store);
    assert!(spawn_is_halted(&events, root, TEST_RUN, "u", &req.id, SystemTime::now(),).unwrap());
}

/// `spawn_is_halted` for unit `u`'s spawn named by `setup` - which parks the run's spawns in
/// a fresh store and plants their markers under a fresh scratch root - evaluated
/// `later_secs` from now.
fn halted(setup: impl FnOnce(&Store, &str) -> String, later_secs: u64) -> bool {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let named = setup(&store, root);
    let events = run_log(&store);
    let now = SystemTime::now() + Duration::from_secs(later_secs);
    spawn_is_halted(&events, root, TEST_RUN, "u", &named, now).unwrap()
}

/// Park unit `u`'s spawn bounded at 300 s and plant its own live marker.
fn parked_with_marker(store: &Store, root: &str) -> String {
    let req = park_bounded(store, "u", 300);
    plant_marker(root, &req.id);
    req.id
}

rigger::test_cases! {
    /// Evaluated 400s later, 100s past the 300s bound: the marker is stale, so the spawn is
    /// halted.
    spawn_is_halted_is_true_once_the_named_spawns_own_marker_has_gone_stale:
        assert!(halted(parked_with_marker, 400));
    /// Evaluated only 10s later, well inside the 300s bound: still actively working.
    spawn_is_halted_is_false_when_the_named_spawns_own_marker_is_still_fresh:
        assert!(!halted(parked_with_marker, 10));
    /// A real result means the spawn ended normally - the tree's dirt (if any) belongs to
    /// whatever runs next, never a halt this spawn left behind.
    spawn_is_halted_is_false_when_the_named_spawn_already_has_a_real_result: assert!(!halted(
        |store, _| {
            let req = park_bounded(store, "u", 300);
            spawn_store::record_result(store, &SpawnResult::ok(&req.id, "done")).unwrap();
            req.id
        },
        0,
    ));
    /// The host's liveness fault is a diagnosis of the hang, not a real
    /// outcome - the same attempt is still presumed to resume against this tree.
    spawn_is_halted_is_true_when_the_named_spawns_only_result_is_its_own_liveness_fault:
        assert!(halted(
            |store, _| {
                let req = park_bounded(store, "u", 300);
                spawn_store::record_result(
                    store,
                    &SpawnResult::liveness_fault(&req.id, "hung", "infra"),
                )
                .unwrap();
                req.id
            },
            0,
        ));
    /// The named spawn (attempt 0) is silent - no marker at all - but a later attempt spawn
    /// of the SAME unit is actively touching its own marker right now.
    spawn_is_halted_is_false_when_a_sibling_spawn_of_the_same_unit_is_still_live: assert!(
        !halted(
            |store, root| {
                let named = park_bounded_attempt(store, "u", 0, 300);
                let live = park_bounded_attempt(store, "u", 1, 300);
                assert_ne!(
                    named.id, live.id,
                    "two attempts of the same unit have distinct ids"
                );
                plant_marker(root, &live.id);
                named.id
            },
            10,
        ),
        "a live sibling spawn of the same unit means the tree is active work, not a halt"
    );
    /// The other unit's spawn is live, but it is not THIS unit's - must not block.
    spawn_is_halted_ignores_a_live_spawn_belonging_to_a_different_unit: assert!(halted(
        |store, root| {
            let named = park_bounded(store, "u", 300);
            let other_unit = park_bounded(store, "v", 300);
            plant_marker(root, &other_unit.id);
            named.id
        },
        10,
    ));
}

#[test]
fn spawn_is_halted_is_true_when_an_unbounded_sibling_already_has_a_real_result() {
    // adv-u103c5-uphold-unbounded-sibling-empirically-confirmed: an UNBOUNDED sibling
    // (`max_wall_clock: None`) maps to `Duration::ZERO`, and `is_stale` never calls a
    // zero bound stale - so a sibling's stale marker alone can NEVER unblock the
    // checkpoint. The sibling's own RESULT must be checked (mirroring the named-spawn
    // check), or a sibling that finished long ago permanently masks every future halt
    // of this unit.
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    // The named spawn (attempt 0) is genuinely silent - no marker, no result.
    let named = park_bounded_attempt(&store, "u", 0, 300);
    // A sibling (attempt 1) was UNBOUNDED and finished normally long ago; its marker
    // was never reclaimed (markers are never reclaimed - a standing finding), so it
    // still sits on disk.
    let mut unbounded = test_request("u", "u", ROLE_IMPLEMENTER, 1, "task");
    unbounded.max_wall_clock = None;
    park_in_run(&store, &unbounded, "", "").unwrap();
    plant_marker(root, &unbounded.id);
    spawn_store::record_result(&store, &SpawnResult::ok(&unbounded.id, "done long ago")).unwrap();
    let events = run_log(&store);
    // Evaluated a full day later - the finished sibling's stale marker must not matter;
    // only its REAL result does.
    let now = SystemTime::now() + Duration::from_secs(86_400);
    assert!(
        spawn_is_halted(&events, root, TEST_RUN, "u", &named.id, now).unwrap(),
        "a sibling that already finished with a real result must never block the \
         checkpoint, regardless of how old or fresh its own marker is"
    );
}

#[test]
fn spawn_is_halted_is_true_when_a_bounded_sibling_completed_moments_ago() {
    // The temporary-mask shape: a BOUNDED sibling whose marker is still fresh (within
    // its own wall-clock window) but which has ALREADY recorded a real result. Marker
    // freshness alone must not mask the checkpoint once the sibling's own result says
    // it is done.
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let named = park_bounded_attempt(&store, "u", 0, 300);
    let finished = park_bounded_attempt(&store, "u", 1, 300);
    plant_marker(root, &finished.id);
    spawn_store::record_result(&store, &SpawnResult::ok(&finished.id, "done")).unwrap();
    let events = run_log(&store);
    // Only 10s later - well inside the 300s bound, so the marker alone reads "fresh".
    let now = SystemTime::now() + Duration::from_secs(10);
    assert!(
        spawn_is_halted(&events, root, TEST_RUN, "u", &named.id, now).unwrap(),
        "a sibling with a real result is not live even while its marker is still fresh"
    );
}

// --- live_spawns tests (spec 101, THE LIVE-WRITER GUARD READS LIVENESS) ---

/// Parks unit `unit`'s implementer spawn at attempt 0 with the wall-clock bound `bound`
/// (`None`: unbounded) and returns its id.
fn park(store: &Store, unit: &str, bound: Option<u64>) -> String {
    let mut req = test_request(unit, unit, ROLE_IMPLEMENTER, 0, "task");
    req.max_wall_clock = bound;
    park_in_run(store, &req, "", "").unwrap();
    req.id
}

/// Records each of `results` on `id`, in order.
fn answer(store: &Store, results: &[SpawnResult]) {
    for res in results {
        spawn_store::record_result(store, res).unwrap();
    }
}

/// The liveness fault on `id`, as the host records it.
fn fault(id: &str) -> SpawnResult {
    SpawnResult::liveness_fault(id, "hung", "infra")
}

/// Plants `id`'s marker under `root` for [`TEST_RUN`] and returns when it was touched.
fn touched(root: &str, id: &str) -> SystemTime {
    plant_marker(root, id);
    let marker = marker_path(root, TEST_RUN, id).unwrap();
    std::fs::metadata(marker)
        .and_then(|m| m.modified())
        .expect("the planted marker has an mtime")
}

/// [`live_spawns`] over the run `setup` records in a fresh store - it parks and answers the
/// spawns and returns the ids whose workers touched a marker under a fresh scratch root -
/// judged `later` after the earliest of those markers was touched.
fn live_after(setup: impl FnOnce(&Store) -> Vec<String>, later: Duration) -> Vec<LiveSpawn> {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let marked = setup(&store);
    let at = marked
        .iter()
        .map(|id| touched(root, id))
        .min()
        .expect("every case marks at least one spawn");
    live_spawns(&run_log(&store), root, TEST_RUN, at + later).unwrap()
}

/// The ids of [`live_after`]'s live spawns, for a case that marks more than one spawn (each
/// marker's own age then differs by the moments between the plantings).
fn live_ids_after(setup: impl FnOnce(&Store) -> Vec<String>, later: Duration) -> Vec<String> {
    live_after(setup, later).into_iter().map(|s| s.id).collect()
}

/// Unit `a`'s spawn bounded at 300 s with each of `results` recorded on it, its marker
/// touched - the run every liveness-fault case below reads.
fn a_answered_by(results: &[fn(&str) -> SpawnResult]) -> impl FnOnce(&Store) -> Vec<String> + '_ {
    move |store| {
        let a = park(store, "a", Some(300));
        let recorded: Vec<SpawnResult> = results.iter().map(|r| r(&a)).collect();
        answer(store, &recorded);
        vec![a]
    }
}

/// Unit `a`'s spawn bounded at `secs`, its marker touched.
fn a_bounded(secs: Option<u64>) -> impl FnOnce(&Store) -> Vec<String> {
    move |store| vec![park(store, "a", secs)]
}

fn live(id: &str, silent_secs: u64, bound_secs: u64) -> LiveSpawn {
    LiveSpawn {
        id: id.to_string(),
        silent_for: Duration::from_secs(silent_secs),
        bound: Duration::from_secs(bound_secs),
    }
}

const A: &str = "a/implementer#0";

rigger::test_cases! {
    /// A marker touched inside the spawn's own bound proves it alive, named with the age the
    /// marker has and the bound that age was judged against.
    live_spawns_names_a_spawn_whose_marker_is_inside_its_bound: assert_eq!(
        live_after(a_bounded(Some(300)), Duration::from_secs(10)),
        vec![live(A, 10, 300)]
    );
    /// At exactly the bound the marker is not yet stale (stale is strictly past the bound).
    live_spawns_keeps_a_marker_aged_exactly_its_bound: assert_eq!(
        live_after(a_bounded(Some(300)), Duration::from_secs(300)),
        vec![live(A, 300, 300)]
    );
    /// One second past the bound the marker is stale: the worker is gone.
    live_spawns_drops_a_marker_one_second_past_its_bound: assert_eq!(
        live_after(a_bounded(Some(300)), Duration::from_secs(301)),
        Vec::<LiveSpawn>::new()
    );
    /// An unbounded spawn's marker never goes stale (`is_stale`'s zero-bound convention):
    /// a day-old marker still reads live, with a zero bound.
    live_spawns_never_calls_an_unbounded_spawns_marker_stale: assert_eq!(
        live_after(a_bounded(None), Duration::from_secs(86_400)),
        vec![live(A, 86_400, 0)]
    );
    /// A bound recorded as zero is the same unbounded spawn.
    live_spawns_reads_a_zero_bound_as_unbounded: assert_eq!(
        live_after(a_bounded(Some(0)), Duration::from_secs(86_400)),
        vec![live(A, 86_400, 0)]
    );
    /// Each spawn is judged against its OWN bound: at 200 s the 300 s spawn is live and the
    /// 100 s one is not.
    live_spawns_judges_each_spawn_against_its_own_bound: assert_eq!(
        live_ids_after(
            |store| vec![park(store, "short", Some(100)), park(store, "long", Some(300))],
            Duration::from_secs(200),
        ),
        vec!["long/implementer#0".to_string()]
    );
    /// Live spawns come back in id order, whatever order they were requested in.
    live_spawns_come_back_in_id_order: assert_eq!(
        live_ids_after(
            |store| vec![park(store, "b", Some(300)), park(store, "a", Some(300))],
            Duration::ZERO,
        ),
        vec![A.to_string(), "b/implementer#0".to_string()]
    );
    /// A requested spawn no worker ever touched a marker for is not live.
    live_spawns_skips_a_spawn_with_no_marker: assert_eq!(
        live_after(
            |store| {
                park(store, "unmarked", Some(300));
                vec![park(store, "a", Some(300))]
            },
            Duration::from_secs(10),
        ),
        vec![live(A, 10, 300)]
    );
    /// A real result ends the spawn whatever its marker says: a marker touched moments ago
    /// does not keep a spawn whose worker already answered live.
    live_spawns_drops_a_spawn_with_a_real_result_however_fresh_its_marker: assert_eq!(
        live_after(a_answered_by(&[|id| SpawnResult::ok(id, "done")]), Duration::from_secs(10)),
        Vec::<LiveSpawn>::new()
    );
    /// An error a worker or operator recorded is a real result too, and ends the spawn.
    live_spawns_drops_a_spawn_with_a_recorded_error_however_fresh_its_marker: assert_eq!(
        live_after(
            a_answered_by(&[|id| SpawnResult::failed(id, "its worker is gone")]),
            Duration::from_secs(10),
        ),
        Vec::<LiveSpawn>::new()
    );
    /// A liveness fault is not the spawn's end: a worker that resumed and touched
    /// its marker inside the bound keeps the spawn live.
    live_spawns_keeps_a_liveness_faulted_spawn_whose_marker_is_inside_its_bound: assert_eq!(
        live_after(a_answered_by(&[fault]), Duration::from_secs(10)),
        vec![live(A, 10, 300)]
    );
    /// The same fault with the marker past its bound: the worker is gone.
    live_spawns_drops_a_liveness_faulted_spawn_whose_marker_outlived_its_bound: assert_eq!(
        live_after(a_answered_by(&[fault]), Duration::from_secs(301)),
        Vec::<LiveSpawn>::new()
    );
    /// The fault, then a real result: the real result ends the spawn, however fresh the
    /// marker.
    live_spawns_drops_a_spawn_whose_real_result_followed_its_liveness_fault: assert_eq!(
        live_after(
            a_answered_by(&[fault, |id| SpawnResult::ok(id, "done")]),
            Duration::from_secs(10),
        ),
        Vec::<LiveSpawn>::new()
    );
}

/// A marker is read under the run it belongs to: another run's marker for the same spawn id
/// proves nothing about this run.
#[test]
fn live_spawns_reads_only_the_named_runs_marker() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let a = park(&store, "a", Some(300));
    let at = touched(root, &a);
    let events = run_log(&store);
    assert_eq!(
        live_spawns(&events, root, "another-run", at).unwrap(),
        Vec::new()
    );
    assert_eq!(
        live_spawns(&events, root, TEST_RUN, at).unwrap(),
        vec![live(A, 0, 300)]
    );
}

/// A marker touched after `now` (clock skew) is not stale and reads as silent for zero.
#[test]
fn live_spawns_reads_a_future_marker_as_just_touched() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let a = park(&store, "a", Some(300));
    let at = touched(root, &a);
    assert_eq!(
        live_spawns(
            &run_log(&store),
            root,
            TEST_RUN,
            at - Duration::from_secs(60)
        )
        .unwrap(),
        vec![live(A, 0, 300)]
    );
}

/// A malformed request fails the read rather than reading as "nothing is live".
#[test]
fn live_spawns_fails_on_a_malformed_request() {
    let events = [Event::new(spawn::TYPE_SPAWN_REQUESTED, b"{}".to_vec())];
    assert!(matches!(
        live_spawns(&events, "/nonexistent", TEST_RUN, SystemTime::now()),
        Err(Error::Backend(_))
    ));
}

/// [`live_spawns`] over unit `a`'s spawn bounded at 300 s followed by a result that cannot be
/// decoded, its marker touched just before the read when `marked`.
fn live_beside_a_malformed_result(marked: bool) -> Result<Vec<LiveSpawn>, Error> {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let a = park(&store, "a", Some(300));
    let mut events = run_log(&store);
    events.push(Event::new(spawn::TYPE_SPAWN_RESULT, b"{}".to_vec()));
    if marked {
        touched(root, &a);
    }
    live_spawns(&events, root, TEST_RUN, SystemTime::now())
}

/// A marker inside its bound needs the spawn's results read, so a malformed result fails the
/// read rather than reading as "nothing is live".
#[test]
fn live_spawns_fails_on_a_malformed_result_a_fresh_marker_needs_read() {
    assert!(matches!(
        live_beside_a_malformed_result(true),
        Err(Error::Backend(_))
    ));
}

/// With no marker the spawn is not live before any result is read: the marker is read first,
/// so the same malformed result is never reached.
#[test]
fn live_spawns_reads_no_result_for_a_spawn_with_no_marker() {
    assert_eq!(live_beside_a_malformed_result(false).unwrap(), Vec::new());
}

// --- MarkerRoots: where a spawn's marker lives is log-carried (spec 101) ---

/// Parks unit `unit`'s implementer spawn bounded at 300 s, recording `marker_root` as the
/// scratch root its step stamps the marker under (empty records none), and returns its id.
fn park_recording(store: &Store, unit: &str, marker_root: &str) -> String {
    let mut req = test_request(unit, unit, ROLE_IMPLEMENTER, 0, "task");
    req.max_wall_clock = Some(300);
    park_in_run(store, &req, "", marker_root).unwrap();
    req.id
}

/// Every marker reader finds a spawn's marker under the root its request recorded, whatever
/// root the reader itself resolved: the guard's live set, the marker-age surfaces and the
/// halted-spawn checkpoint.
#[test]
fn every_marker_reader_reads_under_the_root_the_request_recorded() {
    let recorded = tempfile::tempdir().unwrap();
    let recorded_root = recorded.path().to_str().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let readers_root = elsewhere.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let a = park_recording(&store, "a", recorded_root);
    let at = touched(recorded_root, &a);
    let events = run_log(&store);

    assert_eq!(
        live_spawns(&events, readers_root, TEST_RUN, at).unwrap(),
        vec![live(A, 0, 300)],
        "the reset guard"
    );
    let wave = spawn::step_result(&events).unwrap().wave;
    assert_eq!(
        marker_ages(&events, readers_root, TEST_RUN, &wave, at, &[]).get(&a),
        Some(&0),
        "the marker-age surfaces"
    );
    assert!(
        !spawn_is_halted(&events, readers_root, TEST_RUN, "a", &a, at).unwrap(),
        "the halted-spawn checkpoint"
    );
}

/// The reader's own root is only the fallback, for a request that recorded none (one parked
/// before the root was carried); a recorded root wins over it.
#[test]
fn marker_roots_fall_back_to_the_readers_root_only_for_a_request_that_recorded_none() {
    let store = Store::open(":memory:").unwrap();
    let a = park_recording(&store, "a", "/recorded");
    let b = park_recording(&store, "b", "");
    let roots = MarkerRoots::of(&run_log(&store), "/readers").unwrap();
    assert_eq!(
        roots.marker_path(TEST_RUN, &a),
        marker_path("/recorded", TEST_RUN, &a)
    );
    assert_eq!(
        roots.marker_path(TEST_RUN, &b),
        marker_path("/readers", TEST_RUN, &b)
    );
}

/// A request whose id cannot be read fails the resolution rather than reading as "no root
/// recorded".
#[test]
fn marker_roots_fail_on_a_request_with_no_readable_id() {
    let events = [Event::new(spawn::TYPE_SPAWN_REQUESTED, b"{}".to_vec())];
    assert!(matches!(
        MarkerRoots::of(&events, "/readers"),
        Err(Error::Backend(_))
    ));
}

/// When each spawn's marker was last touched, to the instant, where its request says it lives; a
/// spawn with no marker is missing.
#[test]
fn marker_touches_are_the_instants_and_miss_a_spawn_with_no_marker() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let marked = park_bounded(&store, "marked-unit", 300);
    park_bounded(&store, "unmarked-unit", 300);
    touched(root, &marked.id);
    let marker = marker_path(root, TEST_RUN, &marked.id).unwrap();
    let instant = at(1_000) + Duration::from_millis(250);
    let file = std::fs::File::options().write(true).open(marker).unwrap();
    file.set_modified(instant).unwrap();
    let events = run_log(&store);
    let wave = spawn::step_result(&events).unwrap().wave;
    assert_eq!(wave.len(), 2);
    let touches = marker_touches(&events, root, TEST_RUN, &wave);
    let expected = std::collections::BTreeMap::from([(marked.id, instant)]);
    assert_eq!(touches, expected);
    let missing = marker_touches(&events, "", TEST_RUN, &wave);
    assert_eq!(missing.len(), 0, "no scratch root holds a marker");
}

/// A marker's age reads through the hold intervals it is handed, and an empty slice reads
/// wall clock: only `rigger status` hands it any.
#[test]
fn marker_ages_read_through_the_hold_intervals_and_an_empty_slice_reads_wall_clock() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().to_str().unwrap();
    let store = Store::open(":memory:").unwrap();
    let parked = park_bounded(&store, "aged-unit", 300);
    let touched_at = touched(root, &parked.id);
    let after = |secs: u64| touched_at + Duration::from_secs(secs);
    let events = run_log(&store);
    let wave = spawn::step_result(&events).unwrap().wave;
    for (case, holds, age) in [
        ("no intervals", vec![], 17 * 3600 + 600),
        (
            "a released 17 h hold",
            vec![Span {
                start: after(300),
                end: after(300 + 17 * 3600),
            }],
            600,
        ),
    ] {
        let ages = marker_ages(
            &events,
            root,
            TEST_RUN,
            &wave,
            after(17 * 3600 + 600),
            &holds,
        );
        assert_eq!(
            ages.into_iter().collect::<Vec<_>>(),
            vec![(parked.id.clone(), age)],
            "{case}"
        );
    }
}
