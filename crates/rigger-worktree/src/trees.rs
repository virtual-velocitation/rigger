//! The git implementation of the domain's [`History`], [`Trees`] and [`UnitTree`] interfaces, over
//! [`crate::worktree`].

use std::collections::HashSet;
use std::path::Path;

use rigger_domain::ledger::Kept;
use rigger_domain::run::part_accounts::count::FileLine;
use rigger_domain::run::part_accounts::Changed;
use rigger_domain::worktree::{
    CherryPickOutcome, CommitLine, DiffMode, Error, FileDiff, History, LandOutcome, MergeOutcome,
    StepError, Trees, UnitTree, UNIT_BRANCHES,
};

use crate::discover::{discover, Location};
use crate::worktree::{self, Worktree};

/// The trees git keeps, and the history it holds.
pub struct GitTrees;

impl History for GitTrees {
    fn head(&self, dir: &str) -> String {
        worktree::head_sha_of(dir)
    }

    fn current_branch(&self, dir: &str) -> Result<Option<String>, Error> {
        worktree::current_branch(dir)
    }

    fn branch_tip(&self, dir: &str, branch: &str) -> Result<Option<String>, Error> {
        worktree::ref_commit(dir, &format!("refs/heads/{branch}"))
    }

    fn in_history(&self, dir: &str, ancestor: &str, descendant: &str) -> Result<bool, Error> {
        worktree::in_history(dir, ancestor, descendant)
    }

    fn file_at(&self, dir: &str, commit: &str, path: &str) -> Option<Vec<u8>> {
        worktree::blob_at(dir, commit, path)
    }

    fn nothing(&self, dir: &str) -> String {
        worktree::empty_tree(dir)
    }

    fn same_tree(&self, dir: &str, a: &str, b: &str) -> Result<bool, Error> {
        worktree::same_tree(dir, a, b)
    }

    fn changed_between(&self, dir: &str, from: &str, to: &str) -> Result<HashSet<String>, Error> {
        worktree::changed_between(dir, from, to)
    }

    fn diff_names(&self, dir: &str, from: &str, mode: DiffMode) -> Result<Vec<String>, Error> {
        worktree::diff_names(dir, from, mode)
    }

    fn diff_files(&self, dir: &str, from: &str, to: &str) -> Result<Vec<FileDiff>, Error> {
        worktree::diff_files(dir, from, to)
    }

    fn commits_between(&self, dir: &str, from: &str, to: &str) -> Result<Vec<CommitLine>, Error> {
        worktree::commits_between(dir, from, to)
    }

    fn is_dirty(&self, dir: &str) -> Result<bool, Error> {
        worktree::path_is_dirty(dir)
    }

    fn uncommitted(&self, dir: &str) -> Result<Vec<String>, Error> {
        worktree::uncommitted_paths(dir)
    }

    fn tracked_changes(&self, dir: &str) -> Result<Vec<(String, String)>, Error> {
        worktree::tracked_changes(dir)
    }

    fn paths_changed_since(&self, dir: &str, commit: &str) -> Result<Vec<String>, Error> {
        worktree::paths_changed_since(dir, commit)
    }

    fn files_changed_since(&self, dir: &str, commit: &str) -> Result<Vec<String>, Error> {
        worktree::files_changed_since(dir, commit)
    }

    fn own_commits_refusals(&self, dir: &str, output: &str) -> Result<Vec<String>, Error> {
        worktree::own_commits_refusals(dir, output)
    }

    fn status(&self, dir: &str) -> String {
        worktree::tree_status(dir)
    }

    fn main_line<'r>(&'r self, repo: &'r str, tree: &'r str) -> Box<dyn FileLine + 'r> {
        Box::new(worktree::InTree { repo, tree })
    }
}

/// The path the scratch root of the project at `repo` is keyed on: the physical main checkout
/// (`Repository::main_root`) when `repo` is the top of a worktree, the main checkout's own or a
/// linked one, however spelled; `repo` as spelled when it lies in no repository (an empty `repo`
/// names none) or below the top of a worktree. Where [`discover`] fails, as when git refuses the
/// repository `repo` lies in, `Err` names `repo` and then that failure, whose text may hold git's
/// stderr on lines of its own.
pub fn scratch_key(repo: &str) -> Result<String, String> {
    match discover(Path::new(repo)) {
        Ok(Some(found)) if found.answer(Location::Prefix).is_empty() => {
            Ok(found.main_root().to_string_lossy().into_owned())
        }
        Ok(_) => Ok(repo.to_string()),
        Err(why) => Err(format!(
            "rigger: the scratch root of {repo} keys on that spelling, as git refuses it: {why}"
        )),
    }
}

impl Trees for GitTrees {
    fn scratch_root(&self, repo: &str, configured: &str, log: &dyn Fn(&str)) -> String {
        let key = match scratch_key(repo) {
            Ok(key) => key,
            // A repository that broke keys on the caller's spelling, as no repository does.
            Err(line) => {
                log(&line);
                repo.to_string()
            }
        };
        worktree::scratch_root_from_env(&key, configured)
    }

