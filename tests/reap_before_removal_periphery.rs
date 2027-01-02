//! Periphery (cross-module, real-binary) test for spec 79 criterion 1: the two removal sites
//! the spec-78 run's adversary proved leaking a LIVE process (Goal: "the spec-78 run's
//! adversary proved the class live rather than by inspection") - `reclaim_cache_sibling`'s
//! per-unit build-cache dir, reached via [`Worktree::remove`] (the DOMINANT graceful teardown,
//! spec 79's own "even the exemplar leaks here" - it already reaps the worktree dir itself via
//! git identity, but the SIBLING cache dirs it reclaims afterward were bare `remove_dir_all`
//! calls with no reap of their own), and `Worktree::discard`'s review-fence sibling (spec 79
//! Goal: "`Worktree::discard` leaks a review-fence sibling process; live-confirmed during the
//! spec-78 run").
//!
//! WHAT THE INSIDE-OUT TESTS ARE STRUCTURALLY BLIND TO.
//!
//! `crates/rigger-worktree/src/worktree.rs`'s own
//! `remove_reaps_a_process_rooted_inside_the_worktree_and_spares_one_outside` test (spec 23) proves
//! the WORKTREE dir itself is reaped by `remove()`, and
//! `discard_also_reclaims_the_review_worktrees_store_fence_sibling` (spec 70) proves the fence
//! sibling is REMOVED - but neither ever plants a LIVE process rooted in the sibling dir (the cache
//! dir `remove()` reclaims, or the fence dir `discard()` reclaims), so neither is structurally able
//! to see the exact defect this spec closes: a process rooted in the SIBLING survives the sibling's
//! own bare `remove_dir_all`, outliving the removed dir with a now-deleted cwd. A file-survival or
//! dir-gone assertion passes identically whether the sibling was reaped first or not; only a LIVE
//! PROCESS inside it tells the two cases apart - exactly the same structural blind spot
//! `worktree_remove_relocated_scratch_base_guard_periphery.rs` and
//! `spawn_scratch_reap_authorized_root_periphery.rs` already close for their own call chains.

use crate::common;

use std::path::Path;

use common::fixtures::{assert_teardown_reaps_what_is_rooted_inside, cleanup, sigterm_ignorer_in};
use common::git::{git_ok, init_repo};
use common::wait_until;
use rigger::gate::STORE_FENCE_SUFFIX;
use rigger::reap::processes_rooted_under;
use rigger::worktree::{
    reclaim_worktree_on_branch, review_fence_sibling, unit_cache_sibling, unit_sibling, Worktree,
    UNIT_GATE_SCRATCH_PREFIX, UNIT_WORKTREE_PREFIX,
};

/// The teardown a [`reaps_before_removing`] case drives.
enum Teardown {
    /// A unit worktree (`rigger-wt-<name>` on `rigger/u/<name>`) torn down by
    /// [`Worktree::remove`], the dominant graceful teardown.
    UnitRemove,
    /// A stale review worktree (`rigger-review-<name>` on `rigger/review/<name>`) - its Rust
    /// struct dropped, its registration and dir surviving - cleared by [`Worktree::discard`].
    ReviewDiscard,
}

/// A real repo and scratch root holding `teardown`'s worktree `name`, with a live
/// SIGTERM-ignoring process rooted in `target(<worktree dir>)`: the teardown itself must succeed,
/// must reap that process (SIGTERM then SIGKILL) BEFORE removing its dir (`why` says why), and
/// must still reclaim the dir once it has.
fn reaps_before_removing(teardown: Teardown, name: &str, target: fn(&str) -> String, why: &str) {
    let repo = tempfile::tempdir().unwrap();
    let repo_path = repo.path().canonicalize().unwrap();
    init_repo(&repo_path);

    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    let (dir, branch) = match teardown {
        Teardown::UnitRemove => (format!("rigger-wt-{name}"), format!("rigger/u/{name}")),
        Teardown::ReviewDiscard => (
            format!("rigger-review-{name}"),
            format!("rigger/review/{name}"),
        ),
    };
    let dir = scratch_path.join(dir);

    let wt = Worktree::create(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        &branch,
        scratch_path.to_str().unwrap(),
    )
    .expect("create the worktree");

    let target_path = Path::new(&target(dir.to_str().unwrap())).to_path_buf();
    std::fs::create_dir_all(&target_path).unwrap();

    assert_teardown_reaps_what_is_rooted_inside(
        &target_path,
        None,
        || match teardown {
            Teardown::UnitRemove => wt.remove().expect("remove() itself must still succeed"),
            Teardown::ReviewDiscard => {
                drop(wt); // the Rust struct is gone but the worktree registration + dir survive.
                Worktree::discard(
                    repo_path.to_str().unwrap(),
                    dir.to_str().unwrap(),
                    &branch,
                    scratch_path.to_str().unwrap(),
                )
                .expect("discard() itself must still succeed");
            }
        },
        why,
    );
    assert!(
        !target_path.exists(),
        "{} is still reclaimed once its rooted process is reaped",
        target_path.display()
    );
}

