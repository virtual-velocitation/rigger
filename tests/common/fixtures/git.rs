//! Git fixtures: throwaway repositories and the git commands a suite runs against them.

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The variables that make git read neither the machine's global nor its system configuration.
/// Git reads `/dev/null` as an empty file on every OS, Windows included.
pub const NO_MACHINE_GIT_CONFIG: [(&str, &str); 2] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
];

/// The fixed committer identity a fixture commit carries on a machine with no global git
/// identity (a CI runner), passed through the environment so no repository config is written.
const FIXTURE_IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "t"),
    ("GIT_AUTHOR_EMAIL", "t@e"),
    ("GIT_COMMITTER_NAME", "t"),
    ("GIT_COMMITTER_EMAIL", "t@e"),
];

/// `git init` a repository at `path` with a committer identity and one empty commit, so a base
/// ref like `HEAD` resolves.
pub fn init_repo(path: impl AsRef<Path>) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "t@example.com"],
        &["config", "user.name", "t"],
        &["commit", "--allow-empty", "-q", "-m", "init"],
    ] {
        git_ok(path.as_ref(), args);
    }
}

/// A throwaway directory holding an [`init_repo`] repository - its own git repo with one empty
/// commit, so a base ref like `HEAD` resolves and a real unit worktree can branch from it.
pub fn temp_git_project_with_commit() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create a throwaway git project");
    init_repo(dir.path());
    dir
}