    fn create(
        &self,
        repo: &str,
        dir: &str,
        branch: &str,
        root: &str,
    ) -> Result<Box<dyn UnitTree>, Error> {
        Ok(Box::new(Worktree::create(repo, dir, branch, root)?))
    }

    fn discard(&self, repo: &str, dir: &str, branch: &str, root: &str) -> Result<(), Error> {
        Worktree::discard(repo, dir, branch, root)
    }

    fn reclaim(&self, repo: &str, branch: &str, root: &str) -> Result<Option<String>, Error> {
        worktree::reclaim_worktree_on_branch(repo, branch, root)
    }

    fn reclaim_gate_scratch(&self, dir: &str, root: &str) {
        worktree::reclaim_gate_scratch_sibling(dir, root);
    }

    fn unit_branches(&self, repo: &str) -> Result<Vec<String>, Error> {
        let branches = worktree::branches_under(repo, &[UNIT_BRANCHES])?;
        Ok(branches.into_iter().map(|(name, _)| name).collect())
    }

    fn create_branch(&self, repo: &str, branch: &str, at: &str) -> Result<(), Error> {
        Worktree::create_branch_at(repo, branch, at).map(drop)
    }

    fn delete_branch(&self, repo: &str, branch: &str) -> Result<(), Error> {
        Worktree::delete_branch(repo, branch)
    }

    fn revert_on_base(&self, repo: &str, commit: &str, message: &str) -> Result<String, Error> {
        Worktree::revert_on_base(repo, commit, message)
    }

    fn roll_back(&self, repo: &str, merge: &str, to: &str) -> Result<(), Error> {
        Worktree::reset_to(repo, merge, to)
    }

    fn set_aside(&self, repo: &str, held: &str) -> Result<(), Error> {
        worktree::set_held_aside(repo, held).map(drop)
    }

    fn reap_keeps(&self, repo: &str, landed: Option<&str>, keeps: &[Kept]) -> Result<(), Error> {
        match landed {
            Some(branch) => worktree::reap_keeps(repo, branch, keeps),
            None => worktree::drop_keeps(repo, keeps),
        }
    }

    fn reap_held(&self, repo: &str) -> Result<Vec<String>, Error> {
        worktree::reap_held_refs(repo, "HEAD")
    }
}

impl UnitTree for Worktree {
    fn dir(&self) -> &str {
        &self.dir
    }

    fn branch(&self) -> &str {
        &self.branch
    }

    fn ensure_present(&self) -> Result<(), Error> {
        self.ensure_present()
    }

    fn remove(&self) -> Result<(), Error> {
        self.remove()
    }

    fn reset_branch_to(&self, sha: &str) -> Result<(), Error> {
        self.reset_branch_to(sha)
    }

    fn restore_reviewed_sha(&self, sha: &str) -> Result<(), Error> {
        self.restore_reviewed_sha(sha)
    }

    fn commit_checkpoint(&self, message: &str) -> Result<String, StepError> {
        self.commit_checkpoint(message)
    }

    fn keep_tree_aside(&self, message: &str) -> Result<Option<Kept>, Error> {
        self.keep_tree_aside(message)
    }

    fn keep_lane_aside(&self, message: &str) -> Result<Option<Kept>, Error> {
        self.keep_lane_aside(message)
    }

    fn bring_back(&self, kept: &Kept) -> Result<bool, Error> {
        self.bring_back(kept)
    }

    fn fork_point(&self, to: &str) -> Result<String, Error> {
        self.fork_point(to)
    }

    fn changed_by(&self, to: &str) -> Result<HashSet<String>, Error> {
        self.changed_by(to)
    }

    fn changed_since_base(&self) -> Result<Vec<String>, Error> {
        self.changed_since_base()
    }

    fn committed_since_base(&self) -> Result<Vec<String>, Error> {
        self.committed_since_base()
    }

    fn left_changed(&self) -> Result<Vec<Changed>, Error> {
        self.left_changed()
    }

    fn commits_since_base(&self) -> Result<Vec<(String, Vec<String>)>, Error> {
        let shas = self.commits_since_base()?.into_iter();
        shas.map(|sha| self.files_touched_by_commit(&sha).map(|files| (sha, files)))
            .collect()
    }

    fn merge_in_progress(&self) -> bool {
        self.merge_in_progress()
    }

    fn merge_into_worktree(&self, message: &str) -> Result<MergeOutcome, StepError> {
        self.merge_into_worktree(message)
    }

    fn accept_incoming(&self, path: &str) -> Result<(), StepError> {
        self.accept_incoming(path)
    }

    fn land(&self) -> Result<LandOutcome, Error> {
        self.land()
    }

    fn pick_onto_run_branch(&self, shas: &[String]) -> Result<CherryPickOutcome, StepError> {
        self.cherry_pick_onto_run_branch(shas)
    }

    fn landed_as(&self, sha: &str, since: &str) -> Result<Option<String>, Error> {
        self.find_landed_by_patch_id(sha, since)
    }
}