rigger::test_cases! {
    // `Worktree::remove` is spec 79's named EXEMPLAR ("even the exemplar leaks here"): it
    // already reaps the worktree dir itself (spec 23), then calls `reclaim_cache_sibling`
    // to remove the per-unit `cargo-target-<slug>` cache dir a gate's build populated - a
    // BARE `remove_dir_all` with no reap of its own before this fix. A build a gate spawned
    // with its `CARGO_TARGET_DIR` pointed at the cache (a workflow declaring it over
    // `{build_cache}`, Gap 19) can still be alive when the unit's worktree is torn down; it
    // must be reaped before the cache dir that holds its cwd is removed.
    worktree_remove_reaps_a_process_rooted_in_its_sibling_build_cache_before_reclaiming_it: reaps_before_removing(
        Teardown::UnitRemove,
        "cachereaptest",
        |wt| unit_cache_sibling(wt).expect("a rigger-wt-* worktree dir has a cache sibling"),
        "a process rooted in the per-unit build-cache dir that Worktree::remove reclaims as \
         reclaim_cache_sibling must be reaped (SIGTERM then SIGKILL) BEFORE that dir is \
         removed - a bare remove_dir_all here leaks it as an orphan holding a deleted cwd \
         (spec 79 Goal: 'even the exemplar leaks here')",
    );
    /// SDET periphery (spec 113, THE GATE SCRATCH ROOT HAS ONE LIFECYCLE): the identical
    /// structural gap as
    /// `worktree_remove_reaps_a_process_rooted_in_its_sibling_build_cache_before_reclaiming_it`
    /// above, for the THIRD sibling `reclaim_cache_sibling` reclaims - the unit's gate scratch
    /// root `rigger-gate-<slug>`, handed to every gate that runs for the unit.
    ///
    /// WHAT THE INSIDE-OUT TESTS ARE STRUCTURALLY BLIND TO. `worktree.rs`'s own
    /// `worktree_remove_also_reclaims_the_sibling_gate_scratch_root` test proves the dir is
    /// gone after `remove()` - but it never plants a LIVE process inside it first, so it cannot
    /// see the exact defect class this file exists to close (see this file's own module doc):
    /// a process rooted in the sibling can survive a bare `remove_dir_all`, outliving the
    /// removed dir with a now-deleted cwd. This is the realistic shape for THIS sibling: a gate
    /// tool may fork a build and test binary per pass under the root, and if a unit's worktree
    /// is torn down (escalation, supersede, crash resume) while such a process tree is still
    /// rooted there, only a real reap-before-remove closes the same class of orphan the
    /// sibling build-cache case already guards.
    worktree_remove_reaps_a_process_rooted_in_its_sibling_gate_scratch_root_before_reclaiming_it: reaps_before_removing(
        Teardown::UnitRemove,
        "gatescratchreaptest",
        |wt| {
            unit_sibling(wt, UNIT_GATE_SCRATCH_PREFIX)
                .expect("a rigger-wt-* worktree dir has a gate-scratch-root sibling")
        },
        "a process rooted in the per-unit rigger-gate-<slug> root that Worktree::remove \
         reclaims as reclaim_cache_sibling must be reaped (SIGTERM then SIGKILL) BEFORE that \
         dir is removed - a bare remove_dir_all here leaks a gate's child as an orphan \
         holding a deleted cwd, the same class spec 79 closed for the build cache",
    );
    // spec 79 Goal: "`Worktree::discard` leaks a review-fence sibling process; live-confirmed
    // during the spec-78 run". A standalone review stage's fenced gate run leaves a real
    // sqlite store open in `<dir>-store-fence` (spec 70); a courier process rooted there that
    // is still alive when a resumed review step discards the stale scaffolding must be reaped
    // before that fence dir is removed out from under it.
    discard_reaps_a_process_rooted_in_the_review_worktrees_fence_sibling_before_reclaiming_it: reaps_before_removing(
        Teardown::ReviewDiscard,
        "discard-reap-0",
        |dir| review_fence_sibling(dir).expect("a review worktree has a fence sibling"),
        "a process rooted in the review worktree's store-fence sibling that Worktree::discard \
         reclaims must be reaped (SIGTERM then SIGKILL) BEFORE that dir is removed - a bare \
         remove_dir_all here leaks it as an orphan (spec 79 Goal, live-confirmed spec-78 run)",
    );
    // `reclaim_cache_sibling` removes THREE distinct dirs, each behind its own
    // `reap_dir_before_removal` call: the cache dir's OWN store-fence sibling
    // (`cargo-target-<slug>-store-fence`, populated by a fenced gate courier's real sqlite
    // store per spec 70), the cache dir itself (covered by the sibling test above), and a
    // review-worktree's fence sibling (covered by the `discard` test above). None of the
    // three call sites shares code with another - a process rooted in one and reaped
    // correctly proves nothing about whether the NEXT removal in the same function also
    // reaps first. This test roots a live process in the cache dir's OWN store-fence sibling
    // specifically, the one site neither existing periphery test touches.
    worktree_remove_reaps_a_process_rooted_in_the_cache_dirs_own_store_fence_sibling_before_reclaiming_it: reaps_before_removing(
        Teardown::UnitRemove,
        "cachefencereaptest",
        |wt| {
            let cache_dir = unit_cache_sibling(wt)
                .expect("a rigger-wt-* worktree dir has a cache sibling");
            format!("{cache_dir}{STORE_FENCE_SUFFIX}")
        },
        "a process rooted in the cache dir's OWN store-fence sibling that reclaim_cache_sibling \
         removes must be reaped (SIGTERM then SIGKILL) BEFORE that dir is removed - this is a \
         separate removal call from the cache dir itself, so reaping the cache dir correctly \
         proves nothing about this sibling",
    );
    // `clear_worktree_dir` (spec 79 criterion 1) now reaps `dir` ITSELF before either its
    // `git worktree remove --force` attempt or its bare fallback removal - the shared
    // authority behind `Worktree::create`'s self-heal, `Worktree::discard`, and
    // `reclaim_worktree_on_branch`. The existing `discard` periphery test above proves the
    // review-fence SIBLING is reaped, but plants nothing in the worktree dir itself, so it
    // is structurally blind to whether `clear_worktree_dir`'s OWN reap-then-remove of `dir`
    // actually runs on the real `Worktree::discard` public API path - a process left running
    // with its cwd directly inside a stale review worktree (not a sibling) must be reaped
    // before discard tears the worktree dir down.
    discard_reaps_a_process_rooted_in_the_review_worktree_itself_before_clearing_it: reaps_before_removing(
        Teardown::ReviewDiscard,
        "discard-dir-reap-0",
        str::to_string,
        "a process rooted directly in the review worktree dir that Worktree::discard clears \
         via clear_worktree_dir must be reaped (SIGTERM then SIGKILL) BEFORE that dir is \
         removed - a bare git-worktree-remove/remove_dir_all here leaks it as an orphan",
    );
}

