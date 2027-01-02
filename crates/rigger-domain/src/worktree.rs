//! What a use case asks of the repository a run works in and of its units' trees: the interfaces
//! [`History`], [`Trees`] and [`UnitTree`], the values they answer, the names their branches, trees and
//! scratch stand under, and whether a unit's latest spawn lets its tree be reclaimed. The error
//! values are plain data which `rigger-worktree`
//! re-exports under its historical `worktree::Error` and `worktree::StepError` paths. The agent
//! interface's `Error` has no conversion from either: a worktree result reaches a conductor error
//! only through the conductor's one git step, which halts on a step git did not answer and passes
//! a refusal the unit's own work caused on as the stage's failure.

use std::collections::HashSet;

use crate::eventstore::Event;
use crate::ledger::Kept;
use crate::run::part_accounts::count::FileLine;
use crate::run::part_accounts::Changed;
use crate::spawn::SpawnEvent;
use crate::spawn::REVIEW_TREE_PREFIX;

#[derive(Debug, thiserror::Error)]
#[error("worktree: {0}")]
pub struct Error(pub String);

/// How a CONTENT step failed: a git step whose refusal the unit's own work can cause - its
/// checkpoint commit, the merge of the run branch into its worktree and the acceptance of the run
/// branch's side of a conflicted path, a plan-stage landing's cherry-pick. Every other step is a
/// LIFECYCLE step, whose failure is a plain [`Error`], which converts into
/// [`StepError::Unanswered`].
#[derive(Debug, thiserror::Error)]
pub enum StepError {
    /// Git ran and refused the step (an exit status from 1 to 127: a hook's refusal, a merge
    /// refused over local changes, any error git returns rather than dies on), or rigger's own
    /// guard refused it before git ran (conflict-marker text a commit will not stage, a
    /// cherry-pick an earlier attempt left in progress): the stage's failure, as the unit's.
    #[error("worktree: {0}")]
    Refused(String),
    /// Git did not answer: it could not start, a signal ended it, or it died (an exit status of
    /// 128 or more: a lock, a corrupt object, a missing identity).
    #[error(transparent)]
    Unanswered(#[from] Error),
}

/// Which `git diff` range [`History::diff_names`] compares `from` against `HEAD` with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    /// The committed three-dot diff (`from...HEAD`), anchored on the merge-base of `from`
    /// and `HEAD` - the shared primitive [`UnitTree::changed_since_base`] calls with `from` =
    /// the run branch's CURRENT tip, and the one a resumed
    /// `RunCtx::integrate_and_emit` uses to recompute the SAME fact against an OLDER `from`
    /// (round 4, spec 88 criterion 1) - the tip a durably-recorded landing-intent named -
    /// when `changed_since_base` itself would see nothing: by the time that resume runs, the
    /// run branch has ALREADY fast-forward-absorbed everything this worktree has, so a fresh
    /// diff against its CURRENT tip is empty even though real, unrecorded work landed.
    ///
    /// Three-dot is the RIGHT choice there: `from` is a branch that may have DIVERGED (other
    /// units merged into it meanwhile), so anchoring on its merge-base with `HEAD` reports
    /// only changes new to THIS branch, never unrelated commits that landed on `from` in the
    /// meantime. Do not use it for a same-branch residue check - see [`DiffMode::Direct`].
    MergeBase,
    /// The direct two-dot diff (`from..HEAD`, NOT merge-base-anchored) - a straight
    /// tree-to-tree comparison of the two shas, regardless of whether either is an ancestor
    /// of the other. This is for naming residue on `from`'s OWN branch
    /// (`guard_review_round_tree`, spec 103 criterion 6): `from` there is `round_start_sha`, a
    /// sha this SAME worktree's tip already passed through, so the files that actually
    /// differ are whatever the current tree adds on top of it - even in the non-ancestor
    /// shape (a reviewer's own tooling force-pushing or amending the branch is exactly the
    /// protocol break this guard exists to catch), where a three-dot diff would instead
    /// anchor on their merge-base and pull in unrelated files that already differed at
    /// `from`, over-reporting the round's own residue
    /// (sdet-u103c6-committed-diff-names-triple-dot-non-ancestor).
    Direct,
}

/// One path a diff between two commits changed, as [`History::diff_files`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileDiff {
    /// The path after the change; the deleted path for a deletion.
    pub path: String,
    /// The path before a rename or copy.
    pub old_path: Option<String>,
    /// git's status letter for the change: `A`, `C`, `D`, `M`, `R` or `T`.
    pub status: char,
    /// The lines the change added and removed; none for a binary file.
    pub lines: Option<(u32, u32)>,
    /// The path's unified diff with three lines of context, from its `diff --git` header on.
    pub patch: String,
}

