//! Git fixtures for the integration suites, re-exported from [`super::fixtures`] - the one
//! definition the crate's own unit tests share - plus the suite-only go-gitsemver fixture.
//! The other suite-only fixtures beside it: a commit of given files, a unit branch built on a
//! `rigger-run` base, a linked worktree nested
//! under a project or relocated outside it, and the object database's reads - every object id it holds, the bytes of a
//! blob - with the premise that it holds none.

#![allow(unused_imports)]

use super::fixtures::write_files;
use std::path::{Path, PathBuf};

pub use super::fixtures::{
    commit_at_fixed_date, git_answer, git_commit_all, git_init_quiet, git_ok, git_ok_with_identity,
    git_out, init_repo, install_refusing_hook, run_git, strand_worktree_at,
    temp_git_project_with_commit, trimmed_stdout,
};

/// Write each `(path, content)` of `files` into `repo` through the shared [`write_files`], commit
/// everything as `message` through [`git_commit_all`], and return the new HEAD.
pub fn commit_files(repo: &Path, files: &[(&str, &str)], message: &str) -> String {
    write_files(repo, files);
    git_commit_all(repo, message);
    git_out(repo, &["rev-parse", "HEAD"])
}

/// Makes `repo` a git repository whose `rigger-run` branch commits everything in it with `lib` as
/// its one source file, checked out on a unit branch that `commits` (each `(path, content,
/// message)`, in order) build on it. Returns each commit's short sha.
pub fn build_unit_branch(repo: &Path, lib: &str, commits: &[(&str, &str, &str)]) -> Vec<String> {
    init_repo(repo);
    commit_files(repo, &[("src/lib.rs", lib)], "base");
    git_ok(repo, &["branch", "rigger-run"]);
    git_ok(repo, &["checkout", "-q", "-b", "unit"]);
    commits
        .iter()
        .map(|(rel, content, msg)| {
            commit_files(repo, &[(*rel, *content)], msg);
            git_out(repo, &["rev-parse", "--short", "HEAD"])
        })
        .collect()
}

/// A fixture repository built by [`build_unit_branch`]. Returns it and each commit's short sha.
pub fn unit_branch_repo(
    lib: &str,
    commits: &[(&str, &str, &str)],
) -> (tempfile::TempDir, Vec<String>) {
    let dir = tempfile::tempdir().unwrap();
    let shas = build_unit_branch(dir.path(), lib, commits);
    (dir, shas)
}

/// The run's branch as a spec 162 row names it through `RIGGER_RUN_BRANCH`: a name other than
/// `rigger-run`, and what the repository holds under it.
#[derive(Clone, Copy)]
pub enum RunBranch {
    /// A branch at the unit's first commit, so the range a script reads starts after it.
    AtFirstUnitCommit,
    /// No branch of that name.
    Missing,
    /// A root commit of its own, sharing no history with HEAD.
    Orphan,
}

impl RunBranch {
    /// The name the row hands the script, whatever the repository holds under it.
    pub const NAME: &'static str = "spec-162-run";

    /// Makes `repo` hold this branch, `first` being the unit's first commit.
    pub fn arrange(self, repo: &Path, first: &str) {
        match self {
            Self::AtFirstUnitCommit => {
                git_ok(repo, &["branch", Self::NAME, first]);
            }
            Self::Missing => {}
            Self::Orphan => {
                // A root commit of git's empty tree.
                let empty_tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
                let root = git_out(repo, &["commit-tree", empty_tree, "-m", "other"]);
                git_ok(repo, &["branch", Self::NAME, &root]);
            }
        }
    }
}

/// A git-LINKED worktree `name` nested under `root` (which must hold a commit) at
/// `root/.rigger/tmp/<name>` ([`linked_worktree`]) - the pre-relocation shape a run still spawns
/// its unit worktrees in when no cache home resolves. Its own `git rev-parse --show-toplevel` is
/// the WORKTREE path, distinct from `root` - the divergence a cwd-based resolution mistakes for the
/// owning root.
pub fn nested_worktree(root: &Path, name: &str) -> PathBuf {
    linked_worktree(root, super::cli::rigger_file(root, "tmp").join(name))
}

/// A git-LINKED worktree `name` of `root` (which must hold a commit) relocated OUTSIDE the project,
/// under the cache-home scratch root ([`super::default_scratch_root`]) - the shape a run spawns
/// its unit worktrees in by default ([`linked_worktree`]). No ancestor of it is `root`, so only the
/// worktree's git common dir leads back to the owning root.
pub fn relocated_worktree(root: &Path, name: &str) -> PathBuf {
    linked_worktree(root, super::default_scratch_root(root).join(name))
}

/// A git-LINKED worktree of `root` (which must hold a commit) added at `at`, its parent created
/// first: `at`.
pub fn linked_worktree(root: &Path, at: PathBuf) -> PathBuf {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    git_ok(root, &["worktree", "add", "-q", at.to_str().unwrap()]);
    at
}

/// The id of every object the object database of the repository at `root` holds, loose or
/// packed, in id order: empty for a repository that holds none.
pub fn object_ids(root: &Path) -> std::collections::BTreeSet<String> {
    git_out(
        root,
        &[
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ],
    )
    .lines()
    .map(str::to_string)
    .collect()
}

/// Assert, as a test's premise, that the object database of the repository at `root` holds no
/// object ([`object_ids`] answers empty), so each object it holds afterwards is one the command
/// under test wrote.
pub fn assert_holds_no_object(root: &Path) {
    assert_eq!(
        object_ids(root),
        std::collections::BTreeSet::new(),
        "premise: the object database holds no object before the command runs"
    );
}

/// The bytes the object database of the repository at `root` holds under the blob `id`, as
/// `git cat-file blob` prints them, or `None` when it holds no such blob.
pub fn held_blob(root: &Path, id: &str) -> Option<Vec<u8>> {
    let out = run_git(root, &["cat-file", "blob", id]);
    out.status.success().then_some(out.stdout)
}

/// A go-gitsemver fixture repository at `root`: `go-gitsemver.yml` matching this repo's own
/// (`mode: Mainline`, `tag-prefix: v`), an initial commit tagged `v1.0.0`, then one more commit
/// with `second_commit_message` - enough history for a real version derivation.
pub fn tagged_gitsemver_repo(root: &Path, second_commit_message: &str) {
    git_ok(root, &["init", "-q"]);
    git_ok(root, &["config", "user.email", "t@example.com"]);
    git_ok(root, &["config", "user.name", "t"]);
    std::fs::write(
        root.join("go-gitsemver.yml"),
        "mode: Mainline\ntag-prefix: v\n",
    )
    .expect("write fixture go-gitsemver.yml");
    git_ok(root, &["add", "go-gitsemver.yml"]);
    git_ok(root, &["commit", "-q", "-m", "chore: initial"]);
    git_ok(root, &["tag", "v1.0.0"]);
    std::fs::write(root.join("file.txt"), "second\n").expect("write fixture file");
    git_ok(root, &["add", "file.txt"]);
    git_ok(root, &["commit", "-q", "-m", second_commit_message]);
}