#[test]
fn discard_never_reaps_a_dir_when_the_supplied_authorized_root_does_not_actually_contain_it() {
    // Round-2 fix, spec 79 criterion 1 re-review (adjudication REJECT on diff 0af5281..f8eb209):
    // the round-1 shape derived `reap_dir_before_removal`'s authorized_root as `dir.parent()`,
    // which a canonicalized path ALWAYS `starts_with` after canonicalization - a tautology that
    // could never refuse, for any `dir` with a parent, regardless of whether `dir` was actually
    // placed under the caller's real, independently-resolved scratch root
    // (`arch-u79c1-reap-dir-before-removal-self-authorizes` / `sdet-u79c1-authorized-root-
    // tautology`, both UPHELD). This test is the one no version of that round-1 shape could ever
    // pass: it calls the real `Worktree::discard` public API with an `authorized_root` that does
    // NOT contain `dir` at all (an unrelated tempdir), and proves the live process rooted
    // directly in `dir` SURVIVES - the containment boundary actually refuses an untrusted root,
    // it does not silently substitute `dir`'s own parent for whatever the caller passed.
    let repo = tempfile::tempdir().unwrap();
    let repo_path = repo.path().canonicalize().unwrap();
    init_repo(&repo_path);

    // `dir`'s REAL parent - what the round-1 `dir.parent()` shape would have (wrongly) used as
    // the authority, and also the value `Worktree::create` below is given to set the worktree
    // up correctly in the first place.
    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    let branch = "rigger/review/wrong-root-refused-0";
    let dir = scratch_path.join("rigger-review-wrong-root-refused-0");

    let stale = Worktree::create(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        branch,
        scratch_path.to_str().unwrap(),
    )
    .expect("create the throwaway review worktree");
    drop(stale); // the Rust struct is gone but the worktree registration + dir survive.
    let dir_path = dir.clone();

    let mut child = sigterm_ignorer_in(&dir_path);
    assert!(
        wait_until(|| processes_rooted_under(&dir_path)
            .iter()
            .any(|(pid, _)| *pid == child.id())),
        "precondition: the fixture process is rooted directly in the review worktree dir \
         before discard() runs"
    );

    // An UNRELATED root - not an ancestor of `dir` at all (a sibling tempdir, not
    // `scratch_path`). If `reap_dir_before_removal` still derived its own authority from
    // `dir.parent()` (the round-1 defect), this argument would be ignored entirely and the
    // reap would proceed anyway; it must now be the value that actually gates the reap.
    let unrelated_root = tempfile::tempdir().unwrap();
    let unrelated_root_path = unrelated_root.path().canonicalize().unwrap();
    assert!(
        !dir_path.starts_with(&unrelated_root_path),
        "test setup: the wrong root must not actually contain dir"
    );

    Worktree::discard(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        branch,
        unrelated_root_path.to_str().unwrap(),
    )
    .expect("discard() itself must still succeed even when the reap it gates is refused");

    // Give the (wrongly-authorized-would-have-been) SIGTERM/SIGKILL sequence every chance to
    // have fired if the containment check were a no-op, then assert the process is UNTOUCHED.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let still_alive = matches!(child.try_wait(), Ok(None));
    cleanup(&mut child);
    assert!(
        still_alive,
        "a process rooted in `dir` must be LEFT ALONE when the caller-supplied authorized_root \
         does not actually contain `dir` - reaping it anyway would mean the containment check \
         is a rubber stamp (exactly the round-1 defect: dir.parent() always contains dir, so \
         ANY authorized_root value would have been silently ignored in favor of one derived \
         from dir's own filesystem position)"
    );
    assert!(
        !dir_path.exists(),
        "the dir is still removed even though its reap was refused - reap-refusal must never \
         block the removal itself, matching every other reap call site's best-effort contract"
    );
}