/// One commit, as [`History::commits_between`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitLine {
    /// The commit's abbreviated sha.
    pub sha: String,
    /// The commit message's subject line.
    pub subject: String,
}

/// What [`UnitTree::land`] did with the run branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandOutcome {
    /// The run branch fast-forwarded to the unit's branch: the unit is on the run branch.
    Landed,
    /// The run branch moved after the worktree merge, so a fast-forward was impossible; the
    /// repo is untouched. Merge the new tip into the worktree and land again.
    TipMoved,
    /// The fast-forward was refused because LOCAL content in the repo checkout - untracked,
    /// or a tracked file dirtied but never committed - sits at one of these paths and would
    /// be clobbered (spec 103, criterion 8: A REFUSED LANDING NAMES ITS PATHS). The repo is
    /// untouched, exactly like [`Self::TipMoved`]; unlike a genuine content conflict this
    /// never touches the unit's own branch either - the paths are sorted and deduplicated.
    /// The caller decides what the blocked local content means (operator debris to clear,
    /// or content some unit branch already carries, so nothing is actually lost).
    Blocked(Vec<String>),
}

/// The outcome of [`UnitTree::merge_into_worktree`] (spec 88, criterion 1 round 4, TABLE row
/// 1: "conflict detection"). This is the FRONT HALF of what a single pre-round-4 `integrate`
/// method used to do in one call - merging the run branch's tip into the unit's own worktree
/// and either leaving conflict markers or finishing with a committed, ready-to-land branch -
/// split out so the
/// caller (`integrate_and_emit`) can bracket the durable row-1 record around exactly this
/// mutation and the row-4 record around the separate [`UnitTree::land`] call, instead of both
/// rows sharing one opaque function call with no seam in between.
pub enum MergeOutcome {
    /// The merge (or an already-resolved worktree) is fully committed on the unit's OWN
    /// branch and ready to land via [`UnitTree::land`]. Empty for a true no-op stage (nothing
    /// to merge or land at all) - the caller must not call `land` in that case.
    Ready(String),
    /// The merge CONFLICTED: the sorted, deduplicated list of conflicting paths - the
    /// unmerged ones, or, once none is unmerged, the staged ones whose content still carries
    /// conflict-marker text the merge introduced - read directly from the worktree (never the
    /// event log) so a crash-resumed re-check of an already-in-progress merge answers
    /// identically without re-invoking `git merge` (which git would refuse).
    Conflict(Vec<String>),
}

/// The outcome of [`UnitTree::pick_onto_run_branch`] (spec 88, criterion 4 - PLAN
/// AMENDMENTS LAND): landing a `produces` stage's own commits, each touching its output alone,
/// onto the run branch, so the next plan-critique worktree (branched from the run branch) sees
/// them.
pub enum CherryPickOutcome {
    /// Every named commit applied cleanly, in order: the shas AS THEY LANDED on the run
    /// branch. Usually distinct new commit objects (cherry-pick mints a fresh committer
    /// timestamp), but NOT always - a cherry-pick onto its own original parent, applied
    /// within the same committer-timestamp second, reproduces the byte-identical commit
    /// object (same tree, parent, author, and now-matching committer), so the landed sha
    /// can equal the original. Either way this is what is actually reachable on the run
    /// branch right now - the caller records THIS, never the pre-landing sha it read from
    /// [`UnitTree::commits_since_base`].
    Picked(Vec<String>),
    /// The cherry-pick CONFLICTED partway through and the WHOLE sequence was ABORTED
    /// (git's cherry-pick sequencer unwinds every commit it had already applied this
    /// call), so the run branch is left EXACTLY as it was - the textual-conflict sibling
    /// of [`MergeOutcome::Conflict`]. Carries the conflict detail for the caller's
    /// remediation feedback.
    Conflict(String),
}

/// The namespace a unit's branch stands in: `rigger/u/<unit>`.
pub const UNIT_BRANCHES: &str = "rigger/u/";

/// What a speculation lane's tree dir and branch carry after their unit's ([`lane_name`]).
const LANE_SUFFIX: &str = "-spec";

/// The name speculation lane `lane` of a unit gives its tree dir or its branch, from the unit's
/// own (`rigger-wt-<unit>`, `rigger/u/<unit>`): lane 0 works the unit's own tree on the unit's
/// own branch, and every other lane `<name>-spec<lane>`, so no two lanes share either.
pub fn lane_name(unit_name: &str, lane: u32) -> String {
    if lane == 0 {
        unit_name.to_string()
    } else {
        format!("{unit_name}{LANE_SUFFIX}{lane}")
    }
}