/// Give the repository at `root` (which must hold a commit) the remote `origin`, a bare
/// repository made at the empty directory `bare`, holding `root`'s `HEAD` as its `main`, and
/// fetch it: `origin/main` is then a remote-tracking branch at that commit, one git sets as the
/// upstream of a branch cut from it unless told not to.
pub fn add_origin_main(root: &Path, bare: &Path) {
    git_ok(bare, &["init", "-q", "--bare"]);
    git_ok(root, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git_ok(root, &["push", "-q", "origin", "HEAD:refs/heads/main"]);
    git_ok(root, &["fetch", "-q", "origin"]);
}

/// The physical spelling of `path` (`std::fs::canonicalize`), as repository discovery answers
/// the top of a worktree: the key a scratch root over the top of a temporary repository is
/// keyed on.
pub fn physical(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    std::fs::canonicalize(path)
        .unwrap_or_else(|e| panic!("canonicalize {}: {e}", path.display()))
        .to_string_lossy()
        .into_owned()
}

/// A git-LINKED worktree of `root` (which must hold a commit) added at `at`, its parent created
/// first: `at`.
pub fn linked_worktree(root: &Path, at: PathBuf) -> PathBuf {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    git_ok(root, &["worktree", "add", "-q", at.to_str().unwrap()]);
    at
}

/// A `git -C <dir> <args...>` command, not yet run, that reads no configuration of the machine's
/// ([`NO_MACHINE_GIT_CONFIG`]).
fn git_command(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(args)
        .envs(NO_MACHINE_GIT_CONFIG);
    cmd
}

/// The output of `command` (a `git <args...>`), panicking only when git cannot be spawned.
fn output_of(mut command: Command, args: &[&str]) -> Output {
    command
        .output()
        .unwrap_or_else(|e| panic!("spawn git {args:?}: {e}"))
}

/// `out` (the output of `git <args...>`), asserting it succeeded - naming its stderr when not.
fn succeeded(out: Output, args: &[&str]) -> Output {
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

/// `out`'s stdout, lossily decoded and trimmed.
pub fn trimmed_stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Run `git -C <dir> <args...>`, returning its output whatever its exit status.
pub fn run_git(dir: impl AsRef<Path>, args: &[&str]) -> Output {
    output_of(git_command(dir.as_ref(), args), args)
}

/// Run `git -C <dir> <args...>`, asserting it succeeds (naming its stderr when it does not),
/// and return its output.
pub fn git_ok(dir: impl AsRef<Path>, args: &[&str]) -> Output {
    succeeded(run_git(dir, args), args)
}

/// [`git_ok`] under the fixed [`FIXTURE_IDENTITY`], for a command that creates a commit
/// (`commit`, `commit-tree`, ...) on a machine that may have no identity configured.
pub fn git_ok_with_identity(dir: impl AsRef<Path>, args: &[&str]) -> Output {
    let mut command = git_command(dir.as_ref(), args);
    command.envs(FIXTURE_IDENTITY);
    succeeded(output_of(command, args), args)
}

/// The trimmed stdout of a `git -C <dir> <args...>` that must succeed.
pub fn git_out(dir: impl AsRef<Path>, args: &[&str]) -> String {
    trimmed_stdout(&git_ok(dir, args))
}

/// The trimmed stdout of `git -C <dir> <args...>` when it succeeds with a non-empty answer, or
/// `None` - for a read-only query whose absence is itself the answer (an unborn branch, a ref
/// that does not exist).
pub fn git_answer(dir: impl AsRef<Path>, args: &[&str]) -> Option<String> {
    let out = run_git(dir, args);
    out.status
        .success()
        .then(|| trimmed_stdout(&out))
        .filter(|s| !s.is_empty())
}

/// The repository directory `git rev-parse --git-dir` answers under `dir` ([`git_answer`]), or
/// `None` when `dir` is outside any repository.
pub fn git_dir(dir: impl AsRef<Path>) -> Option<String> {
    git_answer(dir, &["rev-parse", "--git-dir"])
}

/// Assert, as a test's premise, that `dir` is outside any repository: [`git_dir`] answers `None`.
pub fn assert_outside_any_repository(dir: impl AsRef<Path>) {
    assert_eq!(git_dir(dir), None, "the tree is outside any repository");
}

/// The object id git computes for the file at `path` under `dir` (`git hash-object`), the file
/// also written to the repository's object database as a loose object when `write`.
pub fn git_hash_object(dir: impl AsRef<Path>, path: &str, write: bool) -> String {
    let flag: &[&str] = if write { &["-w"] } else { &[] };
    git_out(dir, &[&["hash-object"], flag, &[path]].concat())
}

/// Stage everything in the repository at `dir` and commit it, even when nothing changed, so its
/// head holds the tree the worktree does: the tree the code store describes.
pub fn commit_tree(dir: impl AsRef<Path>) {
    git_ok(dir.as_ref(), &["add", "-A"]);
    git_ok_with_identity(
        dir.as_ref(),
        &["commit", "-q", "--allow-empty", "-m", "tree"],
    );
}

/// Stage everything in the repository at `dir` and commit it as `msg`, asserting both succeed.
pub fn git_commit_all(dir: impl AsRef<Path>, msg: &str) {
    for args in [&["add", "-A"][..], &["commit", "-q", "-m", msg]] {
        git_ok(dir.as_ref(), args);
    }
}

/// Leave a missing but locked worktree registered at `dir`, as a worktree on a removable volume
/// unplugged mid-run is left: the worktree at `dir` - or, when `dir` holds none, one added there
/// detached at HEAD of the repository holding `repo` - is locked, then deleted off disk. Nothing
/// sits at the path for a clear to remove, no prune clears the registration, and git refuses to
/// add a worktree there. Whether the plant took.
pub fn strand_worktree_at(repo: impl AsRef<Path>, dir: &str) -> bool {
    let locked = if Path::new(dir).is_dir() {
        run_git(dir, &["worktree", "lock", dir])
    } else {
        run_git(
            repo,
            &["worktree", "add", "--lock", "--detach", dir, "HEAD"],
        )
    };
    locked.status.success() && std::fs::remove_dir_all(dir).is_ok()
}

/// Install a `pre-commit` hook in the repository at `repo_path` that refuses every commit.
pub fn install_refusing_hook(repo_path: impl AsRef<Path>) {
    let hooks = repo_path.as_ref().join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-commit");
    std::fs::write(&hook, "#!/bin/sh\necho 'hook: refusing' >&2\nexit 1\n").unwrap();
    // Unix only: Windows files have no execute bit.
    #[cfg(unix)]
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// `git -C <dir> commit -q -m <message>` stamped with a fixed, deliberately old author and
/// committer date instead of the wall-clock "now" - so a later cherry-pick of the commit (which
/// stamps its own "now") can never reproduce a byte-identical commit object - asserting it
/// succeeds.
pub fn commit_at_fixed_date(dir: impl AsRef<Path>, message: &str) -> Output {
    git_ok_long_ago(dir, &["commit", "-q", "-m", message])
}

/// [`git_ok`] made at that fixed, old date: what git writes of the time, a commit's dates and a
/// branch's log of its moves alike, says it was then.
pub fn git_ok_long_ago(dir: impl AsRef<Path>, args: &[&str]) -> Output {
    git_ok_at(dir, "2000-01-01T00:00:00", args)
}

/// [`git_ok`] made at `date`, in any form git reads one.
pub fn git_ok_at(dir: impl AsRef<Path>, date: &str, args: &[&str]) -> Output {
    let mut command = git_command(dir.as_ref(), args);
    command
        .env("GIT_AUTHOR_DATE", date)
        .env("GIT_COMMITTER_DATE", date);
    succeeded(output_of(command, args), args)
}

/// `git init -q` at `root` - a repository with no commit, for a test that only needs `root` to
/// sit inside a git work tree.
pub fn git_init_quiet(root: &Path) {
    run_git(root, &["init", "-q"]);
}

/// The directory the loose object `id` goes in, in the repository at `root`: the objects
/// directory's entry named by the id's first two hex digits.
pub fn loose_object_directory(root: &Path, id: &str) -> std::path::PathBuf {
    root.join(".git").join("objects").join(&id[..2])
}

/// The object file of the loose object `id` in the repository at `root`, in its
/// [`loose_object_directory`], made writable so a test can cut or corrupt it (git writes object
/// files read-only).
pub fn loose_object(root: &Path, id: &str) -> std::path::PathBuf {
    let path = loose_object_directory(root, id).join(&id[2..]);
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    // Windows has no mode bits: there the file's read-only flag is cleared.
    #[cfg(unix)]
    permissions.set_mode(0o644);
    #[cfg(not(unix))]
    permissions.set_readonly(false);
    std::fs::set_permissions(&path, permissions).unwrap();
    path
}

/// The definitions a run reads from its item's tree, relative to a project root.
const DEFINITIONS: [&str; 3] = [
    ".rigger/workflow.yml",
    ".rigger/agents",
    ".rigger/instructions",
];

/// Commit the [`DEFINITIONS`] of the repository at `root` (which must hold a commit, else it
/// panics), so an item cut from its `HEAD` holds them: each one `root` holds or its index tracks
/// is staged, ignored files and removals included, and they are committed alone, leaving every
/// other path as it is. Nothing is committed when they hold no change.
pub fn commit_definitions(root: impl AsRef<Path>) {
    let root = root.as_ref();
    let head = git_answer(root, &["rev-parse", "--verify", "-q", "HEAD"]);
    assert!(head.is_some(), "{} holds no commit", root.display());
    let listed = |path: &str| !git_out(root, &["ls-files", "--", path]).is_empty();
    let staged: Vec<&str> = DEFINITIONS
        .into_iter()
        .filter(|path| root.join(path).exists() || listed(path))
        .collect();
    // `git add` or `git commit` handed no path would take the whole tree, hence the two guards.
    if !staged.is_empty() {
        git_ok(root, &[&["add", "-f", "-A", "--"][..], &staged].concat());
    }
    // A commit refuses a path git holds nothing under (an empty directory).
    let held: Vec<&str> = DEFINITIONS
        .into_iter()
        .filter(|path| listed(path) || git_answer(root, &["ls-tree", "HEAD", "--", path]).is_some())
        .collect();
    let diff = [&["diff", "--cached", "--quiet", "--"][..], &held].concat();
    if held.is_empty() || run_git(root, &diff).status.success() {
        return;
    }
    let commit = [&["commit", "-q", "-m", "definitions", "--"][..], &held].concat();
    git_ok_with_identity(root, &commit);
}