#[test]
fn create_reaps_a_process_rooted_in_a_leftover_dir_at_the_deterministic_path_before_healing_it() {
    // Mechanical re-enumeration (spec 79 round-2 diff, `git diff BASE HEAD -- '*.rs' | grep
    // '^\+.*\bpub fn'`) names THREE new/changed public API items: `Worktree::create`,
    // `Worktree::discard`, `reclaim_worktree_on_branch`. `discard` is exhaustively covered
    // above (the fence-sibling, dir-itself, and wrong-root-refusal tests); `create` is not -
    // every existing test in this file calls `Worktree::create` only as SETUP for a
    // brand-new branch (the `else` arm, `git worktree add -b`), never hitting its OWN
    // reap-gated removal.
    //
    // `create`'s doc comment (spec 79 round-2 fix) is explicit: `authorized_root` "gates the
    // self-heal reap below via reap_dir_before_removal" in the "CLEAR A LEFTOVER AT THE
    // DETERMINISTIC DIR" branch - a populated, UNREGISTERED leftover at the deterministic path
    // is cleared via `clear_worktree_dir` before the branch is checked out afresh.
    // `crates/rigger-worktree/src/worktree.rs`'s own
    // `create_heals_a_leftover_dir_at_the_deterministic_path` unit test drives this exact branch
    // but passes an EMPTY `authorized_root`, which `reap_dir_before_removal`'s own doc comment
    // defines as a no-op ("nothing to authorize") - so that test proves the FILE healing,
    // structurally blind to whether a LIVE process in the leftover would actually be reaped. No
    // test, unit or periphery, ever plants one there. This test does.
    let repo = tempfile::tempdir().unwrap();
    let repo_path = repo.path().canonicalize().unwrap();
    init_repo(&repo_path);

    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    let branch = "rigger/u/create-heal-reap-0";
    let dir = scratch_path.join(format!("{UNIT_WORKTREE_PREFIX}create-heal-reap-0"));

    // Establish the durable branch checkpoint, then remove the worktree dir - the branch
    // survives as the resume checkpoint, exactly `create`'s self-heal branch's precondition.
    let wt1 = Worktree::create(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        branch,
        scratch_path.to_str().unwrap(),
    )
    .expect("create the initial worktree");
    std::fs::write(dir.join("carried.txt"), "checkpoint\n").unwrap();
    wt1.commit("rigger: prior window work").unwrap();
    wt1.remove()
        .expect("remove the worktree, leaving the branch as the durable checkpoint");
    assert!(
        !dir.exists(),
        "precondition: the deterministic dir is gone after remove"
    );

    // Plant a POPULATED, UNREGISTERED leftover at the exact deterministic path with a LIVE
    // process rooted inside it.
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("leftover.txt"), "torn\n").unwrap();
    let mut child = sigterm_ignorer_in(&dir);
    assert!(
        wait_until(|| processes_rooted_under(&dir)
            .iter()
            .any(|(pid, _)| *pid == child.id())),
        "precondition: the fixture process is rooted in the leftover dir before create() runs"
    );

    let wt2 = Worktree::create(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        branch,
        scratch_path.to_str().unwrap(),
    )
    .expect("create must self-heal the leftover dir, not wedge on git worktree add");

    let died = wait_until(|| matches!(child.try_wait(), Ok(Some(_))));
    if !died {
        cleanup(&mut child);
    }
    assert!(
        died,
        "Worktree::create's self-heal branch (clear_worktree_dir on a leftover, unregistered \
         dir at the deterministic path) must reap a process rooted inside it (SIGTERM then \
         SIGKILL) BEFORE healing the dir - a bare remove_dir_all here leaks it as an orphan \
         holding a now-deleted cwd, exactly the class spec 79 closes for every other removal \
         site"
    );
    assert!(
        dir.join("carried.txt").exists(),
        "the healed worktree still checks out the branch's committed checkpoint"
    );
    assert!(
        !dir.join("leftover.txt").exists(),
        "the unregistered leftover residue is still removed, not merged into the fresh checkout"
    );
    wt2.remove().unwrap();
}