/// The unit's own name inside a name [`lane_name`] gives a lane past 0, read over a tree dir's
/// name, its slug or a branch alike, or `None` for a name no such lane gives.
pub fn lane_unit(name: &str) -> Option<&str> {
    let (unit, lane) = name.rsplit_once(LANE_SUFFIX)?;
    let numbered = lane
        .parse::<u32>()
        .is_ok_and(|n| n > 0 && n.to_string() == lane);
    (numbered && !unit.is_empty()).then_some(unit)
}

/// The names a unit's tree or branch named `name` answers the sweeps' questions as (is it live,
/// does the workflow declare it, is a spawn of it in flight): its own, then, for a speculation
/// lane's ([`lane_unit`]), its unit's, since a lane works for its unit and its sessions are
/// recorded as the unit's. A run held with a lane's tree in place so finds the tree at its
/// release; a name that only looks like a lane's is still answered as its own first.
pub fn owner_names(name: &str) -> impl Iterator<Item = &str> {
    std::iter::once(name).chain(lane_unit(name))
}

/// The namespace a unit's kept tree stands in ([`UnitTree::keep_tree_aside`]): `rigger/kept/<unit>`.
pub const KEPT_REFS: &str = "rigger/kept/";

/// The namespace rigger moves a ref of a unit's into when that ref must make way and holds
/// commits HEAD lacks: `rigger/orphaned/<unit>-<12-char tip>` ([`orphaned_ref`]).
pub const ORPHANED_REFS: &str = "rigger/orphaned/";

/// The ref the tree of the unit whose branch is `branch` is kept on ([`UnitTree::keep_tree_aside`]):
/// `rigger/kept/<unit>` for `rigger/u/<unit>`. It stands outside the unit branches, so nothing that
/// reads or lands a unit's branch reads it.
pub fn kept_ref(branch: &str) -> String {
    let unit = branch.strip_prefix(UNIT_BRANCHES).unwrap_or(branch);
    format!("{KEPT_REFS}{unit}")
}

/// Whether `kept` holds the tree of the branch `branch` ([`UnitTree::keep_tree_aside`]): it was
/// kept under the branch's own kept ref ([`kept_ref`]), or stood aside from there.
pub fn is_keep_of(kept: &Kept, branch: &str) -> bool {
    let reference = kept_ref(branch);
    kept.reference == reference
        || kept.reference == orphaned_ref(held_unit(&reference), &kept.commit)
}

/// The name a ref of `unit`'s (its sanitized id) whose tip is `tip` stands under once rigger moves
/// it out of the way: `rigger/orphaned/<unit>-<12-char tip>`. Keyed on the tip, so a ref moved at
/// one tip never collides with one moved at another.
pub fn orphaned_ref(unit: &str, tip: &str) -> String {
    format!("{ORPHANED_REFS}{unit}-{}", &tip[..tip.len().min(12)])
}

/// The unit a held ref or a unit branch names: `<unit>` of `rigger/kept/<unit>` and of
/// `rigger/u/<unit>`.
pub fn held_unit(reference: &str) -> &str {
    [KEPT_REFS, UNIT_BRANCHES]
        .iter()
        .find_map(|namespace| reference.strip_prefix(namespace))
        .unwrap_or(reference)
}

/// The shared gate build cache's directory NAME directly under the scratch root (spec 77
/// Problem statement: the driver's own `CARGO_TARGET_DIR`, observed at up to 39G) - the
/// ambient/inherited target any gate build with no per-unit `target_dir` override
/// ([`unit_cache_sibling`](crate::spawn::unit_cache_sibling)'s `None` case) builds into. Named ONCE here so `rigger reset
/// --build-cache` (spec 77 criterion 5), the run-teardown reap
/// ([`shared_build_cache_guard_path`]'s sibling authority) and every
/// shared-lock-holding gate build resolve the identical spelling - never a second,
/// independently-typed literal that could drift.
pub const SHARED_BUILD_CACHE_NAME: &str = "cargo-target";

/// The guard file's path (spec 77 criterion 5, BOUNDED SHARED CACHE): a SIBLING of the
/// shared build cache dir under `scratch_root` - BESIDE it, never inside it, so the guard
/// survives the very rename `rigger reset --build-cache`'s reclaim performs on the cache
/// itself (three rounds of a prior, now-superseded design proved an in-cache lock cannot
/// close this class of race: flock is advisory to lock-takers and never gates unlink, so a
/// lock file that lives inside the directory being renamed/deleted is no protection at
/// all). This is the ONE naming authority both halves of the exclusion protocol resolve
/// through: the exclusive, non-blocking attempt `rigger reset --build-cache` makes, and the
/// shared hold every rigger-launched shared-cache build takes for its whole cargo
/// invocation - so they can never disagree about which file guards which cache.
pub fn shared_build_cache_guard_path(scratch_root: &str) -> String {
    format!("{scratch_root}/{SHARED_BUILD_CACHE_NAME}.lock")
}

