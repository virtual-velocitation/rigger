//! A git checkout's text listing, read from outside its crate: `GitTreeSource::text_files` over a
//! repository `discover` finds, as the composition root opens one.

use crate::common;
use common::fixtures::{
    assert_outside_any_repository, git_commit_all, git_ok, init_repo, run_git, write_text,
};
use rigger_domain::code_view::TreeSource;
use rigger_worktree_git::discover::discover;
use rigger_worktree_git::tree_source::GitTreeSource;
use std::path::{Path, PathBuf};

/// GIVEN a checkout mid-merge with a conflicted file, a checkout holding untracked files under
/// `.rigger/`, or a directory in no git repository, WHEN its text listing is read, THEN the
/// conflicted file, which the index names once per stage, is listed once; of the untracked
/// `.rigger/` files only `.rigger/workflow.yml`, the one hidden path always in scope, is listed;
/// and the directory outside any repository fails naming itself.
#[test]
fn a_checkout_lists_each_file_once_and_an_untracked_hidden_file_only_when_in_scope() {
    struct Row {
        name: &'static str,
        /// Readies the repository at `repo`, a git repository with one empty commit.
        ready: fn(&Path),
        /// The directory listed, readied in the temp directory holding `repo`.
        worktree: fn(&Path) -> PathBuf,
        /// The files listed, or the tail of the error after the listed directory's path.
        listed: Result<&'static [&'static str], &'static str>,
    }
    let rows = [
        Row {
            name: "a checkout whose merge left a file conflicted in all three stages",
            ready: |repo| {
                write_text(repo, "f.txt", "base\n");
                git_commit_all(repo, "base");
                git_ok(repo, &["checkout", "-q", "-b", "other"]);
                write_text(repo, "f.txt", "theirs\n");
                git_commit_all(repo, "theirs");
                git_ok(repo, &["checkout", "-q", "-"]);
                write_text(repo, "f.txt", "ours\n");
                git_commit_all(repo, "ours");
                let merge = run_git(repo, &["merge", "-q", "other"]);
                assert!(!merge.status.success(), "the merge conflicts");
                let stages = run_git(repo, &["ls-files", "--cached", "-z"]).stdout;
                assert_eq!(
                    stages, b"f.txt\0f.txt\0f.txt\0",
                    "the index names f.txt per stage"
                );
            },
            worktree: |dir| dir.join("repo"),
            listed: Ok(&["f.txt"]),
        },
        Row {
            name: "a checkout holding the workflow and another file under .rigger, untracked",
            ready: |repo| {
                write_text(repo, ".rigger/workflow.yml", "stages: []\n");
                write_text(repo, ".rigger/other.yml", "x: 1\n");
            },
            worktree: |dir| dir.join("repo"),
            listed: Ok(&[".rigger/workflow.yml"]),
        },
        Row {
            name: "a directory in no git repository",
            ready: |_| {},
            worktree: |dir| {
                let outside = dir.join("outside");
                std::fs::create_dir(&outside).unwrap();
                assert_outside_any_repository(&outside);
                outside
            },
            listed: Err(" is in no git repository"),
        },
    ];
    for row in rows {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        init_repo(&repo);
        (row.ready)(&repo);
        let worktree = (row.worktree)(dir.path());
        let checkout = discover(&repo).unwrap().expect("the repository is found");
        let listed = GitTreeSource::new(checkout).text_files(&worktree);
        let expected = row
            .listed
            .map(|files| files.iter().map(|f| f.to_string()).collect::<Vec<_>>())
            .map_err(|tail| format!("{}{tail}", worktree.display()));
        assert_eq!(listed, expected, "{}", row.name);
    }
}