/// `reclaim_worktree_on_branch` takes nothing from a worktree its supplied work root does not
/// contain: it reaps no process rooted there and removes neither the tree nor its work, and its
/// error names the tree's path.
#[test]
fn reclaim_worktree_on_branch_takes_nothing_from_a_worktree_its_supplied_root_does_not_contain() {
    let repo = tempfile::tempdir().unwrap();
    let repo_path = repo.path().canonicalize().unwrap();
    init_repo(&repo_path);

    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    let branch = "rigger/u/reclaim-wrong-root-0";
    let dir = scratch_path.join(format!("{UNIT_WORKTREE_PREFIX}reclaim-wrong-root-0"));

    let wt = Worktree::create(
        repo_path.to_str().unwrap(),
        dir.to_str().unwrap(),
        branch,
        scratch_path.to_str().unwrap(),
    )
    .expect("create a lingering worktree for the branch");
    std::fs::write(dir.join("work.rs"), "fn work() {}\n").unwrap();
    wt.commit("rigger: prior window work").unwrap();
    // The handle is dropped without a remove, so the registration and the dir stay.
    drop(wt);

    let mut child = sigterm_ignorer_in(&dir);
    assert!(
        wait_until(|| processes_rooted_under(&dir)
            .iter()
            .any(|(pid, _)| *pid == child.id())),
        "precondition: the fixture process is rooted in the lingering worktree before \
         reclaim_worktree_on_branch() runs"
    );

    // An unrelated root, not an ancestor of `dir`.
    let unrelated_root = tempfile::tempdir().unwrap();
    let unrelated_root_path = unrelated_root.path().canonicalize().unwrap();
    assert!(
        !dir.starts_with(&unrelated_root_path),
        "test setup: the wrong root must not actually contain dir"
    );

    let reclaimed = reclaim_worktree_on_branch(
        repo_path.to_str().unwrap(),
        branch,
        unrelated_root_path.to_str().unwrap(),
    );

    // Give a reap every chance to have fired before the process is read.
    std::thread::sleep(std::time::Duration::from_millis(500));
    let still_alive = matches!(child.try_wait(), Ok(None));
    cleanup(&mut child);
    let e = reclaimed.expect_err("a reclaim of a worktree outside its work root is refused");
    assert!(
        e.0.contains(dir.to_str().unwrap()),
        "the refusal names the tree's path: {}",
        e.0
    );
    assert!(
        still_alive,
        "a process rooted in a worktree outside the work root is left alone"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("work.rs")).ok().as_deref(),
        Some("fn work() {}\n"),
        "the worktree and its work stay"
    );
}