/// The gate store fence's scratch sibling for a STANDALONE REVIEW worktree at
/// `worktree_dir` (spec 70 criterion 3, widened - u4 round 2 fix for
/// `adv-u3c70-store-fence-half-wired-review-worktree-call-site-unfenced`): a review
/// worktree (`rigger-review-<stage>-<attempt>`) owns no per-unit build cache to key off
/// (unlike [`unit_cache_sibling`](crate::spawn::unit_cache_sibling)'s unit-worktree case, which `gate::ExecRunner::run`
/// already fences via its non-empty `target_dir`), yet `run_fan_out_stage`'s EXHAUSTIVE
/// gate pass (conductor.rs) still runs real store-opening couriers inside one. This is a
/// direct sibling of the worktree itself - `{worktree_dir}{gate::STORE_FENCE_SUFFIX}` -
/// the same naming shape as the unit-worktree fence sibling, just not routed through a
/// build cache that does not exist for this kind. Returns None for anything that is not a
/// review worktree (a unit worktree - already fenced above - or the empty worktree-less
/// path), which owns no fence sibling here.
pub fn review_fence_sibling(worktree_dir: &str) -> Option<String> {
    let path = std::path::Path::new(worktree_dir);
    let name = path.file_name()?.to_str()?;
    if !name.starts_with(REVIEW_TREE_PREFIX) {
        return None;
    }
    Some(format!("{worktree_dir}{}", crate::gate::STORE_FENCE_SUFFIX))
}

/// How the subject of a commit ends by which rigger takes the landing at `commit` back off a run's branch.
pub fn takes_back(commit: &str) -> String {
    format!("(revert {commit})")
}

/// What a use case reads of a repository, through a directory in it: the run's checkout or a
/// unit's tree.
pub trait History: Sync {
    /// The commit `dir` stands at; empty where it holds none or cannot be read.
    fn head(&self, dir: &str) -> String;

    /// The branch `dir` has checked out; none where it stands on no branch.
    fn current_branch(&self, dir: &str) -> Result<Option<String>, Error>;

    /// The commit `branch` holds; none where there is no such branch.
    fn branch_tip(&self, dir: &str, branch: &str) -> Result<Option<String>, Error>;

    /// Whether `descendant`'s history holds the commit `ancestor`; an error where that cannot be
    /// told.
    fn in_history(&self, dir: &str, ancestor: &str, descendant: &str) -> Result<bool, Error>;

    /// Whether `branch` holds a commit `dir` does not stand on.
    fn branch_has_work(&self, dir: &str, branch: &str) -> Result<bool, Error> {
        match self.branch_tip(dir, branch)? {
            Some(tip) => Ok(!self.in_history(dir, &tip, "HEAD")?),
            None => Ok(false),
        }
    }

    /// What stands at `path` in `commit`; none where nothing does, or where it cannot be read.
    fn file_at(&self, dir: &str, commit: &str, path: &str) -> Option<Vec<u8>>;

    /// The name of the state that holds no file, to compare another with.
    fn nothing(&self, dir: &str) -> String;

    /// Whether `a` and `b` hold the same files.
    fn same_tree(&self, dir: &str, a: &str, b: &str) -> Result<bool, Error>;

    /// The paths at which `from` and `to` differ, a renamed file at both its paths.
    fn changed_between(&self, dir: &str, from: &str, to: &str) -> Result<HashSet<String>, Error>;

    /// The paths at which what `dir` stands at differs from `from`, as `mode` compares them.
    fn diff_names(&self, dir: &str, from: &str, mode: DiffMode) -> Result<Vec<String>, Error>;

    /// Each file changed from `from` to `to`.
    fn diff_files(&self, dir: &str, from: &str, to: &str) -> Result<Vec<FileDiff>, Error>;

    /// The commits `to` holds and `from` does not, oldest first.
    fn commits_between(&self, dir: &str, from: &str, to: &str) -> Result<Vec<CommitLine>, Error>;

    /// Whether `dir` holds work no commit records; an error where that cannot be told.
    fn is_dirty(&self, dir: &str) -> Result<bool, Error>;

    /// The paths of `dir` that hold work no commit records, a directory no commit knows as one path.
    fn uncommitted(&self, dir: &str) -> Result<Vec<String>, Error>;

    /// The changes no commit records to files one does, each its two-character status and its path.
    fn tracked_changes(&self, dir: &str) -> Result<Vec<(String, String)>, Error>;

    /// Every path of `dir` changed since `commit`, recorded or not, a directory no commit knows as
    /// one path.
    fn paths_changed_since(&self, dir: &str, commit: &str) -> Result<Vec<String>, Error>;

    /// [`Self::paths_changed_since`], each file by itself.
    fn files_changed_since(&self, dir: &str, commit: &str) -> Result<Vec<String>, Error>;

