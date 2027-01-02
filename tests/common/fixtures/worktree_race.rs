//! Two worktrees made at once in one repository.

use rigger::worktree::Worktree;

/// Race two `Worktree::create` calls against the ONE repository at `repo_path` for `rounds`
/// rounds - disjoint branches, and dirs named `{dir_prefix}race-a-{round}` /
/// `{dir_prefix}race-b-{round}` - asserting every create on both threads succeeds: a heal scan on
/// one thread must never delete a sibling's in-flight `git worktree add` admin entry. `context`
/// is appended to the race named in the failure message.
pub fn assert_concurrent_creates_succeed(
    repo_path: &str,
    dir_prefix: &str,
    rounds: u32,
    context: &str,
) {
    for round in 0..rounds {
        let dir_a = format!("{dir_prefix}race-a-{round}");
        let dir_b = format!("{dir_prefix}race-b-{round}");
        let branch_a = format!("rigger/u/race-a-{round}");
        let branch_b = format!("rigger/u/race-b-{round}");

        let (ra, rb) = std::thread::scope(|s| {
            let ha = s.spawn(|| Worktree::create(repo_path, &dir_a, &branch_a, ""));
            let hb = s.spawn(|| Worktree::create(repo_path, &dir_b, &branch_b, ""));
            (ha.join().unwrap(), hb.join().unwrap())
        });

        assert!(
            ra.is_ok(),
            "round {round}: thread A's create must never lose the admin-directory race{context}: \
             {:?}",
            ra.err()
        );
        assert!(
            rb.is_ok(),
            "round {round}: thread B's create must never lose the admin-directory race{context}: \
             {:?}",
            rb.err()
        );
    }
}