/// SDET periphery (spec 113, THE GATE SCRATCH ROOT HAS ONE LIFECYCLE): the conductor's
/// post-merge reclaim calls the public `reclaim_gate_scratch_sibling` on the path of a unit
/// worktree that may ALREADY be gone (a speculating unit's lane 0 removed before the re-gate
/// ran), so no `Worktree::remove` reaches the root the re-gate was handed. Driven straight
/// through the public API with no worktree at that path: a live process rooted in the
/// `rigger-gate-<slug>` root is reaped (SIGTERM then SIGKILL) before the root is removed, while
/// a process rooted in the unit's `cargo-target-<slug>` cache sibling survives and that cache
/// stays on disk - the post-merge reclaim takes the gate scratch root only.
#[test]
fn reclaim_gate_scratch_sibling_reaps_and_removes_only_the_gate_root_of_an_already_removed_worktree(
) {
    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    let worktree_dir = scratch_path.join(format!("{UNIT_WORKTREE_PREFIX}postmerge"));
    let gate_root = scratch_path.join(format!("{UNIT_GATE_SCRATCH_PREFIX}postmerge"));
    let cache = Path::new(
        &unit_cache_sibling(worktree_dir.to_str().unwrap())
            .expect("a rigger-wt-* path has a cache sibling"),
    )
    .to_path_buf();
    std::fs::create_dir_all(&gate_root).unwrap();
    std::fs::write(gate_root.join("rerun.list"), b"left by the re-gate\n").unwrap();
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("lib.rlib"), [0u8; 16]).unwrap();
    assert!(
        !worktree_dir.exists(),
        "precondition: no worktree at the path"
    );

    assert_teardown_reaps_what_is_rooted_inside(
        &gate_root,
        Some(&cache),
        || {
            rigger::worktree::reclaim_gate_scratch_sibling(
                worktree_dir.to_str().unwrap(),
                scratch_path.to_str().unwrap(),
            )
        },
        "reclaim_gate_scratch_sibling",
    );
    assert!(
        !gate_root.exists(),
        "the gate scratch root is removed once its rooted process is reaped"
    );
    assert_eq!(
        std::fs::read(cache.join("lib.rlib")).unwrap(),
        vec![0u8; 16],
        "the unit's build cache is never touched by the gate scratch reclaim"
    );

    // A second call on the now-absent root is a no-op, never a panic.
    rigger::worktree::reclaim_gate_scratch_sibling(
        worktree_dir.to_str().unwrap(),
        scratch_path.to_str().unwrap(),
    );
    assert!(!gate_root.exists());
}