    /// Why `dir`'s own commits cannot land as they stand, where work under `output` is in none.
    fn own_commits_refusals(&self, dir: &str, output: &str) -> Result<Vec<String>, Error>;

    /// What a person is told of the state `dir` is in.
    fn status(&self, dir: &str) -> String;

    /// The checkout at `repo`'s main line as a writer in `tree` asks it, with what was renamed in
    /// that tree, or in the checkout where `tree` is empty.
    fn main_line<'r>(&'r self, repo: &'r str, tree: &'r str) -> Box<dyn FileLine + 'r>;
}

/// The trees and branches of the repository at `repo` that a run makes, keeps and takes away. Each
/// `root` is the scratch root its caller resolved, outside which nothing is removed.
pub trait Trees: History {
    /// The directory every tree and every scratch of a run over `repo` stands in, `configured` being
    /// what the workflow declares; what hinders finding it is said to `log`.
    fn scratch_root(&self, repo: &str, configured: &str, log: &dyn Fn(&str)) -> String;

    /// The tree at `dir` on `branch`, made where it is not there.
    fn create(
        &self,
        repo: &str,
        dir: &str,
        branch: &str,
        root: &str,
    ) -> Result<Box<dyn UnitTree>, Error>;

    /// Take away the tree at `dir` and its `branch`, whatever they hold.
    fn discard(&self, repo: &str, dir: &str, branch: &str, root: &str) -> Result<(), Error>;

    /// Take away the tree `branch` is checked out in and its scratch; answers where it stood, none
    /// where there was none.
    fn reclaim(&self, repo: &str, branch: &str, root: &str) -> Result<Option<String>, Error>;

    /// Take away the gate scratch of the tree at `dir`.
    fn reclaim_gate_scratch(&self, dir: &str, root: &str);

    /// Every branch under [`UNIT_BRANCHES`], sorted.
    fn unit_branches(&self, repo: &str) -> Result<Vec<String>, Error>;

    /// Make `branch` at the commit or branch `at`.
    fn create_branch(&self, repo: &str, branch: &str, at: &str) -> Result<(), Error>;

    /// Take `branch` away, where it is there.
    fn delete_branch(&self, repo: &str, branch: &str) -> Result<(), Error>;

    /// Take back what `commit` did by a commit of its own on the branch `repo` has checked out, and
    /// answer that commit.
    fn revert_on_base(&self, repo: &str, commit: &str, message: &str) -> Result<String, Error>;

    /// Move the branch `repo` has checked out back from `merge`, its tip, to `to`.
    fn roll_back(&self, repo: &str, merge: &str, to: &str) -> Result<(), Error>;

    /// Move what `held` holds, a [`kept_ref`] or a lane's branch, out of the way, to where only a
    /// person or [`Self::reap_held`] removes it. Nothing is done where `held` is not there.
    fn set_aside(&self, repo: &str, held: &str) -> Result<(), Error>;

    /// Take away the keeps `keeps` names, and with a `landed` branch its own [`kept_ref`]; what one
    /// holds that no keep names is set aside first.
    fn reap_keeps(&self, repo: &str, landed: Option<&str>, keeps: &[Kept]) -> Result<(), Error>;

    /// Take away every ref held aside whose work the commit `repo` stands at holds; answers their
    /// names.
    fn reap_held(&self, repo: &str) -> Result<Vec<String>, Error>;
}

/// One unit's tree and the branch it works on.
pub trait UnitTree: Send + Sync {
    /// Where the tree stands.
    fn dir(&self) -> &str;

    /// The branch it works on.
    fn branch(&self) -> &str;

    /// Make the tree again where it is gone.
    fn ensure_present(&self) -> Result<(), Error>;

    /// Take the tree and its scratch away; its branch stays.
    fn remove(&self) -> Result<(), Error>;

    /// Move the branch to `sha` and the tracked files with it.
    fn reset_branch_to(&self, sha: &str) -> Result<(), Error>;

    /// [`Self::reset_branch_to`], with every file no commit knows taken away.
    fn restore_reviewed_sha(&self, sha: &str) -> Result<(), Error>;

    /// Commit everything the tree holds as `message`, and answer the commit; empty where there was
    /// nothing to commit.
    fn commit_checkpoint(&self, message: &str) -> Result<String, StepError>;

    /// Keep the tree as it stands off its branch, and answer where; none where its branch holds it
    /// all.
    fn keep_tree_aside(&self, message: &str) -> Result<Option<Kept>, Error>;

    /// [`Self::keep_tree_aside`] for a lane, whose branch goes with its tree: its commits are kept
    /// too.
    fn keep_lane_aside(&self, message: &str) -> Result<Option<Kept>, Error>;

    /// Bring what `kept` holds back into the tree, uncommitted; answers whether the keep was still
    /// there.
    fn bring_back(&self, kept: &Kept) -> Result<bool, Error>;

    /// Where the history of `to` left the run's branch.
    fn fork_point(&self, to: &str) -> Result<String, Error>;

    /// Every path the unit changed by the commit `to` of its branch, from where that left the run's
    /// branch: a file it deleted among them, a renamed one at both its paths.
    fn changed_by(&self, to: &str) -> Result<HashSet<String>, Error>;

    /// Every path the unit changed since it left the run's branch, committed or not.
    fn changed_since_base(&self) -> Result<Vec<String>, Error>;

    /// The paths its commits changed since it left the run's branch.
    fn committed_since_base(&self) -> Result<Vec<String>, Error>;

    /// Each file it changed and left there, and whether it was there before.
    fn left_changed(&self) -> Result<Vec<Changed>, Error>;

    /// The commits it made since it left the run's branch, oldest first, each with the paths it
    /// touched.
    fn commits_since_base(&self) -> Result<Vec<(String, Vec<String>)>, Error>;

    /// Whether a merge was begun in the tree and not finished.
    fn merge_in_progress(&self) -> bool;

    /// Merge the run's branch into the tree.
    fn merge_into_worktree(&self, message: &str) -> Result<MergeOutcome, StepError>;

    /// Settle the conflict at `path` with the run branch's side.
    fn accept_incoming(&self, path: &str) -> Result<(), StepError>;

    /// Move the run's branch forward to the unit's.
    fn land(&self) -> Result<LandOutcome, Error>;

    /// Put the commits `shas` onto the run's branch, all of them or none.
    fn pick_onto_run_branch(&self, shas: &[String]) -> Result<CherryPickOutcome, StepError>;

    /// The commit after `since` that made the change `sha` made on the run's branch.
    fn landed_as(&self, sha: &str, since: &str) -> Result<Option<String>, Error>;
}

/// The spec-83 (criterion 1) worktree-fence verdict for one unit's LATEST requested spawn:
/// whether the unit's worktree may be reclaimed by the branch GC this pass runs, and the evidence
/// a log line can name so a vanished (or spared) worktree is attributable from the log
/// afterward.
///
/// A FENCE, not a replacement: a caller consults this only for a unit its OWN liveness
/// signal (the ledger's terminal read) already reads as terminal - this closes the gap where
/// that signal races ahead of a straggler spawn still working the SAME unit (a slower confirmatory
/// review lens after the deciding verdict already integrated the unit - spec 83's `u81c1`
/// observation), not a parallel or overriding notion of "unit in flight".
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpawnFence {
    /// No spawn has EVER been requested for this unit - the fence has nothing to add; the
    /// caller's own liveness signal decides alone.
    NoSpawn,
    /// The unit's LATEST requested spawn has no recorded result - keep the worktree live
    /// regardless of the caller's own terminal read. A MISSING liveness marker is never
    /// reapable evidence on its own (spec 83 Design): both "no marker yet" and "a fresh
    /// marker" land here, since only a RECORDED RESULT (a real one, or the liveness fault its
    /// host records for a silent session) ever moves a spawn out of this arm.
    InFlight { spawn: String },
    /// The unit's LATEST requested spawn's result is recorded at event `position` `at` -
    /// eligible for reclaim. `hung` names whether that result is the liveness fault its host
    /// recorded ([`crate::spawn::SpawnResult::is_liveness_fault`]) rather
    /// than a worker- or courier-reported outcome, for a more specific evidence line.
    Terminal {
        spawn: String,
        at: crate::eventstore::Position,
        hung: bool,
    },
}

impl SpawnFence {
    /// Whether this verdict permits a worktree to be reclaimed this sweep: every arm does
    /// except [`SpawnFence::InFlight`] - `NoSpawn` has nothing to fence on, so the caller's
    /// own (pre-spec-83) signal governs alone, exactly as it did before this fence existed.
    pub fn permits_reclaim(&self) -> bool {
        !matches!(self, SpawnFence::InFlight { .. })
    }

    /// The human-readable evidence line named in a sweep's log output for `unit`, so a
    /// worktree's vanish (or its being spared) is attributable from the log after the fact.
    pub fn evidence(&self, unit: &str) -> String {
        match self {
            SpawnFence::NoSpawn => format!("unit {unit:?}: no spawn ever recorded for it"),
            SpawnFence::InFlight { spawn } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} is in flight (no recorded result yet)"
                )
            }
            SpawnFence::Terminal {
                spawn,
                at,
                hung: false,
            } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} terminal (result recorded at position {at})"
                )
            }
            SpawnFence::Terminal {
                spawn,
                at,
                hung: true,
            } => {
                format!(
                    "unit {unit:?}: latest spawn {spawn:?} hung past its max_wall_clock \
                     (its liveness fault was recorded at position {at})"
                )
            }
        }
    }
}