/// SDET periphery (spec 113): `reclaim_gate_scratch_sibling` derives its root only from a unit
/// worktree path. Handed any other dir, it removes nothing - not even a `rigger-gate-<name>`
/// that happens to sit beside it under the same scratch root.
#[test]
fn reclaim_gate_scratch_sibling_removes_nothing_beside_a_dir_that_is_not_a_unit_worktree() {
    let scratch = tempfile::tempdir().unwrap();
    let scratch_path = scratch.path().canonicalize().unwrap();
    for (dir, lookalike) in [
        ("plain", "rigger-gate-plain"),
        ("rigger-review-plain", "rigger-gate-plain"),
        ("x-rigger-wt-plain", "rigger-gate-plain"),
    ] {
        let root = scratch_path.join(lookalike);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("rerun.list"), b"kept\n").unwrap();
        rigger::worktree::reclaim_gate_scratch_sibling(
            scratch_path.join(dir).to_str().unwrap(),
            scratch_path.to_str().unwrap(),
        );
        assert_eq!(
            std::fs::read(root.join("rerun.list")).unwrap(),
            b"kept\n".to_vec(),
            "a dir named {dir} is not a unit worktree, so {lookalike} beside it is kept"
        );
    }
}

/// A TEARDOWN REAPS NOTHING IN A TREE A PERSON LOCKED: a unit worktree a person locked during its
/// stage, torn down by [`Worktree::remove`], and a review worktree a person locked, cleared by
/// [`Worktree::discard`], each fail naming the lock and where, and a live process rooted in the
/// tree and the tree's work both stay.
#[test]
fn a_teardown_reaps_nothing_in_a_tree_a_person_locked() {
    let mut violations = Vec::new();
    for teardown in [Teardown::UnitRemove, Teardown::ReviewDiscard] {
        let repo = tempfile::tempdir().unwrap();
        let repo_path = repo.path().canonicalize().unwrap();
        init_repo(&repo_path);
        let repo_s = repo_path.to_str().unwrap();
        let scratch = tempfile::tempdir().unwrap();
        let scratch_path = scratch.path().canonicalize().unwrap();
        let root = scratch_path.to_str().unwrap();
        let (name, branch) = match teardown {
            Teardown::UnitRemove => ("rigger-wt-locked-0", "rigger/u/locked-0"),
            Teardown::ReviewDiscard => ("rigger-review-locked-0", "rigger/review/locked-0"),
        };
        let dir = scratch_path.join(name);
        let dir_s = dir.to_str().unwrap();
        let wt = Worktree::create(repo_s, dir_s, branch, root).expect("create the worktree");
        std::fs::write(dir.join("work.txt"), "work\n").unwrap();
        git_ok(
            &repo_path,
            &["worktree", "lock", "--reason", "a person's lock", dir_s],
        );
        let mut child = sigterm_ignorer_in(&dir);
        assert!(
            wait_until(|| processes_rooted_under(&dir)
                .iter()
                .any(|(pid, _)| *pid == child.id())),
            "precondition: the fixture process is rooted in {dir_s} before the teardown runs"
        );

        let (row, torn) = match teardown {
            Teardown::UnitRemove => ("remove", wt.remove()),
            Teardown::ReviewDiscard => {
                drop(wt);
                ("discard", Worktree::discard(repo_s, dir_s, branch, root))
            }
        };
        // Give a reap every chance to have fired before reading whether the process lives.
        std::thread::sleep(std::time::Duration::from_millis(500));
        let alive = matches!(child.try_wait(), Ok(None));
        cleanup(&mut child);

        let named = format!(
            "a worktree git marks `locked a person's lock` is registered at {dir_s}: nothing \
             there is cleared or adopted"
        );
        match torn {
            Ok(()) => violations.push(format!("{row}: the teardown went through")),
            Err(e) if e.0.lines().next() != Some(named.as_str()) => violations.push(format!(
                "{row}: the error does not name the lock and where: {}",
                e.0
            )),
            Err(_) => {}
        }
        if !alive {
            violations.push(format!(
                "{row}: the process rooted in the locked tree was reaped"
            ));
        }
        if std::fs::read_to_string(dir.join("work.txt"))
            .ok()
            .as_deref()
            != Some("work\n")
        {
            violations.push(format!("{row}: the work in the locked tree is gone"));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}