/// Classify `unit`'s LATEST requested spawn (spec 83, criterion 1): the one whose liveness
/// governs whether a worktree candidate the caller already reads as terminal may actually be
/// reclaimed. "Latest" is by REQUEST ORDER in `events` (the last
/// [`crate::spawn::TYPE_SPAWN_REQUESTED`] whose [`crate::spawn::SpawnRequest::unit`] matches) -
/// a unit accumulates one spawn per role per attempt (implementer, reviewer, adversary, ...),
/// and it is the most recently dispatched one that can still be working while an earlier one
/// already answered.
///
/// `events` should already be scoped to the run the caller cares about (e.g.
/// [`crate::run::current_run`]) - an unscoped slice risks matching a PRIOR run's
/// identically-named unit's already-resolved spawn as "the latest", which would wrongly
/// permit a reclaim this fence exists to prevent. Reuses [`crate::spawn::recorded`] /
/// [`crate::spawn::latest_result_event`] (the SAME spawn-request/result authority every other
/// liveness reader folds) rather than re-deriving a second notion of "answered".
pub fn spawn_fence(events: &[Event], unit: &str) -> SpawnFence {
    let mut latest: Option<crate::spawn::SpawnRequest> = None;
    for e in events {
        if e.type_ == crate::spawn::TYPE_SPAWN_REQUESTED {
            if let Ok(req) = crate::spawn::SpawnRequest::from_event(e) {
                if req.unit == unit {
                    latest = Some(req);
                }
            }
        }
    }
    let Some(req) = latest else {
        return SpawnFence::NoSpawn;
    };
    match crate::spawn::latest_result_event(events, &req.id) {
        // The latest result event for this id, at the position it sits at - the one later-wins
        // pick `result_of` reads too.
        Ok(Some(event)) => SpawnFence::Terminal {
            spawn: req.id,
            at: event.position,
            hung: crate::spawn::SpawnResult::from_event(event).is_ok_and(|r| r.is_liveness_fault()),
        },
        // A malformed result body degrades identically to "no result yet" - the same
        // conservative direction `result_of`'s own callers already take on decode failure.
        _ => SpawnFence::InFlight { spawn: req.id },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::{SpawnRequest, SpawnResult};
    use crate::test_support::{positioned, test_request};

    /// A request of `unit` for `role` at `attempt`.
    fn request(unit: &str, role: &str, attempt: u32) -> SpawnRequest {
        test_request(unit, unit, role, attempt, "task")
    }

    /// The event `of` is recorded as.
    fn event(of: &impl SpawnEvent) -> Event {
        of.to_event().unwrap()
    }

    #[test]
    fn spawn_fence_is_no_spawn_when_the_unit_has_never_requested_one() {
        assert_eq!(spawn_fence(&[], "ghost-unit"), SpawnFence::NoSpawn);
        assert!(SpawnFence::NoSpawn.permits_reclaim());
    }

    #[test]
    fn spawn_fence_is_in_flight_when_the_latest_spawn_has_no_recorded_result() {
        let req = request("u1", "implementer", 0);
        let fence = spawn_fence(&positioned(vec![event(&req)]), "u1");
        assert_eq!(
            fence,
            SpawnFence::InFlight {
                spawn: req.id.clone()
            }
        );
        assert!(
            !fence.permits_reclaim(),
            "an in-flight latest spawn must NOT permit a reclaim"
        );
        assert!(fence.evidence("u1").contains(&req.id));
    }

    #[test]
    fn spawn_fence_is_terminal_at_the_results_position_once_a_real_result_lands() {
        let req = request("u2", "implementer", 0);
        let fence = spawn_fence(
            &positioned(vec![event(&req), event(&SpawnResult::ok(&req.id, "done"))]),
            "u2",
        );
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: 2,
                hung: false,
            }
        );
        assert!(fence.permits_reclaim());
        let ev = fence.evidence("u2");
        assert!(ev.contains(&req.id) && ev.contains('2'));
    }

    #[test]
    fn spawn_fence_is_terminal_at_the_position_of_its_spawns_latest_result() {
        let req = request("u5", "implementer", 0);
        let real = SpawnResult::ok(&req.id, "done");
        let fault = SpawnResult::liveness_fault(&req.id, "stale marker", "infra");
        // (case, the log, the position in it of the result the fence reads as the one that ended
        // the spawn)
        let rows: [(&str, Vec<Event>, u64); 2] = [
            // A decoy AFTER the real result reuses the SAME id in a DIFFERENT event type (a
            // re-parked `SpawnRequested`, unrealistic in production but constructible directly
            // on the log) - its JSON body still decodes successfully as a `SpawnResult` (both
            // share the `id` field, and `SpawnResult`'s other fields all default), so the pick
            // must match on TYPE *and* id, or the wrong-typed decoy's LATER position (or no
            // position at all) would leak into the evidence instead of the real result's.
            (
                "a later request reusing the id is no result",
                vec![event(&req), event(&real), event(&req)],
                2,
            ),
            (
                "a real result recorded after a liveness fault supersedes it, hang and position",
                vec![event(&req), event(&fault), event(&real)],
                3,
            ),
        ];
        for (case, events, at) in rows {
            assert_eq!(
                spawn_fence(&positioned(events), "u5"),
                SpawnFence::Terminal {
                    spawn: req.id.clone(),
                    at,
                    hung: false,
                },
                "{case}"
            );
        }
    }

    #[test]
    fn spawn_fence_names_a_liveness_fault_result_as_hung() {
        let mut req = request("u3", "implementer", 0);
        req.max_wall_clock = Some(60);
        let fault = SpawnResult::liveness_fault(&req.id, "stale marker", "infra");
        let fence = spawn_fence(&positioned(vec![event(&req), event(&fault)]), "u3");
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: 2,
                hung: true,
            }
        );
        assert!(
            fence.permits_reclaim(),
            "a hung latest spawn IS reclaimable"
        );
        assert!(fence.evidence("u3").contains("hung"));
    }

    #[test]
    fn spawn_fence_tracks_only_the_units_latest_spawn_across_roles_and_attempts() {
        // Two roles for the SAME unit: the implementer already answered (attempt 0), but the
        // review-tier spawn requested AFTER it (attempt 1, a distinct role) has not - the
        // fence must follow the LATEST request, not the first one, keeping the worktree live.
        let first = request("u4", "implementer", 0);
        let answer = SpawnResult::ok(&first.id, "done");
        let review = request("u4", "adversary", 1);
        assert_eq!(
            spawn_fence(
                &positioned(vec![event(&first), event(&answer), event(&review)]),
                "u4"
            ),
            SpawnFence::InFlight {
                spawn: review.id.clone()
            },
            "the LATEST spawn (the still-unanswered review) governs, not the answered implementer"
        );
    }

    #[test]
    fn spawn_fence_scoped_out_of_a_prior_run_never_sees_its_resolved_spawn() {
        // A prior run's unit shared the same slug and its spawn is long resolved; an
        // UNSCOPED read would wrongly see it as terminal. Scoping to the current run (as
        // the conductor's branch GC does) must show `NoSpawn` instead - the current run
        // never requested anything for this unit.
        let prior = request("reused-slug", "implementer", 0);
        let mut events = vec![event(&prior), event(&SpawnResult::ok(&prior.id, "done"))];
        events.push(Event::new(
            crate::run::TYPE_RUN_STARTED,
            br#"{"run":"r2","criteria":["c"]}"#.to_vec(),
        ));
        let events = positioned(events);
        let scoped = crate::run::current_run(&events);
        assert_eq!(spawn_fence(&scoped, "reused-slug"), SpawnFence::NoSpawn);
    }

    #[test]
    fn shared_build_cache_guard_path_is_a_sibling_lock_file_of_the_cache_dir() {
        // spec 77 criterion 5 (BOUNDED SHARED CACHE): the guard lives BESIDE the cache
        // (never inside it), named from the SAME `SHARED_BUILD_CACHE_NAME` constant every
        // reader of this cache uses - so `rigger reset --build-cache`'s exclusive attempt
        // and every gate build's shared hold can never disagree about which file guards
        // which cache, and the rename this reclaim performs on the cache itself can never
        // touch (or invalidate) the guard.
        assert_eq!(
            shared_build_cache_guard_path("/scratch"),
            "/scratch/cargo-target.lock"
        );
        assert!(shared_build_cache_guard_path("/scratch")
            .ends_with(&format!("{SHARED_BUILD_CACHE_NAME}.lock")));
    }

    /// A keep is of the branch it was kept for, on that branch's own kept ref and set aside from it
    /// alike, and of no other lane of the unit's.
    #[test]
    fn a_keep_is_of_the_one_branch_it_was_kept_for() {
        let (tip, other) = ("a".repeat(40), "b".repeat(40));
        let branch = "rigger/u/u1";
        let lane = lane_name(branch, 1);
        let rows = [
            (kept_ref(branch), true, false),
            (kept_ref(&lane), false, true),
            (orphaned_ref("u1", &tip), true, false),
            (orphaned_ref("u1-spec1", &tip), false, true),
            (orphaned_ref("u1-spec1", &other), false, false),
        ];
        for (reference, of_branch, of_lane) in rows {
            let kept = Kept {
                reference: reference.clone(),
                commit: tip.clone(),
            };
            assert_eq!(
                (is_keep_of(&kept, branch), is_keep_of(&kept, &lane)),
                (of_branch, of_lane),
                "{reference}"
            );
        }
    }
}
