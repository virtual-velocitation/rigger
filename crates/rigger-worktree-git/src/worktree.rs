//! Isolate a unit of work in a throwaway git worktree branched from HEAD, so
//! parallel units cannot conflict on the filesystem while the event stream stays
//! the shared decision channel. Integrate commits the agent's changes and merges
//! the branch into the base; the work lands.

use crate::config::RIGGER_DIR;
use crate::eventstore::Event;
use crate::spawn::SpawnEvent;

pub use rigger_domain::worktree::{Error, StepError};

use rigger_domain::ledger::{names_an_item, REVIEW_BRANCHES};
use rigger_domain::reply::{escaped_list, normalize_ws};
use rigger_domain::run::landing::{landed_pieces, Brought, PieceWork};
use rigger_domain::run::part_accounts::count::{FileLine, Reached};
use rigger_domain::run::part_accounts::{Changed, MainLine, Named, Renames, Touched};
use rigger_domain::run::{current_run_base, current_run_base_tip};

/// Which `git diff` range [`Worktree::diff_names`] compares `from` against `HEAD` with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiffMode {
    /// The committed three-dot diff (`from...HEAD`), anchored on the merge-base of `from`
    /// and `HEAD` - the shared primitive [`Worktree::changed_since_base`] calls with `from` =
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

/// One path a diff between two commits changed, as [`Worktree::diff_files`] reads it.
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

/// One commit, as [`Worktree::commits_between`] reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommitLine {
    /// The commit's abbreviated sha.
    pub sha: String,
    /// The commit message's subject line.
    pub subject: String,
}

/// An isolated git worktree for one unit of work.
pub struct Worktree {
    pub dir: String,
    pub branch: String,
    repo: String,
    /// The scratch root [`Self::create`]'s caller independently resolved `dir` under
    /// (spec 79 round-2 fix, `arch-u79c1-reap-dir-before-removal-self-authorizes` /
    /// `sdet-u79c1-authorized-root-tautology`, both UPHELD): carried on the instance so
    /// [`Self::ensure_present`]'s and [`Self::remove`]'s later reap-before-removal calls
    /// reuse the SAME caller-supplied authority `create` was given, rather than
    /// re-deriving one from `dir`'s own filesystem position (`dir.parent()` trivially
    /// contains `dir` after canonicalization, which made the prior shape's containment
    /// check an unconditional pass - see [`reap_dir_before_removal`]'s doc comment).
    /// Empty for a caller with no such root to supply (e.g. a test scaffold that never
    /// exercises the reap boundary), in which case every reap this instance drives is a
    /// no-op, exactly as if no root had ever authorized it.
    authorized_root: String,
    /// Serializes [`Self::ensure_present`]'s call into [`Self::create`]'s mutation path
    /// (spec 64 criterion 3, round 5: adv-u3c3r4-concurrent-lens-ensure-present-races-
    /// worktree-create, sdet-u3c3r4-concurrent-lenses-race-ensure-present-on-the-same-
    /// worktree, both UPHELD). The review tier's lens fan-out shares ONE `&Worktree`
    /// across N real OS threads (`run_review_agents_concurrently`), and each calls
    /// `ensure_present` independently before its own spawn - `create`'s own doc comment
    /// above states its `git worktree add`/adopt path does not support concurrent
    /// callers. This lock is per-WORKTREE (not per-run), so it serializes only concurrent
    /// re-asserts of THIS SAME instance - it never adds contention across different units
    /// racing in `run_wave`; that WIDER admin-directory race is `repo_admin_lock`'s
    /// (per-repository, spec 103 criterion 4), a separate lock this instance-scoped one
    /// composes with rather than duplicates. `()` payload: only mutual exclusion is needed.
    reassert_mu: std::sync::Mutex<()>,
}

/// How a start stands a run's branch up ([`Worktree::planned_run_branch_setup`]), so its caller
/// can gate a refusal on it and tell the operator when the branch stands somewhere OTHER than the
/// base they asked for (a silent divergence otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunBranchSetup {
    /// The branch already exists: it is reused where it stands and NEVER reset, so the units
    /// earlier starts integrated onto it are preserved. `base` is NOT consulted - once the branch
    /// exists, its own history is the run's anchor, and re-anchoring it would discard integrated
    /// work.
    Reused,
    /// The branch does not exist and the requested base resolves: it is cut from that base.
    CreatedFromBase,
    /// The branch does not exist AND the requested base does not resolve: it is cut from the
    /// current HEAD instead. Isolation still holds (units branch off the run's branch, not the
    /// operator's), but the anchor is HEAD, not the base the caller asked for.
    CreatedFromHead,
}

/// What [`Worktree::land`] did with the run branch.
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

/// The namespace a unit's kept tree stands in ([`Worktree::keep_tree_aside`]): `rigger/kept/<unit>`.
pub const KEPT_REFS: &str = "rigger/kept/";

/// The namespace rigger moves a ref of a unit's into when that ref must make way and holds
/// commits HEAD lacks: `rigger/orphaned/<unit>-<12-char tip>` ([`orphaned_ref`]).
pub const ORPHANED_REFS: &str = "rigger/orphaned/";

/// The file name, in a tree's git directory, of the index [`Worktree::keep_tree_aside`] stages
/// through.
const KEPT_INDEX: &str = "rigger-kept-index";

/// A tree kept aside ([`Worktree::keep_tree_aside`]): the ref that holds it, short form
/// ([`kept_ref`]), and its commit, the one type the unit's record carries.
pub use rigger_domain::ledger::Kept;

/// The outcome of [`Worktree::merge_into_worktree`] (spec 88, criterion 1 round 4, TABLE row
/// 1: "conflict detection"). This is the FRONT HALF of what a single pre-round-4 `integrate`
/// method used to do in one call - merging the run branch's tip into the unit's own worktree
/// and either leaving conflict markers or finishing with a committed, ready-to-land branch -
/// split out so the
/// caller (`integrate_and_emit`) can bracket the durable row-1 record around exactly this
/// mutation and the row-4 record around the separate [`Worktree::land`] call, instead of both
/// rows sharing one opaque function call with no seam in between.
pub enum MergeOutcome {
    /// The merge (or an already-resolved worktree) is fully committed on the unit's OWN
    /// branch and ready to land via [`Worktree::land`]. Empty for a true no-op stage (nothing
    /// to merge or land at all) - the caller must not call `land` in that case.
    Ready(String),
    /// The merge CONFLICTED: the sorted, deduplicated list of conflicting paths - the
    /// unmerged ones, or, once none is unmerged, the staged ones whose content still carries
    /// conflict-marker text the merge introduced - read directly from the worktree (never the
    /// event log) so a crash-resumed re-check of an already-in-progress merge answers
    /// identically without re-invoking `git merge` (which git would refuse).
    Conflict(Vec<String>),
}

/// Where [`conflict_markers_present`] reads a path's content.
#[derive(Clone, Copy)]
enum ScanAt<'a> {
    /// The worktree copy, staged or not, of a tracked file or an untracked one `git add -A`
    /// would stage; an ignored file is never read. `untracked` is what git's status names
    /// untracked, a file by its path and a directory it lists whole by its path and a `/`: a
    /// start or end line alone in a file there is content, never a marker line.
    Worktree { untracked: &'a [String] },
    /// The index: what the next `git commit` takes.
    Index,
    /// The tree of a commit, named by any revision git resolves.
    Commit(&'a str),
}

/// The outcome of [`Worktree::cherry_pick_onto_run_branch`] (spec 88, criterion 4 - PLAN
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
    /// [`Self::commits_since_base`].
    Picked(Vec<String>),
    /// The cherry-pick CONFLICTED partway through and the WHOLE sequence was ABORTED
    /// (git's cherry-pick sequencer unwinds every commit it had already applied this
    /// call), so the run branch is left EXACTLY as it was - the textual-conflict sibling
    /// of [`MergeOutcome::Conflict`]. Carries the conflict detail for the caller's
    /// remediation feedback.
    Conflict(String),
}

impl Worktree {
    /// Add a worktree at dir (which must not already exist), on `branch`.
    ///
    /// The branch is a unit's DURABLE checkpoint (resume-continuity): it survives
    /// process death and worktree removal, so the same deterministic branch name is
    /// reused across runs and the unit's committed work persists. This handles BOTH
    /// cases:
    /// - the branch does NOT exist yet: create it off the repo's current HEAD (a
    ///   fresh unit, the historical behavior);
    /// - the branch ALREADY exists with prior commits: check it out into the fresh
    ///   `dir`, REUSING the work a prior window committed - never throwing it away.
    ///
    /// The worktree DIR is transient (it can live in a temp dir and be recreated);
    /// the BRANCH is the checkpoint. A branch that already exists cannot be
    /// `worktree add -b`'d (git refuses to clobber a ref), so we detect it and check
    /// it out instead. A read deciding whether `dir` is cleared - whether the branch exists, where
    /// it is checked out, whether that worktree is there, whether a tree at `dir` is registered
    /// ([`registered_at`]) - that cannot be answered is this call's error, and nothing at `dir`, and
    /// no registration, is cleared on it.
    ///
    /// `authorized_root` is the scratch root the CALLER independently resolved `dir`
    /// under (the same value [`crate::worktree::scratch_root_from_env`] or an
    /// equivalent caller-side authority already produced to build `dir` itself) - spec
    /// 79 round-2 fix. It gates the self-heal reap below via [`reap_dir_before_removal`]
    /// and is carried on the returned instance for [`Self::ensure_present`] and
    /// [`Self::remove`] to reuse later; it is NEVER re-derived here from `dir`'s own
    /// filesystem position (`dir.parent()` trivially contains `dir`, which is exactly
    /// the tautological self-authorization this fix removes). Pass `""` when the
    /// caller has no such root (the reap becomes a no-op, matching the
    /// best-effort/never-fails contract every other reap call site already has).
    pub fn create(
        repo: &str,
        dir: &str,
        branch: &str,
        authorized_root: &str,
    ) -> Result<Self, Error> {
        // Serialize this WHOLE call - heal scan through the `git worktree add` below -
        // against every other in-process admin-directory mutation this process makes for
        // the SAME repository (spec 103 criterion 4, widened at the checkin seam: see
        // `repo_admin_lock`'s doc comment for the race this closes and what it does not).
        {
            let repo_lock = repo_admin_lock(repo);
            let _repo_guard = repo_lock.lock().unwrap();
            // SELF-HEAL before any `git worktree add` (spec 51): a lifecycle killed mid
            // `git worktree remove` can leave a corrupt admin entry (a zero-length `commondir`)
            // that makes EVERY add below hard-fail; prune the provably-corrupt entry first so
            // one crashed lifecycle can never permanently wedge the run. A healthy metadata dir
            // is a no-op, and a healthy registered worktree is never touched.
            heal_corrupt_worktree_admin(repo, &mut |line| {
                rigger_process::whole_line::say(format_args!("{line}"))
            });
            // Read fail-closed: both arms below may clear what sits at `dir`, so a read git
            // cannot answer stops here, never reads as "no branch", and a tree at `dir` is
            // adopted or cleared only on a plain answer of whether it is registered there
            // ([`registered_at`]).
            let present = branch_present(repo, branch)?;
            let registered = registered_at(repo, dir, branch, authorized_root)?;
            if present {
                // FAST PATH - adoption by PATH LOOKUP (Gap 12, spec 06). The dir is now
                // DETERMINISTIC (derived from the unit id / stage+attempt, no per-process
                // uuid), so a resume - or a step that SUPERSEDES a prior one that died -
                // derives the SAME `dir` for this branch. If that dir already IS this branch's
                // worktree, adopt it directly - a check on the dir's own HEAD, with no
                // `git worktree list` porcelain parse and no re-`add` (which git refuses for a
                // branch already checked out). (This handles sequential resume/supersede, not
                // a true create-race for the SAME branch name: two INDEPENDENT `Worktree::create`
                // calls that both see one particular branch absent still race the underlying
                // `git worktree add -b` for THAT branch - rigger never asks two units to create
                // the same branch concurrently, so that shape is not a first-class case. The
                // WIDER admin-directory race - two units' own DIFFERENT worktrees within one
                // `run_wave`, whose heal scans and adds could interleave and corrupt each
                // other's admin entries - is now closed in-process by `repo_admin_lock` above
                // (spec 103 criterion 4); it does not cover a second SEPARATE process adding
                // worktrees against this same repository, which only the `locked`/grace-period
                // guards in `admin_entry_state` defend against.
                // [`Self::ensure_present`]'s OWN repeat calls on the SAME instance are a
                // different shape - N threads that already share one `&Worktree` - and that one
                // IS serialized, by `reassert_mu`.)
                if registered && worktree_on_branch(dir, branch)? {
                    return Ok(Worktree {
                        dir: dir.to_string(),
                        branch: branch.to_string(),
                        repo: repo.to_string(),
                        authorized_root: authorized_root.to_string(),
                        reassert_mu: std::sync::Mutex::new(()),
                    });
                }
                // FALLBACK - adopt-or-prune, for a branch still checked out in a PRIOR
                // process's registration (a killed or superseded `rigger run`) at another path
                // under the work root, or at a path whose dir was deleted out from under git.
                // ADOPT the surviving tree, and prune-then-recreate when its dir is gone. A
                // branch checked out anywhere else - a person's tree on a handed-back unit, the
                // main checkout, a tree git marks locked or prunable - is not the run's: it is
                // an error naming where ([`registration_on`]), so the run holds and nothing
                // there is reaped, cleared or adopted. The read decides the prune and the clear
                // below, so it is read fail-closed.
                match registration_on(repo, branch, authorized_root)? {
                    OnBranch::Under(existing) => {
                        return Ok(Worktree {
                            dir: existing,
                            branch: branch.to_string(),
                            repo: repo.to_string(),
                            authorized_root: authorized_root.to_string(),
                            reassert_mu: std::sync::Mutex::new(()),
                        });
                    }
                    OnBranch::Gone(_) => {
                        prune_gone(repo, authorized_root)?;
                    }
                    OnBranch::Nowhere => {}
                }
                // ADOPT A TREE LEFT OFF ITS BRANCH. With the branch checked out nowhere, a
                // worktree still registered at `dir` is the unit's own tree whose HEAD was moved
                // off the branch (a detach, a rebase stopped mid-way, a switch to another
                // branch), and it can hold work the branch does not, committed there or not.
                // Clearing it to re-add the branch would discard that work without a word, so it
                // is adopted as it stands: every commit in it is refused ([`commit_refusal`])
                // until its HEAD is back on the branch, and that refusal is what the unit's next
                // attempt is told.
                if registered {
                    return Ok(Worktree {
                        dir: dir.to_string(),
                        branch: branch.to_string(),
                        repo: repo.to_string(),
                        authorized_root: authorized_root.to_string(),
                        reassert_mu: std::sync::Mutex::new(()),
                    });
                }
                // CLEAR A LEFTOVER AT THE DETERMINISTIC DIR before re-adding. The path carries
                // no per-process part, so anything left at it would make the `add` below fail
                // (`already exists`) on every resume that derives the same path. `registered`
                // answered a plain no, so no tree git registers is there: what is there is a
                // plain directory, or a tree whose registration git's prune or the heal removed.
                // A `git worktree add` cut off leaves its entry locked, and a `git worktree
                // remove` cut off after it deleted the tree's link leaves it prunable;
                // [`registered_at`] refuses both, so the run holds naming git's own commands that
                // recover that path ([`marked_entry`]), and nothing git still registers is
                // cleared here. Only the dir is cleared, never the branch, whose committed work
                // is checked out afresh.
                clear_leftover_at(repo, dir, authorized_root)?;
                // Reuse the existing branch's committed work: check it out into the fresh
                // worktree dir, no `-b` (which would refuse, the ref already exists).
                git(repo, &["worktree", "add", dir, branch])?;
            } else {
                // With the branch gone, a tree still registered at `dir` is no leftover of it:
                // it was moved off the branch before the branch was deleted (an adoption deletes
                // the branch it moves aside), and it can hold work nothing else does, committed
                // there or not. Nothing there is cleared or adopted, and the error names it.
                if registered {
                    return Err(Error(format!(
                        "a worktree is registered at {dir}, the path of branch {branch}, which \
                         does not exist: nothing there is cleared or adopted"
                    )));
                }
                // The same wedge with the branch gone too (a branch reclaim deleted both): no
                // worktree of this branch can sit at `dir`, so whatever does is a leftover.
                clear_leftover_at(repo, dir, authorized_root)?;
                git(repo, &["worktree", "add", "-b", branch, dir, "HEAD"])?;
            }
        }
        // The admin directory is written; the refresh writes only the new worktree's own index,
        // so it runs outside the repository's admin lock and a wave's creates never queue on it.
        refresh_checked_out_index(dir)?;
        Ok(Worktree {
            dir: dir.to_string(),
            branch: branch.to_string(),
            repo: repo.to_string(),
            authorized_root: authorized_root.to_string(),
            reassert_mu: std::sync::Mutex::new(()),
        })
    }

    /// Re-assert THIS worktree exists on its branch, at the tip [`Self::create`] would
    /// hand out, right now (ensure-on-park, spec 64 criterion 3: defense in depth).
    ///
    /// `stage_worktree` (the conductor's caller) already guarantees the worktree exists
    /// exactly ONCE, at the top of a unit's `run_stage` call - but that single call can
    /// go on to reach a LATER spawn point (the review tier, after the gates run - real
    /// wall-clock time) in the SAME process. An out-of-band actor that deletes the
    /// worktree in that window - the historical fault this whole spec closes: an agent
    /// finding its assigned worktree gone at spawn - would otherwise hand the next spawn
    /// a `dir` string whose directory no longer exists. Calling this again immediately
    /// before every such LATER spawn closes that window with the SAME deterministic
    /// adopt-or-create machinery `stage_worktree`'s first call already uses, so it never
    /// deviates behavior for the common case: a worktree that is still exactly where it
    /// was left is the FAST `worktree_on_branch` path-lookup inside [`Self::create`], a
    /// cheap no-op.
    ///
    /// Never mutates the branch tip or discards commits - `Self::create`'s adopt path
    /// checks out the branch's CURRENT head exactly as it is; this only guarantees the
    /// DIR is present and checked out.
    ///
    /// Concurrent-caller safe (spec 64 criterion 3, round 5), UNLIKE a bare `Self::create`
    /// call: the review tier's lens fan-out shares ONE `&Worktree` across N real OS
    /// threads (`run_review_agents_concurrently`), each calling this independently right
    /// before its own spawn - so two threads can both find the dir gone at once. `reassert_
    /// mu` serializes this instance's calls into `Self::create`'s mutation path, so at most
    /// one thread actually runs `git worktree add`/adopt at a time; the rest either take
    /// the cheap no-op fast path once the winner has restored it, or (rare: the winner's
    /// OWN restore was itself raced out from under it) retry. Per-INSTANCE, not global - it
    /// never adds contention across a DIFFERENT unit's worktree.
    pub fn ensure_present(&self) -> Result<(), Error> {
        let _lock = self.reassert_mu.lock().unwrap();
        Worktree::create(&self.repo, &self.dir, &self.branch, &self.authorized_root)?;
        Ok(())
    }

    /// Whether the unit's branch has at least one commit beyond the base the run is
    /// integrating into - i.e. the branch carries committed work to REUSE on resume.
    /// A branch that exists but never advanced past the base (`git worktree add -b`
    /// then nothing committed), or no such branch, carries nothing and is treated as no prior
    /// work. Read fail-closed: a read git cannot answer is an error, never a no, since a no
    /// sends the unit back to implement over the work it holds.
    pub fn branch_has_work(repo: &str, branch: &str) -> Result<bool, Error> {
        if !branch_present(repo, branch)? {
            return Ok(false);
        }
        let base = git(repo, &["rev-parse", "HEAD"])?.trim().to_string();
        if branch_tip(repo, branch)? == base {
            return Ok(false);
        }
        // The branch carries work iff it has commits the base does not: a non-empty
        // `base..branch` range.
        let range = format!("{base}..refs/heads/{branch}");
        let count = git(repo, &["rev-list", "--count", &range])?;
        Ok(!matches!(count.trim(), "0" | ""))
    }

    /// Delete the unit's branch ref. Called ONLY after a successful integrate has
    /// merged the branch into the base - the checkpoint has served its purpose and
    /// the merged work lives in the base. An INTERRUPTED unit's branch is NEVER
    /// deleted (that is the whole point of the durable checkpoint), so this is not
    /// part of `remove`, which only tears down the transient dir.
    pub fn delete_branch(repo: &str, branch: &str) -> Result<(), Error> {
        if branch_exists(repo, branch) {
            git(repo, &["branch", "-D", branch])?;
        }
        Ok(())
    }

    /// Create a NEW branch ref `new_branch` pointing at `at_branch` (spec 88, ADOPTION
    /// KEYS ON THE CRITERION): a `git branch --no-track <new_branch> <at_branch>`, so
    /// `at_branch` itself is left completely untouched - a new ref, never a rename, so
    /// the prior unit's own branch name stays resolvable - and the new branch has no upstream:
    /// git would otherwise make a remote-tracking `at_branch` (a run's item cut from
    /// `origin/main`) the upstream a bare push of the new branch follows. `at_branch` is any git
    /// revision, not necessarily a branch name: since round 4 the conductor passes the
    /// exact sha it already read via [`branch_tip`] and recorded as durable provenance
    /// (rather than the moving branch name a second time), so the new ref lands on
    /// EXACTLY the commit the provenance record names even if the source branch moved
    /// in between. This is how the conductor seeds a FRESH unit's durable branch from a
    /// prior (differently-named) run's still un-integrated unit that served the same
    /// criterion: once this ref exists, [`Self::create`]'s ordinary adopt-by-path-lookup
    /// machinery reuses it exactly as it reuses this unit's own prior work on any other
    /// resume.
    ///
    /// Returns the new branch's tip sha (== `at_branch` resolved at the moment of
    /// creation - identical to the input when the caller already passed a sha). The
    /// caller is responsible for confirming `new_branch` does not already exist
    /// ([`branch_exists`]) - `git branch` refuses to clobber an existing ref, so a
    /// caller that races this against an already-started unit fails loudly rather than
    /// silently re-pointing a durable checkpoint.
    pub fn create_branch_at(
        repo: &str,
        new_branch: &str,
        at_branch: &str,
    ) -> Result<String, Error> {
        git(repo, &["branch", "--no-track", new_branch, at_branch])?;
        Ok(git(repo, &["rev-parse", new_branch])?.trim().to_string())
    }

    /// REVERT `commit` on the run branch checked out in `repo` (spec 12, unit 4): apply the
    /// inverse of the commit's diff and record it as a NEW commit carrying `message` (the
    /// compensation provenance) - never a history rewrite, so the reverse gear is evented and
    /// auditable exactly like the forward [`Self::merge_into_worktree`] merge. Returns the
    /// revert commit's sha.
    ///
    /// A merge `commit` is a unit that integrated after its base moved: its second parent is
    /// the prior run tip [`Self::merge_into_worktree`] merged in, so the revert takes back the
    /// commit's diff from that parent, the unit's own change, and keeps the work that landed
    /// beside it.
    ///
    /// A `--no-commit` revert then an explicit commit lets `message` name the compensation
    /// (git's own revert subject would only echo the reverted commit's subject). A revert
    /// that CONFLICTS is aborted so the run branch is left unchanged and the error surfaces -
    /// the compensation then fails loudly rather than landing a half-reverted tree. A revert
    /// that yields NO change (the commit's effect is already gone) commits nothing and
    /// returns the current HEAD, whatever else the checkout holds, so it is safely idempotent
    /// at the git layer too.
    pub fn revert_on_base(repo: &str, commit: &str, message: &str) -> Result<String, Error> {
        let merge = run_git(
            repo,
            &["rev-parse", "--verify", "-q", &format!("{commit}^2")],
        );
        let mainline: &[&str] = if merge.is_ok() { &["-m", "2"] } else { &[] };
        // Reverse-apply the commit's diff to the index/worktree WITHOUT committing, so the
        // compensation message records the rollback instead of git's default "Revert ...".
        let revert = [&["revert", "--no-commit"][..], mainline, &[commit]].concat();
        if let Err(out) = run_git(repo, &revert) {
            // A conflicting revert leaves partial changes staged; abort so the run branch is
            // untouched and the failure is not silently half-applied.
            let _ = run_git(repo, &["revert", "--abort"]);
            return Err(step_failed(format!("revert {commit}"), out));
        }
        // Rigger's own compensation-revert commit (d-checkin-rigger-own-commits-bypass-
        // hooks): the same class as the merge-into-worktree bookkeeping commits above -
        // machine provenance of a rollback, not a commit an agent or a person means to
        // make, so it bypasses hooks too.
        match run_git(repo, &["commit", "--no-edit", "--no-verify", "-m", message]) {
            Ok(_) => {}
            // The commit's effect was already absent, so there is nothing to revert: leave
            // HEAD where it is (idempotent), never an error.
            Err(_) if nothing_to_commit(repo) => {}
            Err(out) => return Err(step_failed(format!("commit revert of {commit}"), out)),
        }
        Ok(git(repo, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Reset the run branch checked out in `repo` from `merge` back to `sha` (spec 12, unit 5):
    /// used to UNDO a merge whose POST-MERGE re-gate went RED, so the broken merged tree never
    /// lands, or whose re-gate an outage kept from judging it before the run was held. Unlike
    /// [`Self::revert_on_base`] (which reverses an ALREADY-integrated commit as a new, evented
    /// commit - unit 4), this removes a merge that was NEVER recorded with an `UnitIntegrated`:
    /// nothing in the log ever claimed it landed, so discarding it is not a history rewrite of
    /// recorded work, it is aborting a failed integration attempt. The caller holds the integrate
    /// lock, so no concurrent integration observes the reset, and a following remediation
    /// re-attempt re-merges against this same restored tip. An empty `sha` (no resolvable
    /// pre-merge tip) is a no-op rather than an error.
    ///
    /// A compare-and-swap: the branch's tip must still be `merge`, so a commit made on top of
    /// it after the landing is never dropped, and any other tip refuses, naming the commits
    /// the merge does not hold. `repo` is the operator's checkout, so the reset keeps its
    /// uncommitted edits: one to a file the merge changed refuses the reset, naming the merge,
    /// those paths and the recovery. A refusal leaves the branch and the edits as they were.
    pub fn reset_to(repo: &str, merge: &str, sha: &str) -> Result<(), Error> {
        if sha.is_empty() {
            return Ok(());
        }
        let tip = git(repo, &["rev-parse", "HEAD"])?.trim().to_string();
        if tip != merge {
            let after = git(repo, &["log", "--format=%h %s", &format!("{merge}..{tip}")])?;
            return Err(Error(format!(
                "refusing to roll back merge {merge} to {sha}: the run branch's tip is {tip}, \
                 and the reset would drop the commits after the merge: {}. Move them off the \
                 run branch so its tip is the merge again, then run `rigger release`",
                after.lines().collect::<Vec<_>>().join("; ")
            )));
        }
        let Err(refused) = git(repo, &["reset", "--keep", sha]) else {
            return Ok(());
        };
        let merged = git(repo, &["diff", "--name-only", "-z", sha, merge])?;
        let blocking: Vec<String> = uncommitted_paths(repo)?
            .into_iter()
            .filter(|p| merged.split('\0').any(|m| m == p))
            .collect();
        if blocking.is_empty() {
            return Err(refused);
        }
        Err(Error(format!(
            "rolling back merge {merge} to {sha} was refused: the checkout holds uncommitted \
             edits to {}, which the merge changed. Stash them (`git stash`), run `rigger \
             release` to finish the rollback, then `git stash pop`; never commit them on the \
             run branch, since a commit on top of the merge stops the rollback ({})",
            blocking.join(", "),
            refused.0.trim()
        )))
    }

    /// Reset THIS worktree's branch HARD to `sha`, discarding only what [`Self::integrate`]
    /// itself added since `sha` - never a unit's genuinely reviewed prior work (spec 88,
    /// criterion 1: a real merge CONFLICT is resolved in place and never reaches this call at
    /// all; the unit's approved rounds stay exactly as they are). The caller passes the
    /// worktree's OWN tip from immediately before its `integrate` call, so this undoes exactly
    /// that call's abandoned merge attempt: a POST-MERGE re-gate going RED (spec 12, unit 5 -
    /// the merge was clean but semantically broken) or the implementer-respawn bound being
    /// exhausted with a real conflict still unresolved (spec 88, criterion 1's ONE
    /// attempt-charging fallback). Leaves the unit's branch clean (any in-progress merge is
    /// also aborted by the hard reset) for its next attempt. Resetting a branch checked out in
    /// its OWN worktree is allowed (unlike deleting it).
    pub fn reset_branch_to(&self, sha: &str) -> Result<(), Error> {
        if sha.is_empty() {
            return Ok(());
        }
        git(&self.dir, &["reset", "--hard", sha])?;
        Ok(())
    }

    /// Restores THIS worktree's TRACKED and UNTRACKED state to `sha` (spec 103, criterion
    /// 6): a review round's own tiers must never leave residue in the unit worktree - the
    /// reviewer discipline every lens, adversary and adjudicator carries forbids writing it, and
    /// the working-discipline body's `## When you review` section, reaching each of them through
    /// `compose` unless a same-named operator file replaces or switches it off, has them reproduce a suspected failure in their OWN scratch worktree, never
    /// this one - so a worktree a round leaves dirty, or whose tip has moved off the sha it
    /// actually judged, is residue, never legitimate work. [`Self::reset_branch_to`] alone rewinds only tracked content; an
    /// untracked file dropped against protocol would otherwise survive the hard reset and
    /// keep the tree dirty for the caller's very next check, so this also runs `git clean`
    /// (respecting `.gitignore`, never `-x`) to clear it. The caller PROVES the worktree is
    /// dirty or its tip has moved, and records a lesson naming what, before calling this -
    /// it does not check either itself.
    pub fn restore_reviewed_sha(&self, sha: &str) -> Result<(), Error> {
        self.reset_branch_to(sha)?;
        git(&self.dir, &["clean", "-fd"])?;
        Ok(())
    }

    /// Discard any leftover worktree at `dir` AND any existing `branch`, so a following
    /// [`Self::create`] checks out a FRESH worktree off the repo's CURRENT HEAD.
    ///
    /// For THROWAWAY review scaffolding whose deterministic branch/dir must never ADOPT a
    /// stale checkpoint: a review stage carries no durable work, so its branch is created
    /// off the base HEAD and torn down each step. If the driver CRASHES after the review
    /// worktree is created but before cleanup, the deterministic review branch+dir survive
    /// pinned at the OLD base HEAD; on resume [`Self::create`] would ADOPT that surviving
    /// worktree (the fast path / registration adopt), and if sibling stages integrated onto
    /// the base meanwhile the reviewers would review STALE code
    /// (adv-u4det-review-adopt-staleness). Because the review worktree holds nothing worth
    /// keeping, the safe resume is always prune-then-recreate: this clears the dir and the
    /// branch so the subsequent `create` mints a fresh checkout of the current HEAD. NEVER
    /// call this on a unit's durable `rigger/u/*` branch - that would throw away a
    /// checkpoint; it is only for the non-durable `rigger/review/*` branch.
    ///
    /// Also reclaims the dir's store-fence sibling (spec 70 criterion 3, u4 round 2 fix for
    /// `adv-u4c70r2-discard-path-leaks-review-fence-sibling`), via the SAME
    /// [`reclaim_cache_sibling`] authority [`Self::remove`]/[`sweep_terminal`]/
    /// [`reclaim_worktree_on_branch`] already call - mirroring the exact clear-then-reclaim
    /// sequence [`reclaim_worktree_on_branch`] uses. `discard` is the FOURTH teardown path
    /// (this doc comment's own crash-resume case, driven by `review_only_worktree` on every
    /// standalone-review-stage attempt): before this fix a fenced review worktree's
    /// `-store-fence` sibling - a live sqlite `events.db` a gate-spawned courier opened -
    /// survived every discard-then-recreate cycle, leaked forever on the operator's small
    /// scratch partition. A unit's durable worktree owns no fence sibling here (`discard` is
    /// never called on one), so this is a no-op on that path.
    ///
    /// `authorized_root` is the SAME caller-resolved scratch root [`Self::create`] takes
    /// (spec 79 round-2 fix) - it gates the reap-before-removal of both `dir` and its
    /// reclaimed siblings, never re-derived from `dir`'s own position. Pass `""` when the
    /// caller has no such root; the reap is then a no-op.
    ///
    /// A tree git marks `locked` at `dir`, there or gone ([`refuse_marked_at`]: a person's lock,
    /// or an add git did not finish), is an error naming git's own commands that recover it, and
    /// nothing is reaped, removed or deleted: the tree, its work, its registration and the branch
    /// stay. A tree git marks `prunable` with its dir there (a remove git did not finish after it
    /// deleted the tree's link) is a throwaway's residue holding nothing kept, so it is reaped and
    /// taken off disk, and [`prune_gone`] drops its registration while it keeps every other tree git
    /// marks `prunable` with its dir there.
    ///
    /// A refusal from git's remove is answered by git's list read again ([`after_refusal`] with
    /// [`Removing::Throwaway`]): a tree git lists unmarked yet refuses to remove, its lock known
    /// absent, is taken off disk again, with one line on stderr saying what git answered; a
    /// `prunable` mark set since the first read is cleared in place, as above; a `locked` one, a
    /// registration git does not list, and a list git cannot give stay errors.
    pub fn discard(
        repo: &str,
        dir: &str,
        branch: &str,
        authorized_root: &str,
    ) -> Result<(), Error> {
        Self::discard_logged(repo, dir, branch, authorized_root, &mut |line| {
            rigger_process::whole_line::say(format_args!("{line}"))
        })
    }

    /// [`Self::discard`]'s real body, the line it says routed through `log` (production wires
    /// stderr), so what it says is a fact a test can read.
    pub fn discard_logged(
        repo: &str,
        dir: &str,
        branch: &str,
        authorized_root: &str,
        log: &mut dyn FnMut(&str),
    ) -> Result<(), Error> {
        // Serialize this WHOLE call - both the dir-present `clear_worktree_dir` path and the
        // dir-absent prune fallback below ([`prune_gone`]) - against every other in-process
        // admin-directory mutation this process makes for the SAME repository (spec 103
        // checkin round 4: a sibling unit's `Worktree::create` heal-scanning or adding into
        // this same admin directory while this call prunes/removes it corrupts whichever one
        // loses the race; see `repo_admin_lock`'s doc comment).
        let repo_lock = repo_admin_lock(repo);
        let _repo_guard = repo_lock.lock().unwrap();
        match occupant(dir)? {
            Some(there) if !there.file_type().is_symlink() && throwaway_unlinked(repo, dir)? => {
                clear_throwaway(dir, authorized_root)?;
                prune_gone(repo, authorized_root)?;
            }
            Some(_) => {
                clear_worktree_dir(repo, dir, authorized_root, &mut Removing::Throwaway(log))?
            }
            None => {
                // No dir to clear, but a killed process may still leave a dangling admin entry,
                // which the prune drops; a locked one it keeps, and the discard with it.
                refuse_marked_at(repo, dir)?;
                prune_gone(repo, authorized_root)?;
            }
        }
        reclaim_cache_sibling(dir, authorized_root);
        Self::delete_branch(repo, branch)
    }

    /// How a start would stand the run's branch `branch` up over `base` in `repo`, computed
    /// WITHOUT any side effect (no branch made, nothing checked out). The SINGLE authority for
    /// the three-way classification: the start gates its base refusals on this answer and then
    /// makes the branch this answer names, so the peek and the act never diverge.
    ///
    /// - `branch` exists: [`RunBranchSetup::Reused`]. It is the run's durable anchor, and reusing
    ///   it is how a later start (or a relaunch after an interruption) CONTINUES the accumulated
    ///   run; `base` is not consulted, since re-anchoring it would orphan every integrated unit.
    /// - `branch` is absent and `base` resolves to a commit: [`RunBranchSetup::CreatedFromBase`].
    /// - `branch` is absent and `base` does NOT resolve (the default `origin/main` on a repo with
    ///   no remote, a `master`-default repo, a pre-fetch clone):
    ///   [`RunBranchSetup::CreatedFromHead`], so the run still gets a branch of its own and its
    ///   units never branch from or merge onto the operator's.
    ///
    /// A run entry reads this before it makes anything, so an obviously-wrong base (spec 18,
    /// criterion 7) is refused with no branch to roll back, and the corrected `--base` retry
    /// anchors fresh because the refused attempt left none.
    pub fn planned_run_branch_setup(repo: &str, branch: &str, base: &str) -> RunBranchSetup {
        if branch_exists(repo, branch) {
            RunBranchSetup::Reused
        } else if ref_resolves(repo, base) {
            RunBranchSetup::CreatedFromBase
        } else {
            RunBranchSetup::CreatedFromHead
        }
    }

    /// The paths an agent created or modified in the worktree.
    ///
    /// Uses `git status --porcelain -z`: NUL-delimited records, which suppresses
    /// the C-quoting that the plain `--porcelain` form applies to paths with
    /// spaces or other special characters. Each record is `XY <path>` where `XY`
    /// is the two-character status and a single space precedes the path. For a
    /// rename or copy (an `R` or `C` in either status column) the `-z` format
    /// splits the entry across two NUL-separated fields - the NEW path first,
    /// then the original - so we keep the new path and skip the original field.
    pub fn changed_files(&self) -> Result<Vec<String>, Error> {
        uncommitted_paths(&self.dir)
    }

    /// Stage and commit the agent's changes on the worktree's branch, returning
    /// the new commit hash - or "" when there was nothing to commit (a read-only
    /// stage, or a stage whose changes are already committed).
    ///
    /// This is the seam that makes a gate measure the COMMITTED artifact, not the
    /// dirty worktree (§3.2): the conductor commits BEFORE running a unit's gates,
    /// so `cargo test` (and every other gate) runs against exactly the tree the
    /// subsequent [`Self::integrate`] merges. Without it a gate could pass on
    /// uncommitted files that never reach the base - a false green.
    ///
    /// This runs [`commit_refusal`]'s refusal (spec 89, criterion 1: A
    /// CHECKPOINT NEVER COMMITS A HALF-MERGE) and the repository's own git hooks - the
    /// hook-RESPECTING half of the pair with [`Self::commit_checkpoint`], for a commit
    /// an agent or a person actually MEANS to make. Every commit rigger itself makes as
    /// its own machine bookkeeping (the pre-gate attempt commit, the merge-into-worktree
    /// steps, a halt `wip` commit, a compensation revert) goes through
    /// [`Self::commit_checkpoint`] instead (spec 92 escalation ruling
    /// d-checkin-rigger-own-commits-bypass-hooks) - a hook enforcing content policy has
    /// no commit of THIS one's shape to police.
    pub fn commit(&self, message: &str) -> Result<String, StepError> {
        self.commit_with(message, false)
    }

    /// A machine-bookkeeping commit: rigger recording its OWN provenance - a checkpoint
    /// preserving whatever a halted or superseded spawn left in its worktree (spec 89,
    /// criterion 1), the conductor's pre-gate attempt commit, [`Self::merge_into_worktree`]'s
    /// pre-merge and merge-conclusion commits, and [`Self::revert_on_base`]'s compensation
    /// commit - never a commit an agent's or a person's own work produces. It runs the
    /// half-merge guard like [`Self::commit`] but bypasses the repository's git hooks
    /// (`--no-verify`): a hook enforces content policy on a commit an agent or a person
    /// MEANS to make, and every one of these is machine bookkeeping of a tree mid-work - a
    /// hook refusing one (the docs-drift hook an earlier `rigger setup` wrote did, when a
    /// unit's rendered docs were ahead of the binary on PATH) turned "never lose a tree"
    /// (and, for the merge/revert sites, "integration always lands") into a dead step (spec 92
    /// escalation ruling d-checkin-rigger-own-commits-bypass-hooks). The policy still holds
    /// where it belongs: the agent's own commits run the hooks, and the gates and `rigger
    /// validate` check what they enforce.
    pub fn commit_checkpoint(&self, message: &str) -> Result<String, StepError> {
        self.commit_with(message, true)
    }

    fn commit_with(&self, message: &str, no_verify: bool) -> Result<String, StepError> {
        if let Some(why) = commit_refusal(&self.dir, &self.branch)? {
            return Err(StepError::Refused(why));
        }
        git(&self.dir, &["add", "-A"])?;
        let args: &[&str] = if no_verify {
            &["commit", "--no-verify", "-m", message]
        } else {
            &["commit", "-m", message]
        };
        match run_git_with_status(&self.dir, args) {
            Ok(_) => {}
            Err(_) if nothing_to_commit(&self.dir) => return Ok(String::new()),
            Err((status, out)) => {
                return Err(content_failure(status, step_failed("commit", out).0))
            }
        }
        Ok(git(&self.dir, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// Keep the tree as it stands on its kept ref ([`kept_ref`]), off the unit's branch, with no
    /// hook and no guard, for a unit that escalates with work outside a commit (work git refused a
    /// step on, a plan its planner left uncommitted), its retry bound spent or a question holding
    /// it: the escalation removes the tree, and this commit is where its work is kept. It takes
    /// every path `git add -A` would stage, through an index of its own in the tree's git directory
    /// (the tree's own index is left as it is, a lock on it included, and a lock a cut-off keep
    /// left on its own is cleared first), on one commit whose one parent is the tree's HEAD. The
    /// unit's branch never moves, wherever HEAD stands: content git refused never enters the
    /// branch's history, and a merge in progress is no parent, so git still meets its conflict when
    /// the branch is checked out again. A clean tree whose HEAD the branch's tip is not is kept as
    /// HEAD itself; a clean tree at the tip keeps nothing (`None`). A kept ref already holding a
    /// keep of this tree on this HEAD answers that commit, so a keep repeated after a cut-off drive
    /// makes no second copy. A kept ref holding another commit is set aside first
    /// ([`set_kept_aside`]), so no kept tree is lost; while a worktree has it checked out, the keep
    /// lands under its own [`orphaned_ref`] instead and the checked-out ref is left as it stands.
    /// Every failure names the step, the branch and the ref on its first line, the same each time.
    pub fn keep_tree_aside(&self, message: &str) -> Result<Option<Kept>, Error> {
        self.keep_aside(message, false)
    }

    /// Keep a speculation lane's tree for the group that lost it: [`Self::keep_tree_aside`], with
    /// a clean tree at the branch's tip kept as that tip, since the lane's branch goes with its
    /// tree. For the same reason, a tip HEAD's history lacks (HEAD left the branch) is the keep's
    /// second parent, the tree clean or not, so no commit the lane made is lost with its branch.
    pub fn keep_lane_aside(&self, message: &str) -> Result<Option<Kept>, Error> {
        self.keep_aside(message, true)
    }

    /// [`Self::keep_tree_aside`], the branch's tip kept too when `whole_branch`
    /// ([`Self::keep_lane_aside`]).
    fn keep_aside(&self, message: &str, whole_branch: bool) -> Result<Option<Kept>, Error> {
        let reference = kept_ref(&self.branch);
        self.keep_on(&reference, message, whole_branch)
            .map_err(|e| {
                step_failed(
                    format!("keeping the tree of {} on {reference}", self.branch),
                    e,
                )
            })
    }

    /// [`Self::keep_aside`] onto `reference`.
    fn keep_on(
        &self,
        reference: &str,
        message: &str,
        whole_branch: bool,
    ) -> Result<Option<Kept>, Error> {
        let tip = branch_tip(&self.repo, &self.branch)?;
        let head = git(&self.dir, &["rev-parse", "HEAD"])?.trim().to_string();
        let mut parents = vec![head.as_str()];
        if whole_branch && !in_history(&self.repo, &tip, &head)? {
            parents.push(&tip);
        }
        let index = git(&self.dir, &["rev-parse", "--git-path", KEPT_INDEX])?;
        let index = std::path::Path::new(&self.dir).join(index.trim());
        let lock = index.with_file_name(format!("{KEPT_INDEX}.lock"));
        for stray in [&index, &lock] {
            remove_if_present(stray)?;
        }
        let staged = staged_tree(&self.dir, &index);
        let _ = std::fs::remove_file(&index);
        let tree = staged?;
        let full = format!("refs/heads/{reference}");
        let held = ref_commit(&self.repo, &full)?;
        let clean = git(&self.dir, &["rev-parse", "HEAD^{tree}"])?.trim() == tree;
        let commit = if clean && parents.len() == 1 {
            if head == tip && !whole_branch {
                return Ok(None);
            }
            head.clone()
        } else {
            match held.as_deref() {
                Some(prior) if keeps(&self.repo, prior, &tree, &parents)? => prior.to_string(),
                _ => {
                    let mut args = vec!["commit-tree", tree.as_str()];
                    for parent in &parents {
                        args.extend(["-p", parent]);
                    }
                    args.extend(["-m", message]);
                    git(&self.dir, &args)?.trim().to_string()
                }
            }
        };
        let kept = |reference: String| {
            Ok(Some(Kept {
                reference,
                commit: commit.clone(),
            }))
        };
        if held.as_deref() == Some(commit.as_str()) {
            return kept(reference.to_string());
        }
        if held.is_some() && checked_out_branches(&self.repo)?.contains(reference) {
            return kept(stand_aside(&self.repo, held_unit(reference), &commit)?);
        }
        set_kept_aside(&self.repo, &self.branch)?;
        git(
            &self.repo,
            &["update-ref", "-m", message, &full, &commit, ""],
        )?;
        kept(reference.to_string())
    }

    /// Bring the work `kept` holds ([`Self::keep_tree_aside`]) back into the tree, over what the
    /// unit's branch holds, for an attempt that goes on from it: everything the keep changed, the
    /// commits its HEAD had off the branch included, uncommitted, and the branch left where it
    /// stands. Where the branch changed the same lines since, the conflict stays in the tree, for
    /// the next commit to refuse ([`commit_refusal`]). A tree with uncommitted work of its own is
    /// left as it is. Returns whether the work came back, `false` when git no longer holds the keep.
    pub fn bring_back(&self, kept: &Kept) -> Result<bool, Error> {
        if ref_commit(&self.repo, &kept.commit)?.is_none() {
            return Ok(false);
        }
        if self.changed_files()?.is_empty() {
            let merge = ["merge", "--squash", "--ff", &kept.commit];
            if let Err((_, out)) = run_git_with_status(&self.dir, &merge) {
                if self.conflicting_paths()?.is_empty() {
                    return Err(git_failed(&merge, out));
                }
            }
        }
        Ok(true)
    }

    /// The staged paths whose index content carries conflict-marker text the in-progress merge
    /// introduced, sorted (op-105-merge-finalize-refuses-markers), by [`markers_introduced`]'s
    /// rule with either parent - `HEAD`, the unit's own side, or `MERGE_HEAD`, the run branch's
    /// tip - as what is already carried: a set a parent holds (a document showing one) never
    /// refuses while a resolution staged with the merge's markers still in it does. The index
    /// is read, not the worktree, because it is what the finalize commit takes.
    fn markers_the_merge_introduced(&self) -> Result<Vec<String>, Error> {
        let staged = nul_paths(&git(&self.dir, &["diff", "--cached", "--name-only", "-z"])?);
        markers_introduced(&self.dir, ScanAt::Index, &staged, &["HEAD", "MERGE_HEAD"])
    }

    /// Every path this unit changed relative to the base the worktree branched
    /// from - the COMMITTED diff ([`Self::committed_since_base`]) UNIONED with
    /// any still-uncommitted changes (`git status`).
    ///
    /// [`Self::changed_files`] alone reports only the dirty worktree, which goes
    /// EMPTY once the conductor commits before gating (§3.2); this method spans the
    /// commit, so a unit's lessons still see the unit's real artifact set whether or
    /// not it was committed first. Paths are sorted and de-duplicated.
    pub fn changed_since_base(&self) -> Result<Vec<String>, Error> {
        let mut paths = self.committed_since_base()?;
        paths.extend(self.changed_files()?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Every path this branch's commits changed relative to the base the worktree branched
    /// from (`git diff --name-only <base>...HEAD`), sorted and de-duplicated: what a landing of
    /// those commits carries, and nothing the tree holds outside a commit.
    pub fn committed_since_base(&self) -> Result<Vec<String>, Error> {
        // Anchor on the branch's merge-base with the repo HEAD, not the repo HEAD
        // itself: other units may have merged into base since this worktree branched,
        // and a three-dot diff from the merge-base reports only THIS branch's own
        // changes, never the unrelated commits that landed meanwhile.
        let base = self.repo_head()?;
        self.diff_names(&base, DiffMode::MergeBase)
    }

    /// The sha the repository's own checkout is at: the base this worktree branched from, or
    /// the run branch's tip once other units landed on it.
    fn repo_head(&self) -> Result<String, Error> {
        Ok(git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_string())
    }

    /// The commit `to` forked from the repository's checkout at: the merge-base of the two, so
    /// a unit that landed on the run branch since this worktree branched moves it nowhere.
    pub fn fork_point(&self, to: &str) -> Result<String, Error> {
        let base = self.repo_head()?;
        Ok(git(&self.dir, &["merge-base", &base, to])?
            .trim()
            .to_string())
    }

    /// Every file this unit leaves changed from where its branch began ([`Self::fork_point`]), sorted by
    /// path: what its commits changed and what no commit records, an untracked file included. A renamed
    /// file is given by its path now, as one that was there; a deleted one, and one changed back, not at all.
    pub fn left_changed(&self) -> Result<Vec<Changed>, Error> {
        let changes = changed_since(&self.dir, &self.fork_point("HEAD")?)?.into_iter();
        let left = changes.filter(|(status, _, _)| *status != 'D');
        Ok(left
            .map(|(status, _, path)| Changed {
                path,
                was_there: status != 'A',
            })
            .collect())
    }

    /// Every path this unit changed by the commit `to` of its branch, from where that began
    /// ([`Self::fork_point`]): that of a file it deleted among them, and a renamed one's old path and new
    /// ([`changed_between`]).
    pub fn changed_by(&self, to: &str) -> Result<std::collections::HashSet<String>, Error> {
        changed_between(&self.dir, &self.fork_point(to)?, to)
    }

    /// Every path the direct diff `from..to` changed, sorted by path, each with its status,
    /// its line counts and its own patch section (`-U3`). Three reads of the one diff, each
    /// with rename detection and with no external diff, text conversion or colour a user's
    /// config may set: the statuses, the counts and the patch. They list the same paths in
    /// the same order; a read where they disagree is an error, never a misattributed patch.
    pub fn diff_files(&self, from: &str, to: &str) -> Result<Vec<FileDiff>, Error> {
        let range = format!("{from}..{to}");
        let read = |form: &[&str]| {
            let mut args = vec!["diff", "-M", "--no-ext-diff", "--no-textconv", "--no-color"];
            args.extend_from_slice(form);
            args.extend([range.as_str(), "--"]);
            git(&self.dir, &args)
        };
        let statuses = read(&["--name-status", "-z"])?;
        let counts = read(&["--numstat", "-z"])?;
        let patch = read(&["-U3"])?;
        file_diffs(&statuses, &counts, &patch)
            .ok_or_else(|| Error(format!("git diff {range}: its reads list different files")))
    }

    /// Whether the commits `a` and `b` hold the same tree: the exact form of "nothing changed
    /// between them", which no diff option or user config can hide.
    pub fn same_tree(&self, a: &str, b: &str) -> Result<bool, Error> {
        let tree = |rev: &str| {
            git(
                &self.dir,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("{rev}^{{tree}}"),
                ],
            )
            .map(|tree| tree.trim().to_string())
        };
        Ok(tree(a)? == tree(b)?)
    }

    /// Every commit reachable from `to` and not from `from`, oldest first, one row each: with
    /// no signature check and no colour a user's config may set, so no line but a commit's
    /// own reaches the rows.
    pub fn commits_between(&self, from: &str, to: &str) -> Result<Vec<CommitLine>, Error> {
        let range = format!("{from}..{to}");
        let out = git(
            &self.dir,
            &[
                "log",
                "--no-show-signature",
                "--no-color",
                "--reverse",
                "--format=%h %s",
                &range,
                "--",
            ],
        )?;
        Ok(out
            .lines()
            .filter_map(|line| line.split_once(' '))
            .map(|(sha, subject)| CommitLine {
                sha: sha.to_string(),
                subject: subject.to_string(),
            })
            .collect())
    }

    /// The diff between `from` and this worktree's current `HEAD`, name-only, sorted and
    /// de-duplicated, in the [`DiffMode`] the caller names: runs one `git diff --name-only -z
    /// <range>` and parses its output, so the two diff MODES (merge-base-anchored three-dot
    /// vs a direct two-dot tree comparison) never drift the parsing logic apart. Each path is
    /// spelled as git stores it ([`nul_paths`]), as [`Self::diff_files`] reads it, never
    /// C-quoted.
    pub fn diff_names(&self, from: &str, mode: DiffMode) -> Result<Vec<String>, Error> {
        let range = match mode {
            DiffMode::MergeBase => format!("{from}...HEAD"),
            DiffMode::Direct => format!("{from}..HEAD"),
        };
        let mut paths = nul_paths(&git(&self.dir, &["diff", "--name-only", "-z", &range])?);
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Every commit already made on this worktree's branch that the run branch's
    /// CURRENT HEAD does not yet have, oldest-first: exactly the commits
    /// [`Self::cherry_pick_onto_run_branch`] would carry across (spec 88, criterion 4 -
    /// PLAN AMENDMENTS LAND). A `produces` stage never runs [`Self::commit`] (it writes
    /// no code the conductor sweeps before gating), so this reads whatever its agent
    /// committed directly with its own git access - an approved amendment to the spec
    /// it is decomposing.
    ///
    /// Unlike [`Self::changed_since_base`]'s three-dot DIFF (which needs the merge-base
    /// correction so an independently-advanced base contributes no unrelated file
    /// noise), a commit RANGE needs no such correction: git's plain two-dot exclusion
    /// (`base..HEAD`) already means "every commit reachable from HEAD but not from
    /// base", which for a worktree branch that only ever gains commits (never rebased)
    /// is precisely this branch's own.
    pub fn commits_since_base(&self) -> Result<Vec<String>, Error> {
        let base = self.repo_head()?;
        let out = git(
            &self.dir,
            &["rev-list", "--reverse", &format!("{base}..HEAD")],
        )?;
        Ok(out
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Every path a single commit `sha` (already on this worktree's own object
    /// database - it need not be on this branch's tip) touched, by ITS OWN parent
    /// diff (`git diff-tree --no-commit-id --name-only -z -r --root <sha>`, each path as it
    /// sits on disk, never quoted), independent
    /// of any other commit around it. Unlike [`Self::changed_since_base`]'s AGGREGATE
    /// three-dot diff across a whole range - which nets a path to nothing when a
    /// LATER commit in the same range reverts an EARLIER one's own touch to that same
    /// path - this answers "what did this ONE commit itself change", so a scope check
    /// walking every commit in [`Self::commits_since_base`] individually can catch a
    /// transient out-of-scope write that the aggregate view would miss entirely
    /// (spec 88, criterion 4, `adv-u88c4-scope-check-nets-the-diff-not-each-commit`).
    /// `--root` makes a parentless (root) commit report every path as added, rather
    /// than erroring for lack of a parent to diff against.
    pub fn files_touched_by_commit(&self, sha: &str) -> Result<Vec<String>, Error> {
        let out = git(
            &self.dir,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-z",
                "-r",
                "--root",
                sha,
            ],
        )?;
        Ok(nul_paths(&out))
    }

    /// Every path this worktree currently has UNMERGED (a real git conflict): each
    /// `U`-status (unmerged) entry from `git diff --name-only --diff-filter=U`, sorted and
    /// deduplicated. Reads WORKTREE STATE directly - never the event log, never a git
    /// command's own exit code - so it answers identically whether called right after
    /// [`Self::integrate`] left markers or on a crash-resumed step that never re-invokes
    /// `git merge` at all (spec 88, criterion 1: "the merge is worktree state, not log
    /// state"). Empty when nothing is unmerged.
    pub fn conflicting_paths(&self) -> Result<Vec<String>, Error> {
        unmerged_paths(&self.dir)
    }

    /// Whether this worktree currently has a merge IN PROGRESS (`MERGE_HEAD` resolves) -
    /// true from the moment [`Self::integrate`] starts a real (non-"up to date") merge
    /// until it is committed, whether or not it carries conflicts. [`Self::integrate`]
    /// reads this to decide whether to invoke `git merge` again (never, once one is
    /// already in progress - git refuses and a re-invocation would error) or to read the
    /// worktree's current state instead - the crash-resume idempotency spec 88, criterion
    /// 1 requires.
    pub fn merge_in_progress(&self) -> bool {
        ref_resolves(&self.dir, "MERGE_HEAD")
    }

    /// Resolve `path`'s unmerged conflict by accepting the INCOMING (run branch) side, then
    /// stage it - a deterministic PLACEHOLDER resolution for a registered regenerable path
    /// (spec 88, criterion 1), never used for a source path a real implementer must resolve.
    /// It exists only to unblock `git commit` (which refuses while ANY path is unmerged, even
    /// one nobody was asked to touch) until the conductor's OWN regeneration pass overwrites
    /// the path for real, in a follow-up commit, after the source conflict is resolved - the
    /// design's "in that order". Git reads `path` literally, never as a pattern or as pathspec
    /// magic, so it acts on that one file.
    pub fn accept_incoming(&self, path: &str) -> Result<(), StepError> {
        let spec = literal_pathspec(path);
        for args in [
            &["checkout", "--theirs", "--", &spec][..],
            &["add", "--", &spec][..],
        ] {
            run_git_with_status(&self.dir, args)
                .map_err(|(status, out)| content_failure(status, git_failed(args, out).0))?;
        }
        Ok(())
    }

    /// Merge the run branch's tip INTO this worktree (spec 88, criterion 1 round 4, TABLE row
    /// 1: "conflict detection" - the mutation between the row's before-record, "the conflicting
    /// path list"'s intent, i.e. the merge about to be attempted, and its after-record, "the
    /// merge-in-progress outcome (conflicts or clean)"). Together with [`Self::land`] (TABLE
    /// row 4) this is the split-in-two FRONT HALF of what a single `integrate` method used to
    /// do before round 4: `integrate_and_emit` calls each half directly so it can durably
    /// record its own row's before/after pair around exactly that one mutation - two rows, two
    /// mutations, two independently resumable boundaries, rather than one opaque call spanning
    /// both (this file's own `mod tests` recomposes the two into a test-only `integrate` that
    /// mirrors the pre-round-4 combined shape, since the tests it re-derives - crash-resume
    /// idempotency, conflict-leaves-markers, non-content-failure-surfaces - exercise the
    /// combined git behavior end to end and gain nothing from being split across two calls).
    ///
    /// A merge already in progress (crash-resume) is NEVER re-entered here: `commit`'s `git add
    /// -A` would blindly stage any still-conflicted file's literal marker text as "resolved"
    /// content, and re-invoking `git merge` would be refused outright by git regardless.
    /// Worktree state - read below via `conflicting_paths` - is the sole authority for what
    /// happens next; this whole commit-and-attempt block is skipped.
    pub fn merge_into_worktree(&self, message: &str) -> Result<MergeOutcome, StepError> {
        // Set only by a fresh attempt's own merge command below - `None` on a crash-resumed
        // re-entry (the block below is skipped entirely) or when no merge was even needed.
        let mut merge_attempt: Option<(Option<i32>, String)> = None;
        if !self.merge_in_progress() {
            // Rigger's own integration bookkeeping commit (spec 92 escalation ruling
            // d-checkin-rigger-own-commits-bypass-hooks): the same class as the
            // conductor's pre-gate attempt commit (`commit_checkpoint`, commit
            // 066ceaaf) - a hook enforces content policy on a commit an agent or a
            // person MEANS to make, never on the machine's own merge-into-worktree
            // step, so this bypasses hooks exactly like that call site.
            let committed = self.commit_checkpoint(message)?;
            // Nothing at all for this unit to contribute (no fresh commit here, and its
            // branch already sits exactly at the run branch's tip): true read-only no-op,
            // matching the historical short circuit exactly - never even attempt a merge.
            if committed.is_empty() {
                let head = git(&self.dir, &["rev-parse", "HEAD"])?.trim().to_string();
                let base = git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_string();
                if head == base {
                    return Ok(MergeOutcome::Ready(String::new()));
                }
            }
            let run_tip = git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_string();
            // Outcome (clean vs conflict) is read from worktree state just below, not
            // from this command's own exit code alone - a genuine CONTENT conflict also
            // exits non-zero, and is read back (and returned) via `conflicting_paths` right
            // below regardless of what this call returns. But a NON-content failure (spec
            // 88 criterion 1, operator ruling point (e): sdet-u88c1-worktree-merge-result-
            // discarded) - e.g. a stray untracked file at a path `run_tip` newly tracks,
            // which git refuses to clobber - leaves BOTH `conflicting_paths()` and
            // `merge_in_progress()` at their ordinary "nothing to do" defaults. Worktree
            // state alone cannot tell that apart from "nothing changed", so the error is
            // captured here and, once the checks below have ruled out a real conflict,
            // surfaced as a genuine `Err` instead of silently falling through to land the
            // unit's branch UNCHANGED.
            merge_attempt =
                run_git_with_status(&self.dir, &["merge", "--no-commit", "--no-ff", &run_tip])
                    .err();
        }
        let conflicts = self.conflicting_paths()?;
        if !conflicts.is_empty() {
            return Ok(MergeOutcome::Conflict(conflicts));
        }
        if self.merge_in_progress() {
            // The finalize commits at HEAD, so a HEAD moved off the unit's branch while the
            // merge stays in progress is refused as every commit there is, before anything reads
            // HEAD as the unit's side: the merge left in progress and nothing committed.
            if let Some(why) = off_branch_refusal(&self.dir, &self.branch)? {
                return Err(StepError::Refused(why));
            }
            // A staged resolution still carrying marker text the merge introduced is no
            // resolution (op-105-merge-finalize-refuses-markers): the paths go back to the
            // caller's conflict route, the merge left in progress and nothing committed. A
            // marker set either parent already carries at that path never refuses.
            let introduced = self.markers_the_merge_introduced()?;
            if !introduced.is_empty() {
                return Ok(MergeOutcome::Conflict(introduced));
            }
            // Every conflict (if any arose) is resolved and staged: finalize the merge
            // commit on the unit's OWN branch before landing it on the run branch. Same
            // bypass as the pre-merge commit just above (d-checkin-rigger-own-commits-
            // bypass-hooks) - this is rigger's own merge-conclusion bookkeeping, not a
            // commit an agent or a person means to make.
            match run_git_with_status(&self.dir, &["commit", "--no-edit", "--no-verify"]) {
                Ok(_) => {}
                Err(_) if nothing_to_commit(&self.dir) => {}
                Err((status, out)) => {
                    return Err(content_failure(status, step_failed("commit merge", out).0))
                }
            }
        } else if let Some((status, out)) = merge_attempt {
            // Worktree state has now ruled out a real content conflict (`conflicts` empty
            // above) and an in-progress merge to finalize (`merge_in_progress` just above) -
            // so a fresh attempt's own merge command failing here is a genuine, non-content
            // error (spec 88 criterion 1, operator ruling point (e)), never a silent no-op.
            return Err(content_failure(
                status,
                step_failed("worktree merge --no-commit --no-ff", out).0,
            ));
        }
        let commit = git(&self.dir, &["rev-parse", "HEAD"])?.trim().to_string();
        Ok(MergeOutcome::Ready(commit))
    }

    /// Land this worktree's branch - already fully resolved and committed by a prior
    /// [`Self::merge_into_worktree`] call that returned `Ready` with a non-empty commit - onto
    /// the run branch (spec 88, criterion 1 round 4, TABLE row 4: "landing", the mutation
    /// between the row's before-record, "the landing intent (unit tip, run tip)", and its
    /// after-record, "the landed sha"). The worktree's branch is, by construction, a strict
    /// descendant of the run branch's tip (the merge `merge_into_worktree` just performed, or
    /// an earlier one already established that), so this lands as a clean fast-forward. A
    /// failure here is a genuine, unexpected error - never a conflict (conflicts are caught,
    /// and returned, by `merge_into_worktree` itself, which the caller must check first).
    pub fn land(&self) -> Result<LandOutcome, Error> {
        // FAST-FORWARD ONLY. `merge_into_worktree` has just merged the run branch's tip into
        // the unit's branch, so a correct landing is always a fast-forward; anything else
        // means the run branch MOVED between that merge and this call (an operator commit, a
        // sibling's landing). A real merge here would resolve nothing the worktree merge did
        // not already resolve - and on a conflict it left the main checkout mid-merge
        // (`MERGE_HEAD`, `UU` paths), which failed every later step (2026-09-15, spec 92).
        // `--ff-only` refuses before it touches the index, so the repo is never left dirty;
        // the caller redoes the worktree merge against the new tip and lands again.
        let Err(out) = run_git(&self.repo, &["merge", "--ff-only", &self.branch]) else {
            return Ok(LandOutcome::Landed);
        };
        // A refusal the checkout's state does not explain, or a state git cannot read, is git's
        // own error.
        match refused_landing(&self.repo, &self.branch) {
            Ok(Some(refused)) => Ok(refused),
            _ => Err(step_failed(
                format!("git merge --ff-only {}", self.branch),
                out,
            )),
        }
    }

    /// Cherry-pick `shas` (oldest-first, from [`Self::commits_since_base`]) from this
    /// worktree's branch onto the run branch, as ONE cherry-pick sequence (spec 88,
    /// criterion 4 - PLAN AMENDMENTS LAND): a `produces` stage's own commits are never
    /// swept and merged like an ordinary unit's ([`Self::merge_into_worktree`] then
    /// [`Self::land`]) - they carry no
    /// code diff to gate, so this lands them directly, preserving each commit's own
    /// identity (never squashed).
    ///
    /// A no-op (`Picked(vec![])`, nothing touched) on an empty `shas`. On a conflict
    /// partway through a multi-commit sequence, `--abort` unwinds the WHOLE sequence
    /// (git's cherry-pick sequencer tracks every commit already applied this call),
    /// mirroring the invariant [`Self::merge_into_worktree`] keeps on a conflict (the run
    /// branch itself is never left mid-merge) - the run branch never carries a
    /// half-landed amendment.
    ///
    /// IDEMPOTENT on a RESUMED already-landed sequence (spec 88 c4,
    /// `sdet-u88c4-cherry-pick-resume-not-idempotent`): a crash between a PRIOR call's
    /// real git success and the caller recording it can mean a resumed process asks
    /// to cherry-pick the SAME `shas` again - [`Self::commits_since_base`] is
    /// identity-based, and a cherry-pick mints a NEW commit object, so the original
    /// commit stays "not yet on the run branch" by identity even once its CONTENT
    /// already landed. Applying a commit whose content is already present produces an
    /// EMPTY patch, which git PAUSES on rather than silently dropping - `--skip`
    /// moves the sequencer past it and on to the next commit, so a batch that is
    /// EVERY pick empty (the whole-resume case) runs through to completion with
    /// nothing new created (`Picked(vec![])`, the SAME no-op shape an empty `shas`
    /// produces), and a batch that is PARTLY empty still lands whichever picks are
    /// genuinely new.
    /// The cherry-pick sequencer's own remaining-pick count for `repo` (spec 88 c4,
    /// arch-u88c4-r7-classification-skip-is-single-shot-not-a-loop): a leftover
    /// `CHERRY_PICK_HEAD`'s pending-commit count, read via `git rev-parse --git-path
    /// sequencer/todo` - WORKTREE-SAFE, since this crate runs several worktrees off
    /// ONE shared object database and sequencer state lives per-worktree under
    /// `.git/worktrees/<name>/sequencer/`, never the shared `.git/sequencer`. Unlike
    /// most `--git-path` uses, git's OWN output here is relative to `repo` (its `-C`
    /// argument is a real chdir for the git subprocess, not for this one) for a
    /// PLAIN repo, but already absolute for a LINKED worktree - joined onto `repo`
    /// only when it is not already absolute, so both shapes resolve correctly from
    /// this process's own cwd. Counts every non-blank, non-comment line (each is one
    /// `pick <sha> <subject>` entry) - this is the SAME quantity
    /// [`Self::cherry_pick_onto_run_branch`]'s fresh-sequence loop bounds itself by
    /// proxy by using `shas.len()` (the two are equal at the point that loop starts,
    /// since nothing has been skipped yet); reading it directly here is what lets the
    /// leftover-marker classification bound its OWN skip loop the identical way when
    /// it has no `shas` of its own to count.
    ///
    /// A MISSING todo file (`io::ErrorKind::NotFound`) is the NORMAL shape for a
    /// leftover sequence whose remaining set is exactly ONE commit, not an anomaly
    /// (adj-u88c4-r8-verdict-reject / sdet-u88c4-r8-single-commit-leftover-marker-
    /// hard-errors-on-missing-sequencer-todo): git's sequencer machinery is never
    /// engaged by a plain single-sha `git cherry-pick <sha>`, so it never creates
    /// `.git/sequencer/` at all - and that single-sha shape is exactly what
    /// [`Self::cherry_pick_onto_run_branch`] issues whenever its caller's own
    /// `shas` (equivalently, the conductor's `still_pending`) has shrunk to one,
    /// the routine steady state of an iterative multi-commit plan amendment, not
    /// merely a literal one-commit-total unit. Reading it as exactly ONE remaining
    /// entry (rather than propagating the io error) guarantees the bounded skip
    /// loop above still attempts at least one `--skip`, so it resolves this
    /// leftover the same way it resolves every other empty-commit pause instead of
    /// hard-failing the very case it exists to handle.
    fn sequencer_todo_remaining(repo: &str) -> Result<usize, Error> {
        let raw = git(repo, &["rev-parse", "--git-path", "sequencer/todo"])?
            .trim()
            .to_string();
        let todo_path = std::path::Path::new(&raw);
        let todo_path = if todo_path.is_absolute() {
            todo_path.to_path_buf()
        } else {
            std::path::Path::new(repo).join(todo_path)
        };
        match std::fs::read_to_string(&todo_path) {
            Ok(contents) => Ok(contents
                .lines()
                .filter(|l| {
                    let l = l.trim();
                    !l.is_empty() && !l.starts_with('#')
                })
                .count()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(1),
            Err(e) => Err(step_failed(format!("reading {}", todo_path.display()), e)),
        }
    }

    pub fn cherry_pick_onto_run_branch(
        &self,
        shas: &[String],
    ) -> Result<CherryPickOutcome, StepError> {
        if shas.is_empty() {
            return Ok(CherryPickOutcome::Picked(Vec::new()));
        }
        // GIT IN-PROGRESS STATE, CLASSIFIED EXPLICITLY (spec 88 c4, operator ruling
        // op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent, item
        // 3, superseding the round-5 fix's blind abort-and-retry): a leftover
        // CHERRY_PICK_HEAD from an earlier, crashed call is read BEFORE anything else
        // and resolved by NAME rather than discarded unconditionally:
        //   - unmerged paths present: a REAL conflict from that earlier call - the
        //     SAME path a fresh conflict takes below (abort, report `Conflict`),
        //     never silently re-run into the identical conflict a second time.
        //   - no unmerged paths: an EMPTY-COMMIT PAUSE (adv-u88c4-r4-cherry-pick-in-
        //     progress-marker-survives-a-crash-mid-skip-loop - a crash WHILE the
        //     skip-loop below was mid-flight) - resolved the SAME way the loop below
        //     resolves it, `--skip`, so the earlier call's own remaining sequencer
        //     todo (if any) completes before this call's fresh sequence for `shas`
        //     ever starts.
        // A state that is neither (still in progress after `--skip`) is not a shape
        // this function recognizes - a hard error naming the marker, never a guess.
        if run_git(
            &self.repo,
            &["rev-parse", "-q", "--verify", "CHERRY_PICK_HEAD"],
        )
        .is_ok()
        {
            // Read from the unmerged paths alone, not `pick_in_conflict`: a leftover whose
            // conflict `rerere` staged by itself is skipped here, and the fresh sequence
            // below picks its commit again. One a skip stops on is refused below, as no
            // empty pick.
            let conflict = || {
                if unmerged_paths(&self.repo).map_or(true, |paths| paths.is_empty()) {
                    return None;
                }
                let detail = run_git(&self.repo, &["diff", "--diff-filter=U"]).unwrap_or_default();
                let _ = run_git(&self.repo, &["cherry-pick", "--abort"]);
                Some(CherryPickOutcome::Conflict(format!(
                    "a leftover cherry-pick from an earlier, crashed attempt conflicted: {detail}"
                )))
            };
            if let Some(conflict) = conflict() {
                return Ok(conflict);
            }
            // BOUNDED LOOP, NOT A SINGLE SHOT (arch-u88c4-r7-classification-skip-is-
            // single-shot-not-a-loop / sdet-u88c4-r7-classification-skip-confirmed-
            // live-and-untested-for-2plus-chained-empties): git's own `--skip` only
            // ever advances the sequencer past the CURRENT paused commit, and the
            // very next one can ALSO be empty (an ordinary shape for a multi-commit
            // plan amendment resumed after a crash) - a single attempt leaves
            // CHERRY_PICK_HEAD still set and would wrongly read as an unrecognized
            // state. This reuses the SAME `skips_left` shape the fresh-sequence loop
            // below uses, bounded by the leftover sequence's OWN remaining `todo`
            // count (read BEFORE any skip, via [`Self::sequencer_todo_remaining`]) -
            // exactly mirroring that loop's `shas.len()` bound and the SAME
            // reasoning: the sequencer's own remaining-commit list strictly shrinks
            // by one each skip, so a correct git can never need more skips than this.
            let mut skips_left = Self::sequencer_todo_remaining(&self.repo)?;
            loop {
                if skips_left == 0 {
                    return Err(StepError::Refused(
                        "CHERRY_PICK_HEAD left in progress by an earlier attempt, and it is \
                         neither a conflict nor a resolvable empty-commit pause: exhausted the \
                         sequencer's own remaining-todo count without resolving"
                            .to_string(),
                    ));
                }
                skips_left -= 1;
                match run_git(&self.repo, &["cherry-pick", "--skip"]) {
                    Ok(_) => break, // the leftover sequence is now fully resolved
                    Err(out) => {
                        if let Some(conflict) = conflict() {
                            return Ok(conflict);
                        }
                        if !pick_is_empty(&self.repo).unwrap_or(false) {
                            return Err(StepError::Refused(format!(
                                "CHERRY_PICK_HEAD left in progress by an earlier attempt, and \
                                 it is neither a conflict nor a resolvable empty-commit pause: \
                                 {out}"
                            )));
                        }
                        // Another empty-commit pause further down the leftover
                        // sequence - loop around and skip it too, bounded by
                        // `skips_left`.
                    }
                }
            }
        }
        let before = git(&self.repo, &["rev-parse", "HEAD"])?.trim().to_string();
        let mut args: Vec<&str> = vec!["cherry-pick"];
        args.extend(shas.iter().map(String::as_str));
        let mut result = run_git(&self.repo, &args);
        // Bounded to `shas.len()` skips: the sequencer's own remaining-commit list
        // strictly shrinks by one each skip, so a correct git can never need more.
        let mut skips_left = shas.len();
        while result.is_err() && skips_left > 0 && pick_is_empty(&self.repo).unwrap_or(false) {
            skips_left -= 1;
            result = run_git(&self.repo, &["cherry-pick", "--skip"]);
        }
        match result {
            Ok(_) => {
                // The shas AS THEY LAND (see the type's doc comment for why this can
                // differ from - or equal - the pre-landing `shas`): every commit the
                // run branch's HEAD gained this call, oldest-first, same two-dot
                // exclusion `commits_since_base` uses. Empty when every pick this call
                // made was already-applied (the resumed no-op case above).
                let out = git(
                    &self.repo,
                    &["rev-list", "--reverse", &format!("{before}..HEAD")],
                )?;
                let landed = out
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect();
                Ok(CherryPickOutcome::Picked(landed))
            }
            Err(out) => {
                let conflicted = pick_in_conflict(&self.repo).unwrap_or(false);
                let _ = run_git(&self.repo, &["cherry-pick", "--abort"]);
                if conflicted {
                    Ok(CherryPickOutcome::Conflict(out))
                } else {
                    Err(step_failed(format!("git cherry-pick {}", shas.join(" ")), out).into())
                }
            }
        }
    }

    /// Git's own STABLE, CONTENT-based identity for commit `sha`'s diff
    /// (`git show <sha> | git patch-id --stable`) - independent of the commit's
    /// parent, author, committer, or timestamp, so a commit re-created by a
    /// different mechanism (a cherry-pick mints a brand new commit object carrying
    /// the SAME diff) is recognized as the SAME change. This is the mechanism the
    /// operator ruling `op-u88c4-next-round-plan-commit-landing-is-log-carried-and-
    /// idempotent`'s item (2) names ("reachable from the run branch by patch-id") -
    /// it replaces
    /// the REMOVED `already_landed_commits`, whose tree-POSITION walk was rejected
    /// three review rounds running (arch-u88c4-r6-operator-ruling-unimplemented-
    /// still-a-heuristic et al.) precisely because a position shifts when anything
    /// else lands on the run branch in between, while a patch-id never does. `dir`
    /// need not be the worktree `sha` originally lived on - every worktree of the
    /// SAME repository shares one object database, so `self.repo` can resolve a sha
    /// that only ever existed on `self.dir`'s branch, and vice versa.
    fn patch_id_of(dir: &str, sha: &str) -> Result<String, Error> {
        use std::process::Stdio;
        let mut show = crate::subprocess::git_in(dir)
            .and_then(|mut git| {
                git.args(["show", "--no-color", sha])
                    .stdout(Stdio::piped())
                    .spawn()
            })
            .map_err(|e| step_failed(format!("git show {sha}"), e))?;
        let show_stdout = show.stdout.take();
        let patch_id = crate::subprocess::git_in(dir).and_then(|mut git| {
            let piped = show_stdout.ok_or_else(|| std::io::Error::other("no stdout pipe"))?;
            git.args(["patch-id", "--stable"])
                .stdin(Stdio::from(piped))
                .output()
        });
        // The Child handle that spawned `show` is waited on directly, never signalled -
        // this crate's handle-bound process lifecycle discipline (spec 78): a process
        // this crate starts is ended only through its own spawning handle, never a
        // shell-out or a computed-pid signal. It is waited on before any error returns, so a
        // failed `patch-id` leaves no unreaped `show`; its pipe's reader is gone by then, so
        // the wait ends.
        let show_status = show.wait();
        let patch_id = patch_id.map_err(|e| step_failed(format!("git patch-id {sha}"), e))?;
        let show_status =
            show_status.map_err(|e| step_failed(format!("waiting on git show {sha}"), e))?;
        if !show_status.success() {
            return Err(step_failed(
                format!("git show {sha}"),
                format!("exited {show_status}"),
            ));
        }
        if !patch_id.status.success() {
            return Err(step_failed(
                format!("git patch-id {sha}"),
                String::from_utf8_lossy(&patch_id.stderr),
            ));
        }
        // A content-FREE commit (`git commit --allow-empty`, e.g. this crate's own
        // `init_repo` test seed) has no diff at all, so `git patch-id` legitimately
        // prints nothing - not a tool failure. The empty string is a valid, distinct
        // identity (never a match for anything, including another empty commit -
        // [`Self::find_landed_by_patch_id`] guards this explicitly rather than
        // letting two content-free commits compare equal).
        Ok(String::from_utf8_lossy(&patch_id.stdout)
            .split_whitespace()
            .next()
            .map(str::to_string)
            .unwrap_or_default())
    }

    /// Public wrapper over [`Self::patch_id_of`] against this worktree's own directory
    /// (see that function's doc comment - the object database is shared, so this
    /// resolves a sha from EITHER this worktree's branch or the run branch it was
    /// created from).
    pub fn patch_id(&self, sha: &str) -> Result<String, Error> {
        Self::patch_id_of(&self.dir, sha)
    }

    /// Search the run branch's history since `since` (`self.repo`, the commits reachable
    /// from its HEAD and not from `since`; its whole history when `since` is empty) for a
    /// commit whose [`Self::patch_id`] matches `original_sha`'s - the RECOVERY half of
    /// ruling item (2): confirming that an intended plan-stage commit already reached the
    /// run branch under a DIFFERENT (cherry-pick-minted) object, without depending on ITS
    /// POSITION in that history at all. `None` when no match is found in that range -
    /// never a guess beyond what was actually searched, so a caller that cannot confirm
    /// simply leaves the sha pending for the next call rather than fabricating an
    /// identity. A `since` the repository does not hold is an error.
    pub fn find_landed_by_patch_id(
        &self,
        original_sha: &str,
        since: &str,
    ) -> Result<Option<String>, Error> {
        let target = self.patch_id(original_sha)?;
        if target.is_empty() {
            // A content-free intended commit carries no reliable identity to search
            // for - never a guess, so this never confirms one.
            return Ok(None);
        }
        let range = match since {
            "" => "HEAD".to_string(),
            base => format!("{base}..HEAD"),
        };
        let out = git(&self.repo, &["rev-list", &range])?;
        for candidate in out.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let candidate_id = self.patch_id(candidate)?;
            if !candidate_id.is_empty() && candidate_id == target {
                return Ok(Some(candidate.to_string()));
            }
        }
        Ok(None)
    }

    /// Delete the worktree (its branch is left for the caller to clean up), and reclaim its
    /// sibling per-unit build cache (`cargo-target-<slug>`, Gap 19). This is the DOMINANT
    /// graceful path a unit's worktree is torn down (the conductor's `run_stage` calls it at
    /// stage-end on integrate / park / err), and the cache is a plain dir git never tracks, so
    /// removing the worktree alone would leak a multi-gigabyte cache on the operator's small
    /// partition. Reclamation is best-effort - a review worktree or an un-built unit has no
    /// such sibling and it is a no-op there - and never changes the removal's result.
    ///
    /// A tree git marks `locked`, or `prunable` with its dir there ([`refuse_marked_at`]: a lock a
    /// person set during the stage, a lost link), is an error naming git's own commands that
    /// recover it, and nothing in it is reaped or removed.
    pub fn remove(&self) -> Result<(), Error> {
        // Serialize this WHOLE call against every other in-process admin-directory mutation
        // this process makes for the SAME repository (spec 103 checkin round 4: this call's
        // own `git worktree remove --force` below writes into `.git/worktrees` exactly like
        // `Worktree::create`'s heal-scan-then-add does; see `repo_admin_lock`'s doc comment).
        let repo_lock = repo_admin_lock(&self.repo);
        let _repo_guard = repo_lock.lock().unwrap();
        refuse_marked_at(&self.repo, &self.dir)?;
        // Reap any process still rooted inside this worktree BEFORE git removes the dir (spec
        // 23): otherwise a build or tool an agent left running holds a now-deleted cwd and
        // outlives its worktree, leaking memory. Scoped to this EXACT dir, so a process rooted
        // at the repo root or outside rigger's scratch is never touched.
        //
        // Authorized by GIT IDENTITY, not by `crate::reap::reap_processes_rooted_under`'s usual
        // "strictly under a resolved scratch root" containment gate (spec 78 round 2, decision
        // `u78c2r2-worktree-remove-identity-not-tree`): a worktree's own dir can legitimately
        // live ANYWHERE relative to `self.repo` - `defaults.workdir`/`RIGGER_TMPDIR` relocation
        // is a real, tested config surface (`tests/scratch_workdir_config.rs`) with no
        // necessary containment relationship to the repo at all - so there is no
        // `authorized_root` this function could compute (from config, env, or `self.repo`
        // itself) that would reliably contain it. [`worktree_on_branch`] is instead the SAME
        // predicate [`Self::create`]'s own fast-path adoption already trusts to mean "this dir
        // IS a real, currently-checked-out git worktree of this exact branch" - a fact git
        // itself attests to, independent of where the dir physically sits - so it authorizes
        // the reap without caring about relocation. A dir that fails this check (already
        // removed, or somehow not on the expected branch) skips the reap: best-effort, never
        // fails the removal below. A dir or HEAD that cannot be read fails the removal instead,
        // so nothing is removed on a read that answered nothing.
        if worktree_on_branch(&self.dir, &self.branch)? {
            if let Ok(base) = std::path::Path::new(&self.dir).canonicalize() {
                crate::reap::reap_authorized(base);
            }
        }
        git(&self.repo, &["worktree", "remove", "--force", &self.dir])?;
        // The sibling cache/fence dirs, unlike `self.dir` above, sit under the ordinary
        // scratch-root containment authority (they are constructed as a sibling of `self.dir`
        // by [`unit_cache_sibling`]/[`review_fence_sibling`], never relocated independently),
        // so they are gated by `self.authorized_root` - the SAME root [`Self::create`] was
        // given for this exact instance (spec 79 round-2 fix), never re-derived here.
        reclaim_cache_sibling(&self.dir, &self.authorized_root);
        Ok(())
    }
}

/// Parse the output of `git status --porcelain -z` into the list of changed
/// destination paths ([`status_records`]).
fn parse_status_z(out: &str) -> Vec<String> {
    status_records(out)
        .into_iter()
        .map(|(_, path)| path.to_string())
        .collect()
}

/// Each record of the output of `git status --porcelain -z`, as its two-character status (`??`
/// for an untracked path) and its destination path, in git's order. Records are
/// NUL-terminated; a rename/copy record is followed by an extra NUL-terminated field holding the
/// original path, which we consume and discard (we want the new path only).
fn status_records(out: &str) -> Vec<(&str, &str)> {
    let mut fields = out.split('\0').filter(|f| !f.is_empty());
    let mut records = Vec::new();
    while let Some(record) = fields.next() {
        // Each record is `XY <path>`: a two-char status, a space, then the path.
        if record.len() < 4 {
            continue;
        }
        let status = &record[..2];
        let path = &record[3..];
        // A rename (`R`) or copy (`C`) in either column carries the original path
        // in the next NUL-separated field; skip it so it is not reported.
        if status.starts_with('R')
            || status.starts_with('C')
            || status[1..].starts_with('R')
            || status[1..].starts_with('C')
        {
            fields.next();
        }
        records.push((status, path));
    }
    records
}

/// Whether a local branch ref exists in the repo. Used by [`Worktree::create`] to
/// decide between creating the unit's deterministic branch and checking out the
/// existing one (reusing a prior window's committed work). Public so the conductor's
/// ADOPTION KEYS ON THE CRITERION check (spec 88) can guard
/// [`Worktree::create_branch_at`] against re-pointing a unit's branch that already
/// exists, and confirm a prior unit's branch is still around before adopting it; also
/// the durable-branch existence check `rigger resume-unit` (spec 88, criterion 3)
/// refuses on when an escalated unit's recorded branch is gone - "refused with the
/// branch name and the reflog hint."
pub fn branch_exists(repo: &str, branch: &str) -> bool {
    branch_present(repo, branch).unwrap_or(false)
}

/// Whether local branch `branch` exists in `repo`, read fail-closed ([`ref_present`]): the
/// conductor decides adopting, quarantining or deleting a unit's branch on this answer, so a read
/// git cannot answer is an error, never a no.
pub fn branch_present(repo: &str, branch: &str) -> Result<bool, Error> {
    ref_present(repo, &format!("refs/heads/{branch}"))
}

/// The CURRENT tip commit sha of local branch `branch` in `repo`, or an error when the
/// branch does not exist. Public so the conductor's ADOPTION KEYS ON THE CRITERION check
/// (spec 88 round 4) can read a prior unit's tip and record it as durable provenance
/// BEFORE seeding the adopting unit's own branch AT that exact sha
/// ([`Worktree::create_branch_at`] pinned to a sha rather than the moving branch name) -
/// closing the crash window between deciding to adopt and creating the branch by making
/// the two agree by construction rather than by re-resolving the (possibly since-moved)
/// branch name a second time.
pub fn branch_tip(repo: &str, branch: &str) -> Result<String, Error> {
    git(repo, &["rev-parse", &format!("refs/heads/{branch}")]).map(|s| s.trim().to_string())
}

/// Delete local branch `branch` of `repo` only while it is at `tip`, the tip a judge read: a
/// branch at another tip, or none, is an error naming what it reads beside `tip`, and a read or
/// a `git branch -D` git refuses (a branch a tree holds among them) is an error in git's words.
pub fn delete_branch_at(repo: &str, branch: &str, tip: &str) -> Result<(), Error> {
    match object_id(repo, &format!("refs/heads/{branch}"))? {
        Some(at) if at == tip => git(repo, &["branch", "-D", branch]).map(drop),
        found => Err(Error(format!(
            "{branch} reads {}, not the judged tip {tip}",
            found.as_deref().unwrap_or("no branch")
        ))),
    }
}

/// The tip of local branch `branch` when its work is LANDED on `onto`, a revision read as it is
/// handed (a branch as `refs/heads/<name>`, so no tag of its name answers for it): the tip is an
/// ancestor of `onto` AND differs from the commit the branch was created at (the oldest
/// entry of its reflog), so a branch that never moved - trivially an ancestor of the branch it
/// was cut from - never reads as landed. `None` whenever either fact cannot be established (no
/// such branch, no reflog), failing closed: `rigger reset --runs` records a unit's terminal
/// event on this answer, and an unprovable landing must leave the unit open.
pub fn landed_branch_tip(repo: &str, branch: &str, onto: &str) -> Option<String> {
    let tip = branch_tip(repo, branch).ok()?;
    let created = cut_at(repo, branch).ok()??;
    let landed = created != tip && is_ancestor(repo, &tip, onto);
    landed.then_some(tip)
}

/// The commit local branch `branch` was created at, the oldest entry of its reflog, or `None`
/// where git kept no log of it.
fn cut_at(repo: &str, branch: &str) -> Result<Option<String>, Error> {
    let moves = logged_moves(repo, &format!("refs/heads/{branch}"), &[])?;
    Ok(moves.into_iter().last().map(|(_, commit)| commit))
}

/// Whether `r` resolves to a commit in `repo` (a branch, tag, remote-tracking ref,
/// or sha). Used by [`Worktree::planned_run_branch_setup`] to distinguish a base ref a
/// run's branch can be cut from from a not-yet-present default (e.g. `origin/main` on a
/// repo with no remote), which plans the cut-from-HEAD fallback rather than an
/// error. Public so a run entry can guard the missing-files base check on a base that
/// actually resolves (an unresolvable base has no tree to look paths up in - checking
/// against it would read as "every path absent" and refuse spuriously).
pub fn ref_resolves(repo: &str, r: &str) -> bool {
    ref_present(repo, r).unwrap_or(false)
}

/// Whether git can hold a branch named `name` (`git check-ref-format refs/heads/<name>`, run in
/// `repo`): `false` only when git answers no, and an error naming the arguments when git cannot
/// answer.
pub fn branch_name_is_valid(repo: &str, name: &str) -> Result<bool, Error> {
    let full = format!("refs/heads/{name}");
    git_affirms(repo, &["check-ref-format", &full])
}

/// Whether `r` resolves to a commit in `repo`, read fail-closed ([`ref_commit`]).
fn ref_present(repo: &str, r: &str) -> Result<bool, Error> {
    ref_commit(repo, r).map(|commit| commit.is_some())
}

/// The commit `r` resolves to in `repo`, read fail-closed through [`object_id`]: `Ok(None)` only
/// when git answers that it resolves to none, and an error when git cannot answer (it cannot
/// start, `repo` cannot be entered or holds no repository, or git ends any other way), so a caller
/// about to clear what sits at a path never reads a failed read as absence.
pub fn ref_commit(repo: &str, r: &str) -> Result<Option<String>, Error> {
    object_id(repo, &format!("{r}^{{commit}}"))
}

/// The id of the object git names `object` in `repo` (`git rev-parse --verify --quiet`), read
/// fail-closed ([`quiet_rev_parse`]): `Ok(None)` only when git answers that it names no such object.
pub fn object_id(repo: &str, object: &str) -> Result<Option<String>, Error> {
    quiet_rev_parse(repo, &[object])
}

/// Whether the file `commit` holds at `path` in `repo` is the text `text`: line for line, whether
/// its lines end in LF or CRLF, or else as git would store `text` at that path, through its clean
/// filter. `None` where `commit` holds nothing there; a read git cannot answer is an error.
pub fn holds_text(repo: &str, commit: &str, path: &str, text: &str) -> Result<Option<bool>, Error> {
    let Some(held) = object_id(repo, &format!("{commit}:{path}"))? else {
        return Ok(None);
    };
    let args = ["cat-file", "blob", &held];
    let copy = git_output(repo, &args, GitOutput::Stdout)
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))?;
    let lf = |text: &str| text.replace("\r\n", "\n");
    Ok(Some(
        lf(&String::from_utf8_lossy(&copy)) == lf(text)
            || stdin_object_id(repo, &["--path", path], text)? == held,
    ))
}

/// What `git rev-parse --verify --quiet <args>` answers in `repo`, read fail-closed:
/// `Ok(Some(answer))` when git names one, `Ok(None)` when git answers that there is none, and an
/// error naming the arguments when git cannot answer (it cannot start, `repo` cannot be entered or
/// holds no repository, or git ends any other way).
fn quiet_rev_parse(repo: &str, args: &[&str]) -> Result<Option<String>, Error> {
    let args = [&["rev-parse", "--verify", "--quiet"], args].concat();
    finish_git_query(start_git(repo, &args))
        .map(|answer| answer.map(|out| String::from_utf8_lossy(&out).trim().to_string()))
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))
}

/// When the branch `base` names was last brought up to date in the repository at `dir`, a clone's
/// copy of a remote's branch or a branch of its own, as far as git kept a record; none where it kept
/// none, and where `base` names no branch.
///
/// Three records tell of it, and the latest of them is the answer. The branch's own (its reflog)
/// holds when it last moved, but nothing of a fetch that found nothing new. `FETCH_HEAD` holds what
/// the last fetch found, whether or not anything was new, and its time is that fetch's; each
/// worktree has one of its own, so all are read. One counts only when it names the remote's branch
/// that `base` is the copy of or, for a branch of the clone's own, the one it follows, found at the
/// commit `base` is at and at that remote's address: a fetch of another branch, or of another
/// remote's branch of that name, names that one alone, and a fetch that failed names none. A
/// remote's branch that never moved since `git clone` made it has neither, and the clone is in the
/// record of the remote's own name.
pub fn last_brought_up_to_date(
    dir: &str,
    base: &str,
) -> Result<Option<std::time::SystemTime>, Error> {
    let named = quiet_rev_parse(dir, &["--symbolic-full-name", base])?.unwrap_or_default();
    let of_the_clone = named.starts_with("refs/heads/");
    let (true, Some(at)) = (
        of_the_clone || named.starts_with("refs/remotes/"),
        ref_commit(dir, base)?,
    ) else {
        return Ok(None);
    };
    // The time of the last entry of `reference`'s reflog that `only` picks.
    let logged = |reference: &str, only: &[&str]| -> Result<_, Error> {
        let moves = logged_moves(dir, reference, &[&["-1"], only].concat())?;
        let last = moves.first().map(|(second, _)| *second);
        Ok(last.map(|s| std::time::UNIX_EPOCH + std::time::Duration::from_secs(s)))
    };
    let moved = logged(&named, &[])?;
    // The remote's branch it is the copy of, or the one it follows.
    let fetched_as = match of_the_clone {
        true => git(dir, &["for-each-ref", "--format=%(upstream)", &named])?,
        false => named,
    };
    let fetched_as = fetched_as.trim().strip_prefix("refs/remotes/");
    let (Some((remote, branch)), Some((common, linked))) = (
        fetched_as.and_then(|branch| branch.split_once('/')),
        admin_dirs(dir).map_err(Error)?,
    ) else {
        return Ok(moved);
    };
    let mut times = vec![moved];
    let name = format!("refs/remotes/{remote}/HEAD");
    if !of_the_clone && ref_present(dir, &name)? {
        times.push(logged(&name, &["--grep-reflog=^clone: "])?);
    }
    let url = git(dir, &["ls-remote", "--get-url", remote])?;
    let found = format!("branch '{branch}' of ");
    for tree in linked.into_iter().chain([common]) {
        let file = tree.join("FETCH_HEAD");
        // The time first: a fetch made between the two reads is then no later than it was.
        let fetched = std::fs::metadata(&file).and_then(|file| file.modified());
        let names = std::fs::read(&file).unwrap_or_default();
        let names_base = String::from_utf8_lossy(&names).lines().any(|line| {
            let mut fields = line.splitn(3, '\t');
            let at_base = fields.next() == Some(&*at);
            let from = fields.nth(1).and_then(|named| named.strip_prefix(&found));
            at_base && from.is_some_and(|from| address(from) == address(url.trim()))
        });
        times.push(fetched.ok().filter(|_| names_base));
    }
    Ok(times.into_iter().max().flatten())
}

/// The address `url` of a remote, less its scheme and what git leaves out of an address it writes to
/// `FETCH_HEAD`: the user and the password, the slashes it ends with, and its `.git`.
fn address(url: &str) -> &str {
    let at = url.split_once("://").map_or(url, |(_, at)| at);
    let host = at.split('/').next().unwrap_or_default();
    let at = &at[host.rfind('@').map_or(0, |user| user + 1)..];
    let at = at.trim_end_matches('/');
    at.strip_suffix(".git").unwrap_or(at).trim_end_matches('/')
}

/// The ref the tree of the unit whose branch is `branch` is kept on ([`Worktree::keep_tree_aside`]):
/// `rigger/kept/<unit>` for `rigger/u/<unit>`. It stands outside the unit branches, so nothing that
/// reads or lands a unit's branch reads it.
pub fn kept_ref(branch: &str) -> String {
    let unit = branch.strip_prefix(UNIT_BRANCHES).unwrap_or(branch);
    format!("{KEPT_REFS}{unit}")
}

/// Whether `kept` holds the tree of the branch `branch` ([`Worktree::keep_tree_aside`]): it was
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
fn held_unit(reference: &str) -> &str {
    [KEPT_REFS, UNIT_BRANCHES]
        .iter()
        .find_map(|namespace| reference.strip_prefix(namespace))
        .unwrap_or(reference)
}

/// Whether `commit` is a keep of `tree` on `parents`: it holds that tree, and its parents are
/// `parents`, in that order.
fn keeps(repo: &str, commit: &str, tree: &str, parents: &[&str]) -> Result<bool, Error> {
    let line = git(repo, &["rev-list", "--parents", "-n1", commit])?;
    if line.split_whitespace().skip(1).ne(parents.iter().copied()) {
        return Ok(false);
    }
    Ok(git(repo, &["rev-parse", &format!("{commit}^{{tree}}")])?.trim() == tree)
}

/// Stand `commit` of `unit`'s under [`orphaned_ref`], unless that ref is there already; answers
/// its name.
fn stand_aside(repo: &str, unit: &str, commit: &str) -> Result<String, Error> {
    let aside = orphaned_ref(unit, commit);
    let full = format!("refs/heads/{aside}");
    if !ref_present(repo, &full)? {
        git(repo, &["update-ref", &full, commit, ""])?;
    }
    Ok(aside)
}

/// Set aside the kept ref of the unit whose branch is `branch` ([`kept_ref`]): its commit moves to
/// [`orphaned_ref`], which only a person or [`reap_held_refs`] removes, and the kept ref is
/// deleted, unless a worktree has it checked out, when it is left as it stands. Answers where the
/// commit now stands aside, or `None` when there is no kept ref. A repeat after a cut-off one
/// finishes it.
pub fn set_kept_aside(repo: &str, branch: &str) -> Result<Option<String>, Error> {
    set_held_aside(repo, &kept_ref(branch))
}

/// The branches the speculation lanes past 0 of the unit whose branch is `branch` left in `repo`
/// ([`lane_name`]).
pub fn lane_branches(repo: &str, branch: &str) -> Result<Vec<String>, Error> {
    let mut lanes = branch_names_under(repo, UNIT_BRANCHES)?;
    lanes.retain(|name| lane_unit(name) == Some(branch));
    Ok(lanes)
}

/// Set aside each of `lanes` ([`lane_branches`]), as [`set_kept_aside`] sets a kept ref aside.
pub fn set_lanes_aside(repo: &str, lanes: &[String]) -> Result<(), Error> {
    lanes
        .iter()
        .try_for_each(|lane| set_held_aside(repo, lane).map(drop))
}

/// [`set_kept_aside`] for the kept ref or the lane's branch `kept`, short form.
fn set_held_aside(repo: &str, kept: &str) -> Result<Option<String>, Error> {
    let full = format!("refs/heads/{kept}");
    let Some(tip) = ref_commit(repo, &full)? else {
        return Ok(None);
    };
    let aside = stand_aside(repo, held_unit(kept), &tip)?;
    if !checked_out_branches(repo)?.contains(kept) {
        git(repo, &["update-ref", "-d", &full, &tip])?;
    }
    Ok(Some(aside))
}

/// THE UNIT'S KEEPS GO WITH ITS LANDING: called where the branch `branch` of a unit whose work
/// has landed is reaped, `keeps` the trees the unit's record names ([`Kept`]). Each kept ref of
/// the unit's, its own ([`kept_ref`]) and each one a recorded keep names, is deleted when its
/// tip is a recorded keep and set aside ([`set_kept_aside`]) when it is not, so a commit a
/// person made on it, or a keep no record names, is never lost. Each recorded keep standing
/// aside, under the [`orphaned_ref`] of its commit or the name it landed under while its kept ref
/// was checked out, is deleted while it still holds that commit. A ref a worktree has checked out
/// is left as it stands, and no other ref is read: another lineage's ref sharing the unit's
/// prefix holds no recorded commit, and a record naming a ref outside the held namespaces
/// names nothing this deletes.
pub fn reap_keeps(repo: &str, branch: &str, keeps: &[Kept]) -> Result<(), Error> {
    reap_named(repo, vec![kept_ref(branch)], keeps)
}

/// The keeps a speculation group made of its lanes git refused ([`Worktree::keep_lane_aside`]),
/// dropped once another lane settled the group without landing the unit: [`reap_keeps`] over
/// the refs the keeps name alone, so the unit's own kept ref, holding a keep of an earlier
/// attempt that goes when the unit lands, is not read.
pub fn drop_keeps(repo: &str, keeps: &[Kept]) -> Result<(), Error> {
    reap_named(repo, Vec::new(), keeps)
}

/// [`reap_keeps`] over the kept refs `kept_refs` and each one a keep of `keeps` names.
fn reap_named(repo: &str, mut kept_refs: Vec<String>, keeps: &[Kept]) -> Result<(), Error> {
    let checked_out = checked_out_branches(repo)?;
    let recorded = |tip: &str| keeps.iter().any(|k| k.commit == tip);
    for k in keeps {
        if k.reference.starts_with(KEPT_REFS) && !kept_refs.contains(&k.reference) {
            kept_refs.push(k.reference.clone());
        }
    }
    for kept in &kept_refs {
        let full = format!("refs/heads/{kept}");
        match ref_commit(repo, &full)? {
            Some(_) if checked_out.contains(kept) => {}
            Some(tip) if recorded(&tip) => {
                git(repo, &["update-ref", "-d", &full, &tip])?;
            }
            Some(_) => {
                set_held_aside(repo, kept)?;
            }
            None => {}
        }
    }
    for k in keeps {
        let aside = match k.reference.strip_prefix(KEPT_REFS) {
            Some(unit) => orphaned_ref(unit, &k.commit),
            None => k.reference.clone(),
        };
        let full = format!("refs/heads/{aside}");
        if aside.starts_with(ORPHANED_REFS)
            && !checked_out.contains(&aside)
            && ref_commit(repo, &full)?.as_deref() == Some(k.commit.as_str())
        {
            git(repo, &["update-ref", "-d", &full, &k.commit])?;
        }
    }
    Ok(())
}

/// Every branch of `repo` under `refs/heads/<prefix>` for each of `prefixes` (each keeping its
/// trailing `/`, so a branch at any depth below it is listed), each with its tip, sorted by name.
/// Each is read by its full name and named without `refs/heads/`, never by git's short name, which
/// grows a prefix beside a same-named tag or remote ref.
pub fn branches_under(repo: &str, prefixes: &[&str]) -> Result<Vec<(String, String)>, Error> {
    let patterns: Vec<String> = prefixes.iter().map(|p| format!("refs/heads/{p}")).collect();
    let mut args = vec!["for-each-ref", "--format=%(refname) %(objectname)"];
    args.extend(patterns.iter().map(String::as_str));
    let listed = git(repo, &args)?;
    let mut branches: Vec<(String, String)> = listed
        .lines()
        .filter_map(|line| line.trim().rsplit_once(' '))
        .filter_map(|(full, tip)| Some((full.strip_prefix("refs/heads/")?, tip)))
        .map(|(name, tip)| (name.to_string(), tip.to_string()))
        .collect();
    branches.sort();
    Ok(branches)
}

/// Every ref rigger holds aside in `repo`, kept ([`KEPT_REFS`]) and orphaned ([`ORPHANED_REFS`]),
/// each with its tip, sorted by name ([`branches_under`]).
pub fn held_refs(repo: &str) -> Result<Vec<(String, String)>, Error> {
    branches_under(repo, &[KEPT_REFS, ORPHANED_REFS])
}

/// Every review branch ([`REVIEW_BRANCHES`]) of `repo`, sorted by name ([`branches_under`]). A
/// listing git refuses is an error.
pub fn review_branches(repo: &str) -> Result<Vec<String>, Error> {
    branch_names_under(repo, REVIEW_BRANCHES)
}

/// Every item branch ([`ITEM_BRANCHES`](rigger_domain::ledger::ITEM_BRANCHES)) of `repo`, sorted
/// by name ([`branches_under`]): what `rigger reset --runs` judges for deletion. A listing git
/// refuses is an error.
pub fn item_branches(repo: &str) -> Result<Vec<String>, Error> {
    branch_names_under(repo, rigger_domain::ledger::ITEM_BRANCHES)
}

/// The names of the branches of `repo` under `prefix` ([`branches_under`]), without their tips.
fn branch_names_under(repo: &str, prefix: &str) -> Result<Vec<String>, Error> {
    branches_under(repo, &[prefix])
        .map(|branches| branches.into_iter().map(|(name, _)| name).collect())
}

/// Delete every ref rigger holds aside ([`held_refs`]) whose tip `head`'s history holds, so it holds
/// nothing `head` lacks; answers the refs deleted. A ref holding commits `head` lacks stays, and so
/// does one a worktree has checked out.
pub fn reap_held_refs(repo: &str, head: &str) -> Result<Vec<String>, Error> {
    let checked_out = checked_out_branches(repo)?;
    let mut reaped = Vec::new();
    for (name, tip) in held_refs(repo)? {
        let full = format!("refs/heads/{name}");
        if !checked_out.contains(&name) && in_history(repo, &tip, head)? {
            git(repo, &["update-ref", "-d", &full, &tip])?;
            reaped.push(name);
        }
    }
    Ok(reaped)
}

/// Remove the file at `path` when it is there; any other failure is an error naming the path.
fn remove_if_present(path: &std::path::Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(step_failed(format!("removing {}", path.display()), e))
        }
        _ => Ok(()),
    }
}

/// Whether the repo-relative `path` exists in the tree of the commit `base_ref` names -
/// as either a blob (file) or a sub-tree (directory). Implemented with
/// `git cat-file -e <base_ref>:<path>`, which exits 0 when the object is present and
/// non-zero (with a captured, non-leaking diagnostic) when it is absent or `base_ref`
/// does not resolve. A run entry uses this to check the files a spec names against the base
/// the run is anchored on, so an obviously-wrong base (none of them present) is refused before
/// the run parks its first unit (spec 18).
/// Callers must have already confirmed `base_ref` resolves (see [`ref_resolves`]); against
/// an unresolvable ref every path reads as absent.
pub fn path_in_ref(repo: &str, base_ref: &str, path: &str) -> bool {
    run_git(repo, &["cat-file", "-e", &format!("{base_ref}:{path}")]).is_ok()
}

/// Whether the commit git just failed to make in `dir` would have recorded no change: the index
/// holds what HEAD does ([`index_is_head`]) and no merge is in progress, since a commit that
/// concludes a merge records the merge whatever its tree. A state git cannot read answers no, so
/// the commit's own failure stands.
fn nothing_to_commit(dir: &str) -> bool {
    matches!(ref_present(dir, "MERGE_HEAD"), Ok(false)) && index_is_head(dir).unwrap_or(false)
}

/// Whether the index of the tree at `dir` holds what HEAD does, whatever the tree holds beside
/// it: an untracked file and an edit not staged are no part of the index, and a file only marked
/// to be added (`git add -N`) reads as absent from it, as a commit takes it. A submodule's change
/// counts though its configuration hides it from a diff.
fn index_is_head(dir: &str) -> Result<bool, Error> {
    git_affirms(
        dir,
        &[
            "diff-index",
            "--cached",
            "--quiet",
            "--ignore-submodules=none",
            "--ita-invisible-in-index",
            "HEAD",
        ],
    )
}

/// Why git refused to fast-forward the checkout at `repo` to `branch`, read from the state it left
/// as it was: the tip moved when `branch`'s history does not hold HEAD, else the paths in the way
/// ([`paths_in_the_way`]). `None` when neither explains it, or when a merge or a cherry-pick is
/// not concluded there, which git refuses to merge over wherever the tip stands.
fn refused_landing(repo: &str, branch: &str) -> Result<Option<LandOutcome>, Error> {
    if !unmerged_paths(repo)?.is_empty()
        || ref_present(repo, "MERGE_HEAD")?
        || ref_present(repo, "CHERRY_PICK_HEAD")?
    {
        return Ok(None);
    }
    if !in_history(repo, "HEAD", branch)? {
        return Ok(Some(LandOutcome::TipMoved));
    }
    let paths = paths_in_the_way(repo, branch)?;
    Ok((!paths.is_empty()).then_some(LandOutcome::Blocked(paths)))
}

/// The local files a fast-forward of the checkout at `repo` to `branch` would overwrite, sorted,
/// each once. Of the paths at which `branch` differs from both HEAD and the index, a tracked one
/// is in the way when its file holds an edit no commit records, a directory in its place included
/// and a file only gone from the checkout aside; and where the index holds none, the file standing
/// there or in place of one of its directories is, unless git ignores it or `branch` itself
/// removes it. That file is looked for on disk: `git status` lists neither a FIFO nor a file
/// inside a nested repository. Nor does it list an edit to a file whose index entry is marked to
/// hide one ([`hidden_paths`]), which the merge refuses to overwrite all the same.
fn paths_in_the_way(repo: &str, branch: &str) -> Result<Vec<String>, Error> {
    let top = std::path::Path::new(repo);
    let changed = changed_between(repo, "HEAD", branch)?;
    let read = status_read(repo, &["--no-renames", "--untracked-files=no"], &[])?;
    let edits: std::collections::HashMap<&str, &str> = status_records(&read.records)
        .into_iter()
        .map(|(status, path)| (path, status))
        .collect();
    let args = ["diff-index", "--cached", "--name-status", "-z", branch];
    let unheld = name_status_entries(&git(repo, &args)?)
        .ok_or_else(|| git_failed(&args, "its listing ends inside an entry"))?;
    let hidden = hidden_paths(repo)?;
    let mut in_the_way = std::collections::BTreeSet::new();
    for (status, _, path) in unheld {
        if !changed.contains(&path) {
            continue;
        }
        if let Some(edit) = edits.get(path.as_str()) {
            if *edit != " D" || !is_gone(&top.join(&path)) {
                in_the_way.insert(path);
            }
        } else if status == 'D' {
            // In the branch and not in the index.
            if let Some(file) = file_standing_at(top, &path) {
                let removed = file != path && changed.contains(file);
                if !removed && !is_ignored(repo, file)? {
                    in_the_way.insert(file.to_string());
                }
            }
        } else if hidden.contains(&path) && differs_from_index(repo, &path)? {
            in_the_way.insert(path);
        }
    }
    Ok(in_the_way.into_iter().collect())
}

/// The tracked paths of the checkout at `repo` whose edits `git status` does not list, their index
/// entries marked assume-unchanged (a lowercase tag of `git ls-files -v`) or skip-worktree (`S`).
fn hidden_paths(repo: &str) -> Result<std::collections::HashSet<String>, Error> {
    Ok(git(repo, &["ls-files", "-v", "-z"])?
        .split('\0')
        .filter_map(|record| record.split_once(' '))
        .filter(|(tag, _)| *tag == "S" || tag.starts_with(|c: char| c.is_ascii_lowercase()))
        .map(|(_, path)| path.to_string())
        .collect())
}

/// Whether what stands at the tracked `path` of the checkout at `repo` is not what the index holds
/// there, whatever its entry is marked: a file of other content or mode, or no file at all but
/// something in its place. Nothing standing there is no difference.
fn differs_from_index(repo: &str, path: &str) -> Result<bool, Error> {
    let top = std::path::Path::new(repo);
    if file_standing_at(top, path) != Some(path) {
        return Ok(!is_gone(&top.join(path)));
    }
    let (held, standing) = (format!(":0:{path}"), literal_pathspec(path));
    let args = ["diff", "--quiet", "--no-ext-diff", &held, "--", &standing];
    Ok(!git_affirms(repo, &args)?)
}

/// Whether nothing stands at `path`, its directory there or not. A file in place of one of its
/// directories is something standing in its way, as git reads it.
fn is_gone(path: &std::path::Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The file, of any kind but a directory, standing under `top` at `path` or in place of one of
/// its directories.
fn file_standing_at<'a>(top: &std::path::Path, path: &'a str) -> Option<&'a str> {
    path.match_indices('/')
        .map(|(at, _)| &path[..at])
        .chain([path])
        .find(|p| {
            top.join(p)
                .symlink_metadata()
                .is_ok_and(|file| !file.is_dir())
        })
}

/// Whether git ignores the untracked `path` of the checkout at `repo`. The leading `./` keeps git
/// from reading a path that starts with `:` as pathspec magic.
fn is_ignored(repo: &str, path: &str) -> Result<bool, Error> {
    git_affirms(repo, &["check-ignore", "-q", "--", &format!("./{path}")])
}

/// Whether the cherry-pick git stopped in `repo` stopped on a conflict: a path is unmerged, or the
/// pick in progress records a resolution `rerere` staged by itself. A pick that starts clears the
/// resolutions an earlier merge left recorded, so with one in progress they are its own.
fn pick_in_conflict(repo: &str) -> Result<bool, Error> {
    Ok(!unmerged_paths(repo)?.is_empty()
        || (ref_present(repo, "CHERRY_PICK_HEAD")?
            && !git(repo, &["ls-files", "--resolve-undo"])?.is_empty()))
}

/// Whether the cherry-pick git stopped in `repo` stopped on a commit that changes nothing there:
/// one is in progress, not in conflict ([`pick_in_conflict`]), and the index holds what HEAD does
/// ([`index_is_head`]).
fn pick_is_empty(repo: &str) -> Result<bool, Error> {
    Ok(ref_present(repo, "CHERRY_PICK_HEAD")? && !pick_in_conflict(repo)? && index_is_head(repo)?)
}

/// The raw bytes `path` holds in the tree of `git_ref` within `repo`, or `None` when
/// `git_ref` does not resolve or does not carry that path. Implemented as `git show
/// <ref>:<path>`, reading ONLY its stdout - unlike the [`run_git`]/[`git`] primitives this
/// module mostly builds on (which fold stdout and stderr together for diagnostics), a
/// caller here wants a file's real content, never diagnostic text mixed into it. Used by the
/// conductor's land-refused lesson (spec 103 criterion 8) to find any unit branch whose tip
/// already carries byte-identical content at a path a refused landing was blocked by.
pub fn blob_at(repo: &str, git_ref: &str, path: &str) -> Option<Vec<u8>> {
    let out = crate::subprocess::git_in(repo)
        .and_then(|mut git| git.args(["show", &format!("{git_ref}:{path}")]).output())
        .ok()?;
    out.status.success().then_some(out.stdout)
}

/// The failure of the git command whose arguments are `args`, run under `root`, for the cause
/// `why`: `git <args> in <root> failed`, then `why` ([`step_failed`]), spelled from the argument
/// vector the process ran or could not start with, so the text names the command that failed.
pub(crate) fn git_failure(args: &[&str], root: &std::path::Path, why: &str) -> Error {
    step_failed(format!("git {} in {}", args.join(" "), root.display()), why)
}

/// The one `git cat-file --batch` process the code store's tree source reads its blobs from:
/// started once for a repository, asked for one object at a time, and ended by
/// closing its standard input and waiting for it on every exit path - when this is dropped -
/// never by a signal. It runs with `GIT_NO_LAZY_FETCH=1`, so a blob a partial clone has not
/// fetched is one git does not hold, never a network read.
pub struct BlobBatch {
    /// The process, holding the standard input the requests are written to.
    process: std::process::Child,
    /// The process's standard output, the answers.
    answers: std::io::BufReader<std::process::ChildStdout>,
}

impl BlobBatch {
    /// Start the batch process as `git`, a git command run in `root`, over the repository holding
    /// `root` ([`BLOB_BATCH`], its start read by [`batch_answer`]), or answer none when `root` lies
    /// in no repository ([`crate::discover::rev_parse`]), so no object database stands there to
    /// ask. Where git refuses inside a repository, and where a batch `git` cannot start there, the
    /// start fails, naming the command, the root and the cause.
    pub fn start(
        root: &std::path::Path,
        mut git: std::process::Command,
    ) -> Result<Option<Self>, Error> {
        use crate::discover::{rev_parse, Location};
        use std::process::Stdio;

        if rev_parse(root, Location::CommonDir)
            .map_err(Error)?
            .is_none()
        {
            return Ok(None);
        }
        batch_answer(
            root,
            git.args(BLOB_BATCH)
                .env("GIT_NO_LAZY_FETCH", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn(),
        )
    }

    /// The bytes of the object `id` names, or none when the repository does not hold it:
    /// whatever made git answer `missing` for it (an absent object, a loose object whose header
    /// is corrupt), and an `id` that is not all hexadecimal digits, which is never written to
    /// the process, so no id can read as two requests. A process that stopped before its answer
    /// was whole - it died, as git dies on a loose object whose body is truncated - fails the
    /// read, naming the object and its remedy.
    pub fn blob(&mut self, id: &str) -> Result<Option<Vec<u8>>, Error> {
        if !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        self.answer(id).ok_or_else(|| {
            Error(format!(
                "git cat-file --batch stopped while answering object {id}: restore the object \
                 or remove it, after which git answers it missing and its entry resolves from \
                 the tree"
            ))
        })
    }

    /// Ask the process for the object `id` and read its whole answer: the object's bytes, or
    /// none for an answer that carries no size (`<id> missing`). `None` when the process
    /// stopped before the answer was whole.
    fn answer(&mut self, id: &str) -> Option<Option<Vec<u8>>> {
        use std::io::{BufRead, Read, Write};

        let requests = self.process.stdin.as_mut()?;
        writeln!(requests, "{id}").ok()?;
        requests.flush().ok()?;
        // `<id> <type> <size>` for an object git holds, then its bytes and one line break.
        let header = self.answers.by_ref().lines().next()?.ok()?;
        let Some(size) = header
            .rsplit(' ')
            .next()
            .and_then(|size| size.parse::<usize>().ok())
        else {
            return Some(None);
        };
        let mut bytes = vec![0; size + 1];
        self.answers.read_exact(&mut bytes).ok()?;
        bytes.truncate(size);
        Some(Some(bytes))
    }
}

/// The arguments of the one batch process a [`BlobBatch`] reads its blobs from.
const BLOB_BATCH: [&str; 2] = ["cat-file", "--batch"];

/// What the start of the batch process under `root` - a repository, as discovery found -
/// answers, its spawn having answered `spawned`: the batch over a process that started, and for
/// one that could not a failure naming the batch's command, the root and the cause
/// ([`git_failure`]).
fn batch_answer(
    root: &std::path::Path,
    spawned: std::io::Result<std::process::Child>,
) -> Result<Option<BlobBatch>, Error> {
    let mut process = spawned.map_err(|e| git_failure(&BLOB_BATCH, root, &e.to_string()))?;
    Ok(process.stdout.take().map(|answers| BlobBatch {
        answers: std::io::BufReader::new(answers),
        process,
    }))
}

impl Drop for BlobBatch {
    /// End the process through its own handle: waiting closes its standard input first, at
    /// which `git cat-file --batch` exits, and then reaps it.
    fn drop(&mut self) {
        let _ = self.process.wait();
    }
}

/// Every unit branch (`rigger/u/*`) currently present in `repo`, sorted for determinism
/// ([`branches_under`]). Empty when git is unavailable or `repo` is not a repository. Used by the
/// conductor's land-refused lesson (spec 103 criterion 8) to search every unit's branch for one
/// whose tip already carries the content a refused landing was blocked by, and by `rigger
/// validate`'s residue scan to flag unit branches no live unit owns.
pub fn unit_branches(repo: impl AsRef<std::ffi::OsStr>) -> Vec<String> {
    branch_names_under(&repo.as_ref().to_string_lossy(), UNIT_BRANCHES).unwrap_or_default()
}

/// The name of the branch checked out in the tree or repository at `dir`, or `None` on a
/// detached HEAD. An unborn HEAD (a fresh repo with no commit) still names its branch. A HEAD git
/// cannot read is an error naming `dir`, never a detached HEAD.
pub fn current_branch(dir: &str) -> Result<Option<String>, Error> {
    let args = ["symbolic-ref", "-q", "HEAD"];
    match run_git_with_status(dir, &args) {
        Ok(head) => {
            let head = head.trim();
            Ok(Some(
                head.strip_prefix("refs/heads/").unwrap_or(head).to_string(),
            ))
        }
        // `symbolic-ref -q` exits 1, saying nothing, exactly when HEAD is detached.
        Err((Some(1), _)) => Ok(None),
        Err((_, out)) => Err(step_failed(
            format!("reading the branch checked out at {dir}"),
            git_failed(&args, out).0,
        )),
    }
}

/// Whether the repository holding `dir` has any remote, whatever its name. A name that git's
/// configuration mentions with no URL, as a person's own can, is no remote. A repository git
/// cannot be asked about is an error, never one with no remote.
pub fn has_remote(dir: &str) -> Result<bool, Error> {
    // Each line is `<name>\t<url>`, the URL empty for a name with none.
    let listed = git(dir, &["remote", "-v"])?;
    let mut urls = listed.lines().filter_map(|line| line.split_once('\t'));
    Ok(urls.any(|(_, url)| !url.trim().is_empty()))
}

// UNIT_WORKTREE_PREFIX, UNIT_CACHE_PREFIX, unit_cache_sibling, UNIT_GATE_SCRATCH_PREFIX,
// UNIT_REVIEW_CACHE_PREFIX, unit_scratch_slug and unit_sibling are defined in `crate::spawn` (spec 93, criterion 1) rather
// than
// here: `spawn::WaveItem::from` (a PURE fold, part of the `core` lane) needs
// `unit_cache_sibling`, and this module is `store`-gated (real git/filesystem
// operations) and excluded from `core`. Re-exported so this module's own ~30 call
// sites are unaffected.
pub use crate::spawn::{
    unit_cache_sibling, unit_scratch_slug, unit_sibling, ITEM_TREE_PREFIX, REVIEW_TREE_PREFIX,
    UNIT_CACHE_PREFIX, UNIT_GATE_SCRATCH_PREFIX, UNIT_REVIEW_CACHE_PREFIX, UNIT_WORKTREE_PREFIX,
};

/// The shared gate build cache's directory NAME directly under the scratch root (spec 77
/// Problem statement: the driver's own `CARGO_TARGET_DIR`, observed at up to 39G) - the
/// ambient/inherited target any gate build with no per-unit `target_dir` override
/// ([`unit_cache_sibling`]'s `None` case) builds into. Named ONCE here so `rigger reset
/// --build-cache` (spec 77 criterion 5), the run-teardown reap
/// ([`crate::worktree::shared_build_cache_guard_path`]'s sibling authority) and every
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
/// (unlike [`unit_cache_sibling`]'s unit-worktree case, which `gate::ExecRunner::run`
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

/// Reclaim the per-unit build cache that is a SIBLING of the unit worktree at `worktree_dir`
/// (Gap 19) - the ONE mutation authority for cache reclamation, called from every worktree
/// removal path: [`Worktree::remove`] (the dominant graceful teardown) and
/// [`reclaim_worktree_on_branch`] (the resume-path branch GC). A no-op for any dir that owns
/// no such cache (a review worktree, or a unit whose gates never ran cargo, has none).
/// Best-effort: a failed reclaim of a throwaway cache must never fail worktree teardown.
///
/// Also reclaims the gate store fence's own sibling scratch dir (spec 70 criterion 3,
/// `cargo-target-<slug>{gate::STORE_FENCE_SUFFIX}`) at the SAME coordinate: `gate::
/// ExecRunner::run` derives it as a further-suffixed sibling of this same cache path
/// whenever a unit-worktree gate runs with a non-empty target_dir (the everyday case), and
/// nothing else on any path ever removes it - left alone, it is a live sqlite events.db
/// (plus WAL/SHM) orphaned forever on every such gate run. Reclaiming it HERE, in the one
/// authority already reclaiming its `cargo-target-<slug>` sibling, means every current and
/// future call site inherits the fix uniformly rather than needing its own copy.
///
/// Widened (spec 70, u4 round 2 fix for
/// `adv-u3c70-reclaim-shares-the-same-exclusion-fix-fence-alone-leaks`): a standalone
/// review worktree owns no `cargo-target-<slug>` cache above, but now that
/// `gate::ExecRunner::run` fences its store resolution too (via [`review_fence_sibling`]),
/// it owns THAT fence sibling and must be reclaimed here in lockstep - `Worktree::remove`
/// runs for both worktree kinds (its own doc comment), so fixing only the fence half
/// without widening this reclaim half in the SAME change would leave a newly-created,
/// previously-nonexistent leak on every review-worktree gate run.
///
/// Reaps each sibling before removing it (spec 79, criterion 1 - "even the exemplar leaks
/// here": [`Worktree::remove`] already reaps the worktree dir itself, but a real gate build
/// pointed at the cache dir, or a fenced courier that opened the fence dir's sqlite store,
/// can still be alive when the worktree it is a sibling of is torn down; a bare removal here
/// would outlive that process's now-deleted cwd exactly like the worktree dir itself would).
///
/// `authorized_root` is the caller's independently-resolved scratch root (spec 79 round-2
/// fix, `arch-u79c1-reap-dir-before-removal-self-authorizes` / `sdet-u79c1-authorized-root-
/// tautology`, both UPHELD): passed straight through to [`reap_dir_before_removal`] for
/// every sibling, NEVER re-derived from `worktree_dir`'s own position. Every call site
/// already has this value to hand ([`Worktree::remove`]/[`Worktree::discard`] carry or take
/// it, [`sweep_terminal`] already resolves it to confirm each candidate lies under it,
/// [`reclaim_worktree_on_branch`]'s caller resolves it the same way `Worktree::create`'s
/// callers do).
fn reclaim_cache_sibling(worktree_dir: &str, authorized_root: &str) {
    for sibling in scratch_siblings(worktree_dir) {
        reap_then_remove_scratch(&sibling, authorized_root);
    }
}

/// The scratch dirs that serve the worktree at `worktree_dir` beside it, in the order
/// [`reclaim_cache_sibling`] reclaims them: a unit worktree's store fence and build cache
/// (`cargo-target-<slug>{gate::STORE_FENCE_SUFFIX}`, `cargo-target-<slug>`), a review worktree's
/// store fence ([`review_fence_sibling`]), a unit's review build cache (`review-target-<slug>`,
/// the sibling that holds every reviewer's own build cache) and its gate scratch root
/// (`rigger-gate-<slug>`, spec 113). The one derivation of what goes with a worktree, read by
/// every removal path and by the sweeps' rule for what a tree git marks keeps ([`kept_by_git`]).
fn scratch_siblings(worktree_dir: &str) -> Vec<String> {
    let cache = unit_cache_sibling(worktree_dir);
    let unit_fence = cache
        .as_ref()
        .map(|cache| format!("{cache}{}", crate::gate::STORE_FENCE_SUFFIX));
    [
        unit_fence,
        cache,
        review_fence_sibling(worktree_dir),
        unit_sibling(worktree_dir, UNIT_REVIEW_CACHE_PREFIX),
        unit_sibling(worktree_dir, UNIT_GATE_SCRATCH_PREFIX),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// Reap any process rooted in the scratch dir `dir` through [`reap_dir_before_removal`], under
/// the caller's independently resolved `authorized_root`, then remove it. Best-effort: a failed
/// removal of throwaway scratch never fails the caller.
fn reap_then_remove_scratch(dir: &str, authorized_root: &str) {
    reap_dir_before_removal(dir, authorized_root);
    let _ = std::fs::remove_dir_all(dir);
}

/// Reclaim the gate scratch root (`rigger-gate-<slug>`) that is a SIBLING of the unit worktree
/// at `worktree_dir` (spec 113, THE GATE SCRATCH ROOT HAS ONE LIFECYCLE): reap any process
/// still rooted in it, under the caller's independently resolved `authorized_root`, then remove
/// it ([`reap_then_remove_scratch`]). [`reclaim_cache_sibling`] reclaims it with the unit's
/// other siblings; this serves the conductor's post-merge reclaim (the root a passing post-merge
/// re-gate was handed goes at the landing, even when the worktree at that path was already
/// removed). A no-op for any dir that is not a unit worktree, and for a root already gone.
/// Best-effort: a failed removal of a throwaway root never fails the caller.
pub fn reclaim_gate_scratch_sibling(worktree_dir: &str, authorized_root: &str) {
    if let Some(root) = unit_sibling(worktree_dir, UNIT_GATE_SCRATCH_PREFIX) {
        reap_then_remove_scratch(&root, authorized_root);
    }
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

/// Sweep the scratch root's TERMINAL worktrees: prune stale registrations ([`prune_gone`], which
/// keeps a tree git marks `prunable` with its dir there), then remove
/// every registered worktree under `root` whose branch tip is already an ancestor of
/// `run_branch` - integrated, so the worktree
/// serves no in-flight unit. Unmerged branches are in-flight checkpoints and are left
/// alone, and so is an ITEM's tree, as the run branch's own is: a tree whose directory name
/// starts with [`ITEM_TREE_PREFIX`], on any branch, and a tree on a branch under
/// [`ITEM_BRANCHES`](rigger_domain::ledger::ITEM_BRANCHES), under any name. A review tree is left
/// too, for [`remove_review_trees`], which judges each one whatever its branch carries. Returns how
/// many worktrees were removed. This is the "the loop cleans up after itself" half of Gap 14:
/// crashed or superseded run processes leak worktrees, and integrate-time removal alone never
/// reclaims them.
///
/// Removing a UNIT worktree also reclaims its sibling per-unit build cache
/// (`cargo-target-<slug>`, Gap 19) via [`reclaim_cache_sibling`]. This is the CRASH-recovery
/// half: a run process killed before it reached [`Worktree::remove`] leaves its worktree
/// still registered, so the graceful reclamation never ran and the sweep must reclaim the
/// cache here. On the dominant graceful path [`Worktree::remove`] already reclaimed it, so
/// this sweep never sees that worktree at all. Reclamation is best-effort and never aborts
/// the sweep.
/// `live_branches` is the `rigger/u/<slug>` set of the CURRENT run's non-terminal units (the
/// same run-scoped fold the conductor already reads to decide liveness elsewhere - see
/// `current_run_units` in the `rigger` binary), never a process-memory list. The merged-only ancestry
/// rule alone is not sufficient: a PARKED unit whose attempt produced an EMPTY diff has a
/// branch tip that IS an ancestor of `run_branch` (trivially - it never advanced past it)
/// while the unit is still live in review, so `live_branches` is checked BEFORE the ancestry
/// test and spares such a worktree outright; a merged-or-dead, not-live worktree is still
/// reclaimed exactly as before.
///
/// `events` is the SAME current-run-scoped slice `live_branches` was folded from (spec 83,
/// criterion 1: THE FENCE). Both pre-existing signals above can still read a branch as
/// terminal while a STRAGGLER spawn for the identical unit keeps working the very worktree
/// this loop is about to remove (the deciding verdict integrates the unit while a slower
/// confirmatory review lens is still running - the observed `u81c1` bug); [`spawn_fence`]
/// closes that gap by consulting the unit's LATEST requested spawn directly. A branch with NO
/// recorded spawn at all ([`SpawnFence::NoSpawn`]) sweeps exactly as before -
/// the fence has nothing to add and must never itself become a reason dead residue lingers.
/// Every fence-relevant decision (kept in flight, or removed with its terminal/hung evidence)
/// is printed, so a worktree's vanish - or its being spared - is attributable from the run's
/// own log output after the fact.
///
/// `declared_units` (spec 89, criterion 1, round 2 fix) is the `rigger/u/<slug>` set of the
/// stages the caller's workflows declare, which for a run start is the union of the main
/// checkout's workflow's stages and the item's - config, never the event log - so it stays
/// populated even at this project's very first run, before a single event has ever been
/// recorded. It narrows ONLY the dirty-spare exception below to a unit one of those workflows
/// actually declares: an unrelated, genuinely dead branch (a prior run's leftover, a hand-made
/// test fixture) that happens to also be dirty is still reclaimed exactly as before this fix -
/// dirtiness alone is not evidence of a halted spawn worth protecting; dirtiness on a branch
/// either definition still claims is.
pub fn sweep_terminal(
    repo: &str,
    root: &str,
    run_branch: &str,
    live_branches: &std::collections::HashSet<String>,
    declared_units: &std::collections::HashSet<String>,
    events: &[Event],
) -> Result<usize, Error> {
    sweep_terminal_logged(
        repo,
        root,
        run_branch,
        live_branches,
        declared_units,
        events,
        &mut |line| rigger_process::whole_line::say(format_args!("{line}")),
    )
}

/// [`sweep_terminal`]'s real body, with its evidence lines routed through an injected `log`
/// sink instead of a hardcoded `eprintln!` (strict DI, per this crate's own discipline: no
/// hardcoded I/O a test cannot observe) - production wires stderr; the fence's own test
/// module wires a `Vec<String>` collector so a KEPT vs. REMOVED decision's evidence text is
/// itself an assertable fact, not merely a side effect no test can see.
pub fn sweep_terminal_logged(
    repo: &str,
    root: &str,
    run_branch: &str,
    live_branches: &std::collections::HashSet<String>,
    declared_units: &std::collections::HashSet<String>,
    events: &[Event],
    log: &mut dyn FnMut(&str),
) -> Result<usize, Error> {
    // Serialize this WHOLE sweep - the prune below and every candidate's own `git worktree
    // remove --force` in the loop - against every other in-process admin-directory mutation
    // this process makes for the SAME repository (spec 103 checkin round 4; see
    // `repo_admin_lock`'s doc comment). The prune reads git's marks first ([`prune_gone`]), so
    // a tree git marks `prunable` with its dir there keeps its registration for the check below.
    let repo_lock = repo_admin_lock(repo);
    let _repo_guard = repo_lock.lock().unwrap();
    prune_gone(repo, root)?;
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut removed = 0;
    for entry in listed(&out) {
        let review = review_branch_of(&entry).is_some();
        let Some(branch) = entry.branch else { continue };
        let d = entry.path;
        // A candidate lies strictly under the work root, compared as resolved paths: a sibling
        // whose path merely begins with the root's text is not under it.
        let under =
            crate::reap::strictly_under(std::path::Path::new(d), std::path::Path::new(root));
        // A speculation lane's tree answers as its unit's too ([`owner_names`]).
        let owners: Vec<&str> = owner_names(branch).collect();
        if under.is_none()
            || branch == run_branch
            || branch.starts_with(rigger_domain::ledger::ITEM_BRANCHES)
            || std::path::Path::new(d)
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with(ITEM_TREE_PREFIX))
            || review
            || owners.iter().any(|owner| live_branches.contains(*owner))
            || !is_ancestor(repo, branch, run_branch)
        {
            continue;
        }
        // A tree git marks (`locked`: an add git did not finish, or a lock a person set;
        // `prunable` with its dir there: a remove git did not finish, or a lost link) is not the
        // sweep's to take: nothing in it or beside it is reaped or removed ([`kept_by_git`]'s
        // rule, the one the orphan sweep keeps by), and the trees after it are still swept.
        if let Some(why) = kept_by_mark(&out, d) {
            log(&format!(
                "rigger run: worktree sweep: kept {d:?} (branch {branch:?}) - {why}"
            ));
            continue;
        }
        // A HALT NEVER DISCARDS A TREE (spec 89, criterion 1), the ordering contract
        // between this sweep and `run_single_stage`'s halted-commit recovery
        // (src/conductor.rs): that recovery captures a prior incarnation's abandoned
        // edit as its own `wip` commit the instant a unit's worktree is adopted, but
        // `rigger run` (`run_cli`) runs THIS sweep strictly BEFORE it ever gets that
        // chance. A candidate that still carries uncommitted changes - an in-progress
        // merge or a real content conflict included, since either always leaves the
        // tree dirty - has not yet had its edit captured, so removing it here would
        // discard it outright rather than merely defer the capture. This spares the
        // candidate regardless of the fence below (even `NoSpawn`, which normally
        // defers entirely to the ancestry signal): a store desynced from the worktree
        // on disk - a restored snapshot, or this project's very first run, adopting a
        // worktree that already exists - never gets a chance to record a spawn before
        // this sweep runs, so the fence alone cannot protect it. An unreadable status
        // (`run_git` errors) is treated as dirty too - liveness here can only be
        // under-, never over-determined, exactly like `live_branches_for_sweep`'s own
        // fail-closed read one call site up. A clean worktree in this same shape
        // (`sweep_terminal_reclaims_a_merged_branch_with_no_spawn_recorded_at_all_
        // unchanged`) is unaffected: it sweeps exactly as it did before this fix.
        //
        // Gated on `declared_units` too (round 2 fix,
        // `step_start_sweep_spares_a_live_units_empty_diff_worktree_but_reclaims_a_dead_
        // ancestor_leftover`): dirtiness ALONE is not proof of a halted spawn worth
        // protecting - a genuinely dead, unrelated branch (a prior run's leftover
        // registration, a hand-made fixture) this workflow never declared is just as
        // dirty-looking and must still be reclaimed exactly as before this criterion; a
        // branch this run's OWN definition still claims as one of its units is the one
        // worth deferring for.
        //
        // The status read itself goes through [`path_is_dirty`] (round 3 fix,
        // `arch-u89c1r2-dirty-check-duplicated-and-diverges-fail-direction`) - the same
        // shared primitive `reclaim_orphan_scratch` (the `rigger` binary) calls too, rather than
        // each growing its own inline `git status` call that can silently pick a
        // different failure direction. `unwrap_or(true)`: an unreadable status fails
        // CLOSED (dirty), never open - see that function's own doc comment for why.
        let dirty = owners.iter().any(|owner| declared_units.contains(*owner))
            && path_is_dirty(d).unwrap_or(true);
        if dirty {
            log(&format!(
                "rigger run: worktree sweep: kept {d:?} (branch {branch:?}) - \
                 uncommitted changes are pending the halt-recovery commit"
            ));
            continue;
        }
        // THE FENCE (spec 83, criterion 1): the unit id doubles as the branch's
        // `rigger/u/<slug>` tail - the same assumption `current_run_units`'
        // dead/live-slug split already makes for a branch in this exact shape. A lane's tree
        // is fenced by its unit's spawns too, which are recorded as the unit's.
        let fences: Vec<(&str, SpawnFence)> = owners
            .iter()
            .map(|owner| {
                let unit = owner.strip_prefix(UNIT_BRANCHES).unwrap_or(owner);
                (unit, spawn_fence(events, unit))
            })
            .collect();
        if let Some((unit, fence)) = fences.iter().find(|(_, fence)| !fence.permits_reclaim()) {
            log(&format!(
                "rigger run: worktree sweep: kept {d:?} (branch {branch:?}) - {}",
                fence.evidence(unit)
            ));
            continue;
        }
        if let Some((unit, fence)) = fences
            .iter()
            .find(|(_, fence)| !matches!(fence, SpawnFence::NoSpawn))
        {
            log(&format!(
                "rigger run: worktree sweep: removing {d:?} (branch {branch:?}) - {}",
                fence.evidence(unit)
            ));
        }
        // Reap any process rooted inside this terminal worktree BEFORE removing it
        // (spec 79, criterion 1): a crashed run process can leave a build or tool
        // still running here, and this is the CRASH-recovery path, not the graceful
        // `Worktree::remove` one - nothing else reaps it. `root` is the SAME root the
        // candidate was confirmed strictly under above.
        crate::reap::reap_processes_rooted_under(
            std::path::Path::new(d),
            std::path::Path::new(root),
        );
        git(repo, &["worktree", "remove", "--force", d])?;
        reclaim_cache_sibling(d, root);
        removed += 1;
    }
    Ok(removed)
}

/// The branch of the review tree `entry` lists, or `None` where it is no review tree. It is one by
/// the review branch checked out there ([`REVIEW_BRANCHES`]) or, where a session took its HEAD off
/// that branch, by its directory's name ([`REVIEW_TREE_PREFIX`]), which names the branch.
fn review_branch_of(entry: &Listed<'_>) -> Option<String> {
    let on = entry.branch.filter(|on| on.starts_with(REVIEW_BRANCHES));
    on.map(str::to_string).or_else(|| {
        let name = std::path::Path::new(entry.path).file_name()?.to_str()?;
        let slug = name.strip_prefix(REVIEW_TREE_PREFIX)?;
        Some(format!("{REVIEW_BRANCHES}{slug}"))
    })
}

/// THE LEFTOVER REVIEW TREES (spec 312): remove every review tree git lists for `repo` strictly
/// under the scratch root `root`, a gone directory's registration included, with its branch
/// ([`Worktree::discard_logged`], which ends what runs in the tree first), whether or not the branch
/// carries a commit, then delete each review branch ([`REVIEW_BRANCHES`]) no tree has checked out.
/// For a caller that knows no review is in flight, since every step that needs a review tree creates
/// it again. A tree git marks `locked` stays with its branch, and so does one `keep` answers a
/// reason for, handed its path; a branch checked out anywhere else, the repository's own checkout
/// included, stays too.
///
/// Best-effort, each outcome one line for `say`: a removal names the tree, its branch, the commit
/// the branch was at and the files that differ ([`review_files`]); what stays, or what git or the
/// filesystem refused to remove, is named with the reason, and the next one is judged. A list git
/// refuses is the one line, and nothing is judged.
pub fn remove_review_trees(
    repo: &str,
    root: &str,
    keep: &dyn Fn(&str) -> Option<String>,
    say: &mut dyn FnMut(&str),
) {
    let words = |e: Error| normalize_ws(&e.0);
    let read = git(repo, &["worktree", "list", "--porcelain"])
        .and_then(|trees| Ok((trees, branches_under(repo, &[REVIEW_BRANCHES])?)));
    let (trees, branches) = match read {
        Ok(read) => read,
        Err(e) => return say(&format!("judged no review tree: {}", words(e))),
    };
    let mut alone: std::collections::BTreeMap<String, String> = branches.into_iter().collect();
    // Git lists the repository's own checkout first, and that is never a leftover.
    for entry in listed(&trees).skip(1) {
        let Some(branch) = review_branch_of(&entry) else {
            continue;
        };
        let dir = entry.path;
        if crate::reap::strictly_under(std::path::Path::new(dir), std::path::Path::new(root))
            .is_none()
        {
            continue;
        }
        let its_branch = alone.remove(&branch);
        let its_branch = its_branch.map(|tip| format!(" and its branch {branch} at {tip}"));
        let named = format!("the review tree {dir}{}", its_branch.unwrap_or_default());
        let locked = entry.mark.filter(|mark| mark_word(mark) == "locked");
        let locked = locked.map(|mark| format!("git marks it `{mark}`"));
        if let Some(why) = locked.or_else(|| keep(dir)) {
            say(&format!("kept {named}: {why}"));
            continue;
        }
        let files = review_files(repo, Some(&entry), &branch);
        match Worktree::discard_logged(repo, dir, &branch, root, say) {
            Ok(()) => say(&format!("removed {named}; {files}")),
            Err(e) => say(&format!("could not remove {named}: {}", words(e))),
        }
    }
    for (branch, tip) in alone {
        let named = format!("the review branch {branch} at {tip}");
        if let Some(entry) = listed(&trees).find(|entry| entry.branch == Some(&branch)) {
            say(&format!(
                "kept {named}: it is checked out at {}, which is no review tree under the scratch \
                 root {root}",
                entry.path
            ));
            continue;
        }
        let files = review_files(repo, None, &branch);
        match delete_branch_at(repo, &branch, &tip) {
            Ok(()) => say(&format!(
                "deleted {named}, which no tree has checked out; {files}"
            )),
            Err(e) => say(&format!("could not delete {named}: {}", words(e))),
        }
    }
}

/// The files that differ in the review tree `tree` from the commit its `branch` was cut at, as a
/// removal says them: committed or not where git can read the tree, and those its commits changed
/// where its directory is gone or there is no tree. Why they could not be read where git keeps no
/// such commit or has lost the link of a tree that is there.
fn review_files(repo: &str, tree: Option<&Listed<'_>>, branch: &str) -> String {
    let differing = || {
        let cut = cut_at(repo, branch)?
            .ok_or_else(|| Error(format!("git keeps no record of where {branch} was cut")))?;
        match tree {
            Some(Listed {
                path, mark: None, ..
            }) => files_changed_since(path, &cut),
            Some(Listed {
                path,
                mark: Some(mark),
                ..
            }) if occupant(path)?.is_some() => Err(Error(format!("git marks it `{mark}`"))),
            _ => {
                let changed = changed_between(repo, &cut, &format!("refs/heads/{branch}"))?;
                let mut files: Vec<String> = changed.into_iter().collect();
                files.sort();
                Ok(files)
            }
        }
    };
    match differing() {
        Ok(files) if files.is_empty() => "no file differs in it".to_string(),
        Ok(files) => format!("files that differ in it: {}", escaped_list(&files)),
        Err(e) => format!(
            "what differs in it could not be read: {}",
            normalize_ws(&e.0)
        ),
    }
}

/// Whether `dir` already exists on disk AS the worktree that has `branch` checked out -
/// a direct PATH LOOKUP (the dir's own HEAD via `symbolic-ref`), NOT a parse of the
/// repo-wide `git worktree list`. Because unit and review worktree dirs are now
/// DETERMINISTIC (derived from the id / stage+attempt, no per-process uuid, Gap 12), a
/// resume or concurrent process derives the same `dir`, and [`Worktree::create`] uses
/// this to ADOPT it without the porcelain adopt-or-prune scan. A dir that is absent, holds
/// no `.git` (so is no git worktree, whatever repository encloses it), or is checked out to a
/// different branch yields false, so the caller falls back to the porcelain adopt-or-prune
/// path. A dir the filesystem cannot read, or a HEAD git cannot read there
/// ([`current_branch`]), is an error, never a no.
pub fn worktree_on_branch(dir: &str, branch: &str) -> Result<bool, Error> {
    if !metadata_at(dir, std::fs::metadata(dir))?.is_some_and(|m| m.is_dir()) {
        return Ok(false);
    }
    let link = std::path::Path::new(dir).join(".git");
    let link_s = link.to_string_lossy();
    if metadata_at(&link_s, std::fs::symlink_metadata(&link))?.is_none() {
        return Ok(false);
    }
    Ok(current_branch(dir)?.as_deref() == Some(branch))
}

/// One entry of `git worktree list --porcelain`: the path git lists, the branch checked out there
/// (none when its HEAD is detached), and the first line marking it `locked` or `prunable`, its
/// reason included.
struct Listed<'a> {
    path: &'a str,
    branch: Option<&'a str>,
    mark: Option<&'a str>,
}

/// The entries of `porcelain`, the output of `git worktree list --porcelain`: blocks separated by
/// a blank line, each opening with its `worktree <path>` line.
fn listed(porcelain: &str) -> impl Iterator<Item = Listed<'_>> {
    porcelain.split("\n\n").filter_map(|entry| {
        let mut lines = entry.lines();
        let path = lines.next()?.strip_prefix("worktree ")?;
        let mut found = Listed {
            path,
            branch: None,
            mark: None,
        };
        for line in lines {
            if let Some(branch) = line.strip_prefix("branch refs/heads/") {
                found.branch = Some(branch);
            } else if found.mark.is_none() && ["locked", "prunable"].contains(&mark_word(line)) {
                found.mark = Some(line);
            }
        }
        Some(found)
    })
}

/// The first word of `line`, a line of a `git worktree list --porcelain` entry.
fn mark_word(line: &str) -> &str {
    line.split_once(' ').map_or(line, |(word, _)| word)
}

/// The path of the worktree that has `branch` checked out, wherever it is, or `None`; a list git
/// cannot give reads as none.
#[cfg(test)]
fn registered_worktree_for(repo: &str, branch: &str) -> Option<String> {
    let out = git(repo, &["worktree", "list", "--porcelain"]).ok()?;
    let found = listed(&out)
        .find(|entry| entry.branch == Some(branch))
        .map(|entry| entry.path.to_string());
    found
}

/// Where a branch is checked out, as [`registration_on`] reads it for a caller working under a
/// work root.
enum OnBranch {
    /// No worktree has the branch checked out.
    Nowhere,
    /// A registration has the branch checked out at this path, with nothing there.
    Gone(String),
    /// A usable tree strictly under the work root has the branch checked out at this path.
    Under(String),
}

/// Where `branch` is checked out, read fail-closed for a caller that takes over or removes the
/// tree it finds there. That tree is the caller's only when it is a directory strictly under
/// `authorized_root`, compared as resolved paths ([`crate::reap::strictly_under`]), that git marks
/// neither `locked` nor `prunable`; a registration with nothing at its path is
/// [`OnBranch::Gone`], for the caller to prune. Anything else is an error naming where the branch
/// is checked out, and nothing there is reaped, cleared or adopted:
/// - a list git refuses, or a registered path the filesystem cannot read;
/// - an entry git marks `locked` (an add git did not finish, or a lock a person set), its dir
///   there or not, since git's prune keeps it;
/// - an entry git marks `prunable` with its dir still there, holding what is in it;
/// - a tree outside the work root, or no directory: a person's tree on a handed-back unit, the
///   main checkout. An empty root contains nothing.
fn registration_on(repo: &str, branch: &str, authorized_root: &str) -> Result<OnBranch, Error> {
    let out = git(repo, &["worktree", "list", "--porcelain"])
        .map_err(|e| step_failed(format!("reading where branch {branch} is checked out"), e.0))?;
    let Some(entry) = listed(&out).find(|entry| entry.branch == Some(branch)) else {
        return Ok(OnBranch::Nowhere);
    };
    let at = entry.path;
    if let Some(mark) = entry.mark.filter(|mark| mark_word(mark) == "locked") {
        return Err(marked_entry(repo, mark, at));
    }
    let Some(found) = metadata_at(at, std::fs::metadata(at))? else {
        return Ok(OnBranch::Gone(at.to_string()));
    };
    if let Some(mark) = entry.mark {
        return Err(marked_entry(repo, mark, at));
    }
    let root = std::path::Path::new(authorized_root);
    if found.is_dir() && crate::reap::strictly_under(std::path::Path::new(at), root).is_some() {
        return Ok(OnBranch::Under(at.to_string()));
    }
    Err(checked_out_elsewhere(branch, at, authorized_root))
}

/// The error for an entry of `repo` git marks `mark` (its `locked` or `prunable` line) registered
/// at `at`: nothing there is cleared or adopted, and the lines after the first name git's own
/// commands that recover that path, for whoever the run's hold reaches. A `locked` entry is an add
/// git did not finish, which git locks before it writes anything else, or a lock a person set; a
/// `prunable` one with its dir there is a remove git did not finish after it deleted the tree's
/// link, or a tree whose link was lost.
fn marked_entry(repo: &str, mark: &str, at: &str) -> Error {
    let recovery = if mark_word(mark) == "locked" {
        let link = std::path::Path::new(at).join(".git");
        format!(
            "if git's add there was cut off, `git -C {repo} worktree remove --force --force {at}` \
             removes that tree and its registration; when git answers that {} does not exist, \
             `git -C {repo} worktree unlock {at}` and then `git -C {repo} worktree prune` remove \
             the registration and keep the files, which rigger may then clear as a leftover\n\
             if a person locked it, `git -C {repo} worktree unlock {at}` lifts the lock and keeps \
             the tree and its work",
            link.display()
        )
    } else {
        format!(
            "`git -C {repo} worktree prune` removes that registration and keeps the files at {at} \
             (it removes every registration git marks prunable); rigger may then clear what is \
             left there as a leftover, so copy out anything worth keeping first"
        )
    };
    Error(format!(
        "a worktree git marks `{mark}` is registered at {at}: nothing there is cleared or \
         adopted\n{recovery}"
    ))
}

/// The error for `branch` checked out at `at`, a tree that is not a directory under the work root
/// `authorized_root`: it names where, and how to free the branch without touching that tree.
fn checked_out_elsewhere(branch: &str, at: &str, authorized_root: &str) -> Error {
    Error(format!(
        "branch {branch} is checked out at {at}, which is not a directory under rigger's work \
         root {authorized_root}: nothing there is cleared or adopted\n\
         the run takes the branch once it is checked out nowhere: `git -C {at} switch --detach` \
         frees it and keeps that tree and its work as they are"
    ))
}

/// Whether `repo` has a worktree registered at `dir` that git can use: an entry of `git worktree
/// list --porcelain` naming `dir`, by the path git lists or by where that path resolves, so
/// neither spelling of a linked path hides it. What the worktree has checked out is not asked. A
/// link at `dir` is no worktree, whatever it names ([`clear_worktree_dir`] removes it as a link),
/// and nothing at `dir` is a no unless git lists a worktree there it marks `locked`.
///
/// Read fail-closed, since [`Worktree::create`] clears `dir` on a no, and anything but a plain yes
/// or no is an error, so nothing at `dir` is cleared or adopted on it:
/// - a list git refuses, or a `dir` the filesystem cannot read or resolve;
/// - a listed path that cannot be resolved for a reason other than nothing being there, since it
///   may be `dir` ([`names_dir`]), when that entry could be the tree of the unit on `branch`
///   ([`could_be_the_units`]), wherever git lists it beside an entry naming `dir`. Any other such
///   entry is passed over, so a worktree on an unreadable disk elsewhere holds no create, yet
///   `dir` is never cleared on its account: with no entry naming `dir`, its error is the answer;
/// - an entry at `dir` git marks `locked` (an add git has not finished, or a lock a person set) or
///   `prunable` (a tree git can no longer use, its dir still there): git's own prune and the heal
///   ([`admin_entry_state`]) leave a locked entry untouched, and a prunable one at a dir
///   that is there still holds what is in it;
/// - an entry git marks `locked` at a `dir` with nothing there, matched by `dir` as given or
///   resolved ([`git_mark_at`]): a clear removed the tree of an add git did not finish, or a
///   person deleted a tree they locked, and git refuses an add at `dir` until the entry is
///   recovered;
/// - a tree at `dir` whose registration git does not list ([`unlisted_registration`]): git leaves
///   out an entry it cannot read, saying nothing.
fn registered_at(
    repo: &str,
    dir: &str,
    branch: &str,
    authorized_root: &str,
) -> Result<bool, Error> {
    match occupant(dir)? {
        Some(found) if !found.file_type().is_symlink() => {}
        Some(_) => return Ok(false),
        None => {
            refuse_marked_at(repo, dir)?;
            return Ok(false);
        }
    }
    let want =
        std::fs::canonicalize(dir).map_err(|e| step_failed(format!("resolving {dir}"), e))?;
    let out = git(repo, &["worktree", "list", "--porcelain"]).map_err(|e| {
        step_failed(
            format!("reading whether a worktree is registered at {dir}"),
            e.0,
        )
    })?;
    let mut named = None;
    let mut passed_over = None;
    for entry in listed(&out) {
        match names_dir(entry.path, dir, &want) {
            Ok(false) => {}
            Ok(true) => {
                named.get_or_insert(entry.mark);
            }
            Err(e) if could_be_the_units(&entry, branch, authorized_root) => return Err(e),
            Err(e) => {
                passed_over.get_or_insert(e);
            }
        }
    }
    match (named, passed_over) {
        (Some(Some(mark)), _) => Err(marked_entry(repo, mark, dir)),
        (Some(None), _) => Ok(true),
        (None, Some(e)) => Err(e),
        (None, None) => unlisted_registration(dir),
    }
}

/// The mark git gives the worktree it lists at `dir` (its `locked` or `prunable` line, reason
/// included), when git lists one there that it marks: a tree a person locked, or one whose add or
/// remove git did not finish ([`marked_entry`] names how each is recovered). The entry is matched
/// as [`listed_at`] matches it. A list git refuses is an error.
fn git_mark_at(repo: &str, dir: &str) -> Result<Option<String>, Error> {
    Ok(listed_at(repo, dir)?.flatten())
}

/// Whether git lists a worktree at `dir`, and the mark it gives it: `None` when git lists none
/// there, `Some(None)` for one it does not mark, and `Some(Some(mark))` for one it marks `locked`
/// or `prunable` (that line, reason included), a marked entry answering before an unmarked one.
/// An entry is matched when a spelling of its path, as git lists it or resolved, is a spelling of
/// `dir`, as given or resolved ([`spellings`]). A list git refuses is an error.
pub fn listed_at(repo: &str, dir: &str) -> Result<Option<Option<String>>, Error> {
    let out = git(repo, &["worktree", "list", "--porcelain"]).map_err(|e| {
        step_failed(
            format!("reading whether git lists a worktree at {dir}"),
            e.0,
        )
    })?;
    let mut found = None;
    for entry in listed_there(&out, dir) {
        if let Some(mark) = entry.mark {
            return Ok(Some(Some(mark.to_string())));
        }
        found = Some(None);
    }
    Ok(found)
}

/// The entries of `porcelain` ([`listed`]) whose path, as git lists it or resolved, is a spelling
/// of `dir`, as given or resolved ([`spellings`]).
fn listed_there<'a>(porcelain: &'a str, dir: &str) -> impl Iterator<Item = Listed<'a>> {
    let spelled = spellings(dir);
    listed(porcelain).filter(move |entry| spellings(entry.path).iter().any(|s| spelled.contains(s)))
}

/// The branch, short form, git lists checked out in the worktree at `dir` (matched as
/// [`listed_at`] matches it), or `None` when git lists no tree there, its HEAD is detached or
/// `repo` is empty (no repository, as [`kept_by_git`] reads it). A list git refuses is an error.
pub fn registered_branch_at(repo: &str, dir: &str) -> Result<Option<String>, Error> {
    if repo.is_empty() {
        return Ok(None);
    }
    let out = git(repo, &["worktree", "list", "--porcelain"])
        .map_err(|e| step_failed(format!("reading the branch git lists at {dir}"), e.0))?;
    let branch = listed_there(&out, dir)
        .find_map(|entry| entry.branch)
        .map(str::to_string);
    Ok(branch)
}

/// Each worktree git lists in a directory named `name`, whatever directory that lies in and
/// whether or not it is still there: its path, as git lists it, and the branch, short form, it has
/// checked out, `None` where its HEAD is detached. A list git refuses is the error, in git's words.
pub fn registered_trees_named(
    repo: &str,
    name: &str,
) -> Result<Vec<(String, Option<String>)>, Error> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let named = |path: &str| std::path::Path::new(path).file_name() == Some(name.as_ref());
    Ok(listed(&out)
        .filter(|entry| named(entry.path))
        .map(|entry| (entry.path.to_string(), entry.branch.map(str::to_string)))
        .collect())
}

/// The branch, short form, of every entry `git worktree list --porcelain` gives for `repo`
/// ([`listed`]): the repository's own checkout's, each linked tree's, and that of an entry git
/// marks `locked` or `prunable`; a tree whose HEAD is detached adds none. Each is a ref a tree
/// holds, which rigger never moves or deletes. A list git refuses is the error, in git's words.
pub fn checked_out_branches(repo: &str) -> Result<std::collections::HashSet<String>, Error> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    Ok(listed(&out)
        .filter_map(|entry| entry.branch)
        .map(str::to_string)
        .collect())
}

/// Whether git marks the worktree it lists at `dir` `prunable` ([`git_mark_at`]), and not
/// `locked`: the tree lost its link (a remove git did not finish after it deleted the link), so
/// git no longer tracks it. Only [`Worktree::discard`], whose trees are throwaways, clears one.
fn throwaway_unlinked(repo: &str, dir: &str) -> Result<bool, Error> {
    Ok(git_mark_at(repo, dir)?.is_some_and(|mark| mark_word(&mark) == "prunable"))
}

/// Refuse `dir` when git lists a worktree there whose mark keeps what is at it ([`git_mark_at`]):
/// `locked` (a person's lock, or an add git did not finish), there or gone, or `prunable` with
/// something still at `dir` (a remove git did not finish after it deleted the tree's link, or a
/// link that was lost), whose files are work git no longer tracks. A `prunable` entry with nothing
/// at `dir` is git's own leftover, which a prune or a remove drops. The error names how to recover
/// the tree ([`marked_entry`]).
fn refuse_marked_at(repo: &str, dir: &str) -> Result<(), Error> {
    match git_mark_at(repo, dir)? {
        Some(mark) if mark_keeps(&mark, dir) => Err(marked_entry(repo, &mark, dir)),
        _ => Ok(()),
    }
}

/// Whether git's `mark` (a `locked` or `prunable` line) on the worktree at `at` keeps what is
/// there and beside it: `locked` always (a person's lock, or an add git did not finish), and
/// `prunable` while something is at `at` (a remove git did not finish after it deleted the tree's
/// link, or a link that was lost), or the filesystem cannot say whether it is. A `prunable` entry
/// with nothing at `at` is git's own leftover, which a prune or a remove drops.
fn mark_keeps(mark: &str, at: &str) -> bool {
    mark_word(mark) == "locked" || !matches!(occupant(at), Ok(None))
}

/// Drop the registrations git keeps for trees whose dir is gone, the job of `git worktree prune`,
/// reading git's marks FIRST. A bare prune drops every entry git marks `prunable`, its dir there or
/// not, so a tree whose link was lost (or whose remove git did not finish after deleting the link)
/// would lose its registration, and its files would then read to every sweep as a leftover nothing
/// registers, to be taken off disk. So: with no `prunable` entry that [`mark_keeps`], the prune runs
/// as before (and also drops an admin entry git cannot list, its gitdir file unreadable); with one,
/// the prune is not run, and each `prunable` entry whose dir is gone is dropped by its own `git
/// worktree remove --force`, so the kept tree's registration stays (an unlistable admin entry then
/// waits for a later prune). A list git refuses, or a removal it refuses, is the error. Every
/// `git worktree prune` rigger runs outside its tests is this one.
///
/// Before each removal, whatever is still rooted under that path (a process whose cwd was deleted
/// with the dir) is reaped within `authorized_root` ([`reap_dir_before_removal`]), as before every
/// removal; nothing is removed from disk, since nothing is there.
///
/// CALLER-LOCKED (spec 103 checkin round 4): it mutates the worktree admin directory, so every
/// caller holds `repo_admin_lock(repo)` across its whole call; this never takes that lock.
fn prune_gone(repo: &str, authorized_root: &str) -> Result<(), Error> {
    let out = git(repo, &["worktree", "list", "--porcelain"])
        .map_err(|e| step_failed("reading git's marks before a prune".to_string(), e.0))?;
    let prunable: Vec<(&str, bool)> = listed(&out)
        .filter_map(|entry| {
            let mark = entry.mark.filter(|mark| mark_word(mark) == "prunable")?;
            Some((entry.path, mark_keeps(mark, entry.path)))
        })
        .collect();
    if prunable.iter().any(|&(_, kept)| kept) {
        for (gone, _) in prunable.into_iter().filter(|&(_, kept)| !kept) {
            reap_dir_before_removal(gone, authorized_root);
            git(repo, &["worktree", "remove", "--force", gone])?;
        }
        return Ok(());
    }
    git(repo, &["worktree", "prune"])?;
    Ok(())
}

/// Why git keeps the scratch at `dir` out of a sweep: `dir` is a worktree git marks, or one of
/// the scratch dirs beside such a tree that serve it ([`scratch_siblings`]), and the mark keeps
/// what is there ([`mark_keeps`]), so nothing at `dir` is reaped or removed. A list git cannot
/// give keeps `dir` too, its error the reason. `None` lets a sweep reclaim `dir`. The one rule
/// both the terminal sweep ([`sweep_terminal`]) and the run-start orphan sweep keep a tree and
/// its siblings by. An empty `repo` names no registry to read, so nothing is kept by it.
pub fn kept_by_git(repo: &str, dir: &str) -> Option<String> {
    if repo.is_empty() {
        return None;
    }
    match git(repo, &["worktree", "list", "--porcelain"]) {
        Ok(out) => kept_by_mark(&out, dir),
        Err(e) => Some(
            step_failed(
                format!("reading whether git marks a worktree at or beside {dir}"),
                e.0,
            )
            .0,
        ),
    }
}

/// [`kept_by_git`]'s rule read over `porcelain`, the output of `git worktree list --porcelain`.
/// A path is matched as [`listed_at`] matches it ([`spellings`]).
fn kept_by_mark(porcelain: &str, dir: &str) -> Option<String> {
    let spelled = spellings(dir);
    let is_dir = |path: &str| spellings(path).iter().any(|s| spelled.contains(s));
    listed(porcelain).find_map(|entry| {
        let mark = entry.mark.filter(|mark| mark_keeps(mark, entry.path))?;
        if is_dir(entry.path) {
            return Some(format!("git marks it `{mark}`"));
        }
        scratch_siblings(entry.path)
            .iter()
            .any(|sibling| is_dir(sibling))
            .then(|| format!("git marks its worktree {} `{mark}`", entry.path))
    })
}

/// Remove the worktree at `dir`, as [`remove_tree_or_leftover`] does, holding the repository's
/// admin lock ([`repo_admin_lock`]) across the call. The refusals it accepts, and the one case it
/// removes `dir` off disk, are [`remove_tree_or_leftover`]'s.
pub fn remove_worktree_at(repo: &str, dir: &str, authorized_root: &str) -> Result<(), Error> {
    let repo_lock = repo_admin_lock(repo);
    let _repo_guard = repo_lock.lock().unwrap();
    remove_tree_or_leftover(repo, dir, authorized_root, &mut Removing::AnyTree)
}

/// Remove the worktree at `dir` only when it is clean and no process holds it, holding the
/// repository's admin lock ([`repo_admin_lock`]) across both steps: the pids of the processes
/// holding `dir` ([`processes_holding`](rigger_process::holders::processes_holding)), removing
/// nothing, or else `git -c status.showUntrackedFiles=normal worktree remove <dir>` with no
/// `--force`, answering no pid. git refuses a tree holding a modified or untracked file (the `-c`
/// keeps a configured `no` from hiding one), a locked tree and one holding a submodule, an error
/// in its words that removes nothing; a registration whose directory is gone loses the
/// registration alone, and a file git ignores goes with the tree. Nothing is reaped or forced.
///
/// reap-exempt (spec 79, criterion 2): the removal runs only when no process holds `dir`, and a
/// held tree is kept and its holders answered rather than reaped (spec 163's reap kills nothing).
pub fn remove_clean_worktree_at(repo: &str, dir: &str) -> Result<Vec<u32>, Error> {
    let repo_lock = repo_admin_lock(repo);
    let _repo_guard = repo_lock.lock().unwrap();
    let holders = rigger_process::holders::processes_holding(std::path::Path::new(dir));
    if !holders.is_empty() {
        return Ok(holders);
    }
    git(
        repo,
        &[
            "-c",
            "status.showUntrackedFiles=normal",
            "worktree",
            "remove",
            dir,
        ],
    )?;
    Ok(Vec::new())
}

/// Remove the worktree at `dir` with `git worktree remove --force`, which deregisters it and
/// tolerates a dirty tree. A tree git marks `locked`, or `prunable` with its dir there
/// ([`refuse_marked_at`]), is refused first, its error naming git's commands that recover it, and
/// nothing in it is reaped or removed; otherwise what runs in `dir` is reaped
/// ([`reap_dir_before_removal`], under the caller's `authorized_root`) before git is asked.
///
/// A refusal from git is answered by reading git's list again ([`listed_at`]) and what `dir`
/// holds, never by what git said ([`after_refusal`]), and `dir` goes off disk another way in one
/// case alone, or, for a throwaway ([`Removing::Throwaway`]), three:
/// - git lists a worktree at `dir` it marks (a mark set since the first read): an error naming
///   git's commands that recover it ([`marked_entry`]), and nothing is removed; for a throwaway
///   only under a `locked` mark, a `prunable` one being cleared in place ([`clear_throwaway`]);
/// - git lists one at `dir` it does not mark: git's refusal is the error, and nothing is removed;
///   a throwaway is taken off disk ([`clear_throwaway`]), its one line saying what git answered;
/// - git lists none at `dir`, and nothing is there: done, nothing to remove;
/// - git lists none at `dir`, and `dir`'s `.git` names a registration still on disk
///   ([`unlisted_registration`]): an error, and nothing is removed;
/// - git lists none at `dir`, and `dir` names no registration (git's "not a working tree": a
///   leftover a killed process left, or a tree whose registration was pruned): `dir` is removed
///   off disk.
///
/// A list git cannot give, on either read, or a `dir` the filesystem cannot read, is an error,
/// and nothing is removed. An empty `repo` names no repository: the first read fails, so nothing
/// is reaped or removed.
///
/// CALLER-LOCKED, as [`clear_worktree_dir`] is.
fn remove_tree_or_leftover(
    repo: &str,
    dir: &str,
    authorized_root: &str,
    removing: &mut Removing<'_>,
) -> Result<(), Error> {
    refuse_marked_at(repo, dir)?;
    reap_dir_before_removal(dir, authorized_root);
    let refused = match git(repo, &["worktree", "remove", "--force", dir]) {
        Ok(_) => return Ok(()),
        Err(refused) => refused,
    };
    let relisted = listed_at(repo, dir)?;
    let throwaway = matches!(removing, Removing::Throwaway(_));
    match after_refusal(relisted.as_ref().map(Option::as_deref), throwaway) {
        AfterRefusal::KeepMarked(mark) => Err(marked_entry(repo, mark, dir)),
        AfterRefusal::KeepRefused => Err(refused),
        AfterRefusal::ClearThrowaway { unmarked } => {
            if let (true, Removing::Throwaway(log)) = (unmarked, removing) {
                log(&refused_throwaway_line(dir, &refused));
            }
            clear_throwaway(dir, authorized_root)
        }
        AfterRefusal::Leftover if occupant(dir)?.is_none() => Ok(()),
        AfterRefusal::Leftover => {
            unlisted_registration(dir)?;
            std::fs::remove_dir_all(dir)
                .map_err(|e| step_failed(format!("removing leftover worktree dir {dir}"), e))
        }
    }
}

/// Whose tree a removal ([`remove_tree_or_leftover`]) clears, which decides what it does when
/// git refuses to remove it ([`after_refusal`]).
enum Removing<'l> {
    /// Any tree: a person's, a unit's, an orphan's. Every refusal from git keeps it.
    AnyTree,
    /// A throwaway tree [`Worktree::discard`] clears, holding nothing kept; `log` takes the one
    /// line saying what git answered when the tree is taken off disk after git refused it.
    Throwaway(&'l mut dyn FnMut(&str)),
}

/// What a removal does once git refused `git worktree remove` at a dir, by what git's list, read
/// again, says there (`relisted`: none listed, one unmarked, or one marked with that line) and
/// whether the tree is a throwaway ([`Removing::Throwaway`]).
#[derive(Debug, PartialEq, Eq)]
enum AfterRefusal<'m> {
    /// Keep the tree; the error names git's mark and the commands that recover it.
    KeepMarked(&'m str),
    /// Keep the tree; git's refusal is the error.
    KeepRefused,
    /// Take the throwaway off disk ([`clear_throwaway`]), saying what git answered first when
    /// git lists it `unmarked`.
    ClearThrowaway {
        /// Whether git lists the tree with no mark (else it marks it `prunable`).
        unmarked: bool,
    },
    /// Git lists nothing there: a leftover, off disk unless it names a registration.
    Leftover,
}

/// [`AfterRefusal`] for what git's list, read again, says at the dir (`relisted`), for a
/// throwaway or any tree. Every refusal keeps any tree git lists. A throwaway is kept only under
/// a `locked` mark: it holds nothing kept, so one git lists unmarked or marks `prunable` is taken
/// off disk.
fn after_refusal(relisted: Option<Option<&str>>, throwaway: bool) -> AfterRefusal<'_> {
    match relisted {
        Some(Some(mark)) if throwaway && mark_word(mark) == "prunable" => {
            AfterRefusal::ClearThrowaway { unmarked: false }
        }
        Some(Some(mark)) => AfterRefusal::KeepMarked(mark),
        Some(None) if throwaway => AfterRefusal::ClearThrowaway { unmarked: true },
        Some(None) => AfterRefusal::KeepRefused,
        None => AfterRefusal::Leftover,
    }
}

/// The one line a discard says when it takes a throwaway tree at `dir` off disk after git, listing
/// it unmarked, `refused` to remove it: where, and git's answer on the same line.
fn refused_throwaway_line(dir: &str, refused: &Error) -> String {
    let answer: Vec<&str> = refused
        .0
        .lines()
        .skip(1)
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    format!(
        "rigger: git refused to remove the throwaway worktree at {dir}, which it lists unmarked, \
         so its dir is removed: {}",
        answer.join("; ")
    )
}

/// Take the throwaway tree at `dir` off disk, reaping what runs in it first (under
/// `authorized_root`, [`reap_dir_before_removal`]); nothing at `dir` is nothing to remove. The
/// [`prune_gone`] that follows drops its registration. Only [`Worktree::discard`] clears a tree
/// this way.
fn clear_throwaway(dir: &str, authorized_root: &str) -> Result<(), Error> {
    reap_dir_before_removal(dir, authorized_root);
    if occupant(dir)?.is_none() {
        return Ok(());
    }
    std::fs::remove_dir_all(dir)
        .map_err(|e| step_failed(format!("removing throwaway tree {dir}"), e))
}

/// The spellings of the place `dir` names: `dir` as given, and `dir` resolved or, with nothing at
/// `dir` to resolve, its parent resolved and joined with its name, since git records the path it
/// resolved when it added the tree.
fn spellings(dir: &str) -> Vec<std::path::PathBuf> {
    let given = std::path::Path::new(dir);
    let resolved = given.canonicalize().ok().or_else(|| {
        let parent = given.parent()?.canonicalize().ok()?;
        Some(parent.join(given.file_name()?))
    });
    std::iter::once(given.to_path_buf())
        .chain(resolved)
        .collect()
}

/// Whether `entry`, a worktree git lists, could be the tree of the unit on `branch` working under
/// `authorized_root`: it has that branch checked out, or its path lies under the root, as given or
/// resolved. The comparison is by path components and never resolves the entry's own path, which
/// is what cannot be resolved. An empty root has nothing under it.
fn could_be_the_units(entry: &Listed<'_>, branch: &str, authorized_root: &str) -> bool {
    if entry.branch == Some(branch) {
        return true;
    }
    if authorized_root.is_empty() {
        return false;
    }
    let path = std::path::Path::new(entry.path);
    let root = std::path::Path::new(authorized_root);
    path.starts_with(root)
        || root
            .canonicalize()
            .is_ok_and(|resolved| path.starts_with(resolved))
}

/// Whether `path`, a worktree `git worktree list` names, is `dir`: the same spelling, or the same
/// place once resolved (`want` is `dir` resolved). A path with nothing at it is not `dir`; one that
/// cannot be resolved any other way (a permission, a link to itself on the way) may be, and is an
/// error naming both.
fn names_dir(path: &str, dir: &str, want: &std::path::Path) -> Result<bool, Error> {
    if path == dir {
        return Ok(true);
    }
    match std::fs::canonicalize(path) {
        Ok(resolved) => Ok(resolved == want),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(step_failed(
            format!("resolving {path}, a worktree git lists, to tell whether it is {dir}"),
            e,
        )),
    }
}

/// The answer for a `dir` no listed worktree names: an error when `dir` is a tree whose
/// registration is still there, or cannot be read, though git does not list it; otherwise no.
/// A tree's `.git` file names its registration (`gitdir: <path>`, relative to `dir` when not
/// absolute). No `.git` file, no `gitdir` line, or a registration with nothing at it is a
/// leftover, as is what the heal ([`heal_corrupt_worktree_admin`]) removed the registration of.
fn unlisted_registration(dir: &str) -> Result<bool, Error> {
    let gitfile = std::path::Path::new(dir).join(".git");
    let gitfile_s = gitfile.to_string_lossy();
    if !metadata_at(&gitfile_s, std::fs::metadata(&gitfile))?.is_some_and(|m| m.is_file()) {
        return Ok(false);
    }
    let named = std::fs::read_to_string(&gitfile)
        .map_err(|e| step_failed(format!("reading the worktree link {gitfile_s}"), e))?;
    let Some(admin) = named.trim_end().strip_prefix("gitdir: ") else {
        return Ok(false);
    };
    let admin = std::path::Path::new(dir).join(admin);
    let admin_s = admin.to_string_lossy();
    match metadata_at(&admin_s, std::fs::metadata(&admin))? {
        Some(_) => Err(Error(format!(
            "{dir} is a worktree whose registration {admin_s} git does not list: nothing there is \
             cleared or adopted"
        ))),
        None => Ok(false),
    }
}

/// What sits at `dir`, read from the path's own entry and never by following a link, so a link -
/// dangling or not - is itself what sits there ([`metadata_at`]).
fn occupant(dir: &str) -> Result<Option<std::fs::Metadata>, Error> {
    metadata_at(dir, std::fs::symlink_metadata(dir))
}

/// What `read`, a metadata read of `path`, answers: `None` when nothing is there, the metadata
/// when something is, and an error naming `path` when the filesystem cannot answer, never a no.
/// The read is [`std::fs::symlink_metadata`] for the path's own entry, a link being itself, or
/// [`std::fs::metadata`] to follow a link to what it names.
fn metadata_at(
    path: &str,
    read: std::io::Result<std::fs::Metadata>,
) -> Result<Option<std::fs::Metadata>, Error> {
    match read {
        Ok(found) => Ok(Some(found)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(step_failed(format!("reading what sits at {path}"), e)),
    }
}

/// Remove whatever occupies `dir` so a subsequent `git worktree add <dir>` cannot
/// hard-fail on a pre-existing path, then prune dangling worktree admin entries. Handles
/// BOTH a worktree git still tracks (deregistered cleanly via `git worktree remove
/// --force`, which also tolerates a dirty tree) AND a bare leftover directory a killed
/// process left behind (`git worktree remove` refuses it - "not a working tree" - and git's
/// list, read again, names nothing there, so it goes off disk). Every other refusal from git
/// keeps `dir` and is the error ([`remove_tree_or_leftover`] lists them). Used to defend the
/// now-DETERMINISTIC unit dir in
/// [`Worktree::create`] and to reset a throwaway review worktree in [`Worktree::discard`],
/// and (via [`reclaim_worktree_on_branch`]) to tear down a lingering worktree on resume.
///
/// Reaps whatever is rooted inside `dir` FIRST (spec 79, criterion 1): whichever teardown
/// path the caller ends up on - `Worktree::create`'s self-heal, `Worktree::discard`'s reset,
/// or [`reclaim_worktree_on_branch`]'s resume-path reclaim - a build, tool, or courier a
/// prior process left running inside `dir` must not outlive the dir holding a now-deleted
/// cwd. `authorized_root` is threaded straight through to [`reap_dir_before_removal`] - see
/// that function's doc comment for why it must be the CALLER's independently-resolved root,
/// never derived from `dir` itself.
///
/// CALLER-LOCKED (spec 103 checkin round 4): this mutates the repository's worktree admin
/// directory (`git worktree remove --force` / `git worktree prune`), so every call site -
/// `Worktree::create`, `Worktree::discard`, [`reclaim_worktree_on_branch`] - already holds
/// `repo_admin_lock(repo)` across its own whole call before reaching here. This function
/// itself must NEVER take that lock: `std::sync::Mutex` is not reentrant, and doing so would
/// deadlock every one of its callers against itself.
///
/// An empty `repo` names no repository to deregister `dir` from, so this fails before it reaps
/// or removes anything: git's refusal of that path is never read as "nothing is registered here".
///
/// A symlink at `dir` is removed as a link and nothing else: what it names - a directory, another
/// registered worktree, nothing at all - is never reaped, deregistered or removed, since `git
/// worktree remove --force` given a link removes the worktree the link names. A Unix link is
/// unlinked like a file; a Windows directory link, which the file call refuses, is removed as a
/// directory entry, which removes the link alone.
///
/// A tree git marks `locked` at `dir`, or `prunable` with its dir there ([`refuse_marked_at`]: a
/// person's lock, an add or remove git did not finish, a lost link), is an error naming git's own
/// commands that recover it ([`marked_entry`]), and nothing there is reaped, deregistered or
/// removed: the mark says the tree is kept.
fn clear_worktree_dir(
    repo: &str,
    dir: &str,
    authorized_root: &str,
    removing: &mut Removing<'_>,
) -> Result<(), Error> {
    if repo.is_empty() {
        return Err(step_failed(
            format!("clearing worktree dir {dir}"),
            crate::subprocess::NO_REPOSITORY,
        ));
    }
    if occupant(dir)?.is_some_and(|m| m.file_type().is_symlink()) {
        std::fs::remove_file(dir)
            .or_else(|_| std::fs::remove_dir(dir))
            .map_err(|e| step_failed(format!("removing the link at {dir}"), e))?;
    } else {
        remove_tree_or_leftover(repo, dir, authorized_root, removing)?;
    }
    prune_gone(repo, authorized_root)?;
    Ok(())
}

/// Clear a leftover sitting at `dir`, the path a worktree is about to be added at, through
/// [`clear_worktree_dir`]: a plain directory, a registration git still tracks there, or a link.
/// Nothing at `dir` ([`occupant`]) is a no-op, and a read the filesystem cannot answer is an
/// error. CALLER-LOCKED, as [`clear_worktree_dir`] is.
fn clear_leftover_at(repo: &str, dir: &str, authorized_root: &str) -> Result<(), Error> {
    if occupant(dir)?.is_some() {
        clear_worktree_dir(repo, dir, authorized_root, &mut Removing::AnyTree)?;
    }
    Ok(())
}

/// Reap every process rooted inside `dir` (spec 79, criterion 1) before a caller in this
/// module removes it, gated by [`crate::reap::reap_processes_rooted_under`]'s usual
/// strictly-under-`authorized_root` containment check.
///
/// `authorized_root` MUST be a value the CALLER independently resolved via the SAME
/// authority it already used to build `dir` itself (`scratch_root_from_env`/
/// `scratch_root_path_from_env`, or an equivalent caller-side resolution) - spec 79
/// round-2 fix, decision `u79c1r2-reap-dir-before-removal-authorized-root-param`
/// (supersedes the round-1 shape). The prior round-1 version of this function computed
/// `dir.parent()` and used THAT as the authorized root: a canonicalized path always
/// `starts_with` its own canonicalized parent, so that containment check was a
/// TAUTOLOGY - it could never refuse, for any `dir` with a parent, regardless of
/// whether `dir` was actually placed under the run's real, independently-resolved
/// scratch root (reviewed and rejected: `arch-u79c1-reap-dir-before-removal-self-
/// authorizes` / `sdet-u79c1-authorized-root-tautology`, both UPHELD - mirrors spec
/// 78 round 2's `u78c2r2-authorized-root-caller-supplied`, which this function now
/// finally also honors: "a root the CALLER resolves and supplies... never re-derived
/// here from base's own git/filesystem position"). An empty `authorized_root` (no such
/// root to hand, e.g. a test scaffold that never exercises this boundary) is a no-op:
/// [`crate::reap::processes_rooted_under`]'s canonicalize of `""` fails to resolve,
/// which the containment gate already reads as "nothing to authorize", so it refuses
/// safely rather than reaping unconditionally.
fn reap_dir_before_removal(dir: &str, authorized_root: &str) {
    if authorized_root.is_empty() {
        return;
    }
    crate::reap::reap_processes_rooted_under(
        std::path::Path::new(dir),
        std::path::Path::new(authorized_root),
    );
}

/// Prune PROVABLY-CORRUPT worktree admin entries before a `git worktree add`, so one
/// crashed worktree lifecycle can never permanently block every later add (spec 51).
///
/// A `git worktree remove` (or a bare-directory sweep) killed mid-flight can leave an admin
/// entry under `<git-common-dir>/worktrees/<name>/` whose `commondir` (or `gitdir`) marker
/// is truncated to ZERO length. git reads EVERY admin entry up-front on any worktree
/// command, so a single such entry makes every subsequent `git worktree add` hard-fail
/// (`fatal: failed to read .git/worktrees/<name>/commondir`, exit 128) - and even
/// `git worktree list` / `git worktree prune` fail the same way, so git's own prune cannot
/// recover it and the corrupt entry must be removed off disk directly.
///
/// The metadata dir is located via `git rev-parse --git-common-dir`, which does NOT read
/// the per-worktree admin entries and so still succeeds under the corruption. The healing is
/// NARROW: only a PROVABLY-corrupt entry is removed - one whose `commondir` OR `gitdir`
/// marker is missing or zero-length; a healthy registered worktree (both markers present and
/// non-empty) is never touched. Best-effort and non-failing, mirroring the sweep helpers: a
/// repo with no linked worktrees (no metadata dir) is a no-op.
///
/// reap-exempt (spec 79, criterion 2): the dir this removes is one worktree's admin
/// METADATA entry under `<git-common-dir>/worktrees/<name>/` (a few marker files git itself
/// reads), never a process's working directory - no process ever has its cwd inside a git
/// admin dir - and it is removed only when [`admin_entry_state`] has already proven
/// the entry provably corrupt (a marker file missing or zero-length). Nothing hostable, so no
/// reap is needed here.
///
/// CALLER-LOCKED (spec 103 checkin round 4): its only production call site
/// (`Worktree::create`) already holds `repo_admin_lock(repo)` across its whole call before
/// reaching here. This function itself must NEVER take that lock: `std::sync::Mutex` is not
/// reentrant, and doing so would deadlock `Worktree::create` against itself. (Its unit tests
/// below call it directly, bypassing `Worktree::create` and the lock entirely - that is fine,
/// they exercise the heal predicate in isolation, not the concurrency guard.)
///
/// An entry whose marker is missing or empty but that is not proven older than
/// [`HEAL_GRACE_PERIOD`] is left, and `log` is told so, naming the bound.
pub fn heal_corrupt_worktree_admin(repo: &str, log: &mut dyn FnMut(&str)) {
    // A heal that cannot find the common directory heals nothing, whether `repo` lies in no
    // repository or git refuses there: the `git worktree add` it precedes runs git in the same
    // repository and fails, naming git's refusal.
    let Ok(Some((_, linked))) = admin_dirs(repo) else {
        return;
    };
    for admin in linked {
        if !admin.is_dir() {
            continue;
        }
        match admin_entry_state(&admin) {
            AdminEntry::Corrupt => {
                let _ = std::fs::remove_dir_all(&admin);
            }
            AdminEntry::Young => log(&format!(
                "rigger: left worktree admin entry {} in place: its commondir or gitdir marker is \
                 missing or empty, but it is not proven older than the {} s grace \
                 (HEAL_GRACE_PERIOD) git may still be writing it in, so a later heal removes it",
                admin.display(),
                HEAL_GRACE_PERIOD.as_secs()
            )),
            AdminEntry::Leave => {}
        }
    }
}

/// The administrative directories of the repository `repo` lies in: the one its worktrees share, and
/// what its `worktrees` holds, one for each linked worktree. None where `repo` lies in no
/// repository, and a failure naming git's refusal where git refuses there.
fn admin_dirs(repo: &str) -> Result<Option<(std::path::PathBuf, Vec<std::path::PathBuf>)>, String> {
    use crate::discover::{rev_parse, Location};
    let repo = std::path::Path::new(repo);
    // Git names it in full, or from `repo`.
    let common = rev_parse(repo, Location::CommonDir)?.map(|common| repo.join(common));
    Ok(common.map(|common| {
        let linked = std::fs::read_dir(common.join("worktrees"));
        let linked = linked.into_iter().flatten().flatten();
        let linked = linked.map(|worktree| worktree.path()).collect();
        (common, linked)
    }))
}

/// Per-repository in-process mutual exclusion across EVERY in-process mutation of a
/// repository's worktree admin directory (`.git/worktrees/<name>/`) - originally scoped to
/// just [`heal_corrupt_worktree_admin`] and the `git worktree add` it guards (spec 103
/// criterion 4), widened at the whole-spec checkin seam (round 4) once a second admin-
/// directory writer, [`Worktree::discard`], was found racing a sibling's [`Worktree::create`]
/// in the same wave (`adv-checkin-r3-discard-vs-create-race-flakes-the-new-soak-
/// test`): `git worktree prune`/`git worktree remove --force`/`git worktree add` all read
/// and rewrite the SAME admin directory, so every one of them - not just `add` - must be
/// serialized against every other. [`Worktree::create`] is a plain associated function with
/// no owning instance - `run_wave` spawns one real OS thread per concurrent unit in a wave
/// and each calls `create` independently against the SAME shared repository, so nothing
/// before criterion 4 serialized one thread's heal scan against a sibling thread's in-flight
/// `git worktree add` writing into that same admin directory (the exact shape the Goal
/// names: "a batch-mate's add on a concurrent thread... is deleted mid-write"); nothing
/// before this round serialized that same heal scan / `add` against a DIFFERENT thread's
/// `discard`-driven `git worktree prune` or `remove --force` doing the same thing from the
/// other direction. [`Worktree::ensure_present`]'s own `reassert_mu` is a DIFFERENT,
/// narrower lock - per-worktree instance, serializing only concurrent re-asserts of ONE
/// already-created `Worktree`; this one is per-REPOSITORY, serializing every admin-directory
/// mutation this process makes against that repo, whichever unit, instance, or call site it
/// is for.
///
/// Every public entry point that mutates the admin directory takes this ONCE, for its whole
/// call: [`Worktree::create`], [`Worktree::discard`], [`Worktree::remove`],
/// [`sweep_terminal_logged`], and [`reclaim_worktree_on_branch`]. The helpers those
/// entry points call - [`clear_worktree_dir`] and [`heal_corrupt_worktree_admin`] - are
/// deliberately left LOCK-FREE: the underlying `std::sync::Mutex` is not reentrant, and
/// every caller of either helper already holds this lock across the helper's call, so a
/// helper that also locked would deadlock its own caller. Never add a new admin-directory
/// mutation site without taking this lock at ITS public entry point first.
///
/// This is defense IN ADDITION TO the heal predicate's own `locked`/grace-period guards
/// above, never a replacement for them: a lock held by THIS process cannot serialize
/// against a `git worktree` command some OTHER process runs against the same repository (a
/// second `rigger` process, or an operator's own `git` invocation) - only the marker git
/// itself writes into the entry is authoritative across process boundaries.
///
/// Keyed by the repo path exactly as the caller spells it (never canonicalized), so two
/// spellings of one repository hold two locks. A run spells its repository two ways, the desk
/// at its start and the item's tree once it drives: every desk-spelled mutation of a start (the
/// item's tree made, its sweeps) ends before `conductor::run`, whose mutations spell the tree, so
/// the two spellings never mutate at once. Two DIFFERENT repositories simply get two different
/// map entries and never contend on each other's lock. Mirrors the existing
/// `static TMP_NONCE: AtomicU64` synchronization primitive in `src/registry.rs` - an
/// internal concurrency detail, not an injected dependency.
fn repo_admin_lock(repo: &str) -> std::sync::Arc<std::sync::Mutex<()>> {
    static LOCKS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>,
    > = std::sync::OnceLock::new();
    let registry = LOCKS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    registry
        .lock()
        .unwrap()
        .entry(repo.to_string())
        .or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(())))
        .clone()
}

/// An admin entry must sit unwritten-to for this long before the heal will touch it (spec
/// 103 criterion 4). git's own five-file write (mkdir, `locked`, `gitdir`, `HEAD`,
/// `commondir`) is not atomic, so a scan landing mid-write sees the SAME missing-marker
/// shape as a genuinely abandoned entry; only age tells the two apart.
const HEAL_GRACE_PERIOD: std::time::Duration = std::time::Duration::from_secs(60);

/// What the heal does with one admin entry ([`admin_entry_state`]).
#[derive(Debug, PartialEq)]
enum AdminEntry {
    /// Provably corrupt and safe to heal now: removed.
    Corrupt,
    /// Corrupt-shaped, but not proven older than [`HEAL_GRACE_PERIOD`]: left, and said.
    Young,
    /// Healthy, locked, or a marker read that proves nothing: left.
    Leave,
}

/// What the heal does with a worktree admin-entry directory: [`AdminEntry::Corrupt`] when it is
/// PROVABLY corrupt AND SAFE TO HEAL RIGHT NOW, [`AdminEntry::Young`] when only its age keeps it:
/// its `commondir` or `gitdir` marker file is MISSING or ZERO-LENGTH - the exact residue a
/// killed `git worktree remove` leaves, and precisely what makes git's up-front admin-entry
/// read fail - AND it carries neither of the two signs of a live, in-flight `git worktree
/// add` (spec 103 criterion 4, gap 57 third hit: `checkin94-gap57-root-fix-moves-to-
/// spec-103`):
///
/// - a `locked` marker: git writes this into an entry mid-add and its OWN `worktree prune`
///   already refuses to touch a locked entry for exactly this reason - an entry carrying it
///   is honored the same way here, never healed regardless of its other markers' state.
/// - younger than [`HEAL_GRACE_PERIOD`]: git's five-file write is not atomic, so a scan
///   landing between two of those writes sees a legitimately in-flight add as
///   indistinguishable from an abandoned one; the entry directory's own mtime (bumped by
///   every file git writes into it) is the recency signal, and metadata this fresh survives
///   even with a marker missing. A metadata read that fails outright (the entry vanished
///   mid-scan, or a permissions race) is treated the same as "too young to prove" - never
///   healed on an unprovable age.
///
/// A healthy entry always has both markers present and non-empty, so this never flags a
/// live worktree regardless of age or lock state. A marker is missing only when the filesystem
/// says nothing is there: a marker read failing any other way (a permission, a link to itself)
/// proves nothing, and the entry is left alone, as it is when the `locked` marker cannot be
/// read.
fn admin_entry_state(admin: &std::path::Path) -> AdminEntry {
    // A marker's length when it is there, `None` when nothing is, an error when the read fails.
    let read = |marker: &str| match std::fs::metadata(admin.join(marker)) {
        Ok(found) => Ok(Some(found.len())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    };
    if !matches!(read("locked"), Ok(None)) {
        return AdminEntry::Leave;
    }
    let marker_gone = ["commondir", "gitdir"]
        .iter()
        .any(|marker| matches!(read(marker), Ok(None | Some(0))));
    if !marker_gone {
        return AdminEntry::Leave;
    }
    let old_enough = std::fs::metadata(admin)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mtime| std::time::SystemTime::now().duration_since(mtime).ok())
        .is_some_and(|age| age >= HEAL_GRACE_PERIOD);
    if old_enough {
        AdminEntry::Corrupt
    } else {
        AdminEntry::Young
    }
}

/// Tear down any scratch worktree still CHECKED OUT on `branch`, then reclaim its sibling
/// per-unit build cache - the branch-keyed half of the ordered teardown that
/// [`Worktree::remove`] (the graceful `run_stage` path) already performs. git REFUSES to
/// delete a branch that is still checked out in a worktree, so branch-GC on resume must remove the
/// lingering worktree FIRST or the `git branch -D` fails and BOTH the branch and the worktree
/// survive as per-unit debris.
///
/// The residue this reclaims: a driver process killed between its `UnitIntegrated` emit and
/// [`Worktree::remove`] leaves a worktree still registered on the unit's now-integrated
/// branch, so the branch-GC a resumed `rigger run` performs reclaims it here.
///
/// This composes the EXISTING single-authorities, minting no parallel teardown:
/// [`registration_on`] finds where the branch is checked out and whether that tree is the
/// run's to take, [`clear_worktree_dir`] deregisters a usable tree under the work root, a
/// prune ([`prune_gone`]) drops a registration whose dir was deleted out from under git (so even a
/// residue that no longer occupies disk stops holding the branch), and [`reclaim_cache_sibling`]
/// reclaims the multi-gigabyte `cargo-target-<slug>` cache of a tree under the work root,
/// exactly as the two teardowns above do. A branch with no lingering worktree is a graceful
/// no-op. A branch checked out anywhere else - a person's tree, the main checkout, a tree git
/// marks locked or prunable - is [`registration_on`]'s error naming where, and nothing there is
/// reaped or removed. The answer is the dir this took the branch from, if any.
///
/// The owning STEP process is dead on this path, but that is not the same as "nothing is
/// rooted in the dir" (spec 79, criterion 1 - the prior wording here claimed exactly that,
/// and the spec's Goal names it wrong): a build, test binary, or dash the dead step's own
/// gate spawned can independently outlive it, so [`clear_worktree_dir`] and
/// [`reclaim_cache_sibling`] both reap whatever they find rooted inside before removing
/// anything, exactly as [`Worktree::remove`]'s live in-window teardown does.
///
/// `authorized_root` is the caller's independently-resolved scratch root (spec 79 round-2
/// fix), threaded straight through to both [`clear_worktree_dir`] and
/// [`reclaim_cache_sibling`] - resolved by the caller via the SAME authority
/// [`Worktree::create`]'s own callers already use, never re-derived from `dir`.
pub fn reclaim_worktree_on_branch(
    repo: &str,
    branch: &str,
    authorized_root: &str,
) -> Result<Option<String>, Error> {
    // Serialize this WHOLE call against every other in-process admin-directory mutation
    // this process makes for the SAME repository (spec 103 checkin round 4: this call's own
    // `clear_worktree_dir` below writes into `.git/worktrees` exactly like `Worktree::
    // create`'s heal-scan-then-add does; see `repo_admin_lock`'s doc comment).
    let repo_lock = repo_admin_lock(repo);
    let _repo_guard = repo_lock.lock().unwrap();
    match registration_on(repo, branch, authorized_root)? {
        OnBranch::Nowhere => Ok(None),
        OnBranch::Gone(dir) => {
            prune_gone(repo, authorized_root)?;
            let root = std::path::Path::new(authorized_root);
            if crate::reap::strictly_under(std::path::Path::new(&dir), root).is_some() {
                reclaim_cache_sibling(&dir, authorized_root);
            }
            Ok(Some(dir))
        }
        OnBranch::Under(dir) => {
            clear_worktree_dir(repo, &dir, authorized_root, &mut Removing::AnyTree)?;
            reclaim_cache_sibling(&dir, authorized_root);
            Ok(Some(dir))
        }
    }
}

/// The current HEAD sha of the git checkout at `dir`, or `""` when `dir` is empty
/// (a repo-less run, which has no worktree to stamp) or git cannot resolve it.
///
/// This is the seam spec-11 unit-1 uses to stamp the reviewed sha as metadata on the
/// review-boundary events (`verified`, the review-reject `UnitFailed`, `reviewed`),
/// mirroring the commit `UnitIntegrated` already carries: two review verdicts on the
/// SAME sha are reviewer noise (the flip-flop metric), so the fold needs the sha the
/// tiers actually judged. It is deliberately non-failing - an unresolvable HEAD yields
/// an empty stamp that the emit path then omits, never an error that fails the run.
pub fn head_sha_of(dir: &str) -> String {
    if dir.is_empty() {
        return String::new();
    }
    run_git(dir, &["rev-parse", "HEAD"])
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// How far a file's recorded modification time can trail the system clock: filesystems stamp
/// files from a coarse clock that advances once per scheduler tick, 10 ms at the coarsest
/// common tick rate. A write this long past a second's boundary is stamped with the new second.
const FILE_CLOCK_LAG: std::time::Duration = std::time::Duration::from_millis(20);

/// Refreshes the index of the worktree just checked out at `dir`, so a read of it re-hashes no
/// file. git compares a file's modification time with its index entry's to the second, so it
/// cannot tell a file modified in the second the index was written from the one it recorded:
/// it takes every such entry as possibly changed and re-hashes its file on every read that does
/// not write the index back, as a read never does. A checkout writes its files and then its
/// index within the same second, and a refresh in that second records it again; so the refresh
/// waits until the clock has passed the second of the checkout's index write (at most a second,
/// once per worktree), and the index it writes is then later than every file. The operator's
/// own checkout is not rigger's to write: their own git refreshes it.
///
/// A refresh git refuses fails the create, as a git that cannot read the worktree it has just
/// checked out fails every step after it as well.
fn refresh_checked_out_index(dir: &str) -> Result<(), Error> {
    use crate::discover::{rev_parse, Location};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let git_dir = rev_parse(std::path::Path::new(dir), Location::GitDir)
        .map_err(Error)?
        .ok_or_else(|| Error(format!("{dir} is in no git repository")))?;
    let index = std::path::Path::new(&git_dir).join(crate::tree_source::INDEX);
    let written = match std::fs::metadata(&index).and_then(|m| m.modified()) {
        Ok(written) => written,
        // A checkout that writes no index has no entry to re-hash.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(step_failed(format!("reading {}", index.display()), e)),
    };
    // Nor has one of an empty tree, whose index lists no file: it needs no wait.
    if git(dir, &["ls-files", "-z"])?.is_empty() {
        return Ok(());
    }
    let second = written
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let past = UNIX_EPOCH + Duration::from_secs(second + 1) + FILE_CLOCK_LAG;
    if let Ok(wait) = past.duration_since(SystemTime::now()) {
        std::thread::sleep(wait);
    }
    git(dir, &["update-index", "-q", "--refresh"]).map(drop)
}

/// The paths a git `--name-only -z` listing wrote, in its order, each spelled as git stores it.
fn nul_paths(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect()
}

/// The `(status, path before, path)` of each entry `git diff --name-status -z` wrote, in its
/// order: a rename or copy names both its paths. None when the output ends inside an entry.
fn name_status_entries(out: &str) -> Option<Vec<(char, Option<String>, String)>> {
    let mut fields = out.split('\0').filter(|f| !f.is_empty());
    let mut entries = Vec::new();
    while let Some(status) = fields.next() {
        let letter = status.chars().next()?;
        let first = fields.next()?.to_string();
        entries.push(if matches!(letter, 'R' | 'C') {
            (letter, Some(first), fields.next()?.to_string())
        } else {
            (letter, None, first)
        });
    }
    Some(entries)
}

/// The `(added, removed)` lines of each entry `git diff --numstat -z` wrote, in its order;
/// none for a binary file, whose counts git writes as `-`.
fn numstat_lines(out: &str) -> Vec<Option<(u32, u32)>> {
    let mut fields = out.split('\0');
    let mut lines = Vec::new();
    while let Some(record) = fields.next() {
        let mut cols = record.splitn(3, '\t');
        let (Some(added), Some(removed), Some(path)) = (cols.next(), cols.next(), cols.next())
        else {
            continue;
        };
        if path.is_empty() {
            // A rename or copy: its two paths follow as fields of their own.
            fields.nth(1);
        }
        lines.push(added.parse().ok().zip(removed.parse().ok()));
    }
    lines
}

/// The files one diff changed, sorted by path, from its three reads: its `--name-status -z`
/// `statuses`, its `--numstat -z` `counts` and its `-U3` `patch`. None when the reads disagree:
/// a count or a patch section too many or too few for the entries the statuses list.
fn file_diffs(statuses: &str, counts: &str, patch: &str) -> Option<Vec<FileDiff>> {
    let counts = numstat_lines(counts);
    let mut sections = patch_sections(patch).into_iter();
    let mut files = Vec::new();
    for (status, old_path, path) in name_status_entries(statuses)? {
        // git writes a change between a file and a symlink as a deletion and a creation.
        let parts = if status == 'T' { 2 } else { 1 };
        let own: Vec<&str> = sections.by_ref().take(parts).collect();
        if own.len() != parts {
            return None;
        }
        let patch = own.concat();
        let lines = *counts.get(files.len())?;
        files.push(FileDiff {
            path,
            old_path,
            status,
            lines,
            patch,
        });
    }
    if counts.len() != files.len() || sections.next().is_some() {
        return None;
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Some(files)
}

/// The sections of a `git diff` patch, each from a `diff --git` header line up to the next.
fn patch_sections(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = patch
        .split_inclusive('\n')
        .scan(0, |at, line| {
            let start = *at;
            *at += line.len();
            Some((start, line))
        })
        .filter(|(_, line)| line.starts_with("diff --git "))
        .map(|(start, _)| start)
        .collect();
    starts.push(patch.len());
    starts.windows(2).map(|w| &patch[w[0]..w[1]]).collect()
}

/// The git conflict-marker lines that `scope`'s files carry at `at`, by path, [`Standing`] and
/// line: the marker scan's one home. A COMPLETE, ORDERED set - a start line (`<<<<<<< `), then a
/// separator (`=======`), then an end line (`>>>>>>> `), each a whole line with any trailing `\r`
/// of a CRLF file dropped ([`marker`]) - stands its three lines [`Standing::InSet`]; a diff3 base
/// section (`||||||| `) between start and separator is content to it, like any other line. A
/// start or end line in no complete set (a start with no end after it, the three out of order,
/// the start and end of a hunk git wrote around a set the file carries, which form no set of
/// their own once that set sits between them) stands [`Standing::Alone`], in a file the index
/// holds: git writes a conflict hunk only into such a path, so in an untracked file a start or
/// end line alone (a quoted email, a fixture showing half a conflict) is content, and only a
/// complete set there is answered. A separator-shaped
/// line alone (a Setext heading's underline, an RST title's over- and underline) is no conflict,
/// so the scan answers none. [`ScanAt::Worktree`] reads the worktree copy (staged or
/// not) of every file a commit's `git add -A` would stage, an untracked one included and an
/// ignored one never, [`ScanAt::Index`] what the next `git commit` takes, and [`ScanAt::Commit`]
/// a commit's tree. Each line is answered with the number of times it stands so at that path, which
/// [`markers_introduced`] compares with what a commit already carries: read at the worktree
/// against `HEAD`, it is [`commit_refusal`]'s; read at the index against both parents, it is
/// [`Worktree::merge_into_worktree`]'s finalize refusal, through
/// [`Worktree::markers_the_merge_introduced`].
///
/// At the worktree this is [`commit_refusal`]'s half-merge guard (spec 89, criterion 1: A
/// CHECKPOINT NEVER COMMITS A HALF-MERGE) - deliberately a CONTENT check, not an
/// index-state one: the commit's own `git add -A` is what clears a conflicted path's
/// UNMERGED index flag the instant it is staged, REGARDLESS of whether the staged content
/// is a genuine resolution or still the raw marker text (exactly what let the 2026-09-12
/// incident's checkpoint treat a conflicted file as "resolved") - so an index-state check
/// taken right before that same `add` cannot tell a still-broken path from one a caller
/// (an implementer's edit, or [`crate::conductor`]'s `regenerate_conflicted_paths`
/// overwriting a registered-regenerable path) has ALREADY fixed on disk but not yet
/// staged; both look identically "unmerged" at that instant. Content is the one signal
/// that is true regardless of staging order.
///
/// `scope` (round 2 fix, spec 89 criterion 1 -
/// `adv-u89c1-conflict-marker-scan-is-repo-wide-content-not-diff-scoped-false-positive`) is
/// the CALLER's own path list ([`commit_refusal`]'s uncommitted union unmerged paths, both
/// read before the commit's `git add -A` can clear either signal; the finalize's staged
/// paths) - never an unconditional whole-tracked-tree scan: a pre-existing, untouched file ELSEWHERE in
/// the repo that merely happens to contain a complete marker set (a document showing one, say)
/// must never block a commit that never touches it. An empty `scope` (nothing pending) is a no-op - never even shells out -
/// matching the unconditional call's own no-op on a genuinely clean tree. `git grep` exits
/// 1 (not an error) when nothing matches, distinct from a real invocation failure.
fn conflict_markers_present(
    dir: &str,
    at: ScanAt<'_>,
    scope: &[String],
) -> Result<MarkerLines, Error> {
    let mut lines = MarkerLines::new();
    if scope.is_empty() {
        return Ok(lines);
    }
    // `-z` ends each path with a NUL, so a path is read whole whatever it spells; the
    // line-number, column and colour flags are pinned off so no git config adds any of them to a
    // line, and the pattern syntax is pinned to basic so no git config reads the patterns as
    // another. The separator's pattern leaves the line's end open, so a CRLF line reaches
    // [`marker`], which reads the whole line.
    let mut args = vec![
        "grep",
        "-I",
        "-z",
        "--no-line-number",
        "--no-column",
        "--no-color",
        "--basic-regexp",
        "-e",
        "^<<<<<<< ",
        "-e",
        "^=======",
        "-e",
        "^>>>>>>> ",
    ];
    match at {
        ScanAt::Worktree { .. } => args.push("--untracked"),
        ScanAt::Index => args.push("--cached"),
        ScanAt::Commit(rev) => args.push(rev),
    }
    // The pathspec separator joins the SAME argument list, never its own single-argument
    // call, so the no-os-kill audit's whole-tree argv-separator shape - aimed at a
    // negative-pid kill target, not a git pathspec - never matches here. Each path is read
    // literally, so a file named like pathspec magic (`:notes.md`, `:(x).md`) is scanned as
    // itself.
    args.push("--");
    let out = crate::subprocess::git_in(dir)
        .and_then(|mut git| {
            git.args(&args)
                .args(scope.iter().map(|path| literal_pathspec(path)))
                .output()
        })
        .map_err(|e| step_failed("git grep conflict markers", e))?;
    match out.status.code() {
        Some(0) => {}
        Some(1) => return Ok(lines),
        _ => {
            return Err(step_failed(
                "git grep conflict markers",
                String::from_utf8_lossy(&out.stderr),
            ));
        }
    }
    // A commit's hits name `<rev>:<path>`; the worktree's and the index's name the path.
    let prefix = match at {
        ScanAt::Commit(rev) => format!("{rev}:"),
        ScanAt::Worktree { .. } | ScanAt::Index => String::new(),
    };
    // git grep lists a path's hits together, in the order they sit in it, so the set being
    // read is the run of marker lines since its start: a start opens a new one, cutting off the
    // run before it, a separator that does not continue it is passed over, an end that does not
    // stands alone, and an end after its separator completes it. A run a later start or the
    // path's last hit cuts off leaves its start alone.
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut rest: &str = &stdout;
    let mut open: Vec<&str> = Vec::new();
    let mut open_in = "";
    while let Some((name, tail)) = rest.split_once('\0') {
        let (line, next) = tail.split_once('\n').unwrap_or((tail, ""));
        rest = next;
        let path = name.strip_prefix(prefix.as_str()).unwrap_or(name);
        if path != open_in {
            cut_off(&mut lines, open_in, &mut open);
            open_in = path;
        }
        let Some(this) = marker(line) else {
            continue;
        };
        match (open.last().and_then(|last| marker(last)), this) {
            (_, Marker::Start) => {
                cut_off(&mut lines, path, &mut open);
                open.push(line);
            }
            (Some(Marker::Start), Marker::Separator) => open.push(line),
            (Some(Marker::Separator), Marker::End) => {
                open.push(line);
                for line in open.drain(..) {
                    stand(&mut lines, path, Standing::InSet, line);
                }
            }
            (_, Marker::End) => stand(&mut lines, path, Standing::Alone, line),
            (_, Marker::Separator) => {}
        }
    }
    cut_off(&mut lines, open_in, &mut open);
    if let ScanAt::Worktree { untracked } = at {
        lines.retain(|(path, standing, _), _| {
            *standing == Standing::InSet || !names_path(untracked, path)
        });
    }
    Ok(lines)
}

/// Whether `entries`, paths as git's status names them (a directory it lists whole by its path
/// and a `/`), name `path`: the path itself, or a directory holding it.
fn names_path(entries: &[String], path: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry == path || (entry.ends_with('/') && path.starts_with(entry.as_str())))
}

/// Where a conflict-marker line stands in its file ([`conflict_markers_present`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Standing {
    /// One of the three lines of a complete, ordered set.
    InSet,
    /// A start or end line in no complete set.
    Alone,
}

/// Each conflict-marker line [`conflict_markers_present`] reads, by path, [`Standing`] and line
/// text without its line ending, with the number of times it stands so at that path.
type MarkerLines = std::collections::BTreeMap<(String, Standing, String), usize>;

/// Count `line` once more as standing `standing` at `path` in `lines`, keyed without the trailing
/// `\r` of a CRLF file, so a line a CRLF checkout of an LF commit reads is the commit's own.
fn stand(lines: &mut MarkerLines, path: &str, standing: Standing, line: &str) {
    let line = line.strip_suffix('\r').unwrap_or(line);
    *lines
        .entry((path.to_string(), standing, line.to_string()))
        .or_default() += 1;
}

/// End the `open` run of marker lines at `path` with no set completed: its start, when it has
/// one, stands alone in `lines`, and its separator is passed over.
fn cut_off(lines: &mut MarkerLines, path: &str, open: &mut Vec<&str>) {
    if let Some(start) = open.first() {
        stand(lines, path, Standing::Alone, start);
    }
    open.clear();
}

/// The paths in `scope` where the content read `at` holds a conflict-marker line more times in
/// one [`Standing`] ([`conflict_markers_present`]) than any one commit of `carriers` holds it so
/// at that path, sorted. Marker text a commit already carries (a fixture, a document showing a
/// set) is that file's content, never a conflict; a conflict beside it is a set more than the
/// commit carries, even one whose lines repeat the carried set's, and a hunk git wrote around it
/// holds start and end lines alone that the commit does not. The one rule of [`commit_refusal`]
/// (`HEAD` carries) and of the merge finalize ([`Worktree::markers_the_merge_introduced`], either
/// parent carries).
fn markers_introduced(
    dir: &str,
    at: ScanAt<'_>,
    scope: &[String],
    carriers: &[&str],
) -> Result<Vec<String>, Error> {
    let found = conflict_markers_present(dir, at, scope)?;
    let mut hit: Vec<String> = found.keys().map(|(path, _, _)| path.clone()).collect();
    hit.dedup();
    let mut carried = MarkerLines::new();
    for rev in carriers {
        for (line, sets) in conflict_markers_present(dir, ScanAt::Commit(rev), &hit)? {
            let most = carried.entry(line).or_default();
            *most = (*most).max(sets);
        }
    }
    let mut introduced: Vec<String> = found
        .into_iter()
        .filter(|(line, sets)| *sets > carried.get(line).copied().unwrap_or_default())
        .map(|((path, _, _), _)| path)
        .collect();
    introduced.dedup();
    Ok(introduced)
}

/// The three lines of a git conflict-marker set, in the order [`conflict_markers_present`]
/// requires them.
#[derive(Clone, Copy)]
enum Marker {
    /// `<<<<<<< ` and the side it names.
    Start,
    /// `=======`, the whole line.
    Separator,
    /// `>>>>>>> ` and the side it names.
    End,
}

/// Which conflict-marker line `line` is, read with any trailing `\r` of a CRLF file dropped, or
/// `None` for any other line.
fn marker(line: &str) -> Option<Marker> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    if line.starts_with("<<<<<<< ") {
        Some(Marker::Start)
    } else if line == "=======" {
        Some(Marker::Separator)
    } else if line.starts_with(">>>>>>> ") {
        Some(Marker::End)
    } else {
        None
    }
}

/// Why a commit of the tree rooted at `dir` for the unit's `branch` would be refused because its
/// HEAD is off `branch` ([`head_off_branch`]), in words naming where the HEAD stands and the
/// fact that commits made while it is off `branch` are not on the branch and so never land, or
/// `None` when it is on `branch`. These words are the one home of that fact: the stop hook's
/// reason carries them through its refusal lines. It is the first refusal of
/// [`commit_refusal`], and the one a merge's finalize commit asks before it runs
/// ([`Worktree::merge_into_worktree`]), whose marker check reads the index against both parents
/// instead.
fn off_branch_refusal(dir: &str, branch: &str) -> Result<Option<String>, Error> {
    Ok(head_off_branch(dir, branch)?.map(|on| {
        format!(
            "refusing to commit in {dir}: HEAD is not on the unit's branch {branch} (git status: \
             {on}) - commits made while HEAD is off {branch} are not on it and will not land"
        )
    }))
}

/// Why a commit of the tree rooted at `dir` for the unit's `branch` would be refused before it
/// runs, in words naming the cause, or `None` when nothing would refuse it: the HEAD is off
/// `branch` ([`off_branch_refusal`]), or conflict-marker text `HEAD` does not already carry sits
/// in a changed or unmerged path ([`markers_introduced`], spec 89 criterion 1: A CHECKPOINT NEVER
/// COMMITS A HALF-MERGE). Read-only: it changes nothing in the tree. [`Worktree::commit`] and
/// [`Worktree::commit_checkpoint`] refuse on it, and a writing session's Stop hook asks it before
/// the session may end.
///
/// The marker scan's scope (spec 89, criterion 1, round 2 fix
/// `adv-u89c1-conflict-marker-scan-is-repo-wide-content-not-diff-scoped-false-positive`) is read
/// before the commit's `git add -A` stages anything - staging is exactly what clears a
/// conflicted path's UNMERGED index flag (see [`conflict_markers_present`]'s doc comment
/// on why the content check exists at all), and the changed paths themselves (`git status
/// --porcelain`) would otherwise report nothing pending for a path the commit is about to stage.
pub fn commit_refusal(dir: &str, branch: &str) -> Result<Option<String>, Error> {
    if let Some(why) = off_branch_refusal(dir, branch)? {
        return Ok(Some(why));
    }
    let status = status_read(dir, &[], &[])?;
    let records = status_records(&status.records);
    let untracked: Vec<String> = records
        .iter()
        .filter(|(code, _)| *code == "??")
        .map(|(_, path)| path.to_string())
        .collect();
    let mut scope: Vec<String> = records
        .into_iter()
        .map(|(_, path)| path.to_string())
        .collect();
    scope.extend(unmerged_paths(dir)?);
    scope.sort();
    scope.dedup();
    let at = ScanAt::Worktree {
        untracked: &untracked,
    };
    if !markers_introduced(dir, at, &scope, &["HEAD"])?.is_empty() {
        return Ok(Some(format!(
            "refusing to commit in {dir}: conflict-marker text is present in file content the \
             commit would carry - resolve it before committing, or, where the lines are meant to \
             be there, commit the file yourself so its committed text holds them"
        )));
    }
    Ok(None)
}

/// Why the conductor's next content steps on the tree rooted at `dir`, for the unit's `branch`,
/// would be refused, one line naming each cause, empty when none would: an operation git has
/// left unfinished there ([`unfinished_operation`]), which refuses every later merge into the
/// tree until it is concluded, then the commit's own refusal ([`commit_refusal`]). Read-only: it
/// changes nothing in the tree and runs nothing but git's reads. `rigger hook stop` asks it
/// before a writing session may end, so the session that left the tree so is the one told.
pub fn checkpoint_refusals(dir: &str, branch: &str) -> Result<Vec<String>, Error> {
    let mut refusals = Vec::new();
    if let Some(operation) = unfinished_operation(dir)? {
        refusals.push(format!(
            "{operation} is in progress in {dir} - git refuses the next merge into this tree \
             until it is concluded"
        ));
    }
    refusals.extend(commit_refusal(dir, branch)?);
    Ok(refusals)
}

/// Why a producer's tree rooted at `dir` is not ready for the conductor, which lands only the
/// commits made there and never commits the tree itself: the changes no commit records, untracked
/// files included, in the stage's `output` - the one scope the plan landing carries
/// ([`in_producer_output`](rigger_domain::agent::in_producer_output)) - named in a line saying to
/// commit them; then, beside that line, the rest named in one saying they never land, are refused
/// in a commit, and may be taken out of the tree. Work outside the output alone is no refusal: it
/// never lands whatever the session does, so it holds nothing up. Empty when the output holds no
/// such work. Each side is git's own status read scoped to it ([`status_read`]), never one read
/// split after the fact: git names a directory it tracks nothing in by that directory alone, so
/// a plan in a nested output (`docs/specs/`) under a parent git tracks nothing in reads, unscoped,
/// as the parent (`docs/`), which lies outside the output. The outside read names that parent
/// too, the output left out, so a parent holding the output is read again file by file and each
/// file named by its first directory beside the output ([`beside_scope`]): a line telling the
/// session to take the parent out of the tree would take its plan out with it. Read-only, like
/// [`checkpoint_refusals`]. `rigger hook stop --own-commits <output>` asks it before a producer's
/// session may end, and the conductor asks it again once the session has ended, failing the
/// attempt on any line, since that work would otherwise never reach the run branch.
pub fn own_commits_refusals(dir: &str, output: &str) -> Result<Vec<String>, Error> {
    let scope = format!("{}/", output.trim_end_matches('/'));
    let not_scope = format!(":(exclude,literal){scope}");
    let changed = |options: &[&str], pathspecs: &[&str]| -> Result<Vec<String>, Error> {
        Ok(parse_status_z(
            &status_read(dir, options, pathspecs)?.records,
        ))
    };
    let mut inside = changed(&[], &[&literal_pathspec(&scope)])?;
    if inside.is_empty() {
        return Ok(Vec::new());
    }
    inside.sort();
    let mut outside = Vec::new();
    for path in changed(&[], &[&not_scope])? {
        if path.ends_with('/') && scope.starts_with(&path) {
            let parent = literal_pathspec(&path);
            let files = changed(&["--untracked-files=all"], &[&parent, &not_scope])?;
            outside.extend(files.iter().map(|file| beside_scope(file, &scope)));
        } else {
            outside.push(path);
        }
    }
    outside.sort();
    outside.dedup();
    let mut refusals = vec![format!(
        "{dir} holds work in {output} that no commit records: {} - the conductor lands \
         only the commits made there, so commit this work for it to reach the run branch",
        inside.join(", ")
    )];
    if !outside.is_empty() {
        refusals.push(format!(
            "{dir} also holds work outside {output} that no commit records: {} - it \
             never lands, and a commit touching it is refused as outside the stage's output, so \
             leave it out of the commit; it may be taken out of the tree",
            outside.join(", ")
        ));
    }
    Ok(refusals)
}

/// `path` cut back to its first directory that does not hold `scope`, both relative to the
/// tree's root and the scope ending in `/`: `docs/notes/a.md` beside `docs/specs/` is
/// `docs/notes/`, and a file in a directory holding the scope is itself (`docs/scratch.md`). It
/// names work beside the scope by directory, as git's status does, without naming a directory
/// the scope lies in.
fn beside_scope(path: &str, scope: &str) -> String {
    path.match_indices('/')
        .map(|(at, _)| &path[..=at])
        .find(|dir| !scope.starts_with(dir))
        .unwrap_or(path)
        .to_string()
}

/// The most lines of `git status` [`tree_status`] carries; the rest are counted.
pub const TREE_STATUS_LINES: usize = 40;

/// `git status` in `dir` in git's own words, its first [`TREE_STATUS_LINES`] lines with the rest
/// counted ([`long_status`]); what git said instead when it fails. A producer's `Stop` hook and
/// the conductor's failure of a producer's attempt each carry it beside [`own_commits_refusals`].
pub fn tree_status(dir: &str) -> String {
    let status = long_status(dir).unwrap_or_else(|e| e.to_string());
    let lines: Vec<&str> = status.trim_end().lines().collect();
    if lines.len() <= TREE_STATUS_LINES {
        return lines.join("\n");
    }
    let rest = lines.len() - TREE_STATUS_LINES;
    format!(
        "{}\n({rest} more lines)",
        lines[..TREE_STATUS_LINES].join("\n")
    )
}

/// The operation git has left unfinished in the tree rooted at `dir`, or `None`: a merge
/// (`MERGE_HEAD` resolves, [`Worktree::merge_in_progress`]'s read), a cherry-pick
/// (`CHERRY_PICK_HEAD`), a revert (`REVERT_HEAD`), or a rebase (git's `rebase-merge` or
/// `rebase-apply` state directory exists). Read fail-closed: a read git cannot answer is an
/// error, never a no.
pub fn unfinished_operation(dir: &str) -> Result<Option<&'static str>, Error> {
    for (head, operation) in [
        ("MERGE_HEAD", "a merge"),
        ("CHERRY_PICK_HEAD", "a cherry-pick"),
        ("REVERT_HEAD", "a revert"),
    ] {
        if ref_present(dir, head)? {
            return Ok(Some(operation));
        }
    }
    for state in ["rebase-merge", "rebase-apply"] {
        let args = ["rev-parse", "--git-path", state];
        let at = finish_git_query(start_git(dir, &args))
            .ok()
            .flatten()
            .ok_or_else(|| git_failed(&args, "git did not name the path"))?;
        let at = std::path::Path::new(dir).join(String::from_utf8_lossy(&at).trim());
        if at
            .try_exists()
            .map_err(|e| step_failed(format!("reading {}", at.display()), e))?
        {
            return Ok(Some("a rebase"));
        }
    }
    Ok(None)
}

/// Where the HEAD of the tree rooted at `dir` stands when it is not on `branch`, in git's own
/// words (the first line of [`long_status`]: `HEAD detached at ...`, `interactive rebase in
/// progress; onto ...`, `On branch ...`), or `None` when it is on `branch`. A HEAD git cannot
/// read is an error, never an answer ([`current_branch`]).
pub fn head_off_branch(dir: &str, branch: &str) -> Result<Option<String>, Error> {
    if current_branch(dir)?.as_deref() == Some(branch) {
        return Ok(None);
    }
    let status = long_status(dir)?;
    Ok(Some(
        status.lines().next().unwrap_or_default().trim().to_string(),
    ))
}

/// `git status` in `dir` in its long form, the one whose first line says where the HEAD stands,
/// with its hints and colour off and its untracked files listed by directory, so no setting of
/// the user's git configuration changes its words or names a command to run. Read with optional
/// locks off, so it rewrites nothing, not even the index.
fn long_status(dir: &str) -> Result<String, Error> {
    git(
        dir,
        &[
            "--no-optional-locks",
            "-c",
            "advice.statusHints=false",
            "-c",
            "color.status=false",
            "status",
            "--long",
            "--untracked-files=normal",
        ],
    )
}

/// The unmerged paths of the tree rooted at `dir`, sorted, each once:
/// [`Worktree::conflicting_paths`]'s read. Read from the index's entries (`git ls-files -u`,
/// one record per conflicted stage, `<mode> <object> <stage>` and a tab before the path), which
/// rewrites nothing, where a porcelain diff may refresh the index's stat cache.
fn unmerged_paths(dir: &str) -> Result<Vec<String>, Error> {
    let out = git(dir, &["ls-files", "-u", "-z"])?;
    let mut paths: Vec<String> = out
        .split('\0')
        .filter_map(|record| record.split_once('\t'))
        .map(|(_, path)| path.to_string())
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// `git <args>` in `dir` for its answer: standard output on success, which every caller parses
/// (a sha, a porcelain or NUL-separated listing), so a warning git gives on standard error is
/// never read as part of it; a failure names what git said on both streams ([`git_failed`]).
pub fn git(dir: &str, args: &[&str]) -> Result<String, Error> {
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    git_output(dir, args, GitOutput::StdoutOrBoth)
        .map(text)
        .map_err(|out| git_failed(args, text(out)))
}

/// Whether git answers yes to the query `git <args>` in `dir` ([`finish_git_query`]): `false` only
/// when it answers no, and an error naming the arguments when it cannot answer.
fn git_affirms(dir: &str, args: &[&str]) -> Result<bool, Error> {
    finish_git_query(start_git(dir, args))
        .map(|answer| answer.is_some())
        .map_err(|out| git_failed(args, String::from_utf8_lossy(&out).trim()))
}

/// The error of a `git <args>` run that failed: `git <args> failed`, then what git said
/// ([`step_failed`]).
fn git_failed(args: &[&str], out: impl std::fmt::Display) -> Error {
    step_failed(format!("git {}", args.join(" ")), out)
}

/// The error of a `step` that failed: `<step> failed` on the first line, which reads the same each
/// time the step fails, and what git or the filesystem `answer`ed that time on the lines below
/// ([`fault_text`](rigger_domain::run::fault_text)), so the same step failing again is the same
/// fault to a hold, however the answer's words differ.
fn step_failed(step: impl std::fmt::Display, answer: impl std::fmt::Display) -> Error {
    Error(rigger_domain::run::fault_text(
        format!("{step} failed"),
        answer,
    ))
}

/// What the tree rooted at `dir` holds changed since `commit`, committed or not, untracked files
/// included ([`diffed`]). It is read through an index of its own, so the tree's stays as it is.
fn changed_since(dir: &str, commit: &str) -> Result<Vec<(char, Option<String>, String)>, Error> {
    let scratch = tempfile::tempdir().map_err(|e| step_failed("making a private index", e))?;
    let tree = staged_tree(dir, &scratch.path().join("index"))?;
    diffed(dir, commit, &tree)
}

/// Git finds the renames, whatever limit a user's config sets to the search for them.
const RENAMES_FOUND: [&str; 2] = ["-M", "-l0"];

/// How what `after` holds differs from what `before` does, two commits or trees of the repository at `dir`,
/// as [`name_status_entries`] reads it, renames found ([`RENAMES_FOUND`]).
fn diffed(
    dir: &str,
    before: &str,
    after: &str,
) -> Result<Vec<(char, Option<String>, String)>, Error> {
    let [renames, without_limit] = RENAMES_FOUND;
    let args = [
        "diff-tree",
        "-r",
        renames,
        without_limit,
        "--name-status",
        "-z",
        before,
        after,
        "--",
    ];
    name_status_entries(&git(dir, &args)?)
        .ok_or_else(|| git_failed(&args, "its answer ends inside an entry"))
}

/// Each file of `changes` ([`diffed`]) that was renamed, by its path before and after.
fn renames(changes: Vec<(char, Option<String>, String)>) -> Vec<(String, String)> {
    let renamed = changes.into_iter();
    renamed
        .filter_map(|(_, before, after)| Some((before?, after)))
        .collect()
}

/// The tree `git add -A` stages over HEAD in the tree rooted at `dir`, written through the index
/// at `index` rather than the tree's own.
fn staged_tree(dir: &str, index: &std::path::Path) -> Result<String, Error> {
    let with_index = |args: &[&str]| -> Result<String, Error> {
        let mut command = crate::subprocess::git_in(dir).map_err(|e| git_failed(args, e))?;
        command.env("GIT_INDEX_FILE", index);
        finish_git(start_command(command, args), GitOutput::Stdout)
            .map(|out| String::from_utf8_lossy(&out).trim().to_string())
            .map_err(|out| git_failed(args, String::from_utf8_lossy(&out).trim()))
    };
    with_index(&["read-tree", "HEAD"])?;
    with_index(&["add", "-A"])?;
    with_index(&["write-tree"])
}

/// Whether the git worktree rooted at `dir` has uncommitted changes (a dirty tree) - the
/// single [`status_read`] primitive every dirty-tree check shares (spec 89 round 3,
/// `arch-u89c1r2-dirty-check-duplicated-and-diverges-fail-direction`), so no call site grows
/// its own inline `git status` that could diverge on which way to fail when the status read
/// itself fails. `pub`, not `pub(crate)`, because its callers live in other crates (see
/// [`branch_tip`], [`ref_resolves`], [`path_in_ref`] for the same cross-crate shape).
///
/// Returns `Err` exactly like the `git`/`run_git` primitives this is built on, so a caller
/// picks its own fail direction explicitly rather than this function silently picking one for
/// everybody. A caller that guards a tree picks fail CLOSED on purpose - `unwrap_or(true)`,
/// an unreadable status counts as dirty - because "A HALT NEVER
/// DISCARDS A TREE" (spec 89, criterion 1) means an unreadable tree must default to "protect
/// it", never "safe to remove". For the same reason a warning git gives beside its records (a
/// directory in the tree it cannot open) reads as dirty: git could not vouch for the whole tree.
pub fn path_is_dirty(dir: &str) -> Result<bool, Error> {
    let read = status_read(dir, &[], &[])?;
    Ok(!read.records.is_empty() || !read.warning.is_empty())
}

/// The changes `dir`'s tracked files hold that no commit records, untracked files aside, as each
/// one's two-character status and path ([`status_records`]), in git's order. A warning git gives
/// beside its records is an error, since git could not vouch for the whole tree; every error
/// names the tree first, then what git said.
pub fn tracked_changes(dir: &str) -> Result<Vec<(String, String)>, Error> {
    let unreadable =
        |answer: String| step_failed(format!("reading the tracked changes of {dir}"), answer);
    let read = status_read(dir, &["--untracked-files=no"], &[]).map_err(|e| unreadable(e.0))?;
    if !read.warning.is_empty() {
        return Err(unreadable(read.warning));
    }
    Ok(status_records(&read.records)
        .into_iter()
        .map(|(status, path)| (status.to_string(), path.to_string()))
        .collect())
}

/// The paths [`status_read`] reports changed in `dir`'s tree, untracked files included, in git's
/// order ([`parse_status_z`]): git's records alone, never a warning it gave beside them.
pub fn uncommitted_paths(dir: &str) -> Result<Vec<String>, Error> {
    Ok(parse_status_z(&status_read(dir, &[], &[])?.records))
}

/// One path [`uncommitted_files`] lists.
pub struct UncommittedFile {
    /// The path, relative to the top of the tree, as git spells it.
    pub path: String,
    /// Whether git tracks nothing at the path: each of its status records is `??`, untracked,
    /// or `!!`, ignored.
    pub untracked: bool,
    /// The id of the blob git would store for the file standing at the path, through the clean
    /// filters and `core.autocrlf`; none where no file stands there.
    pub blob: Option<String>,
}

/// The files under `pathspecs` (git's pathspec magic) that the tree whose top is `dir` holds
/// uncommitted, ignored ones included: each path git's status names, once, in git's order, with
/// whether it is untracked and the blob git would store for it. It is one [`status_read`] that
/// lists each untracked and each ignored file with rename and copy detection off, whatever
/// `status.renames` says, so a rename lists its source and its destination and a copy its
/// destination alone; then one `git hash-object` over the paths a file stands at, a path
/// standing for none where the filesystem answers that nothing is there
/// ([`is_absent`](rigger_driver::hooks::is_absent)), whatever its records say. Read fail-closed,
/// every error naming the tree first: a warning git gives beside its records, since git could
/// not vouch for the whole tree; a path that is not UTF-8, shown lossily; a symbolic link, whose
/// target `git hash-object` would hash where `git add` stores the link's own text; and a path
/// git cannot hash, in git's words.
pub fn uncommitted_files(dir: &str, pathspecs: &[&str]) -> Result<Vec<UncommittedFile>, Error> {
    let unreadable =
        |answer: String| step_failed(format!("reading the uncommitted files of {dir}"), answer);
    let options = [
        "--untracked-files=all",
        "--ignored=traditional",
        "--no-renames",
    ];
    let read = status_read(dir, &options, pathspecs).map_err(|e| unreadable(e.0))?;
    if !read.warning.is_empty() {
        return Err(unreadable(read.warning));
    }
    // With no rename or copy record, each NUL-ended field is one record: `XY `, then its path.
    for record in read.stdout.split(|byte| *byte == 0) {
        let path = record.get(3..).unwrap_or_default();
        if std::str::from_utf8(path).is_err() {
            let path = String::from_utf8_lossy(path);
            return Err(unreadable(format!(
                "git lists the path {path}, which is not UTF-8"
            )));
        }
    }
    let mut files: Vec<UncommittedFile> = Vec::new();
    for (status, path) in status_records(&read.records) {
        let untracked = matches!(status, "??" | "!!");
        match files.iter_mut().find(|file| file.path == path) {
            Some(file) => file.untracked &= untracked,
            None => files.push(UncommittedFile {
                path: path.to_string(),
                untracked,
                blob: None,
            }),
        }
    }
    let mut standing = Vec::new();
    for (at, file) in files.iter().enumerate() {
        let path = std::path::Path::new(dir).join(&file.path);
        let found = match std::fs::symlink_metadata(&path) {
            Err(e) if rigger_driver::hooks::is_absent(&e) => continue,
            read => metadata_at(&path.to_string_lossy(), read).map_err(|e| unreadable(e.0))?,
        };
        if found.is_some_and(|found| found.file_type().is_symlink()) {
            return Err(unreadable(format!("{} is a symbolic link", file.path)));
        }
        standing.push(at);
    }
    let hashed = standing.iter().map(|at| files[*at].path.as_str());
    let args: Vec<&str> = ["hash-object", "--"].into_iter().chain(hashed).collect();
    let ids = finish_git(start_git(dir, &args), GitOutput::Stdout)
        .map_err(|out| unreadable(git_failed(&args, String::from_utf8_lossy(&out).trim()).0))?;
    let ids = String::from_utf8_lossy(&ids);
    let ids: Vec<&str> = ids.lines().collect();
    // git names one blob for each path it is handed, so any other count is no answer.
    if ids.len() != standing.len() {
        return Err(unreadable(format!(
            "git {} named {} blobs",
            args.join(" "),
            ids.len()
        )));
    }
    for (at, id) in standing.into_iter().zip(ids) {
        files[at].blob = Some(id.to_string());
    }
    Ok(files)
}

/// The arguments of `git status --porcelain -z`, the one status read ([`status_read`]):
/// untracked files listed by directory whatever the user's git
/// configuration says (`status.showUntrackedFiles` may hide them or list each file), and optional
/// locks off, so the read rewrites nothing, not even the index's stat cache.
const STATUS_Z: [&str; 5] = [
    "--no-optional-locks",
    "status",
    "--porcelain",
    "-z",
    "--untracked-files=normal",
];

/// What a [`status_read`] answered: `records`, git's standard output as lossy text; `stdout`,
/// that output's bytes as git gave them; and `warning`, what git said on standard error beside
/// them, empty when it warned nothing.
struct StatusRead {
    records: String,
    stdout: Vec<u8>,
    warning: String,
}

/// `path` as a git pathspec that names it and nothing else: git reads a path that starts with `:`
/// as pathspec magic (`:notes.md` names `notes.md`, and `:(x).md` is refused as unknown magic)
/// and one holding a glob character as a pattern, unless it is marked literal.
fn literal_pathspec(path: &str) -> String {
    format!(":(literal){path}")
}

/// [`literal_pathspec`] for a `path` relative to the top of the tree, as git's tree diffs spell one,
/// wherever in the tree git runs.
fn top_pathspec(path: &str) -> String {
    format!(":(top,literal){path}")
}

/// [`STATUS_Z`] in `dir` with the `options` after it, which git reads over its own
/// (`--untracked-files=all` lists each untracked file), limited to the `pathspecs` (git's pathspec
/// magic, relative to `dir`; none reads the whole tree): the one status read [`path_is_dirty`],
/// [`tracked_changes`], [`uncommitted_paths`], [`uncommitted_files`], [`with_uncommitted`],
/// [`commit_refusal`], [`own_commits_refusals`] and [`paths_in_the_way`] share. The records are git's standard output
/// alone, kept as lossy text and as the bytes git gave, and its standard error is kept beside them
/// as the warning, never read as a record: git warns there when it cannot open a directory in the
/// tree, or when a pathspec names a directory the tree does not hold.
fn status_read(dir: &str, options: &[&str], pathspecs: &[&str]) -> Result<StatusRead, Error> {
    let args: Vec<&str> = STATUS_Z
        .iter()
        .chain(options)
        .chain(&["--"])
        .chain(pathspecs)
        .copied()
        .collect();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let out =
        waited(start_git(dir, &args)).map_err(|start| git_failed(&args, text(&start).trim()))?;
    if !out.status.success() {
        return Err(git_failed(&args, text(&out.stderr).trim()));
    }
    Ok(StatusRead {
        records: text(&out.stdout),
        warning: text(&out.stderr).trim().to_string(),
        stdout: out.stdout,
    })
}

/// Every path `dir`'s tree changed since `commit`: the paths its `HEAD` differs from that commit
/// at, then the [`uncommitted_paths`], sorted, each once.
pub fn paths_changed_since(dir: &str, commit: &str) -> Result<Vec<String>, Error> {
    let committed = git(dir, &["diff", "--name-only", "-z", commit, "HEAD"])?;
    with_uncommitted(dir, nul_paths(&committed), &[])
}

/// [`paths_changed_since`], each file by itself: every file of an untracked directory rather than
/// the directory, and a rename under both its names. A file git ignores is not named.
pub fn files_changed_since(dir: &str, commit: &str) -> Result<Vec<String>, Error> {
    let committed = changed_between(dir, commit, "HEAD")?;
    let uncommitted = ["--no-renames", "--untracked-files=all"];
    with_uncommitted(dir, committed, &uncommitted)
}

/// The paths `committed` and those a [`status_read`] of `dir`'s tree with `options` names, sorted,
/// each once.
fn with_uncommitted(
    dir: &str,
    committed: impl IntoIterator<Item = String>,
    options: &[&str],
) -> Result<Vec<String>, Error> {
    let mut paths: std::collections::BTreeSet<String> = committed.into_iter().collect();
    paths.extend(parse_status_z(&status_read(dir, options, &[])?.records));
    Ok(paths.into_iter().collect())
}

/// Whether commit `ancestor` is in `descendant`'s history (either names any rev) in the
/// repository at `dir`; `false` when it is not, or when git cannot tell.
pub fn is_ancestor(dir: &str, ancestor: &str, descendant: &str) -> bool {
    in_history(dir, ancestor, descendant).unwrap_or(false)
}

/// Whether commit `ancestor` is in `descendant`'s history in the repository at `dir`, read
/// fail-closed: `Ok(false)` only when git answers that it is not, and an error when git cannot
/// answer (a rev it cannot resolve, no repository at `dir`, git ending any other way), so a
/// caller that deletes a branch whose history the descendant holds never reads a failed read as
/// an answer.
pub fn in_history(dir: &str, ancestor: &str, descendant: &str) -> Result<bool, Error> {
    git_affirms(dir, &["merge-base", "--is-ancestor", ancestor, descendant])
}

/// Whether a commit came onto local branch `branch` of the repository at `dir`, whose tip is `tip`,
/// in the second of `at` or later. Git keeps whole seconds, so a move in that very second counts:
/// the caller deletes the branch on a no. The branch's own log of its moves tells, whenever the
/// commits were written: those `tip` holds and the last move before that second did not. Where the
/// log starts later, or is gone, each commit the branch held when it starts is judged by its own
/// date. `at` and the seconds git keeps are compared as one clock's: where `at` is another machine's
/// time and that clock runs ahead of this one's, a commit made here within the difference after `at`
/// reads as made before it.
pub fn gained_since(
    dir: &str,
    branch: &str,
    tip: &str,
    at: std::time::SystemTime,
) -> Result<bool, Error> {
    let since = at.duration_since(std::time::UNIX_EPOCH);
    let since = since.unwrap_or_default().as_secs();
    let moves = logged_moves(dir, &format!("refs/heads/{branch}"), &[])?;
    let before = moves.iter().rev().take_while(|(second, _)| *second < since);
    let before = before.last();
    if let Some((_, held)) = before.or(moves.last()) {
        if !in_history(dir, tip, held)? {
            return Ok(true);
        }
    }
    if before.is_some() {
        return Ok(false);
    }
    let commits = git(dir, &["rev-list", "--timestamp", tip])?;
    // A date that is no number of seconds since 1970 is not known to be older.
    let is_older = |commit| dated(commit).0.is_some_and(|made| made < since);
    Ok(!commits.lines().all(is_older))
}

/// The moves git logged of `reference` in the repository at `dir` that `only`, options of `git log
/// -g`, picks, newest first: the second each was made in and the commit it moved to. None where git
/// kept no log.
fn logged_moves(dir: &str, reference: &str, only: &[&str]) -> Result<Vec<(u64, String)>, Error> {
    let log = ["log", "-g", "--date=unix", "--format=%gd %H"];
    let entries = git(dir, &[&log, only, &[reference, "--"]].concat())?;
    // `<name>@{<seconds>} <commit>`
    let entry = |line: &str| {
        let (name, commit) = line.rsplit_once(' ')?;
        let (_, second) = name.trim_end_matches('}').rsplit_once("@{")?;
        Some((second.parse().ok()?, commit.to_string()))
    };
    Ok(entries.lines().filter_map(entry).collect())
}

/// What git's merge of some work into a base would change there ([`merged_over`]).
struct Merge {
    /// The tree git writes, conflicts and all.
    tree: String,
    /// Whether git merges it without a conflict.
    clean: bool,
    /// The paths at which that tree is not the base's.
    paths: std::collections::HashSet<String>,
}

/// What [`merged_over`] does where the two sides changed one place of a file.
#[derive(Clone, Copy, PartialEq)]
enum Conflicts {
    /// It is a conflict of the merge.
    Kept,
    /// The base's side is taken. What no side can be taken of, a file one changed and the other
    /// deleted, is a conflict all the same.
    ToTheBase,
}

/// What `git merge-tree --write-tree <base> <tip>` would change of `base`, or `None` when it merges
/// cleanly to `base`'s own tree; `over` names the commit to take as their merge base in place of
/// git's own.
fn merged_over(
    dir: &str,
    over: Option<&str>,
    tip: &str,
    base: &str,
    conflicts: Conflicts,
) -> Result<Option<Merge>, Error> {
    let over = over.map(|over| format!("--merge-base={over}"));
    let mut args = vec!["merge-tree", "--write-tree"];
    if conflicts == Conflicts::ToTheBase {
        args.extend(["-X", "ours"]);
    }
    args.extend(over.as_deref());
    args.extend([base, tip]);
    let (clean, written) = finish_git_answer(start_git(dir, &args))
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))?;
    let written = String::from_utf8_lossy(&written);
    let tree = written.lines().next().unwrap_or_default().to_string();
    let paths = changed_between(dir, base, &tree)?;
    Ok((!clean || !paths.is_empty()).then_some(Merge { tree, clean, paths }))
}

/// A commit that holds `tree` alone, the same one however often it is asked for: git before 2.45
/// merges over a commit and no bare tree. It is handed to git whole, since `git commit-tree` would
/// ask who its author is.
fn commit_of(dir: &str, tree: &str) -> Result<String, Error> {
    let commit = format!("tree {tree}\nauthor rigger <> 0 +0000\ncommitter rigger <> 0 +0000\n\n");
    stdin_object_id(dir, &["-t", "commit", "-w"], &commit)
}

/// The id of the object `git hash-object` makes in `dir` of `input`, handed on its standard input,
/// under `options`.
fn stdin_object_id(dir: &str, options: &[&str], input: &str) -> Result<String, Error> {
    use std::{io::Write, process::Stdio};
    let args = [&["hash-object", "--stdin"], options].concat();
    let started = crate::subprocess::git_in(dir).and_then(|mut git| {
        let git = git.args(&args).stdin(Stdio::piped());
        let mut git = git.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        // Where git ended before it read this, its own words say why.
        if let Some(mut stdin) = git.stdin.take() {
            let _ = stdin.write_all(input.as_bytes());
        }
        Ok(git)
    });
    finish_git(started, GitOutput::Stdout)
        .map(|id| String::from_utf8_lossy(&id).trim().to_string())
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))
}

/// Git lists a submodule whose commit changed though `.gitmodules` or a setting says to ignore it.
const NO_SUBMODULE_IGNORED: &str = "--ignore-submodules=none";

/// The paths at which the trees `from` and `to` name differ, a renamed file at both its paths.
pub fn changed_between(
    dir: &str,
    from: &str,
    to: &str,
) -> Result<std::collections::HashSet<String>, Error> {
    changed_as(dir, "ADMT", from, to)
}

/// The paths of [`changed_between`] at which the change is one of the letters `kinds`, as git names
/// them in `--diff-filter`.
fn changed_as(
    dir: &str,
    kinds: &str,
    from: &str,
    to: &str,
) -> Result<std::collections::HashSet<String>, Error> {
    let kinds = format!("--diff-filter={kinds}");
    let args = [
        "diff-tree",
        "-r",
        "--name-only",
        "--no-renames",
        NO_SUBMODULE_IGNORED,
        &kinds,
        "-z",
        from,
        to,
    ];
    Ok(nul_paths(&git(dir, &args)?).into_iter().collect())
}

/// One place at which a file differs between two commits.
struct Hunk {
    /// The lines of the first commit's file that stood there, counted from none: empty, between two
    /// lines, where lines were only added.
    span: std::ops::Range<usize>,
    /// The lines added there.
    added: Vec<Vec<u8>>,
}

impl Hunk {
    /// Whether `base`, a place at which the same file differs between the same first commit and
    /// another, changed this place: a line that stood there, or, where none did, a line on either
    /// side of it.
    fn changed_by(&self, base: &Hunk) -> bool {
        if self.span.is_empty() {
            base.span.start <= self.span.start && self.span.end <= base.span.end
        } else {
            base.span.start < self.span.end && self.span.start < base.span.end
        }
    }

    /// Whether `base`, as [`Self::changed_by`] reads it, may hold part of this change: it changed
    /// this place, and adds a line this adds, or this adds none, and one of the lines it removes is
    /// gone. A line that holds no word (a closing brace, an empty line) tells nothing.
    fn shown_by(&self, base: &Hunk) -> bool {
        let worded = |line: &[u8]| {
            line.iter()
                .any(|byte| byte.is_ascii_alphanumeric() || !byte.is_ascii())
        };
        let mut added = self.added.iter();
        self.changed_by(base)
            && (self.added.is_empty()
                || added.any(|line| worded(line) && base.added.contains(line)))
    }
}

/// Each place at which the file at `path` differs between the commits `from` and `to`, in its
/// order, whatever kind of file it is; none where it differs in no line.
fn hunks(dir: &str, from: &str, to: &str, path: &str) -> Result<Vec<Hunk>, Error> {
    let args = [
        "diff-tree",
        "-p",
        "-U0",
        "--text",
        "--no-renames",
        "--no-ext-diff",
        "--no-textconv",
        "--no-color",
        from,
        to,
        "--",
        &top_pathspec(path),
    ];
    let patch = git_output(dir, &args, GitOutput::Stdout)
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))?;
    let mut hunks: Vec<Hunk> = Vec::new();
    // The lines before the first place, and those between two files, name the files.
    let mut in_place = false;
    for line in patch.split(|byte| *byte == b'\n') {
        if line.starts_with(b"@@ ") {
            // `@@ -<first line>[,<how many>] +... @@`, the line before the place where none stood.
            let header = String::from_utf8_lossy(line);
            let stood = header.split(' ').nth(1).unwrap_or_default();
            let stood = stood.trim_start_matches('-');
            let (first, count) = stood.split_once(',').unwrap_or((stood, "1"));
            let number = |text: &str| text.parse::<usize>().unwrap_or_default();
            let (first, count) = (number(first), number(count));
            let start = first.saturating_sub(usize::from(count > 0));
            hunks.push(Hunk {
                span: start..start + count,
                added: Vec::new(),
            });
            in_place = true;
        } else if line.starts_with(b"diff ") {
            in_place = false;
        } else if let (true, Some(hunk), [b'+', added @ ..]) = (in_place, hunks.last_mut(), line) {
            hunk.added.push(added.to_vec());
        }
    }
    Ok(hunks)
}

/// Work a base may hold: what commit `to` changed since commit `from`.
struct Work<'a> {
    from: &'a str,
    to: &'a str,
    /// The commit git is to merge it over, or none where git finds one by itself.
    over: Option<&'a str>,
    /// The files it changes.
    paths: std::collections::HashSet<String>,
}

impl<'a> Work<'a> {
    /// What commit `to` changed since commit `from`, for git to merge over `over`.
    fn between(
        dir: &str,
        from: &'a str,
        to: &'a str,
        over: Option<&'a str>,
    ) -> Result<Work<'a>, Error> {
        let paths = changed_between(dir, from, to)?;
        Ok(Work {
            from,
            to,
            over,
            paths,
        })
    }

    /// Whether `commit`, where git does not show the work, may hold it in another form: it holds part
    /// of it, or changed every place the work changes.
    ///
    /// Git tells by its merge of the work's undoing: where that changes nothing, `commit` holds none
    /// of the work and left its places as they were, and what it takes out cleanly is the part
    /// `commit` holds. Only where that conflicts are the places read, line by line.
    fn altered_in(&self, dir: &str, commit: &str) -> Result<bool, Error> {
        match merged_over(dir, Some(self.to), self.from, commit, Conflicts::Kept)? {
            None => return Ok(false),
            Some(undoing) if undoing.clean => return Ok(true),
            Some(_) => {}
        }
        let since = changed_between(dir, self.from, commit)?;
        let mut left = !self.paths.is_subset(&since);
        for path in self.paths.intersection(&since) {
            let base = hunks(dir, self.from, commit, path)?;
            for hunk in hunks(dir, self.from, self.to, path)? {
                if base.iter().any(|by| hunk.shown_by(by)) {
                    return Ok(true);
                }
                left |= !base.iter().any(|by| hunk.changed_by(by));
            }
        }
        Ok(!left)
    }
}

/// What git shows of work on a base ([`landed_since`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    /// The whole of it is there, or was.
    There,
    /// It is not there.
    NotThere,
    /// Git cannot tell: the base took some of it, or changed all the lines it changes.
    CannotTell,
}

/// What git shows on `base`, in the repository at `dir`, of the work an item holds at commit `tip`,
/// whose run started with it at commit `start`: whether it was ever there, whatever `base` did to it
/// since.
///
/// When `base`'s history holds `tip` ([`in_history`]: a merge commit, a fast-forward landing), it
/// was when `tip` is not `start`: an item at its start holds no commit of its run's to have landed.
/// Otherwise it was when git's merge of the work changed nothing at a first-parent commit of `base`
/// made since the item last took `base` in (their merge base, the fork) - a squash landing, later
/// rewritten or undone included, and one that also carried a merge of `base` - or changes nothing on
/// it now. That is the only sign of it: no likeness of lines is one. An item that changed no path
/// landed nothing.
///
/// Where the fork lacks what the item held at `start`, earlier work of the item's may have landed
/// alone since, and a run that only undoes part of it leaves an item that is on `base` all the same.
/// There the run's own change must have been on `base` too, merged over what the run was made on:
/// what the item held at `start` with what it took in from `base` since, as git merges the two, or
/// `start` alone where the two conflict.
///
/// Work lands after it is made, on a `base` that holds what it was made on. So the landing comes
/// neither before the first commit of `base` dated as late as `start`, nor before the first at which
/// `base` held the commit the judged work was made on: `start` where the run's own change is judged,
/// else the fork. That commit may be the landing itself, of runs squashed as one. Where `base` never
/// held `start` as it was (squashed with the later run that undid some of it, or altered on its way
/// in), the date alone bounds the walk, so a run that only takes back what a run never landed had
/// changed reads as landed where the rest of its item has; and an item left with no change from the
/// fork, which is on every base, is not shown to have landed.
///
/// A merge is made only at a commit by which `base` had changed every path the last merge left
/// changed (before the work's first, each path of it), since a path `base` has not touched since
/// merges as it did. Any read git cannot answer is an error in git's words.
///
/// Git cannot tell of work it does not show when `base`, at a commit made since `start` that was
/// asked, may have held it in another form ([`Work::altered_in`]): a squash may have changed the
/// item's own lines on its way in, by a fix made on the pull request alone or by its merge of a
/// `base` that had changed them or the lines beside them, and so may another's work at the same
/// lines have. Where `base` never held `start` as it was, that is asked of the whole item's work
/// too, since `base` then differs from `start` by all it never took; and of an item left with no
/// change from the fork, only once `base` may have held what its run undid.
///
/// One landing may read as not there: that of several runs squashed as one, once `base` by a change
/// of its own came to hold what the last began with.
pub fn landed_since(dir: &str, start: &str, tip: &str, base: &str) -> Result<Landing, Error> {
    let there = |yes| match yes {
        true => Landing::There,
        false => Landing::NotThere,
    };
    if in_history(dir, tip, base)? {
        return Ok(there(tip != start));
    }
    let merge_base = |commit: &str| -> Result<String, Error> {
        let met = merge_bases(dir, commit, base)?.into_iter().next();
        met.ok_or_else(|| git_failed(&["merge-base", commit, base], ""))
    };
    let (fork, begun) = (merge_base(tip)?, merge_base(start)?);
    let whole = Work::between(dir, &fork, tip, None)?;
    let as_the_fork = whole.paths.is_empty();
    // What the run was made on, where the fork lacks what the item held at `start`.
    let made_on = match merged_over(dir, None, start, &fork, Conflicts::Kept)? {
        None if as_the_fork => {
            // The fork holds all the item does: work it took back from `base`, if it ever had any.
            return Ok(there(!changed_between(dir, &begun, tip)?.is_empty()));
        }
        None => None,
        Some(took) if took.clean => Some(commit_of(dir, &took.tree)?),
        Some(_) => Some(start.to_string()),
    };
    // The work judged, and the work a base that holds what it was made on holds.
    let (mut judged, mut earlier) = (vec![whole], Work::between(dir, &fork, &fork, None)?);
    if let Some(made_on) = &made_on {
        let own = Work::between(dir, made_on, tip, Some(made_on))?;
        if !own.paths.is_empty() {
            judged.insert(0, own);
            earlier = Work::between(dir, &begun, start, None)?;
        }
    }
    let commits = touching(dir, &fork, base, &judged)?;
    // Where `base` first held what the work was made on, and where it was first as late as the run.
    let (held, _) = first_holding(dir, &commits, std::slice::from_ref(&earlier))?;
    let made = first_as_late_as(dir, &commits, start)?;
    if held.is_none() && as_the_fork {
        // The item is as the fork is, and so on every base: `base` can have taken the run's undoing
        // only where it may have held what that undid.
        let mut took = false;
        for (at, (_, commit)) in commits.iter().enumerate() {
            took = took || earlier.altered_in(dir, commit)?;
            if took && at >= made && judged[0].altered_in(dir, commit)? {
                return Ok(Landing::CannotTell);
            }
        }
        return Ok(Landing::NotThere);
    }
    let after = &commits[made.max(held.unwrap_or(0))..];
    let (landed, asked) = first_holding(dir, after, &judged)?;
    if landed.is_some() || lacking(dir, base, &judged)?.is_none() {
        return Ok(Landing::There);
    }
    let works = if held.is_some() {
        &judged[..1]
    } else {
        &judged[..]
    };
    let now = (!after.is_empty()).then_some(base);
    for commit in (asked.into_iter().map(|at| after[at].1.as_str())).chain(now) {
        let mut altered = true;
        for work in works {
            altered = altered && work.altered_in(dir, commit)?;
        }
        if altered {
            return Ok(Landing::CannotTell);
        }
    }
    Ok(Landing::NotThere)
}

/// The first-parent commits of `base` since `fork` that change a path one of `works` changes, or all of
/// them where there are none, oldest first, each with the time it was made.
fn touching(
    dir: &str,
    fork: &str,
    base: &str,
    works: &[Work],
) -> Result<Vec<(Option<u64>, String)>, Error> {
    let paths: std::collections::HashSet<&String> =
        works.iter().flat_map(|work| &work.paths).collect();
    let paths: Vec<String> = paths.into_iter().map(|path| top_pathspec(path)).collect();
    let since = format!("{fork}..{base}");
    let mut args = vec!["rev-list", "--timestamp", "--first-parent", "--reverse"];
    args.extend([&since, "--"]);
    args.extend(paths.iter().map(String::as_str));
    let commits = git(dir, &args)?;
    let commits = commits.lines().map(dated);
    Ok(commits.map(|(at, id)| (at, id.to_string())).collect())
}

/// The paths at which git's merge of the first of `works` that `commit` lacks would change it, or none
/// where `commit` holds them all.
fn lacking(
    dir: &str,
    commit: &str,
    works: &[Work],
) -> Result<Option<std::collections::HashSet<String>>, Error> {
    for work in works {
        if let Some(merge) = merged_over(dir, work.over, work.to, commit, Conflicts::Kept)? {
            return Ok(Some(merge.paths));
        }
    }
    Ok(None)
}

/// Which of `commits` ([`touching`]) first held all of `works`, and which were asked before it.
fn first_holding(
    dir: &str,
    commits: &[(Option<u64>, String)],
    works: &[Work],
) -> Result<(Option<usize>, Vec<usize>), Error> {
    let (mut seen, mut left) = (works[0].from, works[0].paths.clone());
    let mut asked = Vec::new();
    for (at, (_, commit)) in commits.iter().enumerate() {
        if left.is_subset(&changed_between(dir, seen, commit)?) {
            match lacking(dir, commit, works)? {
                None => return Ok((Some(at), asked)),
                Some(found) => (seen, left) = (commit, found),
            }
            asked.push(at);
        }
    }
    Ok((None, asked))
}

/// The first of `commits` ([`touching`]) made as late as commit `start`, their number where none was.
fn first_as_late_as(
    dir: &str,
    commits: &[(Option<u64>, String)],
    start: &str,
) -> Result<usize, Error> {
    let started = git(dir, &["rev-list", "--timestamp", "--max-count=1", start])?;
    let made = commits.iter().position(|at| at.0 >= dated(&started).0);
    Ok(made.unwrap_or(commits.len()))
}

/// For each of `pieces`, those of one run, the commit of `base`'s own first-parent line that brought its
/// work, in the repository at `dir` (spec 221), whatever `base` did to that since, or none where git
/// shows no such commit. Any read git cannot answer is an error in git's words.
///
/// It is the first of these on that line:
///
/// - the one that took the item in as the piece left it: a squash, at which git's merges of the piece and
///   of the whole item change nothing ([`taken_by`]), or the first whose history holds the piece's
///   commit - a merge commit, that very commit where a fast-forward put it on the line, or the landing
///   of another piece, which merged it;
/// - the one that took the item in so as another piece left it, whose history holds this one: git does
///   not show a piece whose lines a later one rewrote, and what became of them came with the later;
/// - the one that took the piece's own change alone, and not what it was made on, as the piece left it or
///   as later ones rewrote it ([`taken_alone`]), asked only where what it was made on is known.
pub fn places(dir: &str, pieces: &[PieceWork], base: &str) -> Result<Vec<Option<String>>, Error> {
    // For each piece, the commit that took the item in as it left it, and those that took it alone.
    let mut brought = Vec::new();
    for (at, PieceWork { from, tip }) in pieces.iter().enumerate() {
        let merged = first_descendant(dir, tip, base)?;
        if merged.as_ref() == Some(tip) {
            brought.push((merged, Vec::new()));
            continue;
        }
        // A base that merged the piece may have squashed it before.
        let before = merged.as_ref().map(|merged| format!("{merged}^"));
        let before = before.as_deref().unwrap_or(base);
        let met = |commit: &str| -> Result<Option<String>, Error> {
            Ok(merge_bases(dir, commit, before)?.into_iter().next())
        };
        let made_on = from.clone().unwrap_or_else(|| format!("{tip}^"));
        let (mut whole, mut alone) = (None, Vec::new());
        if let Some(fork) = met(tip)? {
            let item = Work::between(dir, &fork, tip, None)?;
            let works = [Work::between(dir, &made_on, tip, Some(&made_on))?, item];
            whole = match taken_by(dir, &works, &fork, before)? {
                None => taken_unseen(dir, &works, &fork, before)?,
                taken => taken,
            };
        }
        if let (Some(_), Some(met)) = (from, met(&made_on)?) {
            alone = taken_alone(dir, &made_on, tip, &pieces[at + 1..], &met, before)?;
        }
        brought.push((whole.or(merged), alone));
    }
    let mut places = Vec::new();
    for (at, PieceWork { tip, .. }) in pieces.iter().enumerate() {
        let (own, alone) = &brought[at];
        let mut first = own.as_ref();
        let mut others: Vec<&String> = alone.iter().collect();
        for (other, (place, _)) in pieces.iter().zip(&brought) {
            if let Some(place) = place.as_ref().filter(|place| Some(*place) != first) {
                if in_history(dir, tip, &other.tip)? {
                    others.push(place);
                }
            }
        }
        for other in others {
            first = match first {
                Some(first) if in_history(dir, first, other)? => Some(first),
                _ => Some(other),
            };
        }
        places.push(first.cloned());
    }
    Ok(places)
}

/// The commit that brought each piece of the run whose events are `run` whose work stands on its branch
/// ([`landed_pieces`]) to the base at `commit`, in the repository at `repo`, in the order they landed. One
/// git shows no such commit of is left out, and so is one whose own commit that repository lacks.
pub fn brought(repo: &str, run: &[Event], commit: &str) -> Result<Vec<Brought>, Error> {
    let mut held = Vec::new();
    for (unit, work) in landed_pieces(run) {
        if ref_commit(repo, &work.tip)?.is_some() {
            held.push((unit, work));
        }
    }
    let (units, works): (Vec<_>, Vec<_>) = held.into_iter().unzip();
    let places = places(repo, &works, commit)?;
    let by = |(unit, commit): (_, Option<_>)| commit.map(|commit| Brought { unit, commit });
    Ok(units.into_iter().zip(places).filter_map(by).collect())
}

/// WHAT OF EVERY RUN'S WORK IS ON THE MAIN LINE ([`MainLine`]), and what reached one file there
/// ([`FileLine`]), as the repository at this path shows it; an empty path names none, which shows nothing.
pub struct InRepo<'r>(pub &'r str);

impl MainLine for InRepo<'_> {
    /// A base that names an item ([`names_an_item`]) is no main line, so nothing is there.
    fn brought(&self, run: &[Event]) -> Option<Vec<Brought>> {
        let base = current_run_base(run)?;
        if names_an_item(&base) {
            return Some(Vec::new());
        }
        let InRepo(repo) = self;
        if repo.is_empty() {
            return None;
        }
        let commit = ref_commit(repo, &base).ok()??;
        brought(repo, run, &commit).ok()
    }

    fn holds(&self, commit: &str, earlier: &str) -> Option<bool> {
        let InRepo(repo) = self;
        let is_held = || in_history(repo, earlier, commit).ok();
        (!repo.is_empty()).then(is_held)?
    }

    /// It shows no writer's tree.
    fn renamed(&self, _run: &[Event]) -> Option<Vec<Renames>> {
        None
    }

    fn names(&self, base: &str, path: &str) -> Option<Vec<Named>> {
        let InRepo(repo) = self;
        (!repo.is_empty()).then(|| names(repo, base, path).ok())?
    }

    fn touched(&self, base: &str, since: &str) -> Option<Vec<Touched>> {
        let InRepo(repo) = self;
        (!repo.is_empty()).then(|| touched(repo, base, since).ok())??
    }

    fn moved(&self, from: &str, to: &str) -> Option<Vec<(String, String)>> {
        let InRepo(repo) = self;
        (!repo.is_empty()).then(|| diffed(repo, from, to).map(renames).ok())?
    }
}

impl FileLine for InRepo<'_> {
    fn reached(&self, base: &str, since: &str, names: &[Named]) -> Option<Reached> {
        let InRepo(repo) = self;
        (!repo.is_empty()).then(|| reached(repo, base, since, names).ok())??
    }

    fn made(
        &self,
        base: &str,
        since: &str,
        commits: &[String],
        works: &[PieceWork],
    ) -> Option<Vec<Vec<usize>>> {
        let InRepo(repo) = self;
        made(repo, base, since, commits, works).ok()
    }

    fn changed(&self, work: &PieceWork, names: &[Named]) -> Option<bool> {
        let InRepo(repo) = self;
        let changed = changed_between(repo, work.from.as_ref()?, &work.tip).ok()?;
        Some(names.iter().any(|name| changed.contains(&name.path)))
    }

    /// As [`landed_since`] tells it of work git does not show; one it cannot judge may be there.
    fn may_hold(&self, base: &str, work: &PieceWork) -> bool {
        let InRepo(repo) = self;
        let from = work.from.as_deref().unwrap_or(&work.tip);
        !matches!(
            landed_since(repo, from, &work.tip, base),
            Ok(Landing::NotThere)
        )
    }
}

/// The last commit of `base`'s own first-parent line that added the file `path`, or deleted it, as `kind`
/// names it in `--diff-filter`, a rename doing each to one of its two paths; none where none did.
fn last_to(dir: &str, kind: &str, base: &str, path: &str) -> Result<Option<String>, Error> {
    let kind = format!("--diff-filter={kind}");
    let args = [
        "log",
        "--max-count=1",
        "--first-parent",
        "--diff-merges=first-parent",
        "--no-renames",
        "--no-show-signature",
        "--format=%H",
        "--no-patch",
        &kind,
        base,
        "--",
        &top_pathspec(path),
    ];
    let commit = git(dir, &args)?;
    Ok(Some(commit.trim().to_string()).filter(|commit| !commit.is_empty()))
}

/// The files commit `commit` renamed from what its first parent, which it must have, held: each path
/// before and after.
fn renamed_by(dir: &str, commit: &str) -> Result<Vec<(String, String)>, Error> {
    Ok(renames(diffed(dir, &format!("{commit}^"), commit)?))
}

/// The names the file at `path` of `base`, or the last that was there, has had on `base`'s own
/// first-parent line, the latest first, each with the commit that gave it ([`MainLine::names`]), in the
/// repository at `dir`. A file written where another stood that was renamed away is a file of its own, and
/// one written where a deleted one stood is that one again.
fn names(dir: &str, base: &str, path: &str) -> Result<Vec<Named>, Error> {
    let mut names = Vec::new();
    let (mut name, mut at) = (path.to_string(), base.to_string());
    loop {
        let added = last_to(dir, "A", &at, &name)?;
        let before = match &added {
            Some(added) => ref_commit(dir, &format!("{added}^"))?,
            None => None,
        };
        let (Some(added), Some(before)) = (added, before) else {
            break;
        };
        let renamed = renamed_by(dir, &added)?.into_iter();
        if let Some((old, _)) = { renamed }.find(|(_, new)| *new == name) {
            names.push(Named {
                path: std::mem::replace(&mut name, old),
                since: Some(added),
            });
            at = before;
            continue;
        }
        let Some(deleted) = last_to(dir, "D", &before, &name)? else {
            break;
        };
        if renamed_by(dir, &deleted)?
            .iter()
            .any(|(old, _)| *old == name)
        {
            names.push(Named {
                path: name,
                since: Some(added),
            });
            return Ok(names);
        }
        at = format!("{deleted}^");
    }
    names.push(Named {
        path: name,
        since: None,
    });
    Ok(names)
}

/// What each commit of `base`'s own first-parent line after its commit `since` changed, the oldest first
/// ([`MainLine::touched`]), in the repository at `dir`, a merge by what it brought; none where `base` does not
/// hold that commit. Renames are found as [`diffed`] finds them ([`RENAMES_FOUND`]).
fn touched(dir: &str, base: &str, since: &str) -> Result<Option<Vec<Touched>>, Error> {
    if !in_history(dir, since, base)? {
        return Ok(None);
    }
    // What no path begins with, before each commit.
    const MARK: char = '\u{1}';
    let [renames, without_limit] = RENAMES_FOUND;
    let args = [
        "log",
        "--first-parent",
        "--diff-merges=first-parent",
        "--reverse",
        renames,
        without_limit,
        "--name-status",
        "-z",
        "--no-show-signature",
        "--format=%x01%H",
        &format!("{since}..{base}"),
        "--",
    ];
    let told = git(dir, &args)?;
    let step = |told: &str| {
        let (by, files) = told.split_once('\0')?;
        let files = name_status_entries(files.strip_prefix('\n').unwrap_or(files))?;
        Some(Touched {
            by: by.to_string(),
            files: (files.into_iter())
                .map(|(_, was, path)| (was, path))
                .collect(),
        })
    };
    let steps: Option<Vec<Touched>> = told.split(MARK).skip(1).map(step).collect();
    let steps = steps.ok_or_else(|| git_failed(&args, "its answer ends inside an entry"))?;
    Ok(Some(steps))
}

/// What became of the file that had `names` ([`names`]) on `base` after its commit `since`
/// ([`FileLine::reached`]), in the repository at `dir`; none where `base` does not hold that commit.
///
/// It is read off `base`'s first-parent line, so what a branch did and undid before it was merged is no
/// change. Of a merge the commits it brought that changed the file are given, under any name it no longer
/// has there too, as the branch may have known it by; and the merge itself only where it made the change.
fn reached(dir: &str, base: &str, since: &str, names: &[Named]) -> Result<Option<Reached>, Error> {
    if !in_history(dir, since, base)? {
        return Ok(None);
    }
    let not_before = format!("^{since}");
    let list = |args: &[&str], paths: &[String]| -> Result<Vec<String>, Error> {
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        let commits = git(
            dir,
            &[&["rev-list"], args, &[&not_before, "--"], &paths].concat(),
        )?;
        Ok(commits.lines().map(str::to_string).collect())
    };
    let mut commits = Vec::new();
    let mut upto = base.to_string();
    for name in names {
        let path = [top_pathspec(&name.path)];
        let given = name.since.as_ref().map(|given| format!("{given}^"));
        let not_given = given.as_ref().map(|before| format!("^{before}"));
        let mut line = vec!["--first-parent", &upto];
        line.extend(not_given.as_deref());
        let merges = list(&[&["--merges"], &line[..]].concat(), &path)?;
        for commit in list(&line, &path)? {
            if !merges.contains(&commit) {
                commits.push(commit);
                continue;
            }
            let others = names.iter().filter(|other| other.path != name.path);
            let lost = others.filter(|other| !path_in_ref(dir, &commit, &other.path));
            let paths: Vec<String> = ([name].into_iter().chain(lost))
                .map(|name| top_pathspec(&name.path))
                .collect();
            let first = format!("^{commit}^");
            let brought = list(&["--full-history", "--no-merges", &commit, &first], &paths)?;
            if brought.is_empty() {
                let args = [
                    "diff-tree",
                    "-c",
                    "-r",
                    "--name-only",
                    "--no-commit-id",
                    "-z",
                    &commit,
                ];
                let itself = nul_paths(&git(dir, &args)?).contains(&name.path);
                commits.extend(itself.then_some(commit));
            } else {
                commits.extend(brought);
            }
        }
        let Some(before) = given else { break };
        upto = before;
    }
    let mut seen = std::collections::HashSet::new();
    commits.retain(|commit| seen.insert(commit.clone()));
    let is_gone = match names.first() {
        Some(Named { path, .. }) if !path_in_ref(dir, base, path) => {
            last_to(dir, "D", base, path)?.is_some()
        }
        _ => false,
    };
    Ok(Some(Reached { commits, is_gone }))
}

/// How the subject of a commit ends by which rigger takes the landing at `commit` back off a run's branch.
pub fn takes_back(commit: &str) -> String {
    format!("(revert {commit})")
}

/// For each of `commits` of `base` since its commit `since`, in the repository at `dir`, those of `works`, by
/// their places, whose own commit it is or whose landing it takes back ([`takes_back`]). A piece's own
/// commits are its tip and each first parent before it, back to what the commit it was made on holds: the
/// landing of a piece has the piece's own line as its first parent, so what it merged in is not its. Of one
/// it is not known on what it was made, that is its tip alone.
fn made(
    dir: &str,
    base: &str,
    since: &str,
    commits: &[String],
    works: &[PieceWork],
) -> Result<Vec<Vec<usize>>, Error> {
    use std::collections::{HashMap, HashSet};
    let not_before = format!("^{since}");
    let history = git(dir, &["rev-list", "--parents", base, &not_before])?;
    let parents: HashMap<&str, Vec<&str>> = (history.lines())
        .filter_map(|line| {
            let mut ids = line.split(' ');
            Some((ids.next()?, ids.collect()))
        })
        .collect();
    let listed = [
        "log",
        "--no-walk=unsorted",
        "--no-show-signature",
        "--format=%s",
    ];
    let each: Vec<&str> = commits.iter().map(String::as_str).collect();
    let subjects = git(dir, &[&listed[..], &each, &["--"]].concat())?;
    let mut made: Vec<Vec<usize>> = (subjects.lines())
        .map(|subject| {
            let taken_back =
                |(_, work): &(usize, &PieceWork)| subject.ends_with(&takes_back(&work.tip));
            (works.iter().enumerate().filter(taken_back))
                .map(|(at, _)| at)
                .collect()
        })
        .collect();
    for (at, PieceWork { from, tip }) in works.iter().enumerate() {
        let (mut held, mut next) = (HashSet::new(), Vec::from_iter(from.as_deref()));
        while let Some(commit) = next.pop() {
            if let Some(parents) = parents.get(commit).filter(|_| held.insert(commit)) {
                next.extend(parents);
            }
        }
        let mut own = Some(&**tip);
        while let Some((commit, parents)) = own
            .and_then(|own| Some((own, parents.get(own)?)))
            .filter(|(own, _)| !held.contains(own))
        {
            if let Some(its) = commits.iter().position(|of| of == commit) {
                made[its].push(at);
            }
            own = from.as_ref().and(parents.first().copied());
        }
    }
    Ok(made)
}

/// What each step to the tree at `dir` renamed, a writer's of the run whose events are `run`, the latest first
/// ([`MainLine::renamed`]); none where that run recorded no commit it began at. Each step is read from what
/// the one before it left, so a name a file had between two of them only is told too.
fn renamed_in(dir: &str, run: &[Event]) -> Result<Option<Vec<Renames>>, Error> {
    let Some(mut at) = current_run_base_tip(run) else {
        return Ok(None);
    };
    let mut steps = Vec::new();
    if let Some(base) = current_run_base(run) {
        let left = git(dir, &["merge-base", &base, &at])?;
        let files = renames(diffed(dir, left.trim(), &at)?);
        steps.push(Renames { by: None, files });
    }
    for (unit, PieceWork { tip, .. }) in landed_pieces(run) {
        if in_history(dir, &tip, "HEAD")? {
            let files = renames(diffed(dir, &at, &tip)?);
            steps.push(Renames {
                by: Some(unit),
                files,
            });
            at = tip;
        }
    }
    let files = renames(changed_since(dir, &at)?);
    steps.push(Renames { by: None, files });
    steps.reverse();
    Ok(Some(steps))
}

/// [`InRepo`] as a writer's emit asks it: with what was renamed in the writer's tree, the worktree at `tree`,
/// or the checkout at `repo` where that is empty.
pub struct InTree<'r> {
    pub repo: &'r str,
    pub tree: &'r str,
}

impl MainLine for InTree<'_> {
    fn brought(&self, run: &[Event]) -> Option<Vec<Brought>> {
        InRepo(self.repo).brought(run)
    }

    fn holds(&self, commit: &str, earlier: &str) -> Option<bool> {
        InRepo(self.repo).holds(commit, earlier)
    }

    fn names(&self, base: &str, path: &str) -> Option<Vec<Named>> {
        InRepo(self.repo).names(base, path)
    }

    fn touched(&self, base: &str, since: &str) -> Option<Vec<Touched>> {
        InRepo(self.repo).touched(base, since)
    }

    fn moved(&self, from: &str, to: &str) -> Option<Vec<(String, String)>> {
        InRepo(self.repo).moved(from, to)
    }

    fn renamed(&self, run: &[Event]) -> Option<Vec<Renames>> {
        // A writer with no tree of its own works in the run's checkout.
        let dir = if self.tree.is_empty() {
            self.repo
        } else {
            self.tree
        };
        (!dir.is_empty()).then(|| renamed_in(dir, run).ok())??
    }
}

impl FileLine for InTree<'_> {
    fn reached(&self, base: &str, since: &str, names: &[Named]) -> Option<Reached> {
        InRepo(self.repo).reached(base, since, names)
    }

    fn made(
        &self,
        base: &str,
        since: &str,
        commits: &[String],
        works: &[PieceWork],
    ) -> Option<Vec<Vec<usize>>> {
        InRepo(self.repo).made(base, since, commits, works)
    }

    fn changed(&self, work: &PieceWork, names: &[Named]) -> Option<bool> {
        InRepo(self.repo).changed(work, names)
    }

    fn may_hold(&self, base: &str, work: &PieceWork) -> bool {
        InRepo(self.repo).may_hold(base, work)
    }
}

/// The commits of `base`'s first-parent line since commit `met` that took alone what a piece changed
/// between the commits `from` and `tip`: as it left it, and as each of the `later` pieces left it that
/// rewrote some of it, which is that piece's own change and what it left standing of the earlier ones.
fn taken_alone(
    dir: &str,
    from: &str,
    tip: &str,
    later: &[PieceWork],
    met: &str,
    base: &str,
) -> Result<Vec<String>, Error> {
    let alone = |changes: &[Change]| -> Result<Option<String>, Error> {
        let works = (changes.iter()).map(|(from, to)| Work::between(dir, from, to, Some(from)));
        taken_by(dir, &works.collect::<Result<Vec<_>, _>>()?, met, base)
    };
    // The changes that make up the piece's work as it stands.
    let mut changes = vec![(from.to_string(), tip.to_string())];
    let mut taken = Vec::from_iter(alone(&changes)?);
    for PieceWork { from, tip } in later {
        let Some(from) = from else { continue };
        let (mut rewritten, mut standing) = (false, Vec::new());
        for change in changes {
            let before = left_of(dir, &change, from)?;
            let rewrote = match &before {
                Some((from, to)) => {
                    merged_over(dir, Some(from), to, tip, Conflicts::Kept)?.is_some()
                }
                None => false,
            };
            if rewrote {
                standing.extend(left_of(dir, &change, tip)?);
            } else {
                standing.push(change);
            }
            rewritten |= rewrote;
        }
        changes = standing;
        if rewritten {
            // First, as [`taken_by`] asks no commit made before what the first was made on.
            changes.insert(0, (from.clone(), tip.clone()));
            taken.extend(alone(&changes)?);
        }
    }
    Ok(taken)
}

/// What the second of two commits changed since the first.
type Change = (String, String);

/// What stands of a change at commit `at`, or `None` where nothing does: what git takes out of `at` as it
/// undoes the change there, `at`'s side kept where another rewrote it.
fn left_of(dir: &str, (from, to): &Change, at: &str) -> Result<Option<Change>, Error> {
    let Some(undone) = merged_over(dir, Some(to), from, at, Conflicts::ToTheBase)? else {
        return Ok(None);
    };
    Ok(Some((commit_of(dir, &undone.tree)?, at.to_string())))
}

/// The first commit of `base`'s first-parent line that is commit `tip` or holds it in its history, or
/// none where `base`'s does not.
fn first_descendant(dir: &str, tip: &str, base: &str) -> Result<Option<String>, Error> {
    if !in_history(dir, tip, base)? {
        return Ok(None);
    }
    let older = format!("{tip}^@");
    let args = [
        "rev-list",
        "--first-parent",
        "--reverse",
        base,
        "--not",
        &older,
    ];
    let line = git(dir, &args)?;
    let line: Vec<&str> = line.lines().collect();
    Ok(first_with(dir, tip, &line)?.map(|at| line[at].to_string()))
}

/// The commit of `base`'s first-parent line since commit `met` that brought all of `works`, the first of
/// which was made on the commit it is from: the first made as late as that which holds them, or none where
/// `base` held them before, as it does a change that only undoes what it never took.
fn taken_by(dir: &str, works: &[Work], met: &str, base: &str) -> Result<Option<String>, Error> {
    let commits = touching(dir, met, base, works)?;
    let made = first_as_late_as(dir, &commits, works[0].from)?;
    let before = made.checked_sub(1).map_or(met, |at| &commits[at].1);
    if lacking(dir, before, works)?.is_none() {
        return Ok(None);
    }
    let (taken, _) = first_holding(dir, &commits[made..], works)?;
    Ok(taken.map(|at| commits[made + at].1.clone()))
}

/// [`taken_by`] of `works` that `base` holds as it stands, where none of the commits that asks is the one:
/// it was dated before the work, by a clock that runs behind, or changed none of the work's paths, the
/// base having renamed them before.
fn taken_unseen(dir: &str, works: &[Work], met: &str, base: &str) -> Result<Option<String>, Error> {
    if lacking(dir, base, works)?.is_some() || lacking(dir, met, works)?.is_none() {
        return Ok(None);
    }
    let commits = touching(dir, met, base, &[])?;
    let (taken, _) = first_holding(dir, &commits, works)?;
    Ok(taken.map(|at| commits[at].1.clone()))
}

/// What git shows of an item on its base ([`item_on_base`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnBase {
    /// The base's history holds the item's tip, or a commit of it is the item and the base holds
    /// nothing the item took back.
    Landed,
    /// No commit of the base made after the item's tip is the item.
    NoCommitIsIt,
    /// A commit of the base is the item, and the base holds work the item took back.
    TookBack,
    /// A commit of the base is the item, and git cannot tell whether the base holds work the item
    /// took back.
    CannotTell,
}

/// What git shows of the item at commit `tip` on `base` in the repository at `dir` (spec 317), whatever
/// `base` did to its lines since. It is asked of the item and the base alone: no start of a run and
/// no record of a landing.
///
/// The item has landed where `base`'s history holds `tip` ([`in_history`]), or where a commit of
/// `base` made after `tip` is the item ([`is_a_commit_of`]) and `base`, as it stands, holds nothing the
/// item took back. What it took back is read off its own line: the first-parent commits of `tip` back
/// to the first on `base`'s own first-parent line, whether or not `base`'s history holds them, since a
/// base that took an earlier state by a merge commit does. Each is merged into `tip` over that first
/// one, `tip`'s side taken where the two conflict inside a file. Where that gives another tree than
/// `tip`'s, it holds work the item took back, and `base` holds none of it where git's merge of `tip`
/// over that tree, the merge [`Work::altered_in`] begins with, changes nothing there. Where that
/// merge conflicts git cannot tell, unless another commit of the line shows that `base` does hold
/// some. An item whose own line never meets the base's has nothing to be merged over, so git cannot
/// tell of it either. A read or a merge git refuses is an error in git's words.
pub fn item_on_base(dir: &str, tip: &str, base: &str) -> Result<OnBase, Error> {
    if in_history(dir, tip, base)? {
        return Ok(OnBase::Landed);
    }
    let not_the_base = format!("^{base}");
    let line = git(
        dir,
        &[
            "rev-list",
            "--timestamp",
            "--parents",
            "--first-parent",
            "--exclude-first-parent-only",
            tip,
            &not_the_base,
        ],
    )?;
    // Newest first, `tip` itself the first: each commit's time, its id and its first parent's, none
    // of a root.
    let line: Vec<(Option<u64>, &str, Option<&str>)> = line
        .lines()
        .map(|line| {
            let (made, commits) = dated(line);
            let mut commits = commits.split(' ');
            (made, commits.next().unwrap_or_default(), commits.next())
        })
        .collect();
    if !is_a_commit_of(dir, &line, base)? {
        return Ok(OnBase::NoCommitIsIt);
    }
    let Some((.., Some(met))) = line.last() else {
        return Ok(OnBase::CannotTell);
    };
    let mut shown = OnBase::Landed;
    for (_, commit, _) in line.iter().skip(1) {
        let with_it = match merged_over(dir, Some(met), commit, tip, Conflicts::ToTheBase)? {
            Some(merge) if !merge.paths.is_empty() => commit_of(dir, &merge.tree)?,
            _ => continue,
        };
        match merged_over(dir, Some(&with_it), tip, base, Conflicts::Kept)? {
            None => {}
            Some(undoing) if undoing.clean => return Ok(OnBase::TookBack),
            Some(_) => shown = OnBase::CannotTell,
        }
    }
    Ok(shown)
}

/// Whether a first-parent commit of `base`, made after the item whose own `line` this is
/// ([`item_on_base`]) and not in its history, is the item: git's merge of the item into that commit's
/// first parent has no conflict and gives the commit's own tree, which is not that parent's. They
/// are asked oldest first, up to the first that is. One dated in the second of the item's tip, as git
/// keeps no less, is not made after it.
///
/// A merge is made only at a commit that may be the item ([`Moves::hold`]), so what `base` gained
/// elsewhere asks for none. The paths the item changed are those of any commit of its own line, since
/// one changed and put back differs at neither end, and those it changed against what it last took
/// from `base`, since a merge of `base` may leave out a file of the base's.
fn is_a_commit_of(
    dir: &str,
    line: &[(Option<u64>, &str, Option<&str>)],
    base: &str,
) -> Result<bool, Error> {
    let Some((made, tip, _)) = line.first() else {
        return Ok(false);
    };
    let mut paths = std::collections::HashSet::new();
    let nothing = empty_tree(dir);
    for (_, commit, parent) in line {
        paths.extend(changed_between(dir, parent.unwrap_or(&nothing), commit)?);
    }
    for met in merge_bases(dir, tip, base)? {
        paths.extend(changed_between(dir, &met, tip)?);
    }
    let since = format!("{tip}..{base}");
    // For each commit that has a parent, `<seconds> <commit> <tree> <parents>`, then each path it changes
    // against its first parent after that change's letter, every one of them ended by a NUL.
    let log = git(
        dir,
        &[
            "log",
            "-z",
            "--first-parent",
            "--diff-merges=first-parent",
            "--min-parents=1",
            "--reverse",
            "--no-show-signature",
            "--format=%ct %H %T %P",
            "--name-status",
            "--no-renames",
            NO_SUBMODULE_IGNORED,
            "--no-relative",
            &since,
            "--",
        ],
    )?;
    let mut fields = log.split('\0').filter(|field| !field.is_empty()).peekable();
    let mut commits = Vec::new();
    while let Some(commit) = fields.next() {
        let (at, commit) = dated(commit);
        let mut ids = commit.split(' ');
        let mut id = || ids.next().unwrap_or_default();
        let (commit, tree, parent) = (id(), id(), id());
        let mut changes = Vec::new();
        while let Some(change) = fields.next_if(|field| !field.contains(' ')) {
            changes.push((change.trim_start(), fields.next().unwrap_or_default()));
        }
        commits.push((at, commit, tree, parent, changes));
    }
    let parents: Vec<&str> = commits.iter().map(|(_, _, _, parent, _)| *parent).collect();
    let (met, lost) = met_along(dir, tip, &parents)?;
    let mut moves = Moves::default();
    moves.taken_away.extend(lost.iter().map(String::as_str));
    for ((at, commit, tree, parent, changes), met) in commits.into_iter().zip(&met) {
        if at > *made && moves.hold(dir, met, parent, &paths, &changes)? {
            let merge = merged_over(dir, None, tip, &format!("{commit}^"), Conflicts::Kept)?;
            if merge.is_some_and(|merge| merge.clean && merge.tree == tree) {
                return Ok(true);
            }
        }
        for (change, path) in changes {
            match change {
                "A" => drop(moves.added.insert(path)),
                "D" => drop(moves.taken_away.insert(path)),
                _ => {}
            }
        }
    }
    Ok(false)
}

/// Every commit git names as a merge base of `one` and `other`, the one it names alone first: none
/// where their histories share none, and more than one where each had merged an earlier state of the
/// other.
fn merge_bases(dir: &str, one: &str, other: &str) -> Result<Vec<String>, Error> {
    let args = ["merge-base", "--all", one, other];
    let found = finish_git_query(start_git(dir, &args))
        .map_err(|out| git_failed(&args, String::from_utf8_lossy(&out).trim()))?;
    let found = found.unwrap_or_default();
    let found = String::from_utf8_lossy(&found);
    Ok(found.lines().map(str::to_string).collect())
}

/// The merge bases of the item at `tip` and each of `parents`, a base's first-parent line oldest
/// first; and the files of those that the base lacked at the commit by which it took them, as it does
/// one it took by a merge commit that renamed it, which no commit of its own takes out.
///
/// They are the same at each commit from the one by which the base last took a state of the item's on,
/// so git is asked once for each such state, the last first, and not once for each commit.
fn met_along(
    dir: &str,
    tip: &str,
    parents: &[&str],
) -> Result<(Vec<Vec<String>>, std::collections::HashSet<String>), Error> {
    let mut met = vec![Vec::new(); parents.len()];
    let mut lost = std::collections::HashSet::new();
    let mut left = parents.len();
    while let Some(last) = left.checked_sub(1) {
        let states = merge_bases(dir, tip, parents[last])?;
        let mut took = 0;
        for state in &states {
            let first = first_with(dir, state, &parents[..left])?;
            took = took.max(first.unwrap_or_default());
        }
        for state in &states {
            lost.extend(changed_as(dir, "D", state, parents[took])?);
        }
        met[took..left].fill(states);
        left = took;
    }
    Ok((met, lost))
}

/// Where on `line`, a first-parent line oldest first, the first commit stands that is `commit` or holds it
/// in its history.
fn first_with(dir: &str, commit: &str, line: &[&str]) -> Result<Option<usize>, Error> {
    let Some(last) = line.last() else {
        return Ok(None);
    };
    let since = format!("{commit}..{last}");
    let holding = git(dir, &["rev-list", "--ancestry-path", &since])?;
    let holding: std::collections::HashSet<&str> = holding.lines().collect();
    Ok((line.iter()).position(|at| *at == commit || holding.contains(at)))
}

/// What a file or a directory a base renamed is among, over however many commits: the files it added by
/// a commit of its own, and those it took away by one or as it took a state of the item's ([`met_along`]).
#[derive(Default)]
struct Moves<'a> {
    added: std::collections::HashSet<&'a str>,
    taken_away: std::collections::HashSet<&'a str>,
}

impl<'a> Moves<'a> {
    /// Whether git's merge of the item into the base's commit `parent`, whose merge bases are `met`, may
    /// make `changes`, those of the commit made on it as letter and path, where the item changed `paths`.
    ///
    /// It never changes a file the base held all along and the item left as it was. Else it may where
    /// the commit changes a path of the item's, and where each path it changes may be one of the
    /// item's under a new name: git's merge puts a change of the item's to a file the base renamed at
    /// that file's new name, which the base added, and a file the item added in a directory the base
    /// renamed in that directory's new place, so the commit adds one named alike. Git is then asked
    /// whether the base renamed any, as its merge tells it: by what the base holds at `parent` against
    /// each merge base, and of those files and directories alone. A commit that only moves files the base
    /// added into a directory the item renamed changes no path of the item's, so it is none of these.
    fn hold(
        &self,
        dir: &str,
        met: &[String],
        parent: &str,
        paths: &std::collections::HashSet<String>,
        changes: &[(&str, &str)],
    ) -> Result<bool, Error> {
        let left_alone = |(change, path): &(&str, &str)| {
            *change != "A" && !paths.contains(*path) && !self.added.contains(path)
        };
        if changes.iter().any(left_alone) {
            return Ok(false);
        }
        if changes.iter().any(|(_, path)| paths.contains(*path)) {
            return Ok(true);
        }
        let gone = |path: &&&str| paths.contains(**path);
        let gone: Vec<&str> = self.taken_away.iter().filter(gone).copied().collect();
        // The files and directories git is asked of.
        let mut asked = std::collections::HashSet::new();
        for (change, path) in changes {
            let moved: Vec<&str> = match *change {
                "A" => {
                    let moved = paths
                        .iter()
                        .filter_map(|own| self.directory_moved(own, path));
                    moved.flatten().collect()
                }
                "D" => Vec::new(),
                _ if gone.is_empty() => Vec::new(),
                _ => [&gone[..], &[path]].concat(),
            };
            if moved.is_empty() {
                return Ok(false);
            }
            asked.extend(moved);
        }
        if asked.is_empty() {
            return Ok(false);
        }
        let asked: Vec<String> = asked.into_iter().map(top_pathspec).collect();
        for met in met {
            let mut args = vec!["diff-tree", "-r"];
            args.extend(RENAMES_FOUND);
            args.extend(["--diff-filter=R", "--name-only"]);
            args.extend([NO_SUBMODULE_IGNORED, met, parent, "--"]);
            args.extend(asked.iter().map(String::as_str));
            if !git(dir, &args)?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The directory the item's file `own` lies in and the one `path` does, each cut back to where the
    /// two paths part from one tail, the top of the tree being empty: where the two files have one name,
    /// and the base took a file out of the first and added one to the second.
    fn directory_moved<'p>(&self, own: &'p str, path: &'p str) -> Option<[&'p str; 2]> {
        let (own, path) = (std::path::Path::new(own), std::path::Path::new(path));
        let tails = own.components().rev().zip(path.components().rev());
        let tail = tails.take_while(|(one, other)| one == other).count();
        let (from, to) = (own.ancestors().nth(tail)?, path.ancestors().nth(tail)?);
        let holds = |files: &std::collections::HashSet<&str>, at| {
            files
                .iter()
                .any(|f| std::path::Path::new(f).starts_with(at))
        };
        let moved = tail > 0 && holds(&self.taken_away, from) && holds(&self.added, to);
        moved.then_some([from.to_str()?, to.to_str()?])
    }
}

/// A line of `git rev-list --timestamp`: a commit's committer time, `None` where that is no number of
/// seconds since 1970, and its id.
fn dated(line: &str) -> (Option<u64>, &str) {
    let (seconds, commit) = line.split_once(' ').unwrap_or_default();
    (seconds.parse().ok(), commit)
}

/// Git's id for the empty tree in SHA-1, its default object format: what [`empty_tree`] answers
/// when git cannot.
pub const SHA1_EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

/// The arguments of git's query for the empty tree's id in a repository's own object format,
/// asked with no input.
pub(crate) const EMPTY_TREE_QUERY: [&str; 4] = ["hash-object", "-t", "tree", "--stdin"];

/// The empty tree's id in the repository at `dir`, in its object format: the base a diff reads
/// every line of a commit from. SHA-1's ([`SHA1_EMPTY_TREE`]) when git cannot answer.
pub fn empty_tree(dir: &str) -> String {
    git(dir, &EMPTY_TREE_QUERY)
        .map(|id| id.trim().to_string())
        .ok()
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| SHA1_EMPTY_TREE.to_string())
}

/// Which of a git run's streams its answer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOutput {
    /// Standard output on success; standard error on failure.
    Stdout,
    /// Standard output on success; standard output followed by standard error on failure.
    StdoutOrBoth,
    /// Standard output followed by standard error, on success and on failure.
    StdoutAndStderr,
}

/// The one runner of `git <args>` in `dir`: `Ok` when git succeeds, `Err` when it fails or
/// cannot start, each holding the bytes `output` names (a start failure holds its message).
pub fn git_output(
    dir: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
    output: GitOutput,
) -> Result<Vec<u8>, Vec<u8>> {
    finish_git(start_git(dir, args), output)
}

/// `git <args>` in `dir`, started as [`start_command`] starts it.
pub fn start_git(
    dir: impl AsRef<std::ffi::OsStr>,
    args: &[&str],
) -> std::io::Result<std::process::Child> {
    start_command(crate::subprocess::git_in(dir)?, args)
}

/// `git`, a git command, run with `args`, no input and its output streams piped, so several can
/// run at once before [`finish_git`] waits for each.
pub fn start_command(
    mut git: std::process::Command,
    args: &[&str],
) -> std::io::Result<std::process::Child> {
    git.args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
}

/// The answer of a git run [`start_git`] started, as [`git_output`] gives it.
pub fn finish_git(
    started: std::io::Result<std::process::Child>,
    output: GitOutput,
) -> Result<Vec<u8>, Vec<u8>> {
    finish_git_with_status(started, output).map_err(|(_, answer)| answer)
}

/// [`finish_git`]'s answer, a failure also holding git's exit status: `None` when git could not
/// start or a signal ended it.
fn finish_git_with_status(
    started: std::io::Result<std::process::Child>,
    output: GitOutput,
) -> Result<Vec<u8>, (Option<i32>, Vec<u8>)> {
    let out = waited(started).map_err(|start| (None, start))?;
    let answer = match (output, out.status.success()) {
        (GitOutput::Stdout | GitOutput::StdoutOrBoth, true) => out.stdout,
        (GitOutput::Stdout, false) => out.stderr,
        (GitOutput::StdoutOrBoth, false) => [out.stdout, out.stderr].concat(),
        (GitOutput::StdoutAndStderr, _) => [out.stdout, out.stderr].concat(),
    };
    if out.status.success() {
        Ok(answer)
    } else {
        Err((out.status.code(), answer))
    }
}

/// The answer of a git query [`start_git`] started that answers a quiet no by exiting 1, as
/// `rev-parse --verify -q` and `symbolic-ref -q` do: standard output when git answers, none for
/// that no, and standard error (the exit status when git said nothing) when git fails any other
/// way or ends by a signal; a start failure holds its message.
pub fn finish_git_query(
    started: std::io::Result<std::process::Child>,
) -> Result<Option<Vec<u8>>, Vec<u8>> {
    finish_git_answer(started).map(|(yes, answer)| yes.then_some(answer))
}

/// [`finish_git_query`]'s answer with what git wrote beside a no: whether git exited 0, and its
/// standard output.
fn finish_git_answer(
    started: std::io::Result<std::process::Child>,
) -> Result<(bool, Vec<u8>), Vec<u8>> {
    let out = waited(started)?;
    match out.status.code() {
        Some(code @ (0 | 1)) => Ok((code == 0, out.stdout)),
        _ if out.stderr.is_empty() => Err(out.status.to_string().into_bytes()),
        _ => Err(out.stderr),
    }
}

/// The output of the git run `started` began, once it ends; a start or wait failure holds its
/// message.
fn waited(started: std::io::Result<std::process::Child>) -> Result<std::process::Output, Vec<u8>> {
    started
        .and_then(std::process::Child::wait_with_output)
        .map_err(|e| e.to_string().into_bytes())
}

/// `git <args>` in `dir`, answering standard output and standard error together as text.
pub fn run_git(dir: &str, args: &[&str]) -> Result<String, String> {
    run_git_with_status(dir, args).map_err(|(_, out)| out)
}

/// [`run_git`]'s answer, a failure also holding git's exit status ([`finish_git_with_status`]).
fn run_git_with_status(dir: &str, args: &[&str]) -> Result<String, (Option<i32>, String)> {
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
    finish_git_with_status(start_git(dir, args), GitOutput::StdoutAndStderr)
        .map(text)
        .map_err(|(status, out)| (status, text(out)))
}

/// A content step's failure ([`StepError`]): `message`, the step's words for the git run that
/// failed with exit `status` ([`run_git_with_status`]). Git ran and refused the step when it
/// exited 1 to 127 - a hook's refusal, a merge refused over local changes or untracked files; it
/// did not answer when it could not start or a signal ended it (no status) or when it died
/// (128 and above, git's own fatal exit: a lock, a corrupt object, a missing identity). A refusal
/// git reports by dying, a merge or a commit over unmerged paths, never reaches here: the commit
/// stages every path before it runs, and the merge reads unmerged paths before it reports a
/// failure, taking them down the conflict route.
fn content_failure(status: Option<i32>, message: String) -> StepError {
    match status {
        Some(1..=127) => StepError::Refused(message),
        _ => StepError::Unanswered(Error(message)),
    }
}

/// Resolve the run's scratch root - where transient worktrees live. Precedence:
/// `env_override` (the `RIGGER_TMPDIR` environment variable, machine-local placement) >
/// `configured` (`defaults.workdir` from workflow.yml, versioned placement) > the
/// cache-home default (spec 89, criterion 2 - see [`cache_scratch_root_from`]). A leading
/// `~/` expands to the home directory ([`rigger_process::home_dir`]), and an override or
/// configured root that is still relative resolves against `repo`. NEVER the OS temp dir:
/// worktrees carry multi-gigabyte build dirs, and on the common small-root/large-home
/// partition layout the OS disk is the one that cannot absorb them (design-intent Gap 14). The
/// resolved dir is created if absent.
pub fn scratch_root(repo: &str, configured: &str, env_override: Option<&str>) -> String {
    scratch_root_with(
        repo,
        configured,
        env_override,
        std::env::var_os(crate::driver::replay::CACHE_HOME_ENV),
        rigger_process::home_dir(),
    )
}

/// [`scratch_root`] with the caller's own `XDG_CACHE_HOME` value and home directory as plain
/// arguments (the shape [`cache_scratch_root_from`] already has), so a unit test drives the whole
/// create-and-sweep path against a throwaway cache home without touching the process
/// environment.
///
/// Creating a root on the cache-home DEFAULT rung also reclaims every sibling root whose
/// repo no longer exists ([`sweep_orphan_scratch_roots`]). The cache-home directory is the
/// one place rigger names for itself, so rigger owns its lifecycle: a root keyed on a repo
/// that is gone - a test fixture's tempdir, a checkout the operator deleted - has no owner
/// left to reclaim it, and without this sweep such roots only ever accumulate (105k of them,
/// about 1 GB, gathered under one operator's `~/.cache/rigger` in three days of self-hosted runs
/// before a shell glob over that directory exhausted the machine's memory). A configured
/// (`defaults.workdir`) or env-overridden (`RIGGER_TMPDIR`) root is the operator's own
/// directory and is never swept.
pub fn scratch_root_with(
    repo: &str,
    configured: &str,
    env_override: Option<&str>,
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> String {
    let expanded =
        scratch_root_path_with(repo, configured, env_override, xdg.clone(), home.clone());
    let _ = std::fs::create_dir_all(&expanded);
    let on_default_rung = cache_scratch_root_from(repo, xdg, home)
        .is_some_and(|default| default == std::path::Path::new(&expanded));
    if on_default_rung {
        if let Some(cache_dir) = std::path::Path::new(&expanded).parent() {
            sweep_orphan_scratch_roots(cache_dir);
        }
    }
    expanded
}

/// Reclaim every entry of `cache_dir` (the `<cache-home>/rigger` directory) that is a
/// scratch root keyed on a repo which no longer exists: an entry whose name decodes
/// ([`crate::liveness::decode_marker_filename`]) to an ABSOLUTE path that is absent from
/// the filesystem. Everything else is left alone - a root whose repo is present (live or
/// merely idle), a name that is not an encoded path at all (`test-tmp`, an operator's own
/// file), a name that decodes to a relative path, and any non-directory. Each root is
/// reaped before it is removed ([`crate::reap::reap_processes_rooted_under`], authorized
/// by `cache_dir` itself - spec 79, criterion 1): a build a dead spawn left running in an
/// orphan's cache must not outlive the directory. Returns the number of roots removed; a
/// missing or unreadable `cache_dir` reclaims nothing. Best-effort and idempotent: a root
/// another sweep removed concurrently is simply not counted.
pub fn sweep_orphan_scratch_roots(cache_dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut reclaimed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(repo) = crate::liveness::decode_marker_filename(name) else {
            continue;
        };
        let repo = std::path::Path::new(&repo);
        if !repo.is_absolute() || repo.exists() {
            continue;
        }
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let root = entry.path();
        crate::reap::reap_processes_rooted_under(&root, cache_dir);
        if std::fs::remove_dir_all(&root).is_ok() {
            reclaimed += 1;
        }
    }
    reclaimed
}

/// Resolve the scratch root PATH by the SAME precedence as [`scratch_root`] but WITHOUT
/// the create-if-absent side effect - the read-only half. `rigger validate`'s residue
/// scan (spec 06) needs the path to READ leftover worktrees/caches under it and must stay
/// read-only, so it resolves here and never conjures a scratch root on a project that
/// never ran. [`scratch_root`] is this plus a `create_dir_all`, keeping ONE resolver.
///
/// The DEFAULT rung (spec 89, criterion 2: SCRATCH IS OUTSIDE THE STORE TREE) is
/// [`cache_scratch_root_from`] - `<cache-home>/rigger/<encoded repo>` - NEVER
/// `<repo>/.rigger/tmp`: a spawn's own scratch, worktrees, and shared build cache nested
/// INSIDE the live store tree would let a `tempfile::tempdir()` created under a spawn's own
/// `TMPDIR` (or the `rigger_scratch` tool's container) walk up into the REAL repo's
/// `.rigger/events.db` - either binding a store it should not have, or (spec 89 Problem 4)
/// having a running spec's live unit worktrees swept as a stray fixture's. A repo-less
/// caller or a homeless environment (neither `XDG_CACHE_HOME` nor a home directory known) has
/// nothing to key a cache path on and keeps the OLD repo-nested degrade - the one case this
/// criterion leaves alone, since a real spawn (this criterion's actual subject) always has
/// both a real repo and a real machine home directory.
pub fn scratch_root_path(repo: &str, configured: &str, env_override: Option<&str>) -> String {
    scratch_root_path_with(
        repo,
        configured,
        env_override,
        std::env::var_os(crate::driver::replay::CACHE_HOME_ENV),
        rigger_process::home_dir(),
    )
}

/// The directory under the repository's `.rigger/` that holds the scratch root when there is no
/// cache home to key it on ([`scratch_root_path`]'s homeless degrade): `<repo>/.rigger/tmp`.
pub const REPOSITORY_SCRATCH_SUBDIR: &str = "tmp";

/// [`scratch_root_path`] with the caller's own `XDG_CACHE_HOME` value and home directory as
/// plain arguments - the pure resolver both [`scratch_root_path`] and [`scratch_root_with`]
/// share.
pub fn scratch_root_path_with(
    repo: &str,
    configured: &str,
    env_override: Option<&str>,
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> String {
    let operator_chosen = match env_override {
        Some(v) if !v.trim().is_empty() => Some(v.trim()),
        _ if !configured.trim().is_empty() => Some(configured.trim()),
        _ => None,
    };
    match operator_chosen {
        // A root the operator chose that is still relative after its `~/` expansion resolves
        // against the repository, never against whatever directory the caller runs from, so a
        // `rigger run` at the repo root and a `rigger reset` in a subdirectory read one root.
        // `Path::join` keeps an absolute root as given, and an empty repo leaves a relative one
        // as given.
        Some(root) => std::path::Path::new(repo)
            .join(expand_home(root.to_string(), home.as_deref()))
            .to_string_lossy()
            .into_owned(),
        // An `XDG_CACHE_HOME` it takes is absolute (`rigger_process::home::xdg_dir`) and the
        // home is what a `~/` would name, so this rung has no `~/` to expand.
        None => cache_scratch_root_from(repo, xdg, home)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| {
                format!(
                    "{}/{RIGGER_DIR}/{REPOSITORY_SCRATCH_SUBDIR}",
                    if repo.is_empty() { "." } else { repo }
                )
            }),
    }
}

/// `path` with a leading `~/` expanded to `home` (the caller's home directory), or as given when
/// it has none or `home` is absent or not UTF-8.
fn expand_home(path: String, home: Option<&std::ffi::OsStr>) -> String {
    match (
        path.strip_prefix("~/"),
        home.and_then(std::ffi::OsStr::to_str),
    ) {
        (Some(rest), Some(home)) => format!("{home}/{rest}"),
        _ => path,
    }
}

/// The cache-home scratch root for `repo` (spec 89, criterion 2): `<cache-home>/rigger/
/// <encoded repo>`. `xdg`/`home` are the caller's own `XDG_CACHE_HOME` value and home directory,
/// taken as plain arguments rather than read from `std::env` internally - mirroring
/// [`crate::driver::replay::cache_home_from`]'s own shape - so this stays a PURE function a
/// unit test drives directly with explicit values, never by mutating (and so racing
/// concurrently-running tests over) the real process environment.
///
/// Reuses TWO existing single authorities rather than inventing a THIRD, narrower identity
/// scheme: [`crate::driver::replay::cache_home_from`] (the exact XDG-then-`<home>/.cache`
/// resolution spec 77 already established for the agent scratch root) supplies the
/// cache home, and [`crate::liveness::marker_filename`] (spec 77's own injective,
/// filesystem-safe byte-hex encoding, already the run-id/spawn-id authority
/// [`crate::driver::replay::spawn_scratch_path`] relies on) turns the repo's path into a
/// directory component - so two repos, however similar their basenames, can never alias
/// onto the same cache directory. Deliberately NOT `main.rs`'s `project_identity_at`
/// machinery (the tracked `.rigger/project.id` file, git-remote hashing, a random
/// fallback): that identity serves a DIFFERENT, durable concern - surviving a repo
/// rename/clone/machine-move for the EVENT HISTORY spec 09 owns - where scratch is the
/// opposite, an inherently machine-local, freely-reapable concern keyed on nothing more
/// than "which checkout on THIS machine right now."
///
/// `None` when `repo` is empty (nothing to key the cache path on) or the environment is
/// homeless (neither `xdg` nor `home` set) - [`scratch_root_path`] degrades to the
/// pre-relocation repo-nested default in either case.
pub fn cache_scratch_root_from(
    repo: &str,
    xdg: Option<std::ffi::OsString>,
    home: Option<std::ffi::OsString>,
) -> Option<std::path::PathBuf> {
    if repo.is_empty() {
        return None;
    }
    let cache_home = crate::driver::replay::cache_home_from(xdg, home)?;
    let encoded = crate::liveness::marker_filename(repo)?;
    Some(cache_home.join("rigger").join(encoded))
}

/// The variable that names the run's scratch root, the override [`scratch_root`] puts first.
pub const SCRATCH_ROOT_ENV: &str = "RIGGER_TMPDIR";

/// [`scratch_root`] with the `RIGGER_TMPDIR` environment variable as the override.
pub fn scratch_root_from_env(repo: &str, configured: &str) -> String {
    let env = std::env::var(SCRATCH_ROOT_ENV).ok();
    scratch_root(repo, configured, env.as_deref())
}

/// [`scratch_root_path`] with the `RIGGER_TMPDIR` environment variable as the override -
/// the read-only resolver `rigger validate` uses to locate (never create) the scratch root.
pub fn scratch_root_path_from_env(repo: &str, configured: &str) -> String {
    let env = std::env::var(SCRATCH_ROOT_ENV).ok();
    scratch_root_path(repo, configured, env.as_deref())
}

#[cfg(test)]
mod blob_batch_tests {
    //! Tests for [`BlobBatch`]: the one `git cat-file --batch` process blobs are read from.

    use super::{BlobBatch, Error};
    use crate::test_support::{
        git_hash_object, git_init_quiet, git_ok_with_identity, git_out, loose_object,
        temp_git_project_with_commit, write_file,
    };
    use rigger_process::os_process;
    use std::path::Path;

    /// The batch process over the repository holding `root`, run as the plain git there.
    fn started(root: &Path) -> Result<Option<BlobBatch>, Error> {
        BlobBatch::start(root, crate::subprocess::git_in(root).unwrap())
    }

    /// What `batch` answers for `id`: the bytes, none, or the error's text.
    pub(super) fn asked(batch: &mut BlobBatch, id: &str) -> Result<Option<Vec<u8>>, String> {
        batch.blob(id).map_err(|e| e.0)
    }

    /// One process answers every object asked of it, in any order and more than once: a blob's
    /// exact bytes - empty, binary, ending without a newline - and none for an id the
    /// repository does not hold, with the answers after a miss still each their own object's.
    #[test]
    fn one_process_answers_each_blob_it_holds_and_none_for_one_it_does_not() {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_file(&root.join("a.txt"), b"first line\nsecond line");
        let text = git_hash_object(root, "a.txt", true);
        write_file(&root.join("b.bin"), &[0, 159, 146, 150, b'\n', b'\n', 255]);
        let binary = git_hash_object(root, "b.bin", true);
        write_file(&root.join("empty"), b"");
        let empty = git_hash_object(root, "empty", true);
        let absent = "1111111111111111111111111111111111111111";

        let mut batch = started(root)
            .unwrap()
            .expect("a repository starts the batch process");
        assert_eq!(
            asked(&mut batch, &text),
            Ok(Some(b"first line\nsecond line".to_vec()))
        );
        assert_eq!(asked(&mut batch, absent), Ok(None));
        assert_eq!(
            asked(&mut batch, &binary),
            Ok(Some(vec![0, 159, 146, 150, b'\n', b'\n', 255]))
        );
        assert_eq!(asked(&mut batch, &empty), Ok(Some(Vec::new())));
        assert_eq!(
            asked(&mut batch, &text),
            Ok(Some(b"first line\nsecond line".to_vec()))
        );
    }

    /// An id that is not all hexadecimal digits is never written to the process - one holding a
    /// space, a ref name, one holding a line break that would read as two requests - and answers
    /// not held; the empty id passes that check, is written, and git answers it missing, so it
    /// answers not held too. After each, the next answer is still its own object's. An object that is not a blob is read
    /// whole like any other, so the answer after it is aligned too.
    #[test]
    fn an_id_that_is_not_hexadecimal_is_not_held_and_never_shifts_the_answers_after_it() {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_file(&root.join("a.txt"), b"the body\n");
        let text = git_hash_object(root, "a.txt", true);
        git_ok_with_identity(root, &["add", "a.txt"]);
        git_ok_with_identity(root, &["commit", "-q", "-m", "one"]);
        let tree = git_out(root, &["rev-parse", "HEAD^{tree}"]);
        let tree_bytes = crate::subprocess::git_in(root)
            .unwrap()
            .args(["cat-file", "tree", &tree])
            .output()
            .unwrap()
            .stdout;

        let mut batch = started(root).unwrap().unwrap();
        for id in [
            "",
            "zz zz",
            "HEAD",
            &format!("{text}\n{text}"),
            &format!("{text} "),
        ] {
            assert_eq!(asked(&mut batch, id), Ok(None), "the id {id:?}");
            assert_eq!(
                asked(&mut batch, &text),
                Ok(Some(b"the body\n".to_vec())),
                "the answer after the id {id:?}"
            );
        }
        assert_ne!(tree_bytes, Vec::<u8>::new());
        assert_eq!(asked(&mut batch, &tree), Ok(Some(tree_bytes)));
        assert_eq!(asked(&mut batch, &text), Ok(Some(b"the body\n".to_vec())));
    }

    /// Outside a repository there is no object database to ask: no batch process is started.
    /// Once the same directory is a repository one is, and it answers.
    #[test]
    fn outside_a_repository_no_batch_process_starts() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(matches!(started(root), Ok(None)));

        git_init_quiet(root);
        write_file(
            &root.join("a.txt"),
            b"held once the directory is a repository\n",
        );
        let id = git_hash_object(root, "a.txt", true);
        let mut batch = started(root)
            .unwrap()
            .expect("a repository starts a batch process");
        assert_eq!(
            asked(&mut batch, &id),
            Ok(Some(b"held once the directory is a repository\n".to_vec()))
        );
    }

    /// A loose object whose body is truncated kills the process mid-answer: the read fails
    /// naming the object and its remedy, and so does every read after it. An object asked before
    /// it was answered whole.
    #[test]
    fn a_truncated_loose_object_fails_the_read_naming_the_object_and_its_remedy() {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_file(&root.join("a.txt"), b"an object git holds whole\n");
        let whole = git_hash_object(root, "a.txt", true);
        write_file(&root.join("b.txt"), b"an object whose body is cut short\n");
        let cut = git_hash_object(root, "b.txt", true);
        let object = loose_object(root, &cut);
        let bytes = std::fs::read(&object).unwrap();
        std::fs::write(&object, &bytes[..bytes.len() - 6]).unwrap();

        let mut batch = started(root).unwrap().unwrap();
        assert_eq!(
            asked(&mut batch, &whole),
            Ok(Some(b"an object git holds whole\n".to_vec()))
        );
        for id in [&cut, &whole] {
            assert_eq!(
                asked(&mut batch, id),
                Err(format!(
                    "git cat-file --batch stopped while answering object {id}: restore the object \
                     or remove it, after which git answers it missing and its entry resolves from \
                     the tree"
                ))
            );
        }
    }

    /// A loose object whose header is corrupt is one git answers `missing` for: it is not held,
    /// and the process goes on answering.
    #[test]
    fn a_loose_object_with_a_corrupt_header_is_not_held_and_the_process_goes_on() {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_file(&root.join("a.txt"), b"an object git holds whole\n");
        let whole = git_hash_object(root, "a.txt", true);
        write_file(&root.join("b.txt"), b"an object whose header is garbage\n");
        let corrupt = git_hash_object(root, "b.txt", true);
        std::fs::write(loose_object(root, &corrupt), b"garbage").unwrap();

        let mut batch = started(root).unwrap().unwrap();
        assert_eq!(asked(&mut batch, &corrupt), Ok(None));
        assert_eq!(
            asked(&mut batch, &whole),
            Ok(Some(b"an object git holds whole\n".to_vec()))
        );
    }

    /// The ids of the live processes whose command line names `dir`.
    fn processes_naming(dir: &Path) -> Vec<u32> {
        let needle = dir.to_str().unwrap();
        os_process::pids()
            .into_iter()
            .filter(|&pid| os_process::command(pid).contains(needle))
            .collect()
    }

    /// The batch is one process for as long as it is held, and dropping it ends that process by
    /// closing its input and waits for it: nothing of it is left, not even an unreaped child.
    #[test]
    fn dropping_the_batch_ends_its_process_and_reaps_it() {
        let dir = temp_git_project_with_commit();
        let root = dir.path();
        write_file(&root.join("a.txt"), b"the body\n");
        let text = git_hash_object(root, "a.txt", true);

        let mut batch = started(root).unwrap().unwrap();
        assert_eq!(asked(&mut batch, &text), Ok(Some(b"the body\n".to_vec())));
        let running = processes_naming(root);
        assert_eq!(running.len(), 1, "one batch process: {running:?}");
        assert_eq!(asked(&mut batch, &text), Ok(Some(b"the body\n".to_vec())));
        assert_eq!(processes_naming(root), running, "still the one process");

        drop(batch);
        assert!(
            !os_process::pids().contains(&running[0]),
            "the process is gone and reaped once the batch is dropped"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstore::Event;
    use crate::liveness::marker_filename;
    use crate::spawn::SpawnEvent;
    use crate::test_support::assert_concurrent_creates_succeed;
    use crate::test_support::assert_teardown_reaps_what_is_rooted_inside;
    use crate::test_support::commit_at_fixed_date;
    use crate::test_support::git_commit_all;
    use crate::test_support::git_ok_at;
    use crate::test_support::run_log;
    use crate::test_support::sleeper_in;
    use crate::test_support::trimmed_stdout;
    use crate::test_support::wait_until;
    use crate::test_support::OwnedChild;

    #[test]
    fn a_content_step_is_a_refusal_only_when_git_ran_and_exited_below_128() {
        // (git's exit status, whether the failure is a refusal)
        let rows: [(Option<i32>, bool); 7] = [
            (Some(1), true),    // a hook's refusal, a content conflict, an error git returns
            (Some(2), true),    // a merge refused over local changes or untracked files
            (Some(127), true),  // the top of the range git returns errors in
            (Some(128), false), // git died: a lock, a corrupt object, a missing identity
            (Some(129), false), // a shell's signal status
            (Some(-1), false),  // no status git gives
            (None, false),      // git could not start, or a signal ended it
        ];
        for (status, refused) in rows {
            match content_failure(status, "the step's words".into()) {
                StepError::Refused(m) => {
                    assert!(refused, "{status:?} must be git not answering");
                    assert_eq!(m, "the step's words");
                }
                StepError::Unanswered(Error(m)) => {
                    assert!(!refused, "{status:?} must be a refusal");
                    assert_eq!(m, "the step's words");
                }
            }
        }
    }

    /// A STEP FAILING AGAIN READS THE SAME FIRST LINE: a failed git or filesystem step's error
    /// names the step on its first line and what git or the OS answered that time on the lines
    /// below. So the same step failing again, however git's or the OS's words differ, is the same
    /// fault to a hold ([`crate::run::RunHeld::same_fault`]), and another step's failure is
    /// another fault.
    #[test]
    fn a_step_failing_again_reads_the_same_first_line() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        let gone = elsewhere.path().join("gone");
        let gone = gone.to_str().unwrap();
        let merge = |branch: &str| git(p, &["merge", "--ff-only", branch]).unwrap_err();
        let unread = |path: &str, kind: std::io::ErrorKind, words: &str| {
            metadata_at(path, Err(std::io::Error::new(kind, words))).unwrap_err()
        };
        // `side` names no branch, then one the checked-out branch cannot fast-forward to.
        let unknown = merge("side");
        for args in [
            &["checkout", "-q", "-b", "side"][..],
            &["commit", "--allow-empty", "-q", "-m", "side"],
            &["checkout", "-q", "-"],
            &["commit", "--allow-empty", "-q", "-m", "ahead"],
        ] {
            run_git(p, args).unwrap();
        }
        let diverged = merge("side");
        let denied = std::io::ErrorKind::PermissionDenied;
        let other = std::io::ErrorKind::Other;
        // Each row: the step, its first failure, its next, and whether the two are the same step.
        let rows: Vec<(&str, Error, Error, bool)> = vec![
            ("a merge refused in other words", unknown, diverged, true),
            (
                "a merge of another branch",
                merge("side"),
                merge("other"),
                false,
            ),
            (
                "a branch tip read in a repository and in a directory that is gone",
                branch_tip(p, "gone").unwrap_err(),
                branch_tip(gone, "gone").unwrap_err(),
                true,
            ),
            (
                "another branch's tip",
                branch_tip(p, "gone").unwrap_err(),
                branch_tip(p, "lost").unwrap_err(),
                false,
            ),
            (
                "a path the filesystem answers in other words",
                unread("/w/x", denied, "denied"),
                unread("/w/x", other, "the device is gone"),
                true,
            ),
            (
                "another path",
                unread("/w/x", denied, "denied"),
                unread("/w/y", denied, "denied"),
                false,
            ),
        ];
        let first_line = |e: &Error| e.0.lines().next().unwrap_or_default().to_string();
        let mismatched: Vec<String> = rows
            .into_iter()
            .filter(|(_, first, next, same)| {
                first.0 == next.0 || (first_line(first) == first_line(next)) != *same
            })
            .map(|(step, first, next, same)| {
                format!("{step}: the same step {same}, the errors {first:?} and {next:?}")
            })
            .collect();
        assert!(mismatched.is_empty(), "{mismatched:#?}");
    }

    #[test]
    fn git_output_answers_the_streams_its_mode_names() {
        // `--version` prints to stdout; an unknown `git var` fails with usage on stderr.
        let rows: [(&str, &[&str], GitOutput, bool, &str); 6] = [
            (
                "stdout on success",
                &["--version"],
                GitOutput::Stdout,
                true,
                "git version",
            ),
            (
                "stderr on failure",
                &["var", "NOPE"],
                GitOutput::Stdout,
                false,
                "usage",
            ),
            (
                "stdout on success, of stdout or both",
                &["--version"],
                GitOutput::StdoutOrBoth,
                true,
                "git version",
            ),
            (
                "both on failure, of stdout or both",
                &["var", "NOPE"],
                GitOutput::StdoutOrBoth,
                false,
                "usage",
            ),
            (
                "both on success",
                &["--version"],
                GitOutput::StdoutAndStderr,
                true,
                "git version",
            ),
            (
                "both on failure",
                &["var", "NOPE"],
                GitOutput::StdoutAndStderr,
                false,
                "usage",
            ),
        ];
        let dir = tempfile::tempdir().unwrap();
        for (name, args, mode, ok, holds) in rows {
            let answer = git_output(dir.path(), args, mode);
            assert_eq!(answer.is_ok(), ok, "{name}");
            let text = String::from_utf8_lossy(answer.as_ref().unwrap_or_else(|e| e)).to_string();
            assert!(text.contains(holds), "{name}: {text}");
        }
    }

    /// A git query answers its output, none for git's quiet no (exit 1), and a failure for any
    /// other exit or a git that could not start.
    #[cfg(unix)]
    #[test]
    fn a_git_query_answers_none_only_for_its_quiet_no() {
        let ran = |script: &str| {
            std::process::Command::new("sh")
                .args(["-c", script])
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
        };
        let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).into_owned();
        /// (name, the run started, what the query answers)
        type Row<'a> = (
            &'a str,
            std::io::Result<std::process::Child>,
            Result<Option<&'a str>, &'a str>,
        );
        let rows: [Row; 5] = [
            ("an answer", ran("echo main"), Ok(Some("main\n"))),
            ("the quiet no", ran("exit 1"), Ok(None)),
            (
                "a failure",
                ran("echo 'fatal: bad object' >&2; exit 128"),
                Err("fatal: bad object\n"),
            ),
            (
                "a failure that says nothing",
                ran("exit 128"),
                Err("exit status: 128"),
            ),
            (
                "a git that could not start",
                Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no git")),
                Err("no git"),
            ),
        ];
        for (name, started, expected) in rows {
            let answer = finish_git_query(started)
                .map(|out| out.map(text))
                .map_err(text);
            assert_eq!(
                answer,
                expected
                    .map(|out| out.map(str::to_owned))
                    .map_err(str::to_owned),
                "{name}"
            );
        }
    }

    /// The batch process's start under a repository discovery found: a `git` that started
    /// is the batch, and one that could not start fails the start, naming the batch's command, the
    /// root and the cause - never none, which would read every entry of a rebuild from the tree
    /// with an object database standing there to ask.
    #[test]
    fn the_batch_start_inside_a_repository_fails_naming_a_git_that_could_not_start() {
        use crate::test_support::temp_git_project_with_commit;
        use std::process::Stdio;

        let inside = temp_git_project_with_commit();
        let root = inside.path();
        let started = crate::subprocess::git_in(root)
            .unwrap()
            .args(BLOB_BATCH)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let could_not_start = || std::io::Error::from(std::io::ErrorKind::WouldBlock);
        let rows = [
            (started, Ok(true)),
            (
                Err(could_not_start()),
                Err(format!(
                    "git cat-file --batch in {} failed\n{}",
                    root.display(),
                    could_not_start()
                )),
            ),
        ];
        for (spawned, answer) in rows {
            assert_eq!(
                batch_answer(root, spawned)
                    .map(|batch| batch.is_some())
                    .map_err(|e| e.0),
                answer
            );
        }
    }

    /// Test-only recomposition of [`Worktree::merge_into_worktree`] + [`Worktree::land`] into
    /// the single combined call this file's OWN pre-round-4 tests were written against (spec
    /// 88, criterion 1 round 4): a plain merge-then-land, matching the production shape
    /// `integrate_and_emit` used before it split the two so it could bracket each with its own
    /// durable row-level record. Kept HERE, test-scoped, rather than in production - production
    /// has no caller for the combined form any more (only this module's tests did, which the
    /// dead-code audit would otherwise flag as a real production surface with zero real
    /// callers) - so the tests that genuinely want to exercise the combined merge+land behavior
    /// end to end (crash-resume idempotency, conflict-leaves-markers-in-place, a non-content
    /// merge failure surfacing) keep doing so through one call, unchanged.
    enum IntegrateOutcome {
        Merged(String),
        Conflict(Vec<String>),
    }

    impl IntegrateOutcome {
        fn expect_merged(self) -> String {
            match self {
                IntegrateOutcome::Merged(sha) => sha,
                IntegrateOutcome::Conflict(paths) => {
                    panic!(
                        "expected a clean merge, got a conflict in: {}",
                        paths.join(", ")
                    )
                }
            }
        }
    }

    trait IntegrateForTest {
        fn integrate(&self, message: &str) -> Result<IntegrateOutcome, StepError>;
    }

    impl IntegrateForTest for Worktree {
        fn integrate(&self, message: &str) -> Result<IntegrateOutcome, StepError> {
            match self.merge_into_worktree(message)? {
                MergeOutcome::Conflict(paths) => Ok(IntegrateOutcome::Conflict(paths)),
                MergeOutcome::Ready(commit) => {
                    if !commit.is_empty() && self.land()? == LandOutcome::TipMoved {
                        return Err(Error("run tip moved under the test".into()).into());
                    }
                    Ok(IntegrateOutcome::Merged(commit))
                }
            }
        }
    }

    /// The empty tree's id is git's own in the repository's object format, SHA-1's in a SHA-1
    /// repository and SHA-256's in a SHA-256 one, and SHA-1's when git cannot answer, as in a
    /// directory that does not exist.
    #[test]
    fn the_empty_tree_is_gits_own_id_in_the_repositorys_object_format() {
        let sha1 = init_repo();
        let sha256 = tempfile::tempdir().unwrap();
        let sha256_dir = sha256.path().to_str().unwrap();
        run_git(sha256_dir, &["init", "-q", "--object-format=sha256"]).unwrap();
        let gone = sha1.path().join("gone");
        let cases = [
            (
                "a SHA-1 repository",
                sha1.path().to_str().unwrap(),
                SHA1_EMPTY_TREE,
            ),
            (
                "a SHA-256 repository",
                sha256_dir,
                "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
            ),
            (
                "a directory git cannot start in",
                gone.to_str().unwrap(),
                SHA1_EMPTY_TREE,
            ),
        ];
        for (case, dir, expected) in cases {
            assert_eq!(empty_tree(dir), expected, "{case}");
        }
    }

    fn init_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().to_str().unwrap();
        for args in [
            &["init", "-q"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["commit", "--allow-empty", "-q", "-m", "init"],
        ] {
            run_git(p, args).unwrap();
        }
        dir
    }

    /// Any remote with a URL answers yes, one not named `origin` included; a name git's
    /// configuration mentions with no URL is none; a directory git cannot be asked about is an
    /// error.
    #[test]
    fn has_remote_answers_for_any_remote_and_errs_where_git_cannot_be_asked() {
        let dir = init_repo();
        let repo = dir.path().to_str().unwrap();
        assert!(!has_remote(repo).unwrap(), "no remote");
        run_git(repo, &["config", "remote.origin.prune", "true"]).unwrap();
        assert!(!has_remote(repo).unwrap(), "a name with no URL");
        run_git(repo, &["remote", "add", "elsewhere", "."]).unwrap();
        assert!(has_remote(repo).unwrap(), "a remote named elsewhere");
        let absent = dir.path().join("absent");
        assert!(
            has_remote(absent.to_str().unwrap()).is_err(),
            "no directory"
        );
    }

    /// Set `path`'s mtime to `secs_ago` seconds in the past (spec 103 criterion 4), so a
    /// heal grace-period check reads it as old without the test actually sleeping. Works on
    /// a directory too: `File::open` succeeds read-only on a directory on Unix, and
    /// `set_modified` only needs an open handle, never write access to its contents.
    fn backdate(path: &std::path::Path, secs_ago: u64) {
        let target = std::time::SystemTime::now() - std::time::Duration::from_secs(secs_ago);
        std::fs::File::open(path)
            .unwrap()
            .set_modified(target)
            .unwrap();
    }

    /// A worktree on `branch` in a fresh temp dir outside any scratch root.
    fn temp_wt(repo_path: &str, branch: &str) -> (std::path::PathBuf, Worktree) {
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(repo_path, wt_path.to_str().unwrap(), branch, "").unwrap();
        (wt_path, wt)
    }

    /// A fresh repo, its path and its scratch root; `on_run_branch` first checks out the
    /// `rigger-run` branch a run-branch test works against.
    fn scratch_repo(on_run_branch: bool) -> (tempfile::TempDir, String, String) {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        if on_run_branch {
            run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        }
        let root = scratch_root(&repo_path, "", None);
        (repo, repo_path, root)
    }

    /// Create the worktree `{root}/{name}` on `branch`, returning its dir.
    fn wt_at(repo_path: &str, root: &str, name: &str, branch: &str) -> (String, Worktree) {
        let dir = format!("{root}/{name}");
        let wt = Worktree::create(repo_path, &dir, branch, "").unwrap();
        (dir, wt)
    }

    /// Create the unit worktree `{root}/rigger-wt-{slug}` on `rigger/u/{slug}`.
    fn unit_wt(repo_path: &str, root: &str, slug: &str) -> (String, Worktree) {
        wt_at(
            repo_path,
            root,
            &format!("{UNIT_WORKTREE_PREFIX}{slug}"),
            &format!("rigger/u/{slug}"),
        )
    }

    /// A worktree rigger checks out holds an index a later read takes as it is. git rewrites
    /// an index it reads (a plain `git status` does) exactly when some entry's file may have
    /// changed since the index was written: stat data that no longer matches, or a file
    /// modified in the second the index was written, which git re-hashes on every read. So a
    /// status that leaves the index's bytes and modification time as they were re-hashed
    /// nothing, and neither will the reads after it.
    #[test]
    fn a_created_worktree_holds_an_index_a_later_read_rehashes_nothing_in() {
        let (_repo, repo_path, root) = scratch_repo(false);
        for i in 0..40 {
            let file = std::path::Path::new(&repo_path).join(format!("f{i}.txt"));
            std::fs::write(file, format!("file {i}\n")).unwrap();
        }
        run_git(&repo_path, &["add", "."]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "files"]).unwrap();
        let (dir, _wt) = wt_at(&repo_path, &root, "fresh", "rigger/u/fresh");
        let index = git(
            &dir,
            &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        )
        .unwrap();
        let index = std::path::PathBuf::from(index.trim());
        let state = || {
            let modified = std::fs::metadata(&index).unwrap().modified().unwrap();
            (std::fs::read(&index).unwrap(), modified)
        };
        let checked_out = state();
        run_git(&dir, &["status"]).unwrap();
        assert!(
            state() == checked_out,
            "a later read rewrote the index of a worktree rigger had just checked out"
        );
    }

    /// A path git would quote (one holding a non-ASCII byte, under the default
    /// `core.quotePath`) reads back from each name-only diff reader as it sits on disk, so a
    /// scope check or a residue list names the file the unit wrote.
    #[test]
    fn a_non_ascii_path_reads_back_unquoted() {
        let (_repo, repo_path, root) = scratch_repo(false);
        run_git(&repo_path, &["config", "core.quotePath", "true"]).unwrap();
        let base = git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
        let (dir, wt) = unit_wt(&repo_path, &root, "accent");
        let want = vec!["caf\u{e9}.txt".to_string(), "plain.txt".to_string()];
        for name in &want {
            std::fs::write(std::path::Path::new(&dir).join(name), "x\n").unwrap();
        }
        run_git(&dir, &["add", "."]).unwrap();
        run_git(&dir, &["commit", "-q", "-m", "accent"]).unwrap();
        let head = git(&dir, &["rev-parse", "HEAD"]).unwrap();
        for (reader, got) in [
            ("diff_names", wt.diff_names(base.trim(), DiffMode::Direct)),
            (
                "files_touched_by_commit",
                wt.files_touched_by_commit(head.trim()),
            ),
        ] {
            assert_eq!(got.unwrap(), want, "{reader}");
        }
    }

    /// A warning git gives on standard error beside an answer it parses never reads back as part
    /// of that answer: a revision named by an ambiguous refname (a branch and a tag of one name)
    /// makes git warn on standard error, and every name-only reader still lists only the paths.
    #[test]
    fn a_warning_git_gives_on_stderr_never_reads_back_as_a_path() {
        let (_repo, repo_path, root) = scratch_repo(false);
        let (dir, wt) = unit_wt(&repo_path, &root, "warned");
        let ambiguous = |name: &str, rev: &str| {
            run_git(&repo_path, &["branch", name, rev]).unwrap();
            run_git(&repo_path, &["tag", name, rev]).unwrap();
        };
        ambiguous("before", "HEAD");
        std::fs::write(std::path::Path::new(&dir).join("a.txt"), "x\n").unwrap();
        run_git(&dir, &["add", "."]).unwrap();
        run_git(&dir, &["commit", "-q", "-m", "a"]).unwrap();
        ambiguous("after", "rigger/u/warned");
        let warned = run_git(&dir, &["rev-parse", "before"]).unwrap();
        assert!(
            warned.contains("ambiguous"),
            "git gave no warning: {warned}"
        );
        let want = vec!["a.txt".to_string()];
        for (reader, got) in [
            ("diff_names", wt.diff_names("before", DiffMode::Direct)),
            (
                "files_touched_by_commit",
                wt.files_touched_by_commit("after"),
            ),
            ("paths_changed_since", paths_changed_since(&dir, "before")),
        ] {
            assert_eq!(got.unwrap(), want, "{reader}");
        }
    }

    /// Rolling the run branch back over a merge keeps the checkout's uncommitted edit and every
    /// commit made after the merge: an edit to a file the merge left alone survives the move; one
    /// to a file the merge changed refuses it, naming the merge, the path and the recovery; and a
    /// commit on top of the merge refuses it, naming that commit. A refusal leaves the branch and
    /// the edit as they were.
    #[test]
    fn a_run_branch_rollback_keeps_an_uncommitted_edit_and_a_later_commit_or_refuses() {
        // (the file the operator edits, whether they commit the edit, what a refusal names)
        let recovery = ["m.txt", "git stash", "rigger release", "git stash pop"];
        for (edited, committed, refusal) in [
            ("notes.txt", false, None),
            ("m.txt", false, Some(&recovery[..])),
            ("notes.txt", true, Some(&["operator edit"][..])),
        ] {
            let (_repo, repo_path, _root) = scratch_repo(false);
            let file = |name: &str| std::path::Path::new(&repo_path).join(name);
            for name in ["notes.txt", "m.txt"] {
                std::fs::write(file(name), "base\n").unwrap();
            }
            run_git(&repo_path, &["add", "."]).unwrap();
            run_git(&repo_path, &["commit", "-q", "-m", "base"]).unwrap();
            let head = || {
                git(&repo_path, &["rev-parse", "HEAD"])
                    .unwrap()
                    .trim()
                    .to_string()
            };
            let pre_merge = head();
            std::fs::write(file("m.txt"), "merged\n").unwrap();
            run_git(&repo_path, &["commit", "-qam", "merge"]).unwrap();
            let merged = head();
            std::fs::write(file(edited), "operator\n").unwrap();
            if committed {
                run_git(&repo_path, &["commit", "-qam", "operator edit"]).unwrap();
            }
            let tip = head();
            let reset = Worktree::reset_to(&repo_path, &merged, &pre_merge);
            match refusal {
                None => {
                    assert!(reset.is_ok(), "{edited}: {reset:?}");
                    assert_eq!(head(), pre_merge, "{edited}");
                }
                Some(named) => {
                    let refused = reset.expect_err(edited).0;
                    for wanted in named.iter().chain([&merged.as_str()]) {
                        assert!(refused.contains(wanted), "{edited}: {wanted}: {refused}");
                    }
                    assert_eq!(head(), tip, "{edited}");
                }
            }
            let kept = std::fs::read_to_string(file(edited)).unwrap();
            assert_eq!(kept, "operator\n", "{edited}");
        }
    }

    /// Create `dir` (with its parents) holding an `x` file for each of `files`.
    fn populate(dir: &str, files: &[&str]) {
        std::fs::create_dir_all(dir).unwrap();
        for f in files {
            std::fs::write(std::path::Path::new(dir).join(f), "x").unwrap();
        }
    }

    fn exists(path: &str) -> bool {
        std::path::Path::new(path).exists()
    }

    /// [`sweep_terminal`] over `root` against `rigger-run`, with no live branch or declared unit.
    fn sweep(repo_path: &str, root: &str, events: &[Event]) -> usize {
        sweep_terminal(
            repo_path,
            root,
            "rigger-run",
            &std::collections::HashSet::new(),
            &std::collections::HashSet::new(),
            events,
        )
        .unwrap()
    }

    /// [`sweep`] through `sweep_terminal_logged`, also returning the evidence lines it printed.
    fn sweep_logged(repo_path: &str, root: &str, events: &[Event]) -> (usize, Vec<String>) {
        let mut lines = Vec::new();
        let removed = sweep_terminal_logged(
            repo_path,
            root,
            "rigger-run",
            &std::collections::HashSet::new(),
            &std::collections::HashSet::new(),
            events,
            &mut |l| lines.push(l.to_string()),
        )
        .unwrap();
        (removed, lines)
    }

    #[test]
    fn path_in_ref_sees_committed_files_and_directories_only() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        std::fs::create_dir_all(repo.path().join("src")).unwrap();
        std::fs::write(repo.path().join("src").join("main.rs"), "fn main() {}\n").unwrap();
        run_git(p, &["add", "src/main.rs"]).unwrap();
        run_git(p, &["commit", "-q", "-m", "add main"]).unwrap();

        // A committed file and its containing directory both resolve in HEAD's tree.
        assert!(path_in_ref(p, "HEAD", "src/main.rs"));
        assert!(path_in_ref(p, "HEAD", "src"));
        // A path never committed does not, and neither does one against an unresolvable ref.
        assert!(!path_in_ref(p, "HEAD", "src/does_not_exist.rs"));
        assert!(!path_in_ref(p, "HEAD", "crates/foo/src/bar.rs"));
        assert!(!path_in_ref(p, "no-such-ref", "src/main.rs"));
    }

    #[test]
    fn integrate_lands_work_in_the_repo() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/test", "").unwrap();

        std::fs::write(wt_path.join("feature.txt"), "work\n").unwrap();
        assert_eq!(wt.changed_files().unwrap(), ["feature.txt"]);

        let commit = wt
            .integrate("rigger: integrate test")
            .unwrap()
            .expect_merged();
        assert!(!commit.is_empty(), "a commit hash should be returned");
        assert!(
            repo.path().join("feature.txt").exists(),
            "the agent's work must be merged into the repo"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn integrate_conflict_merges_the_run_branch_into_the_worktree_leaving_the_unit_branch_untouched(
    ) {
        // Spec 88, criterion 1 (INTEGRATE-CONFLICT MERGES): the unpredicted-overlap case the
        // spec-13 dogfood hit - two units the partitioner placed in ONE batch both add the SAME
        // file with DIFFERENT content off the same base. The first merges; the second's merge
        // CONFLICTS. integrate() must merge the RUN BRANCH'S TIP INTO B's OWN worktree, leave
        // conflict markers there (never abort), and leave B's BRANCH REF untouched (no reset, no
        // lost commit) - so the conductor can re-park B's implementer to resolve on the SAME
        // branch instead of discarding its work or wedging the run.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        // Both worktrees branch off the SAME base, as concurrent batch-mates do.
        let wa = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let a = Worktree::create(&repo_path, wa.to_str().unwrap(), "rigger/u/a", "").unwrap();
        let b = Worktree::create(&repo_path, wb.to_str().unwrap(), "rigger/u/b", "").unwrap();

        // A adds shared.txt and integrates cleanly.
        std::fs::write(wa.join("shared.txt"), "A version\n").unwrap();
        a.integrate("rigger: integrate a").unwrap().expect_merged();
        let head_after_a = run_git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // B adds the SAME file with DIFFERENT content off the same base: an add/add conflict.
        // Committed here (like the conductor's OWN pre-gate commit, which always runs before
        // `integrate` in production) so the branch-untouched assertion below measures the
        // conflict handling alone, not B's own ordinary work commit.
        std::fs::write(wb.join("shared.txt"), "B version\n").unwrap();
        b.commit("rigger: b's own work").unwrap();
        let b_branch_before = run_git(&repo_path, &["rev-parse", "rigger/u/b"])
            .unwrap()
            .trim()
            .to_string();
        match b.integrate("rigger: integrate b").unwrap() {
            IntegrateOutcome::Conflict(paths) => {
                assert_eq!(
                    paths,
                    ["shared.txt"],
                    "the conflict names exactly the conflicting path"
                );
            }
            IntegrateOutcome::Merged(_) => {
                panic!("a divergent add/add merge must conflict, not merge")
            }
        }

        // The RUN BRANCH is untouched: A's content stands, HEAD is unchanged - a conflict never
        // touches the shared repo checkout at all.
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
            "A version\n",
            "a conflict must not alter the run branch"
        );
        let head_now = run_git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(head_now, head_after_a, "HEAD is unchanged after a conflict");

        // B's BRANCH REF is untouched: still the exact commit it carried before this call - no
        // reset, so every prior commit stays exactly as it was.
        let b_branch_after = run_git(&repo_path, &["rev-parse", "rigger/u/b"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            b_branch_after, b_branch_before,
            "the unit branch ref must not move on a conflict (--no-commit never advances it)"
        );

        // The run branch's tip WAS merged INTO B's own worktree: a merge is in progress there,
        // and B's version of shared.txt now carries real conflict markers naming both sides.
        assert!(
            b.merge_in_progress(),
            "the run branch's tip must be merged into the unit's OWN worktree, not aborted"
        );
        let conflicted = std::fs::read_to_string(wb.join("shared.txt")).unwrap();
        assert!(
            conflicted.contains("<<<<<<<") && conflicted.contains("A version"),
            "conflict markers naming both sides are left in place in the worktree: {conflicted}"
        );
        assert_eq!(
            b.conflicting_paths().unwrap(),
            ["shared.txt"],
            "conflicting_paths reads the same list back from worktree state"
        );
    }

    /// `accept_incoming` resolves the one path it is given to the incoming side and stages it.
    /// A name git would read as a pattern or as pathspec magic still names that file alone, so
    /// a sibling conflict stays unmerged for the resolver.
    #[test]
    fn accept_incoming_resolves_exactly_the_named_path() {
        // Each row: the path resolved, and a sibling conflicted beside it.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut rows = [("a name with glob characters", "g/[ab].md", "g/a.md")].to_vec();
        // A name no Windows file system holds, so these rows stand where such a file can.
        #[cfg(unix)]
        rows.extend([
            ("a name like short pathspec magic", ":notes.md", "notes.md"),
            ("a name like long pathspec magic", ":(x).md", "x.md"),
        ]);
        for (row, path, sibling) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap();
            let (wa, a) = temp_wt(repo_path, "rigger/u/a");
            let (wb, b) = temp_wt(repo_path, "rigger/u/b");
            for (dir, text) in [(&wa, "A version\n"), (&wb, "B version\n")] {
                std::fs::create_dir_all(dir.join("g")).unwrap();
                for name in [path, sibling] {
                    std::fs::write(dir.join(name), text).unwrap();
                }
            }
            a.integrate("rigger: integrate a").unwrap().expect_merged();
            b.commit("rigger: b's own work").unwrap();
            assert!(
                matches!(
                    b.integrate("rigger: integrate b").unwrap(),
                    IntegrateOutcome::Conflict(_)
                ),
                "{row}: the add/add merge must conflict"
            );
            let accepted = b.accept_incoming(path);
            assert!(accepted.is_ok(), "{row}: {accepted:?}");
            assert_eq!(
                std::fs::read_to_string(wb.join(path)).unwrap(),
                "A version\n",
                "{row}: the path holds the incoming side"
            );
            assert_eq!(
                b.conflicting_paths().unwrap(),
                [sibling],
                "{row}: only the sibling is still unmerged"
            );
        }
    }

    #[test]
    fn commit_refuses_a_worktree_with_a_merge_left_in_progress() {
        // Spec 89, criterion 1 (A CHECKPOINT NEVER COMMITS A HALF-MERGE): the
        // 2026-09-12 incident this guards against - an ordinary checkpoint's `git add
        // -A && git commit` ran over a worktree where a conflicted `integrate()` call
        // (exactly like the one in the test just above) had left a real merge in
        // progress, silently staging the literal conflict-marker text as "resolved"
        // and landing a merge commit that still carried 2720 markers. `commit` itself
        // must refuse instead: no `git add`, no commit, the merge and its markers
        // left exactly as they were.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wa = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let a = Worktree::create(
            &repo_path,
            wa.to_str().unwrap(),
            "rigger/u/a-commit-guard",
            "",
        )
        .unwrap();
        let b = Worktree::create(
            &repo_path,
            wb.to_str().unwrap(),
            "rigger/u/b-commit-guard",
            "",
        )
        .unwrap();
        std::fs::write(wa.join("shared.txt"), "A version\n").unwrap();
        a.integrate("rigger: integrate a").unwrap().expect_merged();
        std::fs::write(wb.join("shared.txt"), "B version\n").unwrap();
        match b.integrate("rigger: integrate b").unwrap() {
            IntegrateOutcome::Conflict(_) => {}
            IntegrateOutcome::Merged(_) => {
                panic!("a divergent add/add merge must conflict, not merge")
            }
        }
        assert!(
            b.merge_in_progress(),
            "setup must leave a genuine merge in progress"
        );
        let head_before = run_git(wb.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();

        let err = b
            .commit("rigger: b's own work, unaware of the stuck merge")
            .expect_err("commit must refuse a worktree with a merge left in progress");
        assert!(
            err.to_string().contains("conflict"),
            "names the conflict-marker state: {err}"
        );
        assert!(
            err.to_string().contains(wb.to_str().unwrap()),
            "names the worktree: {err}"
        );

        // Nothing was staged or committed: HEAD unchanged, the merge still in
        // progress, and the markers still literally in the file - never staged as
        // "resolved".
        let head_after = run_git(wb.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head_before, head_after, "no commit was made");
        assert!(
            b.merge_in_progress(),
            "the merge is still in progress, never finalized"
        );
        let content = std::fs::read_to_string(wb.join("shared.txt")).unwrap();
        assert!(
            content.contains("<<<<<<<"),
            "conflict markers are untouched: {content}"
        );
    }

    #[test]
    fn commit_refuses_when_tracked_content_carries_conflict_marker_text() {
        // Spec 89, criterion 1: the AFTER-THE-FACT half of the guard. `git add -A`
        // clears a path's UNMERGED index state the instant it is staged, even when
        // the staged CONTENT is still literal marker text - exactly what let the
        // 2026-09-12 incident's checkpoint stage a conflicted file as "resolved".
        // Proven directly at the content layer, independent of which git operation
        // left the markers behind: `merge_in_progress`/`conflicting_paths` are both
        // clean here - only the tracked file's own content carries the markers.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(
            &repo_path,
            wt_path.to_str().unwrap(),
            "rigger/marker-guard",
            "",
        )
        .unwrap();

        std::fs::write(wt_path.join("shared.txt"), "clean\n").unwrap();
        wt.commit("rigger: seed shared.txt").unwrap();
        std::fs::write(
            wt_path.join("shared.txt"),
            "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\n",
        )
        .unwrap();
        assert!(!wt.merge_in_progress());
        assert!(wt.conflicting_paths().unwrap().is_empty());

        let head_before = run_git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        let err = wt
            .commit("rigger: sweep it in")
            .expect_err("commit must refuse tracked content that still carries conflict markers");
        assert!(
            err.to_string().contains("conflict"),
            "names the conflict-marker state: {err}"
        );
        let head_after = run_git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head_before, head_after, "no commit was made");
        let status = run_git(wt_path.to_str().unwrap(), &["status", "--porcelain"]).unwrap();
        assert!(
            status.contains(" M shared.txt"),
            "shared.txt must remain an UNSTAGED modification, never staged by a \
             refused commit: {status:?}"
        );
    }

    /// A COMPLETE, ORDERED SET OF CONFLICT MARKERS, OR A START OR END LINE STANDING IN NONE, IS
    /// CONFLICT-MARKER TEXT: a commit is refused over a start line, then a separator, then an end
    /// line - a diff3 base section between start and separator, and CRLF line ends, included -
    /// and over a start or end line in no such set (a start with no end after it, the three lines
    /// out of order), but never over a separator-shaped line alone (a Setext heading's underline,
    /// an RST title's over- and underline). Marker text the file's committed text already shows (a
    /// fixture, a document about conflicts) is its content, never a conflict, so an edit
    /// elsewhere in that file is not refused, even where the worktree copy has CRLF line ends
    /// and the committed text LF (a `core.autocrlf` checkout); a set beside it is, and so is one
    /// whose lines repeat the shown set's, which is one set more than HEAD carries, and so is a
    /// conflict hunk git wrote around the shown set, holding it on one side or cutting through
    /// it, whose own start and end lines stand in no set HEAD carries.
    #[test]
    fn a_commit_is_refused_over_a_complete_marker_set_or_a_start_or_end_line_in_none() {
        // A committed file's text that shows a marker set.
        const SHOWN: &str = "Markers look like:\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n";
        let shown_edited = format!("{SHOWN}edited\n");
        let shown_edited_crlf = shown_edited.replace('\n', "\r\n");
        let shown_and_a_conflict = format!("{SHOWN}<<<<<<< HEAD\na\n=======\nb\n>>>>>>> other\n");
        let shown_and_its_twin = format!("{SHOWN}<<<<<<< ours\nz\n=======\nw\n>>>>>>> theirs\n");
        // Conflict hunks git wrote over the shown set: holding it whole on the one side, then on
        // the other, then cutting through it, its start and separator on the one side.
        const SHOWN_ON_ONE_SIDE: &str = "Markers look like:\n<<<<<<< HEAD\n<<<<<<< ours\nx\n\
                                         =======\ny\n>>>>>>> theirs\n=======\n>>>>>>> unit\n";
        const SHOWN_ON_THE_OTHER: &str = "Markers look like:\n<<<<<<< HEAD\n=======\n\
                                          <<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n\
                                          >>>>>>> unit\n";
        const SHOWN_CUT_THROUGH: &str = "Markers look like:\n<<<<<<< HEAD\n<<<<<<< ours\nx\n\
                                         =======\n<<<<<<< ours\nx\n>>>>>>> unit\n=======\ny\n\
                                         >>>>>>> theirs\n";
        // Each row: the file's committed text, its text in the commit, and whether the commit is
        // refused.
        let rows = [
            (
                "a Setext heading",
                "seed\n",
                "Title\n=======\nbody\n",
                false,
            ),
            (
                "an RST title, over- and underlined",
                "seed\n",
                "=======\nTitle\n=======\nbody\n",
                false,
            ),
            (
                "a conflict",
                "seed\n",
                "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
                true,
            ),
            (
                "a diff3 conflict",
                "seed\n",
                "<<<<<<< ours\na\n||||||| base\no\n=======\nb\n>>>>>>> theirs\n",
                true,
            ),
            (
                "a conflict with CRLF line ends",
                "seed\n",
                "<<<<<<< ours\r\na\r\n=======\r\nb\r\n>>>>>>> theirs\r\n",
                true,
            ),
            (
                "a start marker with no end",
                "seed\n",
                "<<<<<<< ours\na\n=======\nb\n",
                true,
            ),
            (
                "the markers out of order",
                "seed\n",
                ">>>>>>> theirs\nb\n=======\na\n<<<<<<< ours\n",
                true,
            ),
            (
                "another line of a file whose committed text shows a set",
                SHOWN,
                shown_edited.as_str(),
                false,
            ),
            (
                "another line of that file, its worktree copy in CRLF over the committed LF",
                SHOWN,
                shown_edited_crlf.as_str(),
                false,
            ),
            (
                "a conflict beside the set the committed text shows",
                SHOWN,
                shown_and_a_conflict.as_str(),
                true,
            ),
            (
                "a conflict whose lines repeat the set the committed text shows",
                SHOWN,
                shown_and_its_twin.as_str(),
                true,
            ),
            (
                "a conflict holding the set the committed text shows on its one side",
                SHOWN,
                SHOWN_ON_ONE_SIDE,
                true,
            ),
            (
                "a conflict holding the set the committed text shows on its other side",
                SHOWN,
                SHOWN_ON_THE_OTHER,
                true,
            ),
            (
                "a conflict cutting through the set the committed text shows",
                SHOWN,
                SHOWN_CUT_THROUGH,
                true,
            ),
        ];
        // Every row whose answer is not the one it expects, with the refusal it got.
        let mut wrong = Vec::new();
        for (row, seed, text, refused) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/markers");
            let dir = wt_path.to_str().unwrap();
            std::fs::write(wt_path.join("notes.txt"), seed).unwrap();
            git(dir, &["add", "notes.txt"]).unwrap();
            git(dir, &["commit", "-q", "-m", "seed notes"]).unwrap();
            std::fs::write(wt_path.join("notes.txt"), text).unwrap();
            let refusal = commit_refusal(dir, "rigger/u/markers").unwrap();
            if refusal.is_some() != refused {
                wrong.push((row, refusal));
            }
            wt.remove().unwrap();
        }
        assert_eq!(
            wrong,
            [],
            "rows refused when they should not be, or the reverse"
        );
    }

    /// THE GUARD READS WHAT THE COMMIT CARRIES: a checkpoint's `git add -A` stages a new file as
    /// it stages a tracked one, so a complete marker set in a new file, one inside a new
    /// directory among them, one status is configured not to list and one whose name git would
    /// read as pathspec magic, short or long, refuses the checkpoint and the session's Stop hook
    /// alike, leaving the index as it was, and the hook's line says to resolve it or, where the
    /// lines are meant to be there, to commit the file; an ignored file, which no commit takes,
    /// refuses neither. In a file git does not track, only a complete set counts: git writes a
    /// conflict hunk only into a path its index holds, so a start or end line alone there (a
    /// quoted email, a fixture showing half a conflict) is the file's content, while a staged new
    /// file, which the index holds, still counts one. The escalation's kept tree still keeps the
    /// file as it stands.
    #[test]
    fn a_checkpoint_refuses_marker_text_in_every_file_its_commit_would_carry() {
        const SET: &str = "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n";
        const START_ALONE: &str = "quoted:\n<<<<<<< ours\na\n";
        const END_ALONE: &str = "quoted:\na\n>>>>>>> theirs\n";
        /// How the new file stands before the checkpoint.
        #[derive(Clone, Copy)]
        enum New {
            /// Untracked, as status lists it.
            Untracked,
            /// Untracked, with status configured to list no untracked file.
            Unlisted,
            /// Staged, never committed.
            Staged,
        }
        // Each row: the path written, how it stands, its text, and whether the checkpoint is
        // refused.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut rows = [
            ("a new file", "new.txt", New::Untracked, SET, true),
            (
                "a new file in a new directory",
                "fresh/deep/new.txt",
                New::Untracked,
                SET,
                true,
            ),
            (
                "a new file status does not list",
                "new.txt",
                New::Unlisted,
                SET,
                true,
            ),
            ("an ignored file", "ignored.txt", New::Untracked, SET, false),
            (
                "a start line alone in a new file",
                "new.txt",
                New::Untracked,
                START_ALONE,
                false,
            ),
            (
                "an end line alone in a new file in a new directory",
                "fresh/deep/new.txt",
                New::Untracked,
                END_ALONE,
                false,
            ),
            (
                "a start line alone in a new file status does not list",
                "new.txt",
                New::Unlisted,
                START_ALONE,
                false,
            ),
            (
                "an end line alone in a staged new file",
                "new.txt",
                New::Staged,
                END_ALONE,
                true,
            ),
        ]
        .to_vec();
        // A name no Windows file system holds, so these rows stand where such a file can.
        #[cfg(unix)]
        rows.extend([
            (
                "a new file named like short pathspec magic",
                ":notes.md",
                New::Untracked,
                SET,
                true,
            ),
            (
                "a new file named like long pathspec magic",
                ":(x).md",
                New::Untracked,
                SET,
                true,
            ),
        ]);
        let branch = "rigger/u/untracked-markers";
        for (row, path, new, text, refused) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let (wt_path, wt) = temp_wt(&repo_path, branch);
            let dir = wt_path.to_str().unwrap();
            std::fs::write(wt_path.join(".gitignore"), "ignored.txt\n").unwrap();
            wt.commit("ignore ignored.txt").unwrap();
            if matches!(new, New::Unlisted) {
                run_git(dir, &["config", "status.showUntrackedFiles", "no"]).unwrap();
            }
            let file = wt_path.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, text).unwrap();
            if matches!(new, New::Staged) {
                run_git(dir, &["add", "--", &format!(":(literal){path}")]).unwrap();
            }
            let head = run_git(dir, &["rev-parse", "HEAD"]).unwrap();
            let staged = run_git(dir, &["diff", "--cached", "--name-only"]).unwrap();

            let hook = checkpoint_refusals(dir, branch).unwrap();
            let checkpoint = wt.commit_checkpoint(&format!("checkpoint {row}"));

            assert_eq!(!hook.is_empty(), refused, "{row}: the Stop hook's {hook:?}");
            if refused {
                assert!(
                    hook.iter().any(|line| line.contains("resolve it")
                        && line.contains("where the lines are meant to be there, commit the file")),
                    "{row}: the Stop hook's line names both ways out: {hook:?}"
                );
                assert!(
                    matches!(&checkpoint, Err(StepError::Refused(why)) if why.contains("conflict")),
                    "{row}: {checkpoint:?}"
                );
                assert_eq!(
                    run_git(dir, &["rev-parse", "HEAD"]).unwrap(),
                    head,
                    "{row}: no commit"
                );
                assert_eq!(
                    run_git(dir, &["diff", "--cached", "--name-only"]).unwrap(),
                    staged,
                    "{row}: the index as it was"
                );
                let kept = wt.keep_tree_aside(&format!("kept {row}")).unwrap().unwrap();
                assert_eq!(
                    run_git(dir, &["show", &format!("{}:{path}", kept.commit)]).unwrap(),
                    text,
                    "{row}: the kept tree carries the file as it stands"
                );
            } else {
                assert!(checkpoint.is_ok(), "{row}: {checkpoint:?}");
            }
            wt.remove().unwrap();
        }
    }

    #[test]
    fn commit_checkpoint_commits_through_a_refusing_hook_while_commit_is_refused() {
        // A checkpoint preserves a halted spawn's tree; a content hook (the docs-drift
        // pre-commit hook, in the incident) must not be able to turn that into a lost tree
        // and a dead step. The agent's own commit path keeps running hooks.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        crate::test_support::install_refusing_hook(repo.path());
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(
            &repo_path,
            wt_path.to_str().unwrap(),
            "rigger/checkpoint-hook",
            "",
        )
        .unwrap();
        let head_before = run_git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();

        std::fs::write(wt_path.join("work.txt"), "half-done\n").unwrap();
        let err = wt
            .commit("rigger: an agent's own commit")
            .expect_err("the hook refuses an ordinary commit");
        assert!(
            err.to_string().contains("hook: refusing"),
            "the refusal is the hook's, surfaced verbatim: {err}"
        );
        let head_mid = run_git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head_before, head_mid, "the ordinary commit made nothing");

        let sha = wt
            .commit_checkpoint("wip(unit): tree of halted spawn unit/implementer#1")
            .expect("a checkpoint commits through the refusing hook");
        let head_after = run_git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(sha, head_after.trim(), "the checkpoint sha is HEAD");
        assert_ne!(
            head_before, head_after,
            "the tree was preserved in a commit"
        );
        let shown = run_git(
            wt_path.to_str().unwrap(),
            &["show", "--stat", "--oneline", "HEAD"],
        )
        .unwrap();
        assert!(
            shown.contains("work.txt"),
            "the checkpoint carries the tree: {shown}"
        );
    }

    /// A tree whose commit would record no change has nothing to commit, though a hook refuses
    /// every commit; one with a change staged is the hook's refusal, though the change is a
    /// submodule's, which its configuration hides from a diff.
    #[test]
    fn a_commit_that_would_record_no_change_is_nothing_to_commit_whatever_a_hook_says() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap();
        write_at(
            repo.path(),
            ".gitmodules",
            b"[submodule \"sub\"]\n\tpath = sub\n\turl = ./sub\n\tignore = all\n",
        );
        let link = |dir: &str, digit: &str| {
            let entry = format!("160000,{},sub", digit.repeat(40));
            run_git(dir, &["update-index", "--add", "--cacheinfo", &entry]).unwrap();
        };
        run_git(repo_path, &["add", ".gitmodules"]).unwrap();
        link(repo_path, "1");
        run_git(repo_path, &["commit", "-q", "-m", "a submodule"]).unwrap();
        let (wt_path, wt) = temp_wt(repo_path, "rigger/u/hooked");
        crate::test_support::install_refusing_hook(repo.path());

        assert_eq!(wt.commit("rigger: no change").unwrap(), "");

        link(wt_path.to_str().unwrap(), "2");
        match wt.commit("rigger: a submodule moved") {
            Err(StepError::Refused(why)) => assert!(why.contains("hook: refusing"), "{why}"),
            other => panic!("the hook refuses a commit that records a change: {other:?}"),
        }
        wt.remove().unwrap();
    }

    #[test]
    fn land_is_fast_forward_only_and_reports_a_moved_tip_without_dirtying_the_repo() {
        // The worktree merge has just brought the run tip into the unit branch, so a landing
        // is a fast-forward; if the run branch moved meanwhile, `land` must say so and leave
        // the repo untouched (no MERGE_HEAD, no conflicted index) - the conductor then merges
        // the new tip into the worktree and lands again. A real merge here once left the main
        // checkout mid-merge and failed every later step.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/land-ff", "").unwrap();
        std::fs::write(wt_path.join("unit.txt"), "unit work\n").unwrap();
        wt.commit("rigger: unit work").unwrap();

        // The run branch moves under the unit (an operator commit on the run branch).
        std::fs::write(repo.path().join("operator.txt"), "operator work\n").unwrap();
        git(&repo_path, &["add", "operator.txt"]).unwrap();
        git(
            &repo_path,
            &["commit", "-q", "-m", "operator: moved the tip"],
        )
        .unwrap();
        let tip_before = git(&repo_path, &["rev-parse", "HEAD"]).unwrap();

        assert_eq!(
            wt.land().unwrap(),
            LandOutcome::TipMoved,
            "no fast-forward is possible"
        );
        assert!(
            !repo.path().join(".git").join("MERGE_HEAD").exists(),
            "a refused landing never leaves the repo mid-merge"
        );
        assert_eq!(
            git(&repo_path, &["rev-parse", "HEAD"]).unwrap(),
            tip_before,
            "the run branch is untouched"
        );
        assert_eq!(
            git(&repo_path, &["status", "--porcelain"]).unwrap().trim(),
            "",
            "the main checkout stays clean"
        );

        // Merging the new tip into the worktree makes the next landing a fast-forward.
        match wt.merge_into_worktree("rigger: integrate land-ff").unwrap() {
            MergeOutcome::Ready(c) => assert!(!c.is_empty(), "the merge commits"),
            MergeOutcome::Conflict(paths) => {
                panic!("expected a clean merge, got a conflict on {paths:?}")
            }
        }
        assert_eq!(wt.land().unwrap(), LandOutcome::Landed);
        assert_eq!(
            git(&repo_path, &["rev-parse", "HEAD"]).unwrap(),
            git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"]).unwrap(),
            "the run branch fast-forwarded to the unit branch"
        );
    }

    /// Land a worktree on `branch` whose one commit (`message`) writes `file` as `unit_content`,
    /// while the repo checkout holds `local_content` at that same path, and return the paths
    /// of the `LandOutcome::Blocked` refusal.
    fn land_over_local_content(
        repo_path: &str,
        branch: &str,
        file: &str,
        unit_content: &str,
        local_content: &str,
        message: &str,
    ) -> Vec<String> {
        let (wt_path, wt) = temp_wt(repo_path, branch);
        std::fs::write(wt_path.join(file), unit_content).unwrap();
        wt.commit(message).unwrap();
        std::fs::write(std::path::Path::new(repo_path).join(file), local_content).unwrap();
        match wt.land().unwrap() {
            LandOutcome::Blocked(paths) => paths,
            other => panic!("expected Blocked(_), got {other:?}"),
        }
    }

    #[test]
    fn land_reports_untracked_blocking_paths_and_leaves_the_repo_untouched() {
        // Spec 103 criterion 8 (A REFUSED LANDING NAMES ITS PATHS): a `git merge --ff-only`
        // refusal because untracked local content in the repo checkout would be overwritten
        // is a DISTINCT, recognized outcome - not the generic `Err` every other non-content
        // git failure falls through to - so the caller (the conductor) can name the exact
        // paths in its lesson instead of just relaying git's raw text.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let tip_before = git(&repo_path, &["rev-parse", "HEAD"]).unwrap();

        // Untracked local content sits in the repo checkout at the exact path the unit's
        // branch newly introduces - never committed, so `git status` in the repo never even
        // names it as a change to reconcile.
        let paths = land_over_local_content(
            &repo_path,
            "rigger/land-blocked",
            "new.txt",
            "unit work\n",
            "stray local content\n",
            "rigger: unit work",
        );
        assert_eq!(paths, vec!["new.txt".to_string()]);
        assert!(
            !repo.path().join(".git").join("MERGE_HEAD").exists(),
            "a refused landing never leaves the repo mid-merge"
        );
        assert_eq!(
            git(&repo_path, &["rev-parse", "HEAD"]).unwrap(),
            tip_before,
            "the run branch is untouched"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("new.txt")).unwrap(),
            "stray local content\n",
            "the blocking local content itself is untouched"
        );
    }

    #[test]
    fn land_reports_locally_modified_tracked_blocking_paths() {
        // The sibling shape of the untracked case above: a TRACKED file the repo checkout has
        // dirtied (never committed) blocks the identical fast-forward. Both must resolve to the
        // same `LandOutcome::Blocked` - the caller does not care which local content blocked.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        std::fs::write(repo.path().join("tracked.txt"), "base\n").unwrap();
        git(&repo_path, &["add", "tracked.txt"]).unwrap();
        git(&repo_path, &["commit", "-q", "-m", "add tracked.txt"]).unwrap();

        let paths = land_over_local_content(
            &repo_path,
            "rigger/land-blocked-tracked",
            "tracked.txt",
            "feature version\n",
            "dirty local edit\n",
            "rigger: modify tracked.txt",
        );
        assert_eq!(paths, vec!["tracked.txt".to_string()]);
        assert_eq!(
            std::fs::read_to_string(repo.path().join("tracked.txt")).unwrap(),
            "dirty local edit\n",
            "the blocking local edit itself is untouched"
        );
    }

    #[test]
    fn land_reports_a_generic_error_for_a_refusal_that_is_neither_tip_moved_nor_blocked() {
        // The two named outcomes above (`TipMoved`, `Blocked`) each require their own state of
        // the checkout; every OTHER `git merge --ff-only` failure - this test forces one by
        // pointing the worktree at a branch name that was never created - must fall through
        // to the generic `Err`, never be misread as a content-overwrite `Blocked`.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let mut wt = Worktree::create(
            &repo_path,
            wt_path.to_str().unwrap(),
            "rigger/land-generic-error",
            "",
        )
        .unwrap();
        wt.branch = "rigger/no-such-branch".to_string();

        let err = match wt.land() {
            Err(e) => e,
            Ok(outcome) => panic!("expected a generic Err, got Ok({outcome:?})"),
        };
        assert!(
            !err.to_string()
                .to_ascii_lowercase()
                .contains("would be overwritten by merge"),
            "a missing-branch failure is not a content-overwrite refusal: {err}"
        );
    }

    /// How a refused landing ends.
    enum Refused {
        /// Blocked, naming these paths.
        Blocked(&'static [&'static str]),
        TipMoved,
        /// Git's own error, in git's words.
        Error,
    }

    /// A REFUSED LANDING IS READ FROM THE CHECKOUT: given a unit's one commit and a checkout in
    /// the state each row leaves, a landing git refuses names exactly the files git would have
    /// overwritten, sorted, each once; says the tip moved where the branch no longer holds it; or
    /// is git's own error. No refusal moves the run branch.
    #[test]
    fn a_refused_landing_is_read_from_the_checkout() {
        const UNIT: &str = "rigger/u/landing";
        type Change = fn(&std::path::Path);
        fn at(root: &std::path::Path, args: &[&str]) {
            run_git(root.to_str().unwrap(), args).unwrap();
        }
        fn write(root: &std::path::Path, path: &str) {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            write_at(
                root,
                path,
                format!("{path} in {}\n", root.display()).as_bytes(),
            );
        }
        fn remove(root: &std::path::Path, path: &str) {
            std::fs::remove_file(root.join(path)).unwrap();
        }
        /// Moves the tip by an edit to a.txt, then leaves `step` of a branch that wrote `path`
        /// stopped before its commit.
        fn stop(root: &std::path::Path, path: &str, step: &[&str]) {
            at(root, &["checkout", "-q", "-b", "side"]);
            write_at(root, path, b"the side's\n");
            git_commit_all(root, "side");
            at(root, &["checkout", "-q", "-"]);
            write(root, "a.txt");
            git_commit_all(root, "the tip moves");
            let _ = run_git(root.to_str().unwrap(), &[step, &["side"]].concat());
        }
        use Refused::{Blocked, Error, TipMoved};
        // (the row, the unit's change, what the checkout does meanwhile, how the landing ends);
        // the base holds a.txt, b.txt and k/x.txt.
        let rows: Vec<(&str, Change, Change, Refused)> = vec![
            (
                "an edited file and an untracked one",
                |u| {
                    write(u, "a-new.txt");
                    write(u, "b.txt");
                },
                |c| {
                    write(c, "b.txt");
                    write(c, "a-new.txt");
                },
                Blocked(&["a-new.txt", "b.txt"]),
            ),
            (
                "an untracked file holding what the unit's does",
                |u| write_at(u, "new.txt", b"same\n"),
                |c| write_at(c, "new.txt", b"same\n"),
                Blocked(&["new.txt"]),
            ),
            (
                "an untracked file in an untracked directory",
                |u| write(u, "d/f.txt"),
                |c| write(c, "d/f.txt"),
                Blocked(&["d/f.txt"]),
            ),
            (
                "an untracked file where the unit has a directory of two files",
                |u| {
                    write(u, "d/f.txt");
                    write(u, "d/g.txt");
                },
                |c| write(c, "d"),
                Blocked(&["d"]),
            ),
            (
                "a staged file where the unit has a directory",
                |u| write(u, "d/f.txt"),
                |c| {
                    write(c, "d");
                    at(c, &["add", "d"]);
                },
                Blocked(&["d"]),
            ),
            (
                "an untracked directory where the unit has a file",
                |u| write(u, "d"),
                |c| write(c, "d/f.txt"),
                Error,
            ),
            (
                "a file only marked to be added",
                |u| write(u, "new.txt"),
                |c| {
                    write(c, "new.txt");
                    at(c, &["add", "-N", "new.txt"]);
                },
                Blocked(&["new.txt"]),
            ),
            (
                "a file of a repository nested in the checkout",
                |u| write(u, "d/f.txt"),
                |c| {
                    write(c, "d/f.txt");
                    at(&c.join("d"), &["init", "-q"]);
                },
                Blocked(&["d/f.txt"]),
            ),
            (
                "an edited file the unit deletes",
                |u| remove(u, "a.txt"),
                |c| write(c, "a.txt"),
                Blocked(&["a.txt"]),
            ),
            (
                "an edited file the unit renames",
                |u| at(u, &["mv", "a.txt", "z.txt"]),
                |c| write(c, "a.txt"),
                Blocked(&["a.txt"]),
            ),
            (
                "an edited file the unit makes a directory",
                |u| {
                    remove(u, "a.txt");
                    write(u, "a.txt/f.txt");
                },
                |c| write(c, "a.txt"),
                Blocked(&["a.txt"]),
            ),
            (
                "a staged rename of a file the unit edits",
                |u| write(u, "a.txt"),
                |c| at(c, &["mv", "a.txt", "z.txt"]),
                Blocked(&["a.txt"]),
            ),
            (
                "a staged delete of a file the unit edits",
                |u| write(u, "a.txt"),
                |c| at(c, &["rm", "-q", "a.txt"]),
                Blocked(&["a.txt"]),
            ),
            (
                "a staged edit whose file is gone",
                |u| write(u, "a.txt"),
                |c| {
                    write(c, "a.txt");
                    at(c, &["add", "a.txt"]);
                    remove(c, "a.txt");
                },
                Blocked(&["a.txt"]),
            ),
            (
                "an edited file replaced by a directory",
                |u| write(u, "a.txt"),
                |c| {
                    remove(c, "a.txt");
                    write(c, "a.txt/f.txt");
                },
                Blocked(&["a.txt"]),
            ),
            (
                "a directory replaced by a file, where the unit edits a file in it",
                |u| write(u, "k/x.txt"),
                |c| {
                    std::fs::remove_dir_all(c.join("k")).unwrap();
                    write(c, "k");
                },
                Blocked(&["k/x.txt"]),
            ),
            (
                "a file untracked by a staged delete, where the unit has a directory",
                |u| {
                    remove(u, "a.txt");
                    write(u, "a.txt/f.txt");
                },
                |c| at(c, &["rm", "-q", "--cached", "a.txt"]),
                Error,
            ),
            (
                "a file replaced by a directory, where the unit has a directory",
                |u| {
                    remove(u, "a.txt");
                    write(u, "a.txt/f.txt");
                },
                |c| {
                    remove(c, "a.txt");
                    write(c, "a.txt/g.txt");
                },
                Blocked(&["a.txt"]),
            ),
            (
                "a file replaced by a directory, where the unit deletes it",
                |u| remove(u, "a.txt"),
                |c| {
                    remove(c, "a.txt");
                    write(c, "a.txt/g.txt");
                },
                Blocked(&["a.txt"]),
            ),
            // What git status does not list, by a flag set on the index entry.
            (
                "an edited file marked assume-unchanged",
                |u| write(u, "a.txt"),
                |c| {
                    at(c, &["update-index", "--assume-unchanged", "a.txt"]);
                    write(c, "a.txt");
                },
                Blocked(&["a.txt"]),
            ),
            (
                "an edited file marked skip-worktree, beside an edited one",
                |u| {
                    write(u, "a.txt");
                    write(u, "b.txt");
                },
                |c| {
                    at(c, &["update-index", "--skip-worktree", "a.txt"]);
                    write(c, "a.txt");
                    write(c, "b.txt");
                },
                Blocked(&["a.txt", "b.txt"]),
            ),
            (
                "a file marked assume-unchanged and replaced by a directory",
                |u| write(u, "a.txt"),
                |c| {
                    at(c, &["update-index", "--assume-unchanged", "a.txt"]);
                    remove(c, "a.txt");
                    write(c, "a.txt/f.txt");
                },
                Blocked(&["a.txt"]),
            ),
            // The checkout holds b.txt in the way, and beside it what git does not refuse.
            (
                "beside a clean file marked assume-unchanged, and a marked one gone",
                |u| {
                    write(u, "a.txt");
                    write(u, "b.txt");
                    write(u, "k/x.txt");
                },
                |c| {
                    at(
                        c,
                        &["update-index", "--assume-unchanged", "a.txt", "k/x.txt"],
                    );
                    remove(c, "k/x.txt");
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside a file gone from the checkout alone",
                |u| {
                    write(u, "a.txt");
                    write(u, "b.txt");
                },
                |c| {
                    remove(c, "a.txt");
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside a staged edit equal to the unit's, edited again since",
                |u| {
                    write_at(u, "a.txt", b"same\n");
                    write(u, "b.txt");
                },
                |c| {
                    write_at(c, "a.txt", b"same\n");
                    at(c, &["add", "a.txt"]);
                    write(c, "a.txt");
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside a staged delete of a file the unit deletes",
                |u| {
                    remove(u, "a.txt");
                    write(u, "b.txt");
                },
                |c| {
                    at(c, &["rm", "-q", "a.txt"]);
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside a clean file the unit makes a directory",
                |u| {
                    remove(u, "a.txt");
                    write(u, "a.txt/f.txt");
                    write(u, "b.txt");
                },
                |c| write(c, "b.txt"),
                Blocked(&["b.txt"]),
            ),
            (
                "beside a clean file the unit edits, and edits the unit does not touch",
                |u| {
                    write(u, "a.txt");
                    write(u, "b.txt");
                },
                |c| {
                    write(c, "b.txt");
                    write(c, "k/x.txt");
                    write(c, "other.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside an ignored file the unit adds",
                |u| {
                    write(u, "ignored.txt");
                    write(u, "b.txt");
                },
                |c| {
                    write_at(c, ".git/info/exclude", b"ignored.txt\n");
                    write(c, "ignored.txt");
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "beside an ignored file the unit adds, its name read as pathspec magic",
                |u| {
                    write(u, ":ignored.txt");
                    write(u, "b.txt");
                },
                |c| {
                    write_at(c, ".git/info/exclude", b":ignored.txt\n");
                    write(c, ":ignored.txt");
                    write(c, "b.txt");
                },
                Blocked(&["b.txt"]),
            ),
            (
                "an index another git holds, and nothing in the way",
                |u| write(u, "a.txt"),
                |c| write_at(c, ".git/index.lock", b""),
                Error,
            ),
            (
                "a moved tip beside an edited file",
                |u| {
                    write(u, "a.txt");
                    write(u, "b.txt");
                },
                |c| {
                    write(c, "a.txt");
                    git_commit_all(c, "the tip moves");
                    write(c, "b.txt");
                },
                TipMoved,
            ),
            (
                "a moved tip under a merge not concluded",
                |u| write(u, "b.txt"),
                |c| stop(c, "s.txt", &["merge", "--no-ff", "--no-commit"]),
                Error,
            ),
            (
                "a moved tip under a squash in conflict",
                |u| write(u, "b.txt"),
                |c| stop(c, "a.txt", &["merge", "--squash"]),
                Error,
            ),
            (
                "a moved tip under a cherry-pick with nothing unmerged",
                |u| write(u, "b.txt"),
                |c| {
                    stop(c, "a.txt", &["cherry-pick"]);
                    at(c, &["add", "a.txt"]);
                },
                Error,
            ),
            (
                "a unit's branch that is gone",
                |u| write(u, "b.txt"),
                |c| at(c, &["update-ref", "-d", &format!("refs/heads/{UNIT}")]),
                Error,
            ),
        ];
        for (row, unit, checkout, ends) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            for file in ["a.txt", "b.txt", "k/x.txt"] {
                std::fs::create_dir_all(repo.path().join("k")).unwrap();
                write_at(repo.path(), file, format!("the base's {file}\n").as_bytes());
            }
            git_commit_all(repo.path(), "base");
            let (wt_path, wt) = temp_wt(&repo_path, UNIT);
            unit(&wt_path);
            git_commit_all(&wt_path, "the unit's work");
            checkout(repo.path());
            let tip = git(&repo_path, &["rev-parse", "HEAD"]).unwrap();

            let landed = wt.land();
            let expected = match ends {
                Blocked(paths) => Ok(LandOutcome::Blocked(
                    paths.iter().map(|p| p.to_string()).collect(),
                )),
                TipMoved => Ok(LandOutcome::TipMoved),
                // Git refuses the same landing again in the same words.
                Error => Err(step_failed(
                    format!("git merge --ff-only {UNIT}"),
                    run_git(&repo_path, &["merge", "--ff-only", UNIT]).unwrap_err(),
                )
                .to_string()),
            };
            assert_eq!(landed.map_err(|e| e.to_string()), expected, "{row}");
            assert_eq!(
                git(&repo_path, &["rev-parse", "HEAD"]).unwrap(),
                tip,
                "{row}: the run branch stays"
            );
        }
    }

    #[test]
    fn blob_at_reads_committed_content_and_none_when_absent_or_unresolvable() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        std::fs::write(repo.path().join("f.txt"), "hello\n").unwrap();
        run_git(p, &["add", "f.txt"]).unwrap();
        run_git(p, &["commit", "-q", "-m", "add f.txt"]).unwrap();

        assert_eq!(blob_at(p, "HEAD", "f.txt"), Some(b"hello\n".to_vec()));
        assert_eq!(blob_at(p, "HEAD", "missing.txt"), None);
        assert_eq!(blob_at(p, "no-such-ref", "f.txt"), None);
    }

    #[test]
    fn unit_branches_lists_only_rigger_u_branches_sorted() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        for name in ["rigger/u/zeta", "rigger/u/alpha", "rigger/review/panel-0"] {
            run_git(p, &["branch", name]).unwrap();
        }
        assert_eq!(
            unit_branches(p),
            vec!["rigger/u/alpha".to_string(), "rigger/u/zeta".to_string()],
            "sorted, and never a non-unit branch like rigger/review/*"
        );
    }

    #[test]
    fn creating_a_unit_worktree_writes_nothing_beside_it_under_the_scratch_root() {
        // Spec 125 criterion 4: rigger writes no toolchain's build configuration. Creating a
        // unit worktree under a scratch root leaves that root holding the worktree alone - no
        // `.cargo/config.toml` steering a build tool anywhere.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let root = tempfile::tempdir().unwrap();
        let wt = root.path().join("rigger-wt-unit-a");
        Worktree::create(&repo_path, wt.to_str().unwrap(), "rigger/u/unit-a", "").unwrap();
        let mut entries: Vec<String> = std::fs::read_dir(root.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        entries.sort();
        assert_eq!(entries, vec!["rigger-wt-unit-a".to_string()]);
    }

    #[test]
    fn sweep_orphan_scratch_roots_reclaims_only_roots_whose_decoded_repo_is_gone() {
        let cache = tempfile::tempdir().unwrap();
        let live_repo = tempfile::tempdir().unwrap();
        let live_path = live_repo.path().to_str().unwrap().to_string();
        let enc = |p: &str| crate::liveness::marker_filename(p).unwrap();
        let live = cache.path().join(enc(&live_path));
        let gone = cache
            .path()
            .join(enc(&format!("{live_path}/vanished-checkout")));
        let plain = cache.path().join("test-tmp");
        let relative = cache.path().join(enc("relative/repo"));
        for dir in [&live, &gone, &plain, &relative] {
            std::fs::create_dir_all(dir.join("cargo-target-x")).unwrap();
            std::fs::write(dir.join("cargo-target-x").join("f"), "x").unwrap();
        }
        let file = cache.path().join(enc("/some/where/absent"));
        std::fs::write(&file, "not a root").unwrap();
        assert_eq!(sweep_orphan_scratch_roots(cache.path()), 1);
        assert!(!gone.exists(), "a root whose repo is gone is reclaimed");
        assert!(live.exists(), "a root whose repo exists is kept");
        assert!(plain.exists(), "a name that is not an encoded path is kept");
        assert!(
            relative.exists(),
            "a name that decodes to a relative path is kept"
        );
        assert!(file.exists(), "a non-directory is kept");
        assert_eq!(sweep_orphan_scratch_roots(cache.path()), 0, "idempotent");
        assert_eq!(sweep_orphan_scratch_roots(&cache.path().join("absent")), 0);
    }

    #[test]
    fn creating_the_cache_default_scratch_root_reclaims_orphaned_siblings_but_a_configured_root_never_sweeps(
    ) {
        let xdg = tempfile::tempdir().unwrap();
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let rigger_dir = xdg.path().join("rigger");
        let orphan = rigger_dir
            .join(crate::liveness::marker_filename(&format!("{repo_path}-gone")).unwrap());
        std::fs::create_dir_all(orphan.join("rigger-wt-old")).unwrap();
        let xdg_os = Some(xdg.path().as_os_str().to_os_string());
        let root = scratch_root_with(&repo_path, "", None, xdg_os.clone(), None);
        assert_eq!(
            std::path::Path::new(&root),
            rigger_dir.join(crate::liveness::marker_filename(&repo_path).unwrap())
        );
        assert!(std::path::Path::new(&root).is_dir(), "the root is created");
        assert!(
            !orphan.exists(),
            "the default rung reclaims a sibling whose repo is gone"
        );
        std::fs::create_dir_all(orphan.join("rigger-wt-old")).unwrap();
        let configured = xdg.path().join("operator-chosen");
        let root2 = scratch_root_with(&repo_path, configured.to_str().unwrap(), None, xdg_os, None);
        assert_eq!(std::path::Path::new(&root2), configured);
        assert!(
            orphan.exists(),
            "an operator's configured root sweeps nothing"
        );
    }

    #[test]
    fn commit_ignores_conflict_marker_lookalike_text_in_an_untouched_tracked_file() {
        // Spec 89, criterion 1, round 2 fix
        // (adv-u89c1-conflict-marker-scan-is-repo-wide-content-not-diff-scoped-false-positive):
        // the guard is scoped to THIS commit's own touched/unmerged paths, never an
        // unconditional whole-tracked-tree scan. A pre-existing, ALREADY-committed file this
        // commit never touches - here a document showing a complete conflict-marker set, the
        // same lines a real conflict leaves - must never block an unrelated commit anywhere
        // else in the repo.
        // `commit_refuses_when_tracked_content_carries_conflict_marker_text` above pins the
        // opposite case (the guard MUST still catch marker text in a file THIS commit does
        // touch); this test is its negative-space twin.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(
            &repo_path,
            wt_path.to_str().unwrap(),
            "rigger/marker-lookalike",
            "",
        )
        .unwrap();

        // Seed the lookalike file via raw git, bypassing `Worktree::commit` entirely, so it
        // lands as ALREADY-committed history this test's own commit call below never touches -
        // exactly like any other pre-existing file elsewhere in a real repo.
        const SHOWN: &str = "Markers look like:\n<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n";
        std::fs::write(wt_path.join("notes.md"), SHOWN).unwrap();
        git(wt_path.to_str().unwrap(), &["add", "notes.md"]).unwrap();
        git(
            wt_path.to_str().unwrap(),
            &["commit", "-m", "seed a document showing a marker set"],
        )
        .unwrap();

        // A real edit to a DIFFERENT, unrelated file - the only thing this commit touches.
        std::fs::write(wt_path.join("other.txt"), "hello\n").unwrap();
        let sha = wt
            .commit("rigger: touch an unrelated file")
            .expect("a lookalike elsewhere in the repo must never block this commit");
        assert!(!sha.is_empty(), "the commit must actually land");
        assert_eq!(
            std::fs::read_to_string(wt_path.join("notes.md")).unwrap(),
            SHOWN,
            "the untouched lookalike file is unchanged"
        );
    }

    #[test]
    fn integrate_conflict_is_idempotent_on_a_crash_resumed_worktree() {
        // Spec 88, criterion 1, CONSTRAINTS WALK: "the merge is worktree state, not log state" -
        // a re-park that re-enters integrate() on a worktree ALREADY carrying an in-progress
        // merge (a crash between the first conflict and the resolving commit) must never
        // re-invoke `git merge` (which git refuses on a tree with unmerged paths) and must read
        // the SAME conflict list back from the worktree, not error.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wa = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let a = Worktree::create(&repo_path, wa.to_str().unwrap(), "rigger/u/a", "").unwrap();
        let b = Worktree::create(&repo_path, wb.to_str().unwrap(), "rigger/u/b", "").unwrap();
        std::fs::write(wa.join("shared.txt"), "A version\n").unwrap();
        a.integrate("rigger: integrate a").unwrap().expect_merged();
        std::fs::write(wb.join("shared.txt"), "B version\n").unwrap();

        let first = b.integrate("rigger: integrate b").unwrap();
        let IntegrateOutcome::Conflict(first_paths) = first else {
            panic!("expected a conflict");
        };

        // Re-enter exactly as a resumed step would, with nothing resolved yet.
        let second = b.integrate("rigger: integrate b (resumed)").unwrap();
        let IntegrateOutcome::Conflict(second_paths) = second else {
            panic!("a re-entered integrate on an unresolved conflict must still report Conflict");
        };
        assert_eq!(
            first_paths, second_paths,
            "the re-entered call reads the identical conflict list from worktree state"
        );
        assert!(
            b.merge_in_progress(),
            "the in-progress merge survives the idempotent re-entry untouched"
        );
    }

    /// A merge's finalize commit takes no conflict-marker text the merge introduced
    /// (op-105-merge-finalize-refuses-markers) and lands nowhere but the unit's branch: a
    /// resolution staged with markers still in it, or staged with them and cleared only in the
    /// worktree (the commit takes the index), is a `Conflict` naming the path; a HEAD moved off
    /// the unit's branch while the merge stays in progress is refused in [`commit_refusal`]'s
    /// own words; either way the merge is left in progress and nothing is committed. A
    /// resolution keeping the complete marker set both parents carry at that path (a document
    /// showing one) finalizes clean; one staging a conflict hunk git wrote around that set is a
    /// `Conflict`, the hunk's own start and end lines standing in no set either parent carries.
    #[test]
    fn a_merge_finalize_refuses_marker_text_the_merge_introduced_and_no_line_a_parent_carries() {
        // What every version of the file starts with: a marker set it shows, and a Setext title.
        const SHOWN: &str =
            "Markers look like:\n<<<<<<< ours\nx\n=======\ny\n>>>>>>> theirs\n\nTitle\n=======\n";
        // What the finalize answers.
        enum Finalize {
            Conflict,
            Commits,
            Refused,
        }
        // What is done to the unit's tree once the resolution is staged.
        fn stays(_: &str) {}
        fn onto_another_branch(dir: &str) {
            run_git(dir, &["branch", "elsewhere"]).unwrap();
            run_git(dir, &["symbolic-ref", "HEAD", "refs/heads/elsewhere"]).unwrap();
        }
        fn detached_in_place(dir: &str) {
            run_git(dir, &["update-ref", "--no-deref", "HEAD", "HEAD"]).unwrap();
        }
        let resolved = format!("{SHOWN}A and B\n");
        // A hunk git wrote with the set both parents carry on its one side, staged as resolved.
        let hunk_around_the_set = "Markers look like:\n<<<<<<< HEAD\n<<<<<<< ours\nx\n=======\n\
                                   y\n>>>>>>> theirs\n=======\n>>>>>>> unit\n\nTitle\n=======\n\
                                   A and B\n";
        // (row, what the resolver stages - `None` is the file as the merge left it - what it
        // then leaves in the worktree unstaged, what is then done to the tree, the finalize's
        // answer)
        type Row<'a> = (
            &'static str,
            Option<&'a str>,
            Option<&'a str>,
            fn(&str),
            Finalize,
        );
        let rows: [Row; 6] = [
            (
                "a resolution still carrying the markers",
                None,
                None,
                stays,
                Finalize::Conflict,
            ),
            (
                "a hunk around the marker set both parents carry, staged",
                Some(hunk_around_the_set),
                None,
                stays,
                Finalize::Conflict,
            ),
            (
                "markers staged and cleared only in the worktree",
                None,
                Some(resolved.as_str()),
                stays,
                Finalize::Conflict,
            ),
            (
                "a resolution keeping the marker set both parents carry",
                Some(resolved.as_str()),
                None,
                stays,
                Finalize::Commits,
            ),
            (
                "HEAD pointed at another branch, MERGE_HEAD in place",
                Some(resolved.as_str()),
                None,
                onto_another_branch,
                Finalize::Refused,
            ),
            (
                "HEAD detached in place, MERGE_HEAD in place",
                Some(resolved.as_str()),
                None,
                detached_in_place,
                Finalize::Refused,
            ),
        ];
        for (row, staged, unstaged, then, want) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            std::fs::write(repo.path().join("notes.md"), format!("{SHOWN}base\n")).unwrap();
            run_git(&repo_path, &["add", "notes.md"]).unwrap();
            run_git(&repo_path, &["commit", "-q", "-m", "seed notes"]).unwrap();
            // Each side commits its edit with git itself, as a person's commit on the branch.
            let edit = |dir: &std::path::Path, body: &str| {
                std::fs::write(dir.join("notes.md"), format!("{SHOWN}{body}\n")).unwrap();
                git(dir.to_str().unwrap(), &["commit", "-q", "-am", body]).unwrap();
            };
            let (wa, a) = temp_wt(&repo_path, "rigger/u/a");
            let (wb, b) = temp_wt(&repo_path, "rigger/u/b");
            edit(&wa, "A");
            a.integrate("rigger: integrate a").unwrap().expect_merged();
            edit(&wb, "B");
            let Ok(MergeOutcome::Conflict(first)) = b.merge_into_worktree("rigger: integrate b")
            else {
                panic!("{row}: the divergent edit must conflict first");
            };
            assert_eq!(first, ["notes.md"], "{row}");
            let wb_dir = wb.to_str().unwrap();
            if let Some(content) = staged {
                std::fs::write(wb.join("notes.md"), content).unwrap();
            }
            git(wb_dir, &["add", "notes.md"]).unwrap();
            if let Some(content) = unstaged {
                std::fs::write(wb.join("notes.md"), content).unwrap();
            }
            then(wb_dir);
            let tip = || branch_tip(&repo_path, "rigger/u/b").unwrap();
            let head = || git(wb_dir, &["rev-parse", "HEAD"]).unwrap();
            let (tip_before, head_before) = (tip(), head());
            let refusal = commit_refusal(wb_dir, "rigger/u/b").unwrap();

            let outcome = b.merge_into_worktree("rigger: integrate b");
            let tip_after = tip();
            match (outcome, want) {
                (Ok(MergeOutcome::Conflict(paths)), Finalize::Conflict) => {
                    assert_eq!(paths, ["notes.md"], "{row}: the conflict names the path");
                    assert_eq!(tip_after, tip_before, "{row}: no marker commit lands");
                    assert!(b.merge_in_progress(), "{row}: the merge stays in progress");
                }
                (Ok(MergeOutcome::Ready(commit)), Finalize::Commits) => {
                    assert_eq!(commit, tip_after, "{row}: the merge commits");
                    assert_eq!(
                        git(&repo_path, &["show", "rigger/u/b:notes.md"]).unwrap(),
                        resolved,
                        "{row}: the unit branch holds the resolution"
                    );
                }
                (Err(StepError::Refused(why)), Finalize::Refused) => {
                    assert_eq!(
                        Some(why),
                        refusal,
                        "{row}: refused in the commit's own words"
                    );
                    assert_eq!(tip_after, tip_before, "{row}: the unit branch is unmoved");
                    assert_eq!(head(), head_before, "{row}: nothing is committed at HEAD");
                    assert!(b.merge_in_progress(), "{row}: the merge stays in progress");
                }
                (Ok(MergeOutcome::Conflict(paths)), _) => {
                    panic!("{row}: the finalize answered a conflict in {paths:?}")
                }
                (Ok(MergeOutcome::Ready(commit)), _) => {
                    panic!("{row}: the finalize committed {commit}")
                }
                (Err(e), _) => panic!("{row}: the finalize failed: {e:?}"),
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn integrate_reports_a_non_content_merge_failure_instead_of_silently_landing_a_stale_branch() {
        // Spec 88, criterion 1, operator ruling op-u88c1-round-1-conflict-resolution-is-a-
        // parked-spawn-not-an-inline-loop, point (e): "Every worktree git result is checked: a
        // non-content failure of merge --no-commit ... is an integration ERROR ..., never a
        // silent fall-through that lands an unvalidated branch." (sdet-u88c1-worktree-merge-
        // result-discarded). `git merge --no-commit --no-ff` can fail for a reason that leaves
        // BOTH `conflicting_paths()` and `merge_in_progress()` at their ordinary "nothing to
        // do" defaults - a stray untracked, non-regular file (a build tool's leftover FIFO or
        // socket, say) at a path the run branch's tip newly tracks makes git refuse outright
        // ("untracked working tree files would be overwritten"), with no MERGE_HEAD and no
        // unmerged path ever created. `Worktree::commit`'s own `git add -A` (always run first)
        // cannot sweep it into the unit's own commit first (unlike a plain regular file) - `git
        // add` has no blob to record for a FIFO, so `git status`/`add -A` never even see it -
        // which is exactly what makes this reachable via the ordinary call sequence, not a
        // fabricated repository state. Reading only worktree state (as every other outcome in
        // this function correctly does) cannot distinguish that from "nothing changed", so
        // discarding this command's own Result silently falls through to landing the unit's
        // branch UNCHANGED - never actually merging the run branch's new content in at all.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        // b branches off the CURRENT base first, so its own history never learns about
        // "clash.rs" - only the run branch's tip (landed directly below) tracks it.
        let b = Worktree::create(&repo_path, wb.to_str().unwrap(), "rigger/u/b", "").unwrap();

        // Land "clash.rs" on the run branch directly (simulating a sibling unit's own
        // already-integrated work).
        std::fs::write(repo.path().join("clash.rs"), "FROM_A\n").unwrap();
        run_git(&repo_path, &["add", "--", "clash.rs"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "a lands clash.rs"]).unwrap();

        std::fs::write(wb.join("b.rs"), "B_WORK\n").unwrap();
        b.commit("rigger: b's own work").unwrap();
        // A stray untracked FIFO at the exact path the run branch's tip now carries - `git
        // add -A` cannot stage a non-regular file, so it stays genuinely untracked (invisible
        // to `git status`, even) all the way to the merge attempt below; git itself (not this
        // crate) then refuses to clobber it.
        assert!(
            std::process::Command::new("mkfifo")
                .arg(wb.join("clash.rs"))
                .status()
                .unwrap()
                .success(),
            "test setup: mkfifo must succeed"
        );

        // Git ran and refused the merge (exit 2): the unit's own tree is in the way.
        let err = match b.integrate("rigger: integrate b") {
            Err(StepError::Refused(e)) => e,
            Err(other) => panic!("git refusing the merge over the tree is a refusal: {other:?}"),
            Ok(IntegrateOutcome::Merged(c)) => panic!(
                "a non-content git failure must surface as an Err, never a silent Merged({c:?})"
            ),
            Ok(IntegrateOutcome::Conflict(paths)) => panic!(
                "a non-content git failure is not a real content conflict, got Conflict({paths:?})"
            ),
        };
        assert!(
            err.contains("clash.rs") || err.to_lowercase().contains("untracked"),
            "the real git failure must propagate, not a fabricated message: {err}"
        );
        // The stray FIFO is exactly what git itself refused to touch - proof this is the real
        // git refusal, not some other failure.
        use std::os::unix::fs::FileTypeExt;
        assert!(
            std::fs::symlink_metadata(wb.join("clash.rs"))
                .unwrap()
                .file_type()
                .is_fifo(),
            "git's own refusal leaves the stray file untouched"
        );
        assert!(
            !b.merge_in_progress(),
            "git refused before ever starting the merge - no MERGE_HEAD to speak of"
        );
    }

    #[test]
    fn integrate_propagates_a_genuine_commit_failure_finalizing_a_resolved_merge_instead_of_treating_it_as_a_no_op(
    ) {
        // `merge_into_worktree` takes a failed finalizing `git commit --no-edit` as a benign
        // no-op ONLY where no merge is left in progress and the index holds nothing HEAD does
        // not. Any OTHER failure - a signing failure, disk full -
        // must propagate as a genuine `Err`, never be silently swallowed as if the merge had
        // finished; swallowing it would let `integrate` fall through to `git merge --no-edit`
        // on the run branch believing a merge commit exists that was never actually made.
        // Injected via a permission-denied object write, not a refusing hook: this finalizing
        // commit is rigger's own merge-conclusion bookkeeping, so it now runs `--no-verify`
        // (d-checkin-rigger-own-commits-bypass-hooks) and a hook is no longer an available
        // failure instrument here. A forced signing failure is not available either - per
        // spec 90, the whole suite runs under the hermetic test-git runner's own commit-signing
        // suppression (see `tests/hermetic_test_git_audit.rs`), the SOLE authority for that
        // override, so a repo-local config can never re-enable signing here. A read-only object
        // database is an OS-level failure that override does not touch, so it still proves a
        // genuine, unrelated failure propagates.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wa = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let a = Worktree::create(&repo_path, wa.to_str().unwrap(), "rigger/u/a", "").unwrap();
        let b = Worktree::create(&repo_path, wb.to_str().unwrap(), "rigger/u/b", "").unwrap();
        std::fs::write(wa.join("shared.txt"), "A version\n").unwrap();
        a.integrate("rigger: integrate a").unwrap().expect_merged();
        std::fs::write(wb.join("shared.txt"), "B version\n").unwrap();
        b.commit("rigger: b's own work").unwrap();
        match b.integrate("rigger: integrate b").unwrap() {
            IntegrateOutcome::Conflict(_) => {}
            IntegrateOutcome::Merged(_) => panic!("a divergent add/add merge must conflict"),
        }
        assert!(b.merge_in_progress());

        // Resolve the conflict for real, to content that differs from both sides so the
        // finalizing commit is never itself a no-op.
        std::fs::write(wb.join("shared.txt"), "RESOLVED\n").unwrap();
        run_git(wb.to_str().unwrap(), &["add", "--", "shared.txt"]).unwrap();

        // A worktree's object database is the MAIN repo's (git worktree add shares one
        // `.git/objects`) - strip write permission from it so the finalizing commit cannot
        // write its new tree/commit objects: a genuine, unrelated, OS-level failure. Every
        // directory UNDER it is stripped too, not `objects` alone: git writes a loose object
        // as a temp file inside its two-hex-digit fan-out directory (`objects/xx/`) and
        // renames it there, so a read-only `objects` only stops git creating a NEW fan-out
        // directory. Whether the new tree's and commit's fan-out directories already exist
        // from earlier objects turns on the commit's timestamp-dependent hash, so stripping
        // `objects` alone made the commit fail only at random.
        let objects_dir = repo.path().join(".git").join("objects");
        #[cfg(unix)]
        let stripped = {
            use std::os::unix::fs::PermissionsExt;
            let mut dirs = vec![objects_dir.clone()];
            let mut next = 0;
            while next < dirs.len() {
                for entry in std::fs::read_dir(&dirs[next]).unwrap() {
                    let entry = entry.unwrap();
                    if entry.file_type().unwrap().is_dir() {
                        dirs.push(entry.path());
                    }
                }
                next += 1;
            }
            for dir in &dirs {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).unwrap();
            }
            dirs
        };

        let result = b.integrate("rigger: integrate b (finalize)");

        // Restore write permission on every stripped directory before any assertion can panic
        // and before `repo` drops - otherwise the read-only directories would make its own
        // teardown fail.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in &stripped {
                std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }

        // Git answers an object store it cannot write with an error it returns (exit 1), not
        // one it dies on: a refusal, which reaches the conductor as the stage's failure.
        let err = match result {
            Err(StepError::Refused(e)) => e,
            Err(other) => panic!("a commit git returns an error on is a refusal: {other:?}"),
            Ok(_) => panic!("a genuine commit failure must surface as an Err, not a silent no-op"),
        };
        assert!(
            err.contains("insufficient permission"),
            "the real failure must propagate verbatim: {err}"
        );
        assert!(
            b.merge_in_progress(),
            "a failed finalize must leave the merge in progress, not silently drop it"
        );
    }

    #[test]
    fn integrate_finalizes_a_divergent_merge_that_nets_to_an_empty_commit_when_both_sides_converge_on_identical_content(
    ) {
        // The MIRROR of the genuine-failure test above: two worktrees branch off the SAME base and independently add the SAME file with IDENTICAL content (an honest
        // duplicate fix, not a conflict). Git's 3-way merge resolves "both sides added the
        // same content" cleanly (no markers), but because the histories diverged, `--no-ff`
        // still requires a merge commit for lineage - and because the resulting tree is
        // byte-identical to the unit's own current HEAD, that commit records no change of its
        // own. It must still finalize as a
        // successful [`IntegrateOutcome::Merged`] - never surfaced as a conflict, and never
        // silently dropped without ever finalizing the merge commit either.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wa = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wb = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let a = Worktree::create(&repo_path, wa.to_str().unwrap(), "rigger/u/a", "").unwrap();
        let b = Worktree::create(&repo_path, wb.to_str().unwrap(), "rigger/u/b", "").unwrap();

        std::fs::write(wa.join("shared.txt"), "identical\n").unwrap();
        std::fs::write(wb.join("shared.txt"), "identical\n").unwrap();
        a.integrate("rigger: integrate a").unwrap().expect_merged();
        b.commit("rigger: b's own work").unwrap();

        let commit = match b.integrate("rigger: integrate b").unwrap() {
            IntegrateOutcome::Merged(c) => c,
            IntegrateOutcome::Conflict(paths) => panic!(
                "both sides adding IDENTICAL content must merge cleanly, not conflict: {paths:?}"
            ),
        };
        assert!(
            !commit.is_empty(),
            "a real merge commit hash is still returned, even though its content is empty"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
            "identical\n",
            "the run branch carries the converged content either way"
        );
        assert!(
            !b.merge_in_progress(),
            "the merge must be finalized (MERGE_HEAD cleared), not left dangling"
        );
    }

    /// A merge whose result is the unit's own tree is still a commit to make: while git cannot make
    /// it (another git holds the index), finalizing it is git's error and the merge stays in
    /// progress, and once git can, the merge commit is made with both its parents.
    #[test]
    fn a_merge_that_changes_nothing_is_finalized_or_fails_and_is_never_nothing_to_commit() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap();
        let (wt_path, wt) = temp_wt(repo_path, "rigger/u/same");
        let wt_dir = wt_path.to_str().unwrap();
        for root in [repo.path(), wt_path.as_path()] {
            write_at(root, "same.txt", b"identical\n");
        }
        git_commit_all(repo_path, "the run's work");
        git_commit_all(wt_dir, "the unit's work");
        let head = |dir: &str| git(dir, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        let (run, unit) = (head(repo_path), head(wt_dir));
        run_git(wt_dir, &["merge", "--no-commit", "--no-ff", &run]).unwrap();
        let lock = git(wt_dir, &["rev-parse", "--git-path", "index.lock"]).unwrap();
        let lock = wt_path.join(lock.trim());
        std::fs::write(&lock, "").unwrap();

        match wt.merge_into_worktree("rigger: integrate") {
            Err(StepError::Unanswered(Error(why))) => {
                assert_eq!(why.lines().next(), Some("commit merge failed"))
            }
            other => panic!("the merge git could not conclude: {:?}", other.map(drop)),
        }
        assert_eq!((head(wt_dir), wt.merge_in_progress()), (unit.clone(), true));

        std::fs::remove_file(&lock).unwrap();
        let merged = match wt.merge_into_worktree("rigger: integrate") {
            Ok(MergeOutcome::Ready(merged)) => merged,
            other => panic!("the merge is concluded: {:?}", other.map(drop)),
        };
        assert_eq!(parents_of(wt_dir, &merged), [unit, run]);
        assert!(!wt.merge_in_progress());
        wt.remove().unwrap();
    }

    #[test]
    fn commits_since_base_lists_this_branchs_own_commits_oldest_first() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        // No commits beyond base yet.
        assert_eq!(wt.commits_since_base().unwrap(), Vec::<String>::new());

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-foo.md"), "amend one\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "amend one"],
        )
        .unwrap();
        let first = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        std::fs::write(wt_path.join("specs").join("90-foo.md"), "amend two\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "amend two"],
        )
        .unwrap();
        let second = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        assert_eq!(
            wt.commits_since_base().unwrap(),
            vec![first, second],
            "oldest-first, exactly the two commits beyond the run branch's HEAD"
        );
        wt.remove().unwrap();
    }

    /// Writes `bytes` to `path` under `root`.
    fn write_at(root: &std::path::Path, path: &str, bytes: &[u8]) {
        std::fs::write(root.join(path), bytes).unwrap();
    }

    #[test]
    fn diff_files_reads_each_changed_files_status_counts_and_patch_since_the_fork_point() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let moved = "a line long enough for git to find the file again\n".repeat(4);
        write_at(repo.path(), "kept.txt", b"a\nb\nc\n");
        write_at(repo.path(), "gone.txt", b"bye\n");
        write_at(repo.path(), "before.txt", moved.as_bytes());
        write_at(repo.path(), "blob.bin", b"\0\x01\x02");
        git_commit_all(&repo_path, "base");
        let fork = git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
        let fork = fork.trim();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/packet");
        let dir = wt_path.to_str().unwrap();
        write_at(&wt_path, "kept.txt", b"a\nB\nc\n");
        write_at(&wt_path, "added.txt", b"one\ntwo\n");
        std::fs::remove_file(wt_path.join("gone.txt")).unwrap();
        git_commit_all(dir, "unit change one");
        std::fs::rename(wt_path.join("before.txt"), wt_path.join("after.txt")).unwrap();
        write_at(&wt_path, "blob.bin", b"\0\x03\x04");
        git_commit_all(dir, "unit change two");
        // Another unit lands on the run branch meanwhile: the fork point stays where this
        // unit branched, and that unit's file is no part of this one's diff.
        write_at(repo.path(), "other.txt", b"other\n");
        git_commit_all(&repo_path, "another unit");

        assert_eq!(wt.fork_point("HEAD").unwrap(), fork);
        let files = wt.diff_files(fork, "HEAD").unwrap();
        // (path, status, path before the change, lines added and removed, a line its patch holds)
        type Row = (
            &'static str,
            char,
            Option<&'static str>,
            Option<(u32, u32)>,
            &'static str,
        );
        let rows: [Row; 5] = [
            ("added.txt", 'A', None, Some((2, 0)), "\n+two\n"),
            (
                "after.txt",
                'R',
                Some("before.txt"),
                Some((0, 0)),
                "\nrename to after.txt\n",
            ),
            ("blob.bin", 'M', None, None, "\nBinary files "),
            ("gone.txt", 'D', None, Some((0, 1)), "\n-bye\n"),
            ("kept.txt", 'M', None, Some((1, 1)), "\n+B\n"),
        ];
        let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, rows.map(|row| row.0));
        for (file, (path, status, old_path, lines, holds)) in files.iter().zip(rows) {
            let read = (file.status, file.old_path.as_deref(), file.lines);
            assert_eq!(read, (status, old_path, lines), "{path}");
            assert!(
                file.patch.starts_with("diff --git ") && file.patch.contains(holds),
                "{path}'s patch is its own section, holding {holds:?}: {}",
                file.patch
            );
        }
        assert_eq!(wt.diff_files(fork, fork).unwrap(), Vec::new(), "no change");
        let subjects: Vec<String> = wt
            .commits_between(fork, "HEAD")
            .unwrap()
            .into_iter()
            .map(|c| c.subject)
            .collect();
        assert_eq!(subjects, ["unit change one", "unit change two"]);
        wt.remove().unwrap();
    }

    /// git writes a change between a file and a symlink as a deletion and a creation, two
    /// patch sections for its one changed path.
    #[cfg(unix)]
    #[test]
    fn diff_files_reads_a_type_change_as_one_file_holding_both_its_sections() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        write_at(repo.path(), "link", b"was a file\n");
        write_at(repo.path(), "next.txt", b"x\n");
        git_commit_all(&repo_path, "base");
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/typechange");
        std::fs::remove_file(wt_path.join("link")).unwrap();
        std::os::unix::fs::symlink("next.txt", wt_path.join("link")).unwrap();
        write_at(&wt_path, "next.txt", b"y\n");
        git_commit_all(wt_path.to_str().unwrap(), "type change");

        let fork = wt.fork_point("HEAD").unwrap();
        let files = wt.diff_files(&fork, "HEAD").unwrap();
        let read: Vec<(&str, char, usize)> = files
            .iter()
            .map(|f| {
                (
                    f.path.as_str(),
                    f.status,
                    f.patch.matches("diff --git ").count(),
                )
            })
            .collect();
        assert_eq!(read, [("link", 'T', 2), ("next.txt", 'M', 1)]);
        wt.remove().unwrap();
    }

    /// A [`FileDiff`] for the tables below.
    fn file_diff(
        path: &str,
        old_path: Option<&str>,
        status: char,
        lines: Option<(u32, u32)>,
        patch: &str,
    ) -> FileDiff {
        FileDiff {
            path: path.to_string(),
            old_path: old_path.map(str::to_string),
            status,
            lines,
            patch: patch.to_string(),
        }
    }

    /// A diff's three reads make its files only when they list the same files: each entry of
    /// the statuses takes the next count and the next patch section, a type change two
    /// sections, and the files sort by path; a count or a section too many or too few, or
    /// statuses that end inside an entry, make none, never a misattributed or empty patch.
    #[test]
    fn file_diffs_are_made_only_from_reads_that_agree() {
        let (a, b) = ("diff --git a/a b/a\n+x\n", "diff --git a/b b/b\n-y\n");
        let (gone, made) = ("diff --git a/l b/l\n-was\n", "diff --git a/l b/l\n+now\n");
        let both = format!("{a}{b}");
        let type_change = format!("{gone}{made}");
        // (case, statuses, counts, patch, the files they make)
        type Row<'a> = (&'a str, &'a str, &'a str, &'a str, Option<Vec<FileDiff>>);
        let cases: [Row; 12] = [
            ("no change", "", "", "", Some(Vec::new())),
            (
                "one modified file",
                "M\0a\0",
                "1\t0\ta\0",
                a,
                Some(vec![file_diff("a", None, 'M', Some((1, 0)), a)]),
            ),
            (
                "a rename names both its paths",
                "R100\0old\0new\0",
                "0\t0\t\0old\0new\0",
                "diff --git a/old b/new\nrename to new\n",
                Some(vec![file_diff(
                    "new",
                    Some("old"),
                    'R',
                    Some((0, 0)),
                    "diff --git a/old b/new\nrename to new\n",
                )]),
            ),
            (
                "a binary file has no line counts",
                "M\0a\0",
                "-\t-\ta\0",
                a,
                Some(vec![file_diff("a", None, 'M', None, a)]),
            ),
            (
                "a type change takes two sections",
                "T\0l\0",
                "1\t1\tl\0",
                &type_change,
                Some(vec![file_diff("l", None, 'T', Some((1, 1)), &type_change)]),
            ),
            (
                "files sort by path, each keeping its own count and section",
                "D\0b\0M\0a\0",
                concat!("0\t1\tb\0", "1\t0\ta\0"),
                &format!("{b}{a}"),
                Some(vec![
                    file_diff("a", None, 'M', Some((1, 0)), a),
                    file_diff("b", None, 'D', Some((0, 1)), b),
                ]),
            ),
            ("a count too few", "M\0a\0M\0b\0", "1\t0\ta\0", &both, None),
            (
                "a count too many",
                "M\0a\0",
                concat!("1\t0\ta\0", "0\t1\tb\0"),
                a,
                None,
            ),
            ("a section too many", "M\0a\0", "1\t0\ta\0", &both, None),
            (
                "a section too few",
                "M\0a\0D\0b\0",
                concat!("1\t0\ta\0", "0\t1\tb\0"),
                a,
                None,
            ),
            (
                "a type change with one section",
                "T\0l\0",
                "1\t1\tl\0",
                gone,
                None,
            ),
            (
                "statuses that end inside a rename",
                "R100\0old\0",
                "0\t0\t\0old\0new\0",
                "diff --git a/old b/new\n",
                None,
            ),
        ];
        for (case, statuses, counts, patch, expected) in cases {
            assert_eq!(file_diffs(statuses, counts, patch), expected, "{case}");
        }
    }

    /// A patch splits at each line that opens with `diff --git `, every byte of a section kept:
    /// a CRLF line, git's no-newline marker, a last line with no newline and a hunk line that
    /// holds a header's text after its prefix all stay inside their section, and text before
    /// the first header belongs to none.
    #[test]
    fn patch_sections_split_only_at_a_header_line() {
        let crlf = "diff --git a/c b/c\n@@ -1 +1 @@\n-a\r\n+B\r\n";
        let tail = concat!(
            "diff --git a/t b/t\n-x\n\\ No newline at end of file\n",
            "+y\n\\ No newline at end of file\n"
        );
        let cases: [(&str, String, Vec<&str>); 6] = [
            ("no patch", String::new(), Vec::new()),
            ("CRLF lines", format!("{crlf}{tail}"), vec![crlf, tail]),
            (
                "a hunk line holding a header's text",
                "diff --git a/a b/a\n+diff --git a/x b/x\n".to_string(),
                vec!["diff --git a/a b/a\n+diff --git a/x b/x\n"],
            ),
            (
                "a last line with no newline",
                format!("{tail}diff --git a/u b/u\n+z"),
                vec![tail, "diff --git a/u b/u\n+z"],
            ),
            (
                "text before the first header",
                format!("warning: noise\n{crlf}"),
                vec![crlf],
            ),
            (
                "a header after a CR-ended line",
                format!("{crlf}\r\ndiff --git a/d b/d\n"),
                vec![
                    "diff --git a/c b/c\n@@ -1 +1 @@\n-a\r\n+B\r\n\r\n",
                    "diff --git a/d b/d\n",
                ],
            ),
        ];
        for (case, patch, expected) in cases {
            assert_eq!(patch_sections(&patch), expected, "{case}");
        }
    }

    /// A real diff keeps a CRLF line and git's no-newline marker in the patch of the file that
    /// holds them, with that file's own line counts.
    #[test]
    fn diff_files_keep_a_crlf_line_and_a_missing_final_newline_in_their_own_patch() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["config", "core.autocrlf", "false"]).unwrap();
        write_at(repo.path(), "crlf.txt", b"a\r\nb\r\n");
        write_at(repo.path(), "tail.txt", b"x");
        git_commit_all(&repo_path, "base");
        let fork = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/endings");
        write_at(&wt_path, "crlf.txt", b"a\r\nB\r\n");
        write_at(&wt_path, "tail.txt", b"y");
        git_commit_all(wt_path.to_str().unwrap(), "endings");

        let files = wt.diff_files(&fork, "HEAD").unwrap();
        // (path, its line counts, whether its patch holds its own ending)
        type Read<'a> = (&'a str, Option<(u32, u32)>, bool);
        let read: Vec<Read> = files
            .iter()
            .map(|f| {
                let holds = match f.path.as_str() {
                    "crlf.txt" => "\n-b\r\n+B\r\n",
                    _ => concat!(
                        "\n-x\n\\ No newline at end of file\n",
                        "+y\n\\ No newline at end of file\n"
                    ),
                };
                (f.path.as_str(), f.lines, f.patch.ends_with(holds))
            })
            .collect();
        assert_eq!(
            read,
            [
                ("crlf.txt", Some((1, 1)), true),
                ("tail.txt", Some((1, 1)), true)
            ]
        );
        wt.remove().unwrap();
    }

    /// `diff_names`, `diff_files` and [`paths_changed_since`] spell every path alike, as git
    /// stores it: a path with spaces, a tab, non-ASCII characters or a newline reads raw
    /// through each, never C-quoted by one of them, so a path matched across them is one path.
    #[cfg(unix)]
    #[test]
    fn every_diff_read_spells_a_path_as_git_stores_it() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let fork = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/spelling");
        let dir = wt_path.to_str().unwrap();
        let paths = [
            "dir with space/\u{e9}t\u{e9}.rs",
            "new\nline.rs",
            "plain.rs",
            "tab\there.rs",
        ];
        std::fs::create_dir_all(wt_path.join("dir with space")).unwrap();
        for path in paths {
            write_at(&wt_path, path, b"x\n");
        }
        git_commit_all(dir, "odd paths");

        let mut expected = paths.map(String::from).to_vec();
        expected.sort();
        let files: Vec<String> = wt
            .diff_files(&fork, "HEAD")
            .unwrap()
            .into_iter()
            .map(|f| f.path)
            .collect();
        assert_eq!(
            wt.diff_names(&fork, DiffMode::Direct).unwrap(),
            expected,
            "diff_names"
        );
        assert_eq!(files, expected, "diff_files");
        assert_eq!(
            paths_changed_since(dir, &fork).unwrap(),
            expected,
            "paths_changed_since"
        );
        wt.remove().unwrap();
    }

    /// [`files_changed_since`] names each file a tree changed since a commit, committed or not:
    /// every file of a new directory by itself, and a rename under both its names, where
    /// [`paths_changed_since`] names the directory and the new name alone. A file git ignores is
    /// named by neither.
    #[test]
    fn files_changed_since_names_each_file_committed_or_not() {
        type Work = fn(&std::path::Path);
        fn commit(dir: &std::path::Path) {
            git_commit_all(dir.to_str().unwrap(), "work");
        }
        // (what the tree did since the commit, the work, each file, the paths)
        type Row = (
            &'static str,
            Work,
            &'static [&'static str],
            &'static [&'static str],
        );
        let rows: [Row; 8] = [
            ("nothing", |_| {}, &[], &[]),
            (
                "a commit adding a directory",
                |dir| {
                    std::fs::create_dir(dir.join("new")).unwrap();
                    write_at(dir, "new/one.rs", b"1\n");
                    write_at(dir, "new/two.rs", b"2\n");
                    commit(dir);
                },
                &["new/one.rs", "new/two.rs"],
                &["new/one.rs", "new/two.rs"],
            ),
            (
                "a new directory left uncommitted",
                |dir| {
                    std::fs::create_dir(dir.join("new")).unwrap();
                    write_at(dir, "new/one.rs", b"1\n");
                    write_at(dir, "new/two.rs", b"2\n");
                },
                &["new/one.rs", "new/two.rs"],
                &["new/"],
            ),
            (
                "one file committed, then edited again beside another edit",
                |dir| {
                    write_at(dir, "kept.rs", b"kept, edited\n");
                    commit(dir);
                    write_at(dir, "kept.rs", b"kept, edited twice\n");
                    write_at(dir, "gone.rs", b"gone, edited\n");
                },
                &["gone.rs", "kept.rs"],
                &["gone.rs", "kept.rs"],
            ),
            (
                "a rename committed",
                |dir| {
                    std::fs::rename(dir.join("gone.rs"), dir.join("moved.rs")).unwrap();
                    commit(dir);
                },
                &["gone.rs", "moved.rs"],
                &["moved.rs"],
            ),
            (
                "a rename staged",
                |dir| {
                    run_git(dir.to_str().unwrap(), &["mv", "gone.rs", "moved.rs"]).unwrap();
                },
                &["gone.rs", "moved.rs"],
                &["moved.rs"],
            ),
            (
                "a file deleted",
                |dir| std::fs::remove_file(dir.join("gone.rs")).unwrap(),
                &["gone.rs"],
                &["gone.rs"],
            ),
            (
                "a file git ignores",
                |dir| write_at(dir, "built.log", b"built\n"),
                &[],
                &[],
            ),
        ];
        for (case, work, files, paths) in rows {
            let repo = init_repo();
            let dir = repo.path().to_str().unwrap();
            write_at(repo.path(), ".gitignore", b"*.log\n");
            write_at(repo.path(), "kept.rs", b"kept\n");
            write_at(repo.path(), "gone.rs", b"gone\n");
            commit(repo.path());
            let start = head_sha_of(dir);
            work(repo.path());
            assert_eq!(
                files_changed_since(dir, &start).unwrap(),
                files,
                "{case}: each file"
            );
            assert_eq!(
                paths_changed_since(dir, &start).unwrap(),
                paths,
                "{case}: the paths"
            );
        }
    }

    /// The commits between two revs are one row per commit whatever the user's log config
    /// sets: a signature git would check and print under `log.showSignature`, or colour,
    /// adds no row.
    #[test]
    fn commits_between_reads_one_row_per_commit_whatever_the_log_config() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/signed");
        let dir = wt_path.to_str().unwrap();
        // A verifier that writes its complaint where git prints a signature's check.
        for (key, value) in [
            ("log.showSignature", "true"),
            ("gpg.program", "git"),
            ("color.ui", "always"),
        ] {
            run_git(dir, &["config", key, value]).unwrap();
        }
        let rev = |rev: &str| git(dir, &["rev-parse", rev]).unwrap().trim().to_string();
        let (parent, tree) = (rev("HEAD"), rev("HEAD^{tree}"));
        let commit = [
            format!("tree {tree}"),
            format!("parent {parent}"),
            "author t <t@example.com> 0 +0000".to_string(),
            "committer t <t@example.com> 0 +0000".to_string(),
            "gpgsig -----BEGIN PGP SIGNATURE-----".to_string(),
            " ".to_string(),
            " iQEzBAABCAAdFiEE".to_string(),
            " -----END PGP SIGNATURE-----".to_string(),
            String::new(),
            "signed".to_string(),
            String::new(),
        ]
        .join("\n");
        let body = tempfile::tempdir().unwrap();
        let body_path = body.path().join("commit");
        std::fs::write(&body_path, commit).unwrap();
        let signed = git(
            dir,
            &[
                "hash-object",
                "-t",
                "commit",
                "-w",
                body_path.to_str().unwrap(),
            ],
        )
        .unwrap()
        .trim()
        .to_string();

        let rows = wt.commits_between(&parent, &signed).unwrap();
        let read: Vec<(bool, &str)> = rows
            .iter()
            .map(|c| (signed.starts_with(&c.sha), c.subject.as_str()))
            .collect();
        assert_eq!(read, [(true, "signed")]);
        wt.remove().unwrap();
    }

    /// A merge inside the range reads in both lists: the commits hold the merge and the commit
    /// it brought in beside the branch's own, and the files hold the merged-in path.
    #[test]
    fn a_merge_inside_the_range_reads_in_the_commits_and_the_files() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let fork = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/merging");
        let dir = wt_path.to_str().unwrap();
        write_at(&wt_path, "own.txt", b"own\n");
        git_commit_all(dir, "own change");
        run_git(dir, &["checkout", "-q", "-b", "side", &fork]).unwrap();
        write_at(&wt_path, "side.txt", b"side\n");
        git_commit_all(dir, "side change");
        run_git(dir, &["checkout", "-q", "rigger/u/merging"]).unwrap();
        run_git(dir, &["merge", "-q", "--no-ff", "-m", "merge side", "side"]).unwrap();

        let mut subjects: Vec<String> = wt
            .commits_between(&fork, "HEAD")
            .unwrap()
            .into_iter()
            .map(|c| c.subject)
            .collect();
        subjects.sort();
        assert_eq!(subjects, ["merge side", "own change", "side change"]);
        let read: Vec<(String, char)> = wt
            .diff_files(&fork, "HEAD")
            .unwrap()
            .into_iter()
            .map(|f| (f.path, f.status))
            .collect();
        assert_eq!(
            read,
            [("own.txt".to_string(), 'A'), ("side.txt".to_string(), 'A')]
        );
        wt.remove().unwrap();
    }

    /// Two commits hold the same tree when nothing changed between them - the same commit, or
    /// an empty commit over its parent - and a different one after any change, even a gitlink's
    /// that a user's config hides from every diff; a rev git does not hold is an error.
    #[test]
    fn same_tree_reads_the_two_commits_trees() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/trees");
        let dir = wt_path.to_str().unwrap();
        let head = || git(dir, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        let base = head();
        run_git(dir, &["commit", "-q", "--allow-empty", "-m", "empty"]).unwrap();
        let empty = head();
        let gitlink = format!("160000,{base},sub");
        run_git(dir, &["update-index", "--add", "--cacheinfo", &gitlink]).unwrap();
        run_git(dir, &["commit", "-q", "-m", "gitlink"]).unwrap();
        let linked = head();
        run_git(dir, &["config", "diff.ignoreSubmodules", "all"]).unwrap();
        let cases = [
            ("the same commit", &base, &base, true),
            ("an empty commit over its parent", &base, &empty, true),
            ("a hidden gitlink change", &empty, &linked, false),
        ];
        for (case, a, b, same) in cases {
            assert_eq!(wt.same_tree(a, b).unwrap(), same, "{case}");
        }
        assert!(
            wt.same_tree(&base, &"0".repeat(40)).is_err(),
            "a rev git does not hold"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_lands_commits_preserving_the_original_shas() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-foo.md"), "amend\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(wt_path.to_str().unwrap(), &["commit", "-q", "-m", "amend"]).unwrap();
        let shas = wt.commits_since_base().unwrap();
        assert_eq!(shas.len(), 1);

        let landed = match wt.cherry_pick_onto_run_branch(&shas).unwrap() {
            CherryPickOutcome::Picked(landed) => landed,
            CherryPickOutcome::Conflict(detail) => {
                panic!("a clean specs/-only cherry-pick must not conflict: {detail}")
            }
        };
        assert_eq!(landed.len(), 1, "one commit in, one commit landed");

        // The content landed on the run branch...
        assert_eq!(
            std::fs::read_to_string(repo.path().join("specs").join("90-foo.md")).unwrap(),
            "amend\n",
            "the cherry-picked content must be present on the run branch"
        );
        // ...and the landed sha is the run branch's new HEAD: a real, reachable,
        // revertible commit on the run branch, whatever its relationship to the
        // pre-landing sha (see `CherryPickOutcome::Picked`'s doc comment).
        let run_head = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            landed[0], run_head,
            "the landed sha must be the run branch's new HEAD"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_reports_a_conflict_and_leaves_the_run_branch_untouched() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        // The run branch independently gains a conflicting edit to the same spec path.
        std::fs::create_dir_all(repo.path().join("specs")).unwrap();
        std::fs::write(repo.path().join("specs").join("90-foo.md"), "operator\n").unwrap();
        run_git(&repo_path, &["add", "-A"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "operator edit"]).unwrap();
        let head_before = run_git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // A plan worktree, branched from the PRE-operator-edit base, commits a
        // DIFFERENT amendment to the same path - a genuine conflict on cherry-pick.
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();
        // Rewind the worktree branch to before the operator edit landed, so its own
        // commit is a genuine divergent edit rather than a fast-forward.
        run_git(wt_path.to_str().unwrap(), &["reset", "--hard", "HEAD~1"]).unwrap();
        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-foo.md"), "planner\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "planner amend"],
        )
        .unwrap();
        let sha = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        match wt.cherry_pick_onto_run_branch(&[sha]).unwrap() {
            CherryPickOutcome::Conflict(detail) => assert!(
                detail.to_lowercase().contains("conflict"),
                "the conflict detail names the conflict; got: {detail}"
            ),
            CherryPickOutcome::Picked(_) => {
                panic!("a divergent edit to the same path must conflict, not land")
            }
        }

        // The run branch is UNTOUCHED and no cherry-pick is left in progress.
        assert_eq!(
            std::fs::read_to_string(repo.path().join("specs").join("90-foo.md")).unwrap(),
            "operator\n",
            "the aborted cherry-pick must not alter the run branch"
        );
        let head_now = run_git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(head_now, head_before, "HEAD is unchanged after the abort");
        assert!(
            !repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "no cherry-pick is left in progress after the abort"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_is_idempotent_on_a_resumed_already_landed_sequence() {
        // sdet-u88c4-cherry-pick-resume-not-idempotent / adv-u88c4-crash-resume-halts-
        // the-whole-run-not-just-the-stage: a crash between THIS call's real git
        // success and the caller recording it can mean the SAME shas get cherry-picked
        // again on a resume - the caller recomputes `commits_since_base`, which is
        // IDENTITY-based, and a cherry-pick mints a NEW commit object, so the ORIGINAL
        // sha stays unreachable-by-identity from the run branch even once its content
        // already landed. A second call with the SAME (pre-landing) shas must resolve
        // to a benign no-op (`Picked(vec![])`), never a hard Err that would propagate
        // through the caller's `?` and halt the WHOLE step/wave, not just this stage.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-foo.md"), "amend\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(wt_path.to_str().unwrap(), &["commit", "-q", "-m", "amend"]).unwrap();
        let shas = wt.commits_since_base().unwrap();
        assert_eq!(shas.len(), 1);

        // FIRST call: a real, fresh landing (the pre-crash attempt).
        match wt.cherry_pick_onto_run_branch(&shas).unwrap() {
            CherryPickOutcome::Picked(landed) => assert_eq!(landed.len(), 1),
            CherryPickOutcome::Conflict(detail) => {
                panic!("a clean specs/-only cherry-pick must not conflict: {detail}")
            }
        }
        let head_after_first = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // SECOND call with the SAME (original, pre-landing) `shas` - the resumed-
        // process shape: `commits_since_base` would recompute this identical list,
        // since the landed content sits on the run branch under a DIFFERENT
        // (cherry-pick-minted) commit object.
        let second = wt.cherry_pick_onto_run_branch(&shas);
        assert!(
            second.is_ok(),
            "a resumed already-landed cherry-pick must resolve, never hard-error: {:?}",
            second.err().map(|e| e.to_string())
        );
        match second.unwrap() {
            CherryPickOutcome::Picked(landed) => assert!(
                landed.is_empty(),
                "nothing NEW lands the second time - it was already there; got {landed:?}"
            ),
            CherryPickOutcome::Conflict(detail) => {
                panic!("an already-landed resume must never be treated as a conflict: {detail}")
            }
        }
        // The run branch is UNCHANGED by the idempotent second call, and no
        // cherry-pick is left in progress.
        assert_eq!(
            git(&repo_path, &["rev-parse", "HEAD"]).unwrap().trim(),
            head_after_first,
            "the second, already-applied call must not move the run branch's HEAD"
        );
        assert!(
            !repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "no cherry-pick is left in progress after the idempotent no-op"
        );
        wt.remove().unwrap();
    }

    /// Commit three specs, each adding its OWN new path (no real conflicts among them), on a
    /// temp unit worktree; pre-land the commits at `pre_landed` directly on the run branch,
    /// independent of the interrupted sequence - modeling content that already reached the
    /// run branch by some earlier means, so replaying it becomes an EMPTY re-pick git pauses
    /// on. Then simulate the crash: run the RAW multi-sha cherry-pick directly (bypassing this
    /// crate's own skip-loop entirely) so it naturally pauses on the first now-empty commit
    /// (`paused_on`) - exactly the state a process death mid skip-loop leaves, never a
    /// synthetic one. A FRESH call with the ORIGINAL (identity) shas, exactly as a resumed
    /// process recomputing `commits_since_base` would, must self-heal the leftover marker
    /// through every chained empty commit and complete, never hard-error on git's own
    /// "cherry-pick is already in progress".
    fn assert_self_heals_a_leftover_cherry_pick_marker(pre_landed: &[usize], paused_on: &str) {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/plan");

        let names = ["90-a.md", "90-b.md", "90-c.md"];
        let mut shas = Vec::new();
        for (name, content) in names.iter().zip(["amend a\n", "amend b\n", "amend c\n"]) {
            std::fs::create_dir_all(wt_path.join("specs")).unwrap();
            std::fs::write(wt_path.join("specs").join(name), content).unwrap();
            run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
            run_git(
                wt_path.to_str().unwrap(),
                &["commit", "-q", "-m", &format!("amend {name}")],
            )
            .unwrap();
            shas.push(
                git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
                    .unwrap()
                    .trim()
                    .to_string(),
            );
        }
        assert_eq!(shas.len(), 3);

        let mut pre_land = vec!["cherry-pick"];
        pre_land.extend(pre_landed.iter().map(|&i| shas[i].as_str()));
        run_git(&repo_path, &pre_land).unwrap();
        for &i in pre_landed {
            assert!(
                repo.path().join("specs").join(names[i]).exists(),
                "precondition: {}'s content is already present before the interrupted \
                 sequence starts",
                names[i]
            );
        }

        let raw = run_git(&repo_path, &["cherry-pick", &shas[0], &shas[1], &shas[2]]);
        assert!(
            raw.is_err(),
            "the raw sequence must pause on the empty {paused_on} commit, not succeed outright"
        );
        assert!(
            repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "precondition: a cherry-pick sequencer marker is left in progress"
        );
        assert!(
            run_git(&repo_path, &["ls-files", "--unmerged"])
                .unwrap()
                .trim()
                .is_empty(),
            "precondition: the pause carries ZERO unmerged files - it is not a conflict"
        );

        let resumed = wt.cherry_pick_onto_run_branch(&shas);
        assert!(
            resumed.is_ok(),
            "a leftover in-progress marker must be self-healed, never surfaced as a hard \
             error: {:?}",
            resumed.err().map(|e| e.to_string())
        );
        match resumed.unwrap() {
            CherryPickOutcome::Conflict(detail) => {
                panic!(
                    "a self-healed, non-conflicting sequence must not read as a conflict: {detail}"
                )
            }
            CherryPickOutcome::Picked(_) => {}
        }
        assert!(
            !repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "no cherry-pick is left in progress after the self-healed retry"
        );
        for name in names {
            assert!(
                repo.path().join("specs").join(name).exists(),
                "every commit's content must be present on the run branch after the \
                 self-healed retry completes the interrupted sequence: missing {name}"
            );
        }
        wt.remove().unwrap();
    }

    crate::test_cases! {
        /// adv-u88c4-r4-cherry-pick-in-progress-marker-survives-a-crash-mid-skip-loop: a crash
        /// WHILE the skip-loop is running (not merely after the whole sequence finishes, the
        /// case the sibling idempotency test above covers) leaves a real git CHERRY_PICK_HEAD
        /// sequencer marker on disk - zero unmerged files, since the pause is on an empty
        /// re-pick, never a conflict - that a fresh call must not choke on.
        cherry_pick_onto_run_branch_self_heals_a_leftover_marker_from_a_crash_mid_skip_loop:
            assert_self_heals_a_leftover_cherry_pick_marker(&[1], "second");
        /// arch-u88c4-r7-classification-skip-is-single-shot-not-a-loop /
        /// sdet-u88c4-r7-classification-skip-confirmed-live-and-untested-for-2plus-chained-
        /// empties: an ordinary multi-commit plan amendment can leave TWO OR MORE chained
        /// empty commits ahead of the leftover marker - each `--skip` only ever advances the
        /// sequencer by ONE, so a single attempt still finds CHERRY_PICK_HEAD set on the
        /// SECOND empty commit. Pre-landing the first AND second commits makes the replay
        /// pause on the first (empty) and skipping ONCE land on the second, ALSO empty - the
        /// state a process death right after the pause (before even ONE skip ran) leaves.
        cherry_pick_onto_run_branch_self_heals_a_leftover_marker_ahead_of_two_chained_empty_commits:
            assert_self_heals_a_leftover_cherry_pick_marker(&[0, 1], "first");
    }

    #[test]
    fn cherry_pick_onto_run_branch_self_heals_a_leftover_marker_with_no_sequencer_todo_file() {
        // adj-u88c4-r8-verdict-reject / sdet-u88c4-r8-single-commit-leftover-marker-
        // hard-errors-on-missing-sequencer-todo: git NEVER materializes
        // `.git/sequencer/todo` for a cherry-pick whose remaining set is exactly ONE
        // sha - a plain `git cherry-pick <sha>` never engages the sequencer
        // machinery at all, so `sequencer_todo_remaining`'s
        // `std::fs::read_to_string` sees a genuine `NotFound`, not an empty file.
        // This is the ORDINARY shape for a single-commit plan-stage amendment
        // resumed after a crash, not a corner case - the leftover-marker
        // classification above must resolve it with one `--skip`, never hard-error.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-a.md"), "amend a\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "amend 90-a.md"],
        )
        .unwrap();
        let sha = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        let shas = vec![sha.clone()];

        // Pre-land the ONLY commit's content directly, independent of the
        // interrupted attempt below, so replaying it becomes an EMPTY re-pick.
        run_git(&repo_path, &["cherry-pick", &sha]).unwrap();
        assert!(
            repo.path().join("specs").join("90-a.md").exists(),
            "precondition: the sole commit's content is already present"
        );

        // Simulate the crash: a RAW single-sha cherry-pick (bypassing this crate's
        // own skip-loop entirely), the exact same invocation shape a call with
        // `shas.len() == 1` makes - so it naturally pauses empty with NO sequencer
        // directory ever created.
        let raw = run_git(&repo_path, &["cherry-pick", &sha]);
        assert!(
            raw.is_err(),
            "the raw single-sha pick must pause on the empty commit, not succeed outright"
        );
        assert!(
            repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "precondition: a cherry-pick sequencer marker is left in progress"
        );
        assert!(
            run_git(&repo_path, &["ls-files", "--unmerged"])
                .unwrap()
                .trim()
                .is_empty(),
            "precondition: the pause carries ZERO unmerged files - it is not a conflict"
        );
        let todo_path = git(&repo_path, &["rev-parse", "--git-path", "sequencer/todo"])
            .unwrap()
            .trim()
            .to_string();
        let todo_path = std::path::Path::new(&todo_path);
        let todo_path = if todo_path.is_absolute() {
            todo_path.to_path_buf()
        } else {
            std::path::Path::new(&repo_path).join(todo_path)
        };
        assert!(
            !todo_path.exists(),
            "precondition: git never materializes sequencer/todo for a genuinely \
             single-sha cherry-pick - {} must be ABSENT",
            todo_path.display()
        );

        // A FRESH call with the ORIGINAL (identity) single-element shas, exactly as
        // a resumed process recomputing a shrunk-to-one `still_pending` would - must
        // self-heal the leftover marker despite the missing sequencer/todo file,
        // never hard-error on it.
        let resumed = wt.cherry_pick_onto_run_branch(&shas);
        assert!(
            resumed.is_ok(),
            "a leftover in-progress marker with no sequencer/todo file must be \
             self-healed, never surfaced as a hard error: {:?}",
            resumed.err().map(|e| e.to_string())
        );
        match resumed.unwrap() {
            CherryPickOutcome::Conflict(detail) => {
                panic!("a self-healed, non-conflicting pause must not read as a conflict: {detail}")
            }
            CherryPickOutcome::Picked(_) => {}
        }
        assert!(
            !repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "no cherry-pick is left in progress after the self-healed retry"
        );
        assert!(repo.path().join("specs").join("90-a.md").exists());
        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_self_heals_when_a_multi_commit_amendment_shrinks_to_one_still_pending(
    ) {
        // adv-u88c4-r8-single-commit-trigger-is-any-still-pending-len-1-not-just-
        // single-commit-units: the sibling test above proves the missing-
        // sequencer/todo trigger with a literal one-commit-total unit; this proves
        // the trigger is reachable from the conductor's REAL, routine steady state
        // too - an ordinary multi-commit plan amendment whose `still_pending` set
        // has shrunk to exactly one sha across two separate calls (all-but-one of
        // its commits already confirmed landed), never merely a synthetic single-
        // commit unit.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        let mut shas = Vec::new();
        for (name, content) in [
            ("90-a.md", "amend a\n"),
            ("90-b.md", "amend b\n"),
            ("90-c.md", "amend c\n"),
        ] {
            std::fs::create_dir_all(wt_path.join("specs")).unwrap();
            std::fs::write(wt_path.join("specs").join(name), content).unwrap();
            run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
            run_git(
                wt_path.to_str().unwrap(),
                &["commit", "-q", "-m", &format!("amend {name}")],
            )
            .unwrap();
            shas.push(
                git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
                    .unwrap()
                    .trim()
                    .to_string(),
            );
        }
        assert_eq!(shas.len(), 3);

        // CALL 1: a real, ordinary landing of the first two commits - mirroring the
        // conductor calling `cherry_pick_onto_run_branch(&still_pending)` while two
        // of the amendment's three commits are still pending.
        let first_call = shas[0..2].to_vec();
        let first = wt.cherry_pick_onto_run_branch(&first_call).unwrap();
        match first {
            CherryPickOutcome::Picked(landed) => assert_eq!(landed.len(), 2),
            CherryPickOutcome::Conflict(detail) => {
                panic!("the first two commits must land cleanly: {detail}")
            }
        }
        for name in ["90-a.md", "90-b.md"] {
            assert!(repo.path().join("specs").join(name).exists());
        }

        // The conductor now recomputes `still_pending` down to the ONE commit its
        // patch-id check has not yet confirmed: `shas[2]` alone.
        let still_pending = vec![shas[2].clone()];

        // That sole remaining commit's content is separately, coincidentally
        // already on the run branch (an out-of-band landing, or a duplicate
        // amendment) - so a call with this single-element list pauses empty too.
        run_git(&repo_path, &["cherry-pick", &shas[2]]).unwrap();
        assert!(repo.path().join("specs").join("90-c.md").exists());

        // Simulate a crash mid this SECOND, single-remaining-sha call: the raw
        // single-sha invocation the crate's own fresh path would have made.
        let raw = run_git(&repo_path, &["cherry-pick", &shas[2]]);
        assert!(
            raw.is_err(),
            "the raw single-sha pick must pause on the empty commit, not succeed outright"
        );
        assert!(repo.path().join(".git").join("CHERRY_PICK_HEAD").exists());
        assert!(run_git(&repo_path, &["ls-files", "--unmerged"])
            .unwrap()
            .trim()
            .is_empty());
        let todo_path = git(&repo_path, &["rev-parse", "--git-path", "sequencer/todo"])
            .unwrap()
            .trim()
            .to_string();
        let todo_path = std::path::Path::new(&todo_path);
        let todo_path = if todo_path.is_absolute() {
            todo_path.to_path_buf()
        } else {
            std::path::Path::new(&repo_path).join(todo_path)
        };
        assert!(
            !todo_path.exists(),
            "precondition: a single-element still_pending call never materializes \
             sequencer/todo either - {} must be ABSENT",
            todo_path.display()
        );

        // A FRESH call with the SAME shrunk-to-one still_pending list, exactly as a
        // resumed conductor recomputing it would - must self-heal, never hard-error.
        let resumed = wt.cherry_pick_onto_run_branch(&still_pending);
        assert!(
            resumed.is_ok(),
            "a shrunk-to-one still_pending leftover marker with no sequencer/todo \
             file must be self-healed, never surfaced as a hard error: {:?}",
            resumed.err().map(|e| e.to_string())
        );
        match resumed.unwrap() {
            CherryPickOutcome::Conflict(detail) => {
                panic!("a self-healed, non-conflicting pause must not read as a conflict: {detail}")
            }
            CherryPickOutcome::Picked(_) => {}
        }
        assert!(!repo.path().join(".git").join("CHERRY_PICK_HEAD").exists());
        for name in ["90-a.md", "90-b.md", "90-c.md"] {
            assert!(repo.path().join("specs").join(name).exists());
        }
        wt.remove().unwrap();
    }

    #[test]
    fn patch_id_is_stable_across_a_cherry_pick_but_differs_for_different_content() {
        // op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent, item
        // 2: "an equivalent commit is reachable from the run branch by patch-id" -
        // this is the git-native, CONTENT-based (never tree-POSITION-based) identity
        // `find_landed_by_patch_id` is built on. A cherry-pick mints a brand new
        // commit object (different parent, timestamp, sha) but must carry the SAME
        // patch-id as its original, since `git patch-id` hashes only the diff.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("90-a.md"), "amend a\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        // A FIXED, deliberately old author/committer date - never the wall-clock "now"
        // a bare `git commit` would use - so the cherry-pick below (which stamps its
        // OWN committer time as real "now") cannot coincidentally reproduce a
        // byte-identical commit object in the rare same-committer-second case (see the
        // sibling idempotency tests' identical guard) - which would defeat this very
        // test's own `assert_ne!` below.
        commit_at_fixed_date(wt_path.to_str().unwrap(), "amend a");
        let original = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        let landed = match wt
            .cherry_pick_onto_run_branch(std::slice::from_ref(&original))
            .unwrap()
        {
            CherryPickOutcome::Picked(landed) => landed,
            CherryPickOutcome::Conflict(detail) => {
                panic!("a clean specs/-only cherry-pick must not conflict: {detail}")
            }
        };
        assert_eq!(landed.len(), 1);
        assert_ne!(
            landed[0], original,
            "a cherry-pick mints a genuinely different commit object"
        );

        assert_eq!(
            wt.patch_id(&original).unwrap(),
            wt.patch_id(&landed[0]).unwrap(),
            "the same content re-committed by a cherry-pick must carry the SAME patch-id"
        );

        // A DIFFERENT commit (different content) must carry a DIFFERENT patch-id -
        // proving this is a real content hash, not a constant.
        std::fs::write(wt_path.join("specs").join("90-b.md"), "amend b\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "amend b"],
        )
        .unwrap();
        let other = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_ne!(
            wt.patch_id(&original).unwrap(),
            wt.patch_id(&other).unwrap(),
            "different content must carry a different patch-id"
        );

        wt.remove().unwrap();
    }

    #[test]
    fn find_landed_by_patch_id_recovers_by_content_never_by_position() {
        // op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent, item
        // 2, superseding the removed `already_landed_commits` (a tree-POSITION
        // heuristic UPHELD REJECT three times: arch-u88c4-r6-operator-ruling-
        // unimplemented-still-a-heuristic et al.): the recovery must find an
        // already-landed commit by its CONTENT identity, regardless of what else has
        // landed on the run branch in between - the exact case the old positional
        // walk could not handle (an intervening, unrelated commit shifts every
        // position).
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();
        // The run's recorded base: the run branch before anything landed.
        let base = git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        std::fs::create_dir_all(wt_path.join("specs")).unwrap();
        std::fs::write(wt_path.join("specs").join("98-diverged.md"), "amend\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(wt_path.to_str().unwrap(), &["commit", "-q", "-m", "amend"]).unwrap();
        let original = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        let landed = match wt
            .cherry_pick_onto_run_branch(std::slice::from_ref(&original))
            .unwrap()
        {
            CherryPickOutcome::Picked(landed) => landed,
            CherryPickOutcome::Conflict(detail) => {
                panic!("a clean specs/-only cherry-pick must not conflict: {detail}")
            }
        };
        assert_eq!(landed.len(), 1);

        // MEANWHILE: an unrelated commit lands on the run branch - the shape that
        // broke the old position-based walk.
        std::fs::write(repo.path().join("specs").join("99-unrelated.md"), "x\n").unwrap();
        run_git(&repo_path, &["add", "-A"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "unrelated meanwhile"]).unwrap();

        let recovered = wt
            .find_landed_by_patch_id(&original, &base)
            .unwrap()
            .expect("content-based recovery must succeed despite the intervening commit");
        assert_eq!(
            recovered, landed[0],
            "the recovered sha must be the real, reachable run-branch commit"
        );

        // Content that was never landed at all must never be confirmed.
        std::fs::write(wt_path.join("specs").join("never-landed.md"), "nope\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "never landed"],
        )
        .unwrap();
        let never_landed = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            wt.find_landed_by_patch_id(&never_landed, &base).unwrap(),
            None,
            "content that was never landed must never be confirmed - never a guess"
        );

        // A range that starts after the landing does not reach it, so it never confirms it -
        // never a guess beyond what was actually searched.
        assert_eq!(
            wt.find_landed_by_patch_id(&original, &landed[0]).unwrap(),
            None,
            "a range that starts after the landing must not confirm it"
        );

        // However much lands after it, the landing is found anywhere since the base; with no
        // recorded base the whole history is searched.
        for i in 0..300 {
            run_git(
                &repo_path,
                &["commit", "-q", "--allow-empty", "-m", &format!("later {i}")],
            )
            .unwrap();
        }
        for since in [base.as_str(), ""] {
            assert_eq!(
                wt.find_landed_by_patch_id(&original, since).unwrap(),
                Some(landed[0].clone()),
                "a landing 300 commits back is found since {since:?}"
            );
        }

        // A base the repository does not hold is an error, never an empty search.
        assert!(
            wt.find_landed_by_patch_id(&original, "0123456789abcdef0123456789abcdef01234567")
                .is_err(),
            "an unknown base must fail loudly"
        );

        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_self_heals_a_leftover_conflict_marker_as_conflict() {
        // op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent, item
        // 3 (GIT IN-PROGRESS STATE IS CLASSIFIED EXPLICITLY): a leftover
        // CHERRY_PICK_HEAD from an earlier, crashed call that DOES carry unmerged
        // files is a real conflict from that earlier call, not an empty-commit pause
        // - it must be reported as `Conflict`, never blindly discarded and retried
        // as if nothing had happened.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        std::fs::create_dir_all(repo.path().join("specs")).unwrap();
        std::fs::write(repo.path().join("specs").join("90-a.md"), "base\n").unwrap();
        run_git(&repo_path, &["add", "-A"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "seed 90-a.md"]).unwrap();

        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();
        std::fs::write(wt_path.join("specs").join("90-a.md"), "amend on worktree\n").unwrap();
        run_git(wt_path.to_str().unwrap(), &["add", "-A"]).unwrap();
        run_git(
            wt_path.to_str().unwrap(),
            &["commit", "-q", "-m", "amend 90-a.md"],
        )
        .unwrap();
        let sha = git(wt_path.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();

        // Meanwhile the run branch diverges on the SAME path, so a raw cherry-pick
        // genuinely conflicts.
        std::fs::write(repo.path().join("specs").join("90-a.md"), "diverged\n").unwrap();
        run_git(&repo_path, &["add", "-A"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "diverge 90-a.md"]).unwrap();

        // Simulate the crash: a raw cherry-pick left mid-conflict, bypassing this
        // crate's own conflict handling entirely.
        let raw = run_git(&repo_path, &["cherry-pick", &sha]);
        assert!(raw.is_err(), "the raw cherry-pick must conflict");
        assert!(
            repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "precondition: a cherry-pick sequencer marker is left in progress"
        );
        assert!(
            !run_git(&repo_path, &["ls-files", "--unmerged"])
                .unwrap()
                .trim()
                .is_empty(),
            "precondition: the leftover marker DOES carry unmerged files - a real conflict"
        );

        let resumed = wt.cherry_pick_onto_run_branch(&[sha]);
        assert!(
            resumed.is_ok(),
            "a leftover conflict marker must resolve, never hard-error: {:?}",
            resumed.err().map(|e| e.to_string())
        );
        match resumed.unwrap() {
            CherryPickOutcome::Conflict(_) => {}
            CherryPickOutcome::Picked(landed) => panic!(
                "a leftover marker WITH unmerged files is a real conflict, not a \
                 resolvable pause: got Picked({landed:?})"
            ),
        }
        assert!(
            !repo.path().join(".git").join("CHERRY_PICK_HEAD").exists(),
            "no cherry-pick is left in progress after the classified conflict"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("specs").join("90-a.md")).unwrap(),
            "diverged\n",
            "the run branch is left untouched by a leftover conflict marker"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn cherry_pick_onto_run_branch_reports_the_real_git_failure_not_a_wasted_skip_retry() {
        // The retry loop must break on the FIRST error for a failure that is neither
        // a real conflict NOR the already-applied, now empty commit this loop exists
        // to skip past - a bad
        // (nonexistent) sha is exactly that shape (git fails with "fatal: bad
        // object", before any sequencer state even starts). Breaking immediately
        // means `shas`' own fatal reason reaches the caller; mis-classifying it as
        // skippable would instead waste a `git cherry-pick --skip` call (which
        // itself fails with the unrelated "no cherry-pick in progress", since
        // nothing was ever in progress) and surface THAT confusing message
        // instead of the real one.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/u/plan", "").unwrap();

        let bogus_sha = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".to_string();
        let err = match wt.cherry_pick_onto_run_branch(std::slice::from_ref(&bogus_sha)) {
            Ok(CherryPickOutcome::Picked(landed)) => {
                panic!("a nonexistent sha must never land; got Picked({landed:?})")
            }
            Ok(CherryPickOutcome::Conflict(detail)) => {
                panic!("a nonexistent sha is not a conflict; got Conflict({detail})")
            }
            Err(e) => e.to_string(),
        };
        // git's own first failure for that pick, run again, so whatever this git version says is
        // what the caller must receive, never a --skip retry's answer in its place.
        let first = run_git(&repo_path, &["cherry-pick", &bogus_sha])
            .expect_err("git refuses to pick a nonexistent sha");
        assert_eq!(
            err,
            step_failed(format!("git cherry-pick {bogus_sha}"), &first).to_string(),
            "the real git failure for a nonexistent sha must reach the caller, rather than a \
             wasted --skip retry's message masking it"
        );
        wt.remove().unwrap();
    }

    /// How a cherry-pick onto the run branch ends.
    enum Pick {
        /// Nothing new lands.
        Nothing,
        Conflict,
        /// Git's own error, in git's words.
        Error,
    }

    /// Install a hook in `repo` that refuses the commit a cherry-pick makes.
    fn refuse_picks(repo: &str) {
        crate::test_support::install_refusing_hook(repo);
        let hooks = std::path::Path::new(repo).join(".git/hooks");
        std::fs::rename(hooks.join("pre-commit"), hooks.join("prepare-commit-msg")).unwrap();
    }

    /// A STOPPED CHERRY-PICK IS READ FROM GIT'S STATE: given a unit's one commit and a run branch
    /// in the state each row leaves, a pick that changes nothing is skipped whatever else the
    /// checkout holds; one stopped on a conflict is a conflict, though `rerere` staged its
    /// resolution; and one stopped any other way is git's own error. None moves the run branch,
    /// leaves a pick in progress, or touches what the checkout held beside it.
    #[test]
    fn a_stopped_cherry_pick_is_read_from_gits_state() {
        /// Commits a text of the run branch's own to the file the unit writes.
        fn diverge(repo: &str) {
            write_at(repo.as_ref(), "f.txt", b"the run's\n");
            git_commit_all(repo, "the run's own work");
        }
        /// [`diverge`], with the conflict the unit's pick meets recorded as resolved to `text`,
        /// for `rerere` to stage when the pick meets it again.
        fn recorded(repo: &str, sha: &str, text: &[u8]) {
            diverge(repo);
            for key in ["rerere.enabled", "rerere.autoupdate"] {
                run_git(repo, &["config", key, "true"]).unwrap();
            }
            run_git(repo, &["cherry-pick", sha]).unwrap_err();
            write_at(repo.as_ref(), "f.txt", text);
            run_git(repo, &["rerere"]).unwrap();
            run_git(repo, &["cherry-pick", "--abort"]).unwrap();
        }
        type Before = fn(&str, &str);
        // (the row, what the run branch and its checkout do before the pick of the unit's sha, how
        // the pick ends, the checkout's status after it)
        let rows: [(&str, Before, Pick, &str); 7] = [
            (
                "a pick that changes nothing",
                |repo, sha| drop(run_git(repo, &["cherry-pick", sha]).unwrap()),
                Pick::Nothing,
                "",
            ),
            (
                "a pick that changes nothing beside an edit and an untracked file",
                |repo, sha| {
                    run_git(repo, &["cherry-pick", sha]).unwrap();
                    write_at(repo.as_ref(), "base.txt", b"edited\n");
                    write_at(repo.as_ref(), "stray.txt", b"stray\n");
                },
                Pick::Nothing,
                " M base.txt\n?? stray.txt\n",
            ),
            ("a conflict", |repo, _| diverge(repo), Pick::Conflict, ""),
            (
                "a conflict rerere resolves to a text of its own",
                |repo, sha| recorded(repo, sha, b"both\n"),
                Pick::Conflict,
                "",
            ),
            (
                "a conflict rerere resolves to the run branch's text",
                |repo, sha| recorded(repo, sha, b"the run's\n"),
                Pick::Conflict,
                "",
            ),
            (
                "a commit a hook refuses",
                |repo, _| refuse_picks(repo),
                Pick::Error,
                "",
            ),
            (
                "a pick refused over an untracked file, the index still recording how the last \
                 merge's conflict was resolved",
                |repo, _| {
                    run_git(repo, &["checkout", "-q", "-b", "side"]).unwrap();
                    write_at(repo.as_ref(), "base.txt", b"the side's\n");
                    git_commit_all(repo, "the side's work");
                    run_git(repo, &["checkout", "-q", "-"]).unwrap();
                    write_at(repo.as_ref(), "base.txt", b"the run's\n");
                    git_commit_all(repo, "the run's work");
                    run_git(repo, &["merge", "side"]).unwrap_err();
                    write_at(repo.as_ref(), "base.txt", b"both\n");
                    git_commit_all(repo, "resolved");
                    assert_ne!(run_git(repo, &["ls-files", "--resolve-undo"]).unwrap(), "");
                    write_at(repo.as_ref(), "f.txt", b"stray\n");
                },
                Pick::Error,
                "?? f.txt\n",
            ),
        ];
        for (row, before, ends, status) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap();
            write_at(repo.path(), "base.txt", b"base\n");
            git_commit_all(repo_path, "base");
            let (wt_path, wt) = temp_wt(repo_path, "rigger/u/plan");
            write_at(&wt_path, "f.txt", b"the unit's\n");
            git_commit_all(&wt_path, "the unit's work");
            let shas = wt.commits_since_base().unwrap();
            before(repo_path, &shas[0]);
            let tip = git(repo_path, &["rev-parse", "HEAD"]).unwrap();

            let picked = wt.cherry_pick_onto_run_branch(&shas);
            assert_eq!(
                (
                    git(repo_path, &["rev-parse", "HEAD"]).unwrap(),
                    ref_resolves(repo_path, "CHERRY_PICK_HEAD"),
                    git(repo_path, &["status", "--porcelain"]).unwrap().as_str(),
                ),
                (tip, false, status),
                "{row}: the run branch, a pick in progress, the checkout"
            );
            match (ends, picked) {
                (Pick::Nothing, Ok(CherryPickOutcome::Picked(landed))) => {
                    assert_eq!(landed, Vec::<String>::new(), "{row}")
                }
                (Pick::Conflict, Ok(CherryPickOutcome::Conflict(_))) => {}
                // Git stops the same pick again in the same words.
                (Pick::Error, Err(e)) => assert_eq!(
                    e.to_string(),
                    step_failed(
                        format!("git cherry-pick {}", shas[0]),
                        run_git(repo_path, &["cherry-pick", &shas[0]]).unwrap_err()
                    )
                    .to_string(),
                    "{row}"
                ),
                (_, picked) => panic!("{row}: ends otherwise, {:?}", picked.map(drop)),
            }
            wt.remove().unwrap();
        }
    }

    /// A pick an earlier attempt left paused on a commit that changes nothing is skipped, and the
    /// next commit of that sequence, which a hook refuses, is refused in git's words: it is
    /// neither a conflict nor another commit to skip.
    #[test]
    fn a_leftover_cherry_pick_is_skipped_only_past_commits_that_change_nothing() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap();
        let (wt_path, wt) = temp_wt(repo_path, "rigger/u/plan");
        for file in ["f.txt", "g.txt"] {
            write_at(&wt_path, file, b"the unit's\n");
            git_commit_all(&wt_path, file);
        }
        let shas = wt.commits_since_base().unwrap();
        run_git(repo_path, &["cherry-pick", &shas[0]]).unwrap();
        run_git(repo_path, &["cherry-pick", &shas[0], &shas[1]]).unwrap_err();
        refuse_picks(repo_path);

        match wt.cherry_pick_onto_run_branch(&shas) {
            Err(StepError::Refused(why)) => {
                let (rigger, git) = why.split_once(": ").unwrap();
                assert_eq!(
                    rigger,
                    "CHERRY_PICK_HEAD left in progress by an earlier attempt, and it is neither \
                     a conflict nor a resolvable empty-commit pause"
                );
                assert!(git.starts_with("hook: refusing\n"), "{git}");
            }
            other => panic!("the hook's refusal is the step's: {:?}", other.map(drop)),
        }
        assert_eq!(
            ref_commit(repo_path, "CHERRY_PICK_HEAD").unwrap().as_ref(),
            Some(&shas[1]),
            "the refused commit is still the one in progress"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn revert_on_base_rolls_back_an_integrated_commit_with_a_provenance_message() {
        // spec 12, unit 4: revert_on_base reverses an integrated commit's diff on the run
        // branch as a NEW, message-carrying commit (an evented rollback, not a rewrite), so a
        // compensated unit's change is undone with auditable provenance.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/revert", "").unwrap();
        std::fs::write(wt_path.join("wrong.txt"), "buggy\n").unwrap();
        let commit = wt
            .integrate("rigger: integrate wrong")
            .unwrap()
            .expect_merged();
        wt.remove().unwrap();
        assert!(
            repo.path().join("wrong.txt").exists(),
            "precondition: the integrated file lands in the repo"
        );

        let revert = Worktree::revert_on_base(
            &repo_path,
            &commit,
            "rigger: compensate unit-a (revert the buggy change)",
        )
        .unwrap();
        assert_ne!(
            revert, commit,
            "the revert is a new commit, not the original"
        );
        assert!(
            !repo.path().join("wrong.txt").exists(),
            "reverting the integrating commit removes its change from the run branch"
        );
        let subjects = run_git(&repo_path, &["log", "--pretty=%s"]).unwrap();
        assert!(
            subjects.lines().any(|l| l.contains("compensate unit-a")),
            "the rollback is evented with the compensation provenance message; log:\n{subjects}"
        );
        // The original integrating commit is still in history (an evented revert never
        // rewrites the past), so the rollback is fully auditable.
        assert!(
            run_git(&repo_path, &["cat-file", "-t", &commit]).is_ok(),
            "the reverted commit remains reachable in history"
        );
    }

    /// A unit whose base moved before it integrated lands as a merge commit whose second parent
    /// is the prior run tip: its revert takes back the unit's own change and keeps the work
    /// that landed on the run branch beside it.
    #[test]
    fn revert_on_base_rolls_back_a_merge_integration_and_keeps_the_prior_run_tip() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(
            &repo_path,
            wt_path.to_str().unwrap(),
            "rigger/revert-merge",
            "",
        )
        .unwrap();
        std::fs::write(wt_path.join("unit.txt"), "the unit's change\n").unwrap();
        std::fs::write(repo.path().join("sibling.txt"), "a sibling's change\n").unwrap();
        run_git(&repo_path, &["add", "sibling.txt"]).unwrap();
        run_git(&repo_path, &["commit", "-q", "-m", "a sibling lands"]).unwrap();
        let prior_tip = run_git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
        let commit = wt
            .integrate("rigger: integrate the unit")
            .unwrap()
            .expect_merged();
        wt.remove().unwrap();
        assert_eq!(
            parents_of(&repo_path, &commit)[1..],
            [prior_tip.trim().to_string()],
            "premise: the integration is a merge whose second parent is the prior run tip"
        );

        Worktree::revert_on_base(&repo_path, &commit, "rigger: compensate the unit").unwrap();
        assert_eq!(
            (
                repo.path().join("unit.txt").exists(),
                std::fs::read_to_string(repo.path().join("sibling.txt")).ok(),
            ),
            (false, Some("a sibling's change\n".to_string())),
            "the revert takes back the unit's change and keeps the sibling's"
        );
    }

    #[test]
    fn revert_on_base_aborts_and_errors_on_a_conflicting_revert() {
        // spec 12, unit 4 (the reverse gear's FAILURE path, which the happy-path test never
        // drives): a compensation whose revert CONFLICTS - a later commit rewrote the same
        // region the condemned commit introduced, the REALISTIC case since a unit that proves
        // a prior unit wrong usually built ON it - must ABORT and surface an error, leaving the
        // run branch UNCHANGED rather than a half-reverted tree. drain_compensations propagates
        // this Err and the run aborts loudly instead of landing a partial rollback.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        // C1 introduces `shared.txt`; a later commit rewrites the SAME line, so reverting C1
        // (which wants to delete the line C1 added) conflicts with the later modification.
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/conflict", "").unwrap();
        std::fs::write(wt_path.join("shared.txt"), "original\n").unwrap();
        let c1 = wt
            .integrate("rigger: integrate original")
            .unwrap()
            .expect_merged();
        wt.remove().unwrap();
        std::fs::write(repo.path().join("shared.txt"), "changed later\n").unwrap();
        run_git(&repo_path, &["add", "shared.txt"]).unwrap();
        run_git(
            &repo_path,
            &["commit", "-m", "later change to the same line"],
        )
        .unwrap();
        let head_before = run_git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
        let head_before = head_before.trim();

        let result =
            Worktree::revert_on_base(&repo_path, &c1, "rigger: compensate unit-a (revert c1)");
        assert!(
            result.is_err(),
            "a conflicting revert surfaces as an error, never a silent half-apply"
        );
        // The run branch is UNCHANGED: same HEAD, the later content stands, and the abort
        // cleaned the sequencer so no revert is left in progress for the next operation.
        let head_after = run_git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(
            head_after.trim(),
            head_before,
            "an aborted revert leaves the run branch HEAD untouched"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path().join("shared.txt")).unwrap(),
            "changed later\n",
            "the conflicting file keeps the branch content, not a half-reverted tree"
        );
        assert!(
            !repo.path().join(".git/REVERT_HEAD").exists(),
            "the abort clears the in-progress revert so the branch is clean for the next op"
        );
    }

    #[test]
    fn revert_on_base_is_idempotent_when_the_effect_is_already_gone() {
        // spec 12, unit 4 (the reverse gear's git-layer idempotency, the last-line defense
        // behind the `compensated_commits` replay guard): reverting a commit whose effect is
        // ALREADY absent from the run branch commits NOTHING and returns the current HEAD -
        // never an error, never a spurious empty commit - so a re-reached rollback is safe.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/idem", "").unwrap();
        std::fs::write(wt_path.join("gone.txt"), "effect\n").unwrap();
        let c1 = wt
            .integrate("rigger: integrate effect")
            .unwrap()
            .expect_merged();
        wt.remove().unwrap();

        // First revert removes the effect and lands a real compensation commit.
        let r1 =
            Worktree::revert_on_base(&repo_path, &c1, "rigger: compensate (revert c1)").unwrap();
        assert!(
            !repo.path().join("gone.txt").exists(),
            "the first revert removes the effect from the run branch"
        );
        let count_after_r1 = run_git(&repo_path, &["rev-list", "--count", "HEAD"]).unwrap();

        // A SECOND revert of the SAME commit - its effect already gone - is a no-op: the
        // commit would record no change, so the unchanged HEAD is returned and none is added.
        let r2 = Worktree::revert_on_base(&repo_path, &c1, "rigger: compensate again (revert c1)")
            .unwrap();
        assert_eq!(
            r2, r1,
            "the idempotent second revert returns the unchanged HEAD"
        );
        let count_after_r2 = run_git(&repo_path, &["rev-list", "--count", "HEAD"]).unwrap();
        assert_eq!(
            count_after_r2.trim(),
            count_after_r1.trim(),
            "the idempotent revert adds no spurious empty commit"
        );
    }

    /// NOTHING TO COMMIT IS THE STATE IN WHICH THE COMMIT WOULD RECORD NO CHANGE: given a commit
    /// whose effect the run branch no longer holds, and a checkout that holds other work beside
    /// it, reverting that commit answers the unchanged HEAD and leaves the other work as it is.
    #[test]
    fn revert_on_base_records_nothing_beside_other_work_in_the_checkout() {
        type Beside = fn(&std::path::Path);
        // (the row, the work beside the revert, the checkout's status before it and after)
        let rows: [(&str, Beside, &str); 3] = [
            (
                "an untracked file",
                |c| write_at(c, "stray.txt", b"stray\n"),
                "?? stray.txt\n",
            ),
            (
                "an edit not staged",
                |c| write_at(c, "base.txt", b"edited\n"),
                " M base.txt\n",
            ),
            (
                "a file only marked to be added",
                |c| {
                    write_at(c, "marked.txt", b"marked\n");
                    run_git(c.to_str().unwrap(), &["add", "-N", "marked.txt"]).unwrap();
                },
                " A marked.txt\n",
            ),
        ];
        for (row, beside, status) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap();
            write_at(repo.path(), "base.txt", b"base\n");
            git_commit_all(repo_path, "base");
            write_at(repo.path(), "wrong.txt", b"wrong\n");
            git_commit_all(repo_path, "wrong");
            let wrong = git(repo_path, &["rev-parse", "HEAD"]).unwrap();
            let head = Worktree::revert_on_base(repo_path, wrong.trim(), "undo").unwrap();
            beside(repo.path());
            let read = || git(repo_path, &["status", "--porcelain"]).unwrap();
            assert_eq!(read(), status, "{row}: premise");

            assert_eq!(
                Worktree::revert_on_base(repo_path, wrong.trim(), "undo again")
                    .map_err(|e| e.to_string()),
                Ok(head.clone()),
                "{row}"
            );
            assert_eq!(
                git(repo_path, &["rev-parse", "HEAD"]).unwrap().trim(),
                head,
                "{row}: no commit is made"
            );
            assert_eq!(read(), status, "{row}: the other work stays");
        }
    }

    /// What a unit's tree carries since its base is read two ways: its commits alone, what a
    /// landing of its commits carries, and those commits with the work no commit records beside
    /// them, what the unit changed. A committed file and an untracked one beside it each read so.
    #[test]
    fn a_trees_commits_since_base_leave_out_the_work_no_commit_records() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/since", "").unwrap();
        std::fs::write(wt_path.join("committed.txt"), "work\n").unwrap();
        wt.commit("rigger: committed").unwrap();
        std::fs::write(wt_path.join("leftover.txt"), "scratch\n").unwrap();

        type Read = fn(&Worktree) -> Result<Vec<String>, Error>;
        let rows: [(&str, Read, &[&str]); 2] = [
            (
                "its commits alone",
                Worktree::committed_since_base,
                &["committed.txt"],
            ),
            (
                "its commits and the work beside them",
                Worktree::changed_since_base,
                &["committed.txt", "leftover.txt"],
            ),
        ];
        for (read, since, expected) in rows {
            assert_eq!(since(&wt).unwrap(), expected, "{read}");
        }
        wt.remove().unwrap();
    }

    #[test]
    fn commit_cleans_the_tree_so_a_gate_sees_the_committed_artifact() {
        // FIX 2: the conductor commits the worktree BEFORE gating, so a gate runs
        // against the committed state, not the dirty worktree. After `commit` the
        // tree must be clean (no uncommitted false-green source) and the work must
        // be a real commit on the branch.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/commit", "").unwrap();

        std::fs::write(wt_path.join("feature.txt"), "work\n").unwrap();
        assert!(
            path_is_dirty(&wt.dir).unwrap(),
            "an uncommitted file leaves a dirty tree"
        );

        let commit = wt.commit("rigger: commit before gating").unwrap();
        assert!(
            !commit.is_empty(),
            "committing must return the new commit hash"
        );
        assert!(
            !path_is_dirty(&wt.dir).unwrap(),
            "after commit the worktree must be clean - the gate sees the committed artifact"
        );
        // The committed file is the one the unit changed relative to base, surviving
        // the now-clean `git status`.
        assert_eq!(wt.changed_since_base().unwrap(), ["feature.txt"]);

        // A second commit with nothing new returns "" (idempotent).
        assert!(wt.commit("rigger: noop").unwrap().is_empty());
        wt.remove().unwrap();
    }

    #[test]
    fn integrate_lands_a_pre_committed_artifact_unchanged() {
        // After the conductor commits before gating, integrate must merge that EXACT
        // committed artifact - not re-commit, not drop it. The merged commit equals
        // the one `commit` produced, so gate-green and merged are the same commit.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt = Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/pre", "").unwrap();

        std::fs::write(wt_path.join("feature.txt"), "work\n").unwrap();
        let committed = wt.commit("rigger: pre-commit").unwrap();
        assert!(!path_is_dirty(&wt.dir).unwrap());

        let merged = wt.integrate("rigger: integrate").unwrap().expect_merged();
        assert_eq!(
            merged, committed,
            "integrate must merge the same commit that was gated, not a new one"
        );
        assert!(
            repo.path().join("feature.txt").exists(),
            "the pre-committed work must land in the repo"
        );
        wt.remove().unwrap();
    }

    #[test]
    fn restore_reviewed_sha_discards_both_tracked_and_untracked_residue() {
        // Spec 103, criterion 6: `reset_branch_to` alone only rewinds TRACKED content - an
        // untracked file (e.g. a reviewer's own scratch droppings, against protocol) would
        // survive a plain `git reset --hard` and keep the tree dirty. This proves
        // `restore_reviewed_sha` clears both: a committed change past `sha` AND an
        // untracked file are both gone, and the worktree is exactly `sha` again.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let wt_path = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt =
            Worktree::create(&repo_path, wt_path.to_str().unwrap(), "rigger/residue", "").unwrap();

        std::fs::write(wt_path.join("reviewed.txt"), "the reviewed work\n").unwrap();
        let reviewed_sha = wt.commit("rigger: reviewed work").unwrap();

        // Residue: a committed change AND an untracked file, both past `reviewed_sha`.
        std::fs::write(wt_path.join("reviewed.txt"), "tampered\n").unwrap();
        wt.commit("wip: residue commit").unwrap();
        std::fs::write(wt_path.join("untracked-residue.txt"), "leftover\n").unwrap();
        assert!(
            path_is_dirty(&wt.dir).unwrap(),
            "premise: the tree must be dirty before restore"
        );

        wt.restore_reviewed_sha(&reviewed_sha).unwrap();

        assert_eq!(
            head_sha_of(wt_path.to_str().unwrap()),
            reviewed_sha,
            "the branch tip must be back at exactly the reviewed sha"
        );
        assert!(
            !path_is_dirty(&wt.dir).unwrap(),
            "the worktree must be clean - both the tracked residue commit and the \
             untracked file must be gone"
        );
        assert!(
            !wt_path.join("untracked-residue.txt").exists(),
            "an untracked file left by the residue must not survive the restore"
        );
        assert_eq!(
            std::fs::read_to_string(wt_path.join("reviewed.txt")).unwrap(),
            "the reviewed work\n",
            "the tracked file must be back at its reviewed content"
        );
        wt.remove().unwrap();
    }

    /// A WARNING IS NO STATUS RECORD: git warns on standard error when it cannot open a directory
    /// in the tree, and that warning names no path the tree changed, so the changed-path reads
    /// name only git's records. The tree still reads dirty, since git could not vouch for all of
    /// it ([`path_is_dirty`]).
    #[cfg(unix)]
    #[test]
    fn a_git_warning_beside_the_status_names_no_path_and_reads_dirty() {
        // Each row: what the tree holds beside a directory git cannot open, the work that puts
        // it there, and the paths the reads name.
        type Row = (&'static str, fn(&std::path::Path), &'static [&'static str]);
        fn nothing(_: &std::path::Path) {}
        fn a_new_file(dir: &std::path::Path) {
            std::fs::write(dir.join("work.txt"), "work\n").unwrap();
        }
        let rows: [Row; 2] = [
            ("a clean tree", nothing, &[]),
            ("a new file", a_new_file, &["work.txt"]),
        ];
        let mut violations = Vec::new();
        for (holds, work, expected) in rows {
            let repo = init_repo();
            let dir = repo.path().to_str().unwrap().to_string();
            let head = head_sha_of(&dir);
            let sealed = repo.path().join("sealed");
            std::fs::create_dir(&sealed).unwrap();
            std::fs::write(sealed.join("inside.txt"), "unseen\n").unwrap();
            work(repo.path());
            unreadable(&sealed);
            assert!(
                std::fs::read_dir(&sealed).is_err(),
                "premise ({holds}): the directory is closed to this user, so git warns on it"
            );
            let dirty = path_is_dirty(&dir);
            let uncommitted = uncommitted_paths(&dir);
            let since = paths_changed_since(&dir, &head);
            full_access(&sealed);
            if !matches!(dirty, Ok(true)) {
                violations.push(format!("{holds}: path_is_dirty is {dirty:?}, not dirty"));
            }
            for (read, paths) in [
                ("uncommitted_paths", uncommitted),
                ("paths_changed_since", since),
            ] {
                match paths {
                    Ok(paths) if paths == expected => {}
                    other => {
                        violations.push(format!("{holds}: {read} is {other:?}, not {expected:?}"))
                    }
                }
            }
        }
        assert!(violations.is_empty(), "{violations:#?}");
    }

    /// `changed_files` on a temp worktree on `branch`, after `work` edits its checkout.
    fn assert_changed_files(branch: &str, work: impl FnOnce(&std::path::Path), expected: &[&str]) {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (wt_path, wt) = temp_wt(&repo_path, branch);
        work(&wt_path);
        assert_eq!(wt.changed_files().unwrap(), expected);
        wt.remove().unwrap();
    }

    crate::test_cases! {
        /// A committed file renamed with `git mv` (so git reports it as `R` rather than an
        /// add+delete pair) yields the destination path only - never the bogus
        /// `orig.txt -> renamed.txt` string the plain --porcelain form would have yielded, and
        /// never the original `orig.txt`.
        changed_files_reports_only_the_rename_destination: assert_changed_files(
            "rigger/rename",
            |wt_path| {
                let wt = wt_path.to_str().unwrap();
                std::fs::write(wt_path.join("orig.txt"), "content\n").unwrap();
                run_git(wt, &["add", "-A"]).unwrap();
                run_git(wt, &["commit", "-q", "-m", "add orig"]).unwrap();
                run_git(wt, &["mv", "orig.txt", "renamed.txt"]).unwrap();
            },
            &["renamed.txt"],
        );
        /// The plain --porcelain form C-quotes this to `"a file.txt"`; the -z form must hand
        /// back the real, unquoted path.
        changed_files_unquotes_paths_with_spaces: assert_changed_files(
            "rigger/spaces",
            |wt_path| std::fs::write(wt_path.join("a file.txt"), "work\n").unwrap(),
            &["a file.txt"],
        );
    }

    #[test]
    fn create_reuses_an_existing_branchs_head() {
        // Resume-continuity: a unit's deterministic branch is the durable checkpoint.
        // After its worktree dir is removed, `create` on the SAME branch must check
        // out the existing branch (not fail trying to re-create the ref, and not
        // branch fresh off HEAD), so a file the prior window committed is present in
        // the recreated worktree - the work is reused, never thrown away.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let branch = "rigger/u/unit-1";

        // Window 1: create the branch, commit work, remove the transient dir. The
        // branch ref survives.
        let dir1 = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt1 = Worktree::create(&repo_path, dir1.to_str().unwrap(), branch, "").unwrap();
        std::fs::write(dir1.join("carried.txt"), "prior-window work\n").unwrap();
        let committed = wt1.commit("rigger: window 1").unwrap();
        assert!(!committed.is_empty(), "window 1 must commit work");
        assert!(
            Worktree::branch_has_work(&repo_path, branch).unwrap(),
            "the branch must carry committed work for resume to reuse"
        );
        wt1.remove().unwrap(); // tear down the transient dir; branch survives.

        // Window 2: a FRESH dir, same branch. `create` must check out the existing
        // branch, so the committed file is present without re-implementing.
        let dir2 = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let wt2 = Worktree::create(&repo_path, dir2.to_str().unwrap(), branch, "").unwrap();
        assert!(
            dir2.join("carried.txt").exists(),
            "the recreated worktree must contain the file committed on the branch in the prior window"
        );
        assert_eq!(
            std::fs::read_to_string(dir2.join("carried.txt")).unwrap(),
            "prior-window work\n",
            "the reused branch's committed content must be intact"
        );
        // The reused worktree's HEAD is the prior window's commit, not the base.
        let head = git(dir2.to_str().unwrap(), &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            head, committed,
            "the reused worktree's HEAD is the branch tip"
        );
        wt2.remove().unwrap();

        // After integrate the branch is cleaned up; an interrupted branch is not.
        Worktree::delete_branch(&repo_path, branch).unwrap();
        assert!(
            !Worktree::branch_has_work(&repo_path, branch).unwrap(),
            "delete_branch removes the checkpoint after it has served its purpose"
        );
    }

    /// A BRANCH'S WORK IS READ FAIL-CLOSED: GIVEN a repository, WHEN a unit branch's work is
    /// read, THEN no such branch and a branch at the base are no work, AND a read git cannot
    /// answer (HEAD unborn beside the branch) is an error, never a no.
    #[test]
    fn branch_has_work_is_no_for_no_new_commits_and_an_error_when_git_cannot_answer() {
        type GitSetup<'a> = &'a [&'a [&'a str]];
        let rows: [(&str, GitSetup, Option<bool>); 3] = [
            ("no such branch", &[], Some(false)),
            (
                "a branch at the base",
                &[&["branch", "rigger/u/s"]],
                Some(false),
            ),
            (
                "an unborn HEAD beside the branch",
                &[
                    &["branch", "rigger/u/s"],
                    &["checkout", "-q", "--orphan", "fresh"],
                ],
                None,
            ),
        ];
        for (what, setup, want) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            for args in setup {
                run_git(&repo_path, args).unwrap();
            }
            assert_eq!(
                Worktree::branch_has_work(&repo_path, "rigger/u/s").ok(),
                want,
                "{what}"
            );
        }
    }

    #[test]
    fn scratch_root_resolves_env_then_config_then_repo_default() {
        // Precedence: RIGGER_TMPDIR (passed as the override param) > defaults.workdir
        // > the cache-home default (spec 89, criterion 2: SCRATCH IS OUTSIDE THE STORE
        // TREE). The default never nests inside the repo's own `.rigger`: a spawn's own
        // TMPDIR/CARGO_TARGET_DIR (via the `rigger_scratch` tool) resolving under
        // `<repo>/.rigger/tmp` would let a `tempfile::tempdir()` created under it walk up
        // into the REAL repo's `.rigger/events.db` and either bind a store it should not
        // have, or (spec 89 Problem 4) have its live worktrees swept as a stray fixture's.
        //
        // This assertion reads (never mutates) the real `XDG_CACHE_HOME`/`HOME` so it never
        // races a concurrently-running test over process-global environment state; on a
        // genuinely homeless host (neither set - a bare CI container) [`scratch_root_path`]
        // has nothing to key a cache path on and keeps the pre-relocation repo-nested
        // degrade, which the `else` arm below proves instead.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        let dflt = scratch_root(&repo_path, "", None);
        let homeful = std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("HOME").filter(|v| !v.is_empty()))
            .is_some();
        if homeful {
            assert_ne!(
                dflt,
                format!("{repo_path}/.rigger/tmp"),
                "the default must no longer nest inside the repo's own .rigger: {dflt:?}"
            );
            assert!(
                !dflt.contains("/.rigger/") && !dflt.ends_with("/.rigger"),
                "the default must never live under any .rigger: {dflt:?}"
            );
            assert!(
                !std::path::Path::new(&dflt).starts_with(&repo_path),
                "the default must live outside the repo entirely, on the cache-home mount: \
                 {dflt:?}"
            );
            let expected = cache_scratch_root_from(
                &repo_path,
                std::env::var_os("XDG_CACHE_HOME"),
                std::env::var_os("HOME"),
            )
            .expect("a non-empty repo with a real HOME/XDG_CACHE_HOME always resolves");
            assert_eq!(
                std::path::PathBuf::from(&dflt),
                expected,
                "must equal the SAME pure resolver the scratch tool, `validate` and the reaper share"
            );
        } else {
            assert_eq!(dflt, format!("{repo_path}/.rigger/tmp"));
        }
        assert!(std::path::Path::new(&dflt).is_dir(), "the root is created");
        // Unlike the pre-relocation default, `dflt` may now live outside `repo`'s own
        // TempDir (on the cache-home mount) and so is NOT auto-cleaned by `repo`'s
        // `Drop` - mirror the tilde-case cleanup below so this test never leaks a real
        // directory onto the operator's `~/.cache/rigger` on every run (round 3 review:
        // sdet-u89c2r3-default-scratch-test-leaks-outside-fixture-tempdir).
        let _ = std::fs::remove_dir_all(&dflt);

        let cfg_dir = repo.path().join("elsewhere");
        let configured = scratch_root(&repo_path, cfg_dir.to_str().unwrap(), None);
        assert_eq!(configured, cfg_dir.to_str().unwrap());

        let env_dir = repo.path().join("env-wins");
        let env = scratch_root(
            &repo_path,
            cfg_dir.to_str().unwrap(),
            Some(env_dir.to_str().unwrap()),
        );
        assert_eq!(env, env_dir.to_str().unwrap(), "env override beats config");

        // A leading ~/ expands to the home directory (workflow.yml can say ~/.rigger/tmp).
        if let Some(home) = rigger_process::home_dir() {
            let tilde = scratch_root(&repo_path, "~/.rigger-scratch-test", None);
            assert_eq!(
                tilde,
                format!("{}/.rigger-scratch-test", home.to_str().unwrap())
            );
            let _ = std::fs::remove_dir_all(tilde);
        }
    }

    // ---- scratch_root_path_with: a root the operator chose resolves against the repository,
    // never against the directory the caller happens to run from ----

    /// The root [`scratch_root_path_with`] resolves for `repo` from the configured
    /// `defaults.workdir` and the `RIGGER_TMPDIR` override, under a cache home that never
    /// decides it (an operator-chosen root outranks the cache-home rung).
    fn operator_root(repo: &str, configured: &str, env_override: Option<&str>) -> String {
        scratch_root_path_with(
            repo,
            configured,
            env_override,
            Some(std::ffi::OsString::from("/xdg-cache")),
            None,
        )
    }

    crate::test_cases! {
        /// A relative `defaults.workdir` names a directory under the repository.
        scratch_root_path_with_anchors_a_relative_configured_root_on_the_repo: assert_eq!(
            operator_root("/home/dev/acme", "rel-scratch", None),
            "/home/dev/acme/rel-scratch"
        );
        /// A relative `RIGGER_TMPDIR` is anchored on the repository the same way.
        scratch_root_path_with_anchors_a_relative_override_on_the_repo: assert_eq!(
            operator_root("/home/dev/acme", "/configured", Some("rel-override")),
            "/home/dev/acme/rel-override"
        );
        /// An absolute root is taken exactly as given.
        scratch_root_path_with_keeps_an_absolute_root_as_given: assert_eq!(
            operator_root("/home/dev/acme", "/abs/scratch", None),
            "/abs/scratch"
        );
        /// With no repository to anchor on, a relative root is left as given.
        scratch_root_path_with_leaves_a_relative_root_as_given_without_a_repo: assert_eq!(
            operator_root("", "rel-scratch", None),
            "rel-scratch"
        );
    }

    crate::test_cases! {
        /// A `~/` root expands under the home the caller hands in and is never anchored on the
        /// repository.
        scratch_root_path_with_expands_a_tilde_root_under_the_given_home_and_never_anchors_it:
            assert_eq!(
                scratch_root_path_with(
                    "/home/dev/acme",
                    "~/scratch",
                    None,
                    None,
                    Some(std::ffi::OsString::from("/home/dev")),
                ),
                "/home/dev/scratch"
            );
        /// With no home handed in, a `~/` root is left as given.
        scratch_root_path_with_leaves_a_tilde_root_as_given_without_a_home: assert_eq!(
            scratch_root_path_with("", "~/scratch", None, None, None),
            "~/scratch"
        );
        /// A home that is not UTF-8 leaves a `~/` root as given.
        #[cfg(unix)]
        scratch_root_path_with_leaves_a_tilde_root_as_given_under_a_non_utf8_home: assert_eq!(
            scratch_root_path_with(
                "",
                "~/scratch",
                None,
                None,
                Some(<std::ffi::OsString as std::os::unix::ffi::OsStringExt>::from_vec(
                    b"/home/\xff".to_vec()
                )),
            ),
            "~/scratch"
        );
        /// A `~/` cache home is a relative path (nothing expands it in the environment), which
        /// the XDG base directory specification makes invalid, so the default cache-home rung
        /// falls back to `.cache` under the given home.
        scratch_root_path_with_takes_a_tilde_cache_home_as_relative_and_falls_to_the_home:
            assert_eq!(
                scratch_root_path_with(
                    "/home/dev/acme",
                    "",
                    None,
                    Some(std::ffi::OsString::from("~/xdg")),
                    Some(std::ffi::OsString::from("/home/dev")),
                ),
                format!(
                    "/home/dev/.cache/rigger/{}",
                    marker_filename("/home/dev/acme").unwrap()
                )
            );
    }

    // ---- cache_scratch_root_from: PURE, so every case is driven with explicit params,
    // never the real process environment (spec 89, criterion 2) ----

    #[test]
    fn cache_scratch_root_from_prefers_xdg_over_home_and_nests_under_rigger() {
        let repo = "/home/dev/acme";
        let got = cache_scratch_root_from(
            repo,
            Some(std::ffi::OsString::from("/xdg-cache")),
            Some(std::ffi::OsString::from("/home/dev")),
        )
        .unwrap();
        assert_eq!(
            got,
            std::path::PathBuf::from("/xdg-cache/rigger").join(marker_filename(repo).unwrap())
        );
    }

    #[test]
    fn cache_scratch_root_from_falls_back_to_home_dot_cache_absent_xdg() {
        let repo = "/home/dev/acme";
        let got = cache_scratch_root_from(repo, None, Some(std::ffi::OsString::from("/home/dev")))
            .unwrap();
        assert_eq!(
            got,
            std::path::PathBuf::from("/home/dev/.cache/rigger")
                .join(marker_filename(repo).unwrap())
        );
    }

    #[test]
    fn cache_scratch_root_from_none_when_repo_is_empty() {
        // Nothing to key the cache path on; the caller degrades to the pre-relocation
        // repo-nested default instead (see `scratch_root_path`).
        assert_eq!(
            cache_scratch_root_from(
                "",
                Some(std::ffi::OsString::from("/xdg-cache")),
                Some(std::ffi::OsString::from("/home/dev")),
            ),
            None
        );
    }

    #[test]
    fn cache_scratch_root_from_none_when_homeless() {
        assert_eq!(cache_scratch_root_from("/home/dev/acme", None, None), None);
    }

    #[test]
    fn cache_scratch_root_from_gives_distinct_repos_distinct_directories() {
        let a = cache_scratch_root_from(
            "/home/dev/proj-a",
            Some(std::ffi::OsString::from("/xdg-cache")),
            None,
        )
        .unwrap();
        let b = cache_scratch_root_from(
            "/home/dev/proj-b",
            Some(std::ffi::OsString::from("/xdg-cache")),
            None,
        )
        .unwrap();
        assert_ne!(
            a, b,
            "two different repos must never alias onto one cache directory"
        );
    }

    /// A never-advanced (terminal) unit worktree `done` and an in-flight one `live` whose
    /// branch carries a commit the run branch does not have, under `root`; returns their dirs.
    fn done_and_live_units(repo_path: &str, root: &str) -> (String, String) {
        let (done_dir, _) = unit_wt(repo_path, root, "done");
        let (live_dir, live) = unit_wt(repo_path, root, "live");
        std::fs::write(std::path::Path::new(&live_dir).join("wip.txt"), "wip\n").unwrap();
        live.commit("rigger: in-flight").unwrap();
        (done_dir, live_dir)
    }

    #[test]
    fn sweep_terminal_removes_merged_worktrees_and_keeps_inflight_ones() {
        // Gap 14 maintenance: a worktree whose branch is already an ancestor of the
        // run branch serves no in-flight unit and is swept; an unmerged branch is a
        // live checkpoint and must be left alone. Only dirs under the scratch root
        // are considered.
        let (_repo, repo_path, root) = scratch_repo(true);
        let (done_dir, live_dir) = done_and_live_units(&repo_path, &root);

        assert_eq!(
            sweep(&repo_path, &root, &[]),
            1,
            "exactly the terminal worktree is swept"
        );
        assert!(
            !exists(&done_dir),
            "the merged/never-advanced worktree is gone"
        );
        assert!(
            std::path::Path::new(&live_dir).join("wip.txt").exists(),
            "the in-flight worktree is untouched"
        );
    }

    /// The sweep takes only worktrees inside its root, compared path component by path
    /// component: a terminal worktree in a sibling dir whose name merely begins with the root's
    /// name is outside it and stays.
    #[test]
    fn sweep_terminal_leaves_a_worktree_beside_its_root_whose_path_merely_begins_with_it() {
        let (_repo, repo_path, _) = scratch_repo(true);
        let place = tempfile::tempdir().unwrap();
        let root = place.path().canonicalize().unwrap().join("root");
        std::fs::create_dir(&root).unwrap();
        let root = root.to_str().unwrap();
        let (beside_dir, _) = unit_wt(&repo_path, &format!("{root}-beside"), "beside");

        assert_eq!(
            sweep(&repo_path, root, &[]),
            0,
            "a worktree outside the root is not the sweep's to take"
        );
        assert!(exists(&beside_dir), "the worktree beside the root stays");
    }

    /// The sweep takes no tree git marks locked, an add git did not finish or a lock a person
    /// set: it is kept as it stands, registration and work included, with a line naming it and
    /// its mark, and the sweep goes on to take the terminal trees after it.
    #[test]
    fn sweep_terminal_keeps_a_tree_git_marks_locked_and_sweeps_the_rest() {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (locked_dir, _) = unit_wt(&repo_path, &root, "a-locked");
        std::fs::write(std::path::Path::new(&locked_dir).join("work.txt"), "work\n").unwrap();
        run_git(
            &repo_path,
            &[
                "worktree",
                "lock",
                "--reason",
                "a person's lock",
                &locked_dir,
            ],
        )
        .unwrap();
        let (done_dir, _) = unit_wt(&repo_path, &root, "done");

        let (removed, lines) = sweep_logged(&repo_path, &root, &[]);

        assert_eq!(
            removed, 1,
            "exactly the terminal tree git does not mark is swept"
        );
        assert!(
            !exists(&done_dir),
            "the terminal tree after the locked one is swept"
        );
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&locked_dir).join("work.txt")).ok(),
            Some("work\n".to_string()),
            "the locked tree and its work stay"
        );
        assert!(
            run_git(&repo_path, &["worktree", "list", "--porcelain"])
                .unwrap()
                .lines()
                .any(|line| line == format!("worktree {locked_dir}")),
            "the locked tree stays registered"
        );
        assert_eq!(
            lines,
            [format!(
                "rigger run: worktree sweep: kept {locked_dir:?} (branch \"rigger/u/a-locked\") - \
                 git marks it `locked a person's lock`"
            )],
            "the kept tree is named with its mark"
        );
    }

    #[test]
    fn sweep_terminal_spares_a_live_units_worktree_even_at_the_empty_diff_run_tip() {
        // Spec 64 criterion 4: the merged-only ancestry rule alone is NOT sufficient. A
        // PARKED unit whose attempt produced an EMPTY diff has a branch tip that IS an
        // ancestor of the run branch (trivially - it never advanced past it) while the
        // unit is still LIVE in review. Liveness - read from the current run's event-log
        // slice, passed in as `live_branches` - must spare it despite it passing the
        // ancestry test; a dead unit in the identical empty-diff shape is still swept.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);

        // Live, empty-diff: branch created off the run branch, never advanced (so it IS
        // an ancestor of run_branch, exactly like a terminal unit) but its unit is still
        // in-flight per the current run's log.
        let live_dir = format!("{root}/rigger-wt-live-empty-diff");
        Worktree::create(&repo_path, &live_dir, "rigger/u/live-empty-diff", "").unwrap();

        // Dead, empty-diff: the identical shape, but no live unit claims its branch - this
        // is the case the pre-existing ancestry rule already swept and must keep sweeping.
        let dead_dir = format!("{root}/rigger-wt-dead-empty-diff");
        Worktree::create(&repo_path, &dead_dir, "rigger/u/dead-empty-diff", "").unwrap();

        let mut live_branches = std::collections::HashSet::new();
        live_branches.insert("rigger/u/live-empty-diff".to_string());

        let removed = sweep_terminal(
            &repo_path,
            &root,
            "rigger-run",
            &live_branches,
            &std::collections::HashSet::new(),
            &[],
        )
        .unwrap();
        assert_eq!(removed, 1, "only the dead empty-diff worktree is swept");
        assert!(
            std::path::Path::new(&live_dir).exists(),
            "the live unit's worktree survives despite its branch tip equalling the run tip"
        );
        assert!(
            !std::path::Path::new(&dead_dir).exists(),
            "a dead unit in the identical empty-diff shape is still reclaimed"
        );
    }

    // --- Spec 83, criterion 1: THE FENCE (direct `spawn_fence` unit tests) ---

    use crate::conductor::STREAM;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::{EventStore, ExpectedRevision};
    use crate::spawn::SpawnResult;

    #[test]
    fn spawn_fence_is_no_spawn_when_the_unit_has_never_requested_one() {
        assert_eq!(spawn_fence(&[], "ghost-unit"), SpawnFence::NoSpawn);
        assert!(SpawnFence::NoSpawn.permits_reclaim());
    }

    #[test]
    fn spawn_fence_is_in_flight_when_the_latest_spawn_has_no_recorded_result() {
        let store = Store::open(":memory:").unwrap();
        let req = crate::spawn::test_request("u1", "u1", "implementer", 0, "task");
        store
            .append(STREAM, ExpectedRevision::Any, &[req.to_event().unwrap()])
            .unwrap();
        let events = run_log(&store);

        let fence = spawn_fence(&events, "u1");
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
        let store = Store::open(":memory:").unwrap();
        let req = crate::spawn::test_request("u2", "u2", "implementer", 0, "task");
        store
            .append(STREAM, ExpectedRevision::Any, &[req.to_event().unwrap()])
            .unwrap();
        let res = SpawnResult::ok(&req.id, "done");
        let pos = store
            .append(STREAM, ExpectedRevision::Any, &[res.to_event().unwrap()])
            .unwrap()
            .one("result")
            .unwrap();
        let events = run_log(&store);

        let fence = spawn_fence(&events, "u2");
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: pos,
                hung: false,
            }
        );
        assert!(fence.permits_reclaim());
        let ev = fence.evidence("u2");
        assert!(ev.contains(&req.id) && ev.contains(&pos.to_string()));
    }

    #[test]
    fn spawn_fence_is_terminal_at_the_position_of_its_spawns_latest_result() {
        let req = crate::spawn::test_request("u5", "u5", "implementer", 0, "task");
        let real = || SpawnResult::ok(&req.id, "done").to_event().unwrap();
        // (case, the events appended after the request, the index among them of the result the
        // fence reads as the one that ended the spawn)
        let rows = [
            // A decoy AFTER the real result reuses the SAME id in a DIFFERENT event type (a
            // re-parked `SpawnRequested`, unrealistic in production but constructible directly
            // on the log) - its JSON body still decodes successfully as a `SpawnResult` (both
            // share the `id` field, and `SpawnResult`'s other fields all default), so the pick
            // must match on TYPE *and* id, or the wrong-typed decoy's LATER position (or no
            // position at all) would leak into the evidence instead of the real result's.
            (
                "a later request reusing the id is no result",
                vec![real(), req.to_event().unwrap()],
                0,
            ),
            (
                "a real result recorded after a liveness fault supersedes it, hang and position",
                vec![
                    SpawnResult::liveness_fault(&req.id, "stale marker", "infra")
                        .to_event()
                        .unwrap(),
                    real(),
                ],
                1,
            ),
        ];
        for (case, after, ended_by) in rows {
            let store = Store::open(":memory:").unwrap();
            store
                .append(STREAM, ExpectedRevision::Any, &[req.to_event().unwrap()])
                .unwrap();
            let positions: Vec<_> = after
                .into_iter()
                .map(|e| {
                    store
                        .append(STREAM, ExpectedRevision::Any, &[e])
                        .unwrap()
                        .one("event")
                        .unwrap()
                })
                .collect();
            assert_eq!(
                spawn_fence(&run_log(&store), "u5"),
                SpawnFence::Terminal {
                    spawn: req.id.clone(),
                    at: positions[ended_by],
                    hung: false,
                },
                "{case}"
            );
        }
    }

    #[test]
    fn spawn_fence_names_a_liveness_fault_result_as_hung() {
        let store = Store::open(":memory:").unwrap();
        let mut req = crate::spawn::test_request("u3", "u3", "implementer", 0, "task");
        req.max_wall_clock = Some(60);
        store
            .append(STREAM, ExpectedRevision::Any, &[req.to_event().unwrap()])
            .unwrap();
        let fault = SpawnResult::liveness_fault(&req.id, "stale marker", "infra");
        let pos = store
            .append(STREAM, ExpectedRevision::Any, &[fault.to_event().unwrap()])
            .unwrap()
            .one("result")
            .unwrap();
        let events = run_log(&store);

        let fence = spawn_fence(&events, "u3");
        assert_eq!(
            fence,
            SpawnFence::Terminal {
                spawn: req.id.clone(),
                at: pos,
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
        let store = Store::open(":memory:").unwrap();
        let impl_req = crate::spawn::test_request("u4", "u4", "implementer", 0, "task");
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[impl_req.to_event().unwrap()],
            )
            .unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[SpawnResult::ok(&impl_req.id, "done").to_event().unwrap()],
            )
            .unwrap();

        let review_req = crate::spawn::test_request("u4", "u4", "adversary", 1, "review");
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[review_req.to_event().unwrap()],
            )
            .unwrap();
        let events = run_log(&store);

        let fence = spawn_fence(&events, "u4");
        assert_eq!(
            fence,
            SpawnFence::InFlight {
                spawn: review_req.id.clone()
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
        let store = Store::open(":memory:").unwrap();
        let prior =
            crate::spawn::test_request("reused-slug", "reused-slug", "implementer", 0, "task");
        store
            .append(STREAM, ExpectedRevision::Any, &[prior.to_event().unwrap()])
            .unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[SpawnResult::ok(&prior.id, "done").to_event().unwrap()],
            )
            .unwrap();
        store
            .append(
                STREAM,
                ExpectedRevision::Any,
                &[Event::new(
                    crate::run::TYPE_RUN_STARTED,
                    br#"{"run":"r2","criteria":["c"]}"#.to_vec(),
                )],
            )
            .unwrap();
        let events = run_log(&store);
        let scoped = crate::run::current_run(&events);

        assert_eq!(spawn_fence(&scoped, "reused-slug"), SpawnFence::NoSpawn);
    }

    /// A `SpawnRequested` event for `unit`, unanswered - the shape `spawn_fence` reads as
    /// "in flight".
    fn requested(unit: &str) -> Event {
        let req = crate::spawn::test_request(unit, unit, "implementer", 0, "task");
        req.to_event().unwrap()
    }

    /// A `SpawnRequested` for `unit` followed by the `SpawnResult` `result` builds for its id:
    /// `SpawnResult::ok` is the shape `spawn_fence` reads as "terminal", a liveness fault the
    /// shape it reads as "hung".
    fn requested_with(unit: &str, result: impl FnOnce(&str) -> SpawnResult) -> Vec<Event> {
        let req = crate::spawn::test_request(unit, unit, "implementer", 0, "task");
        let res = result(&req.id);
        vec![req.to_event().unwrap(), res.to_event().unwrap()]
    }

    /// Sweep a merged unit worktree `slug` that reads terminal by BOTH pre-spec-83 signals
    /// (merged into the run branch, absent from `live_branches`) with `events` recorded: it is
    /// reclaimed exactly when `reclaimed`, and otherwise survives on disk.
    fn assert_sweep_of_a_merged_unit(slug: &str, events: &[Event], reclaimed: bool, why: &str) {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (dir, _) = unit_wt(&repo_path, &root, slug);
        assert_eq!(
            sweep(&repo_path, &root, events),
            usize::from(reclaimed),
            "{why}"
        );
        assert_eq!(exists(&dir), !reclaimed, "{why}");
    }

    crate::test_cases! {
        /// Spec 83, criterion 1: THE FENCE - exactly the shape that raced ahead of a straggler
        /// spawn in the observed bug (a reviewer's verdict integrates the unit while an
        /// adversary/sdet lens for the SAME unit is still working the identical worktree). No
        /// liveness MARKER exists at all - the Design's explicit "absence is never reapable
        /// evidence on its own" case - so the worktree survives despite reading terminal by
        /// every pre-spec-83 signal.
        sweep_terminal_spares_a_merged_branch_whose_units_latest_spawn_is_still_in_flight:
            assert_sweep_of_a_merged_unit(
                "fenced",
                &[requested("fenced")],
                false,
                "an in-flight latest spawn must fence off the reclaim entirely",
            );
        /// The counterpart to the fence case: once the SAME shape's latest spawn has actually
        /// answered, the fence must not block the pre-existing removal.
        sweep_terminal_reclaims_a_merged_branch_once_its_latest_spawn_has_a_real_result:
            assert_sweep_of_a_merged_unit(
                "answered",
                &requested_with("answered", |id| SpawnResult::ok(id, "done")),
                true,
                "a terminal latest spawn does not block the reclaim",
            );
        /// A latest spawn the liveness sweep already classified hung (a recorded
        /// liveness-fault SpawnResult, spec 10 unit 3) is ALSO terminal for fencing purposes:
        /// "hung past max_wall_clock" is the fence's other reclaim-eligible arm.
        sweep_terminal_reclaims_a_merged_branch_whose_latest_spawn_is_hung:
            assert_sweep_of_a_merged_unit(
                "hung",
                &requested_with("hung", |id| {
                    SpawnResult::liveness_fault(id, "stale marker", "infra")
                }),
                true,
                "a hung latest spawn does not block the reclaim",
            );
        /// Back-compat: a branch whose unit never recorded ANY spawn (`SpawnFence::NoSpawn`)
        /// must sweep exactly as it did before spec 83 - the fence has nothing to add and must
        /// never itself become a NEW reason to keep dead residue around forever.
        sweep_terminal_reclaims_a_merged_branch_with_no_spawn_recorded_at_all_unchanged:
            assert_sweep_of_a_merged_unit("nospawn", &[], true, "no spawn recorded at all");
    }

    #[test]
    fn sweep_terminal_spares_a_dirty_no_spawn_worktree_pending_halt_recovery() {
        // Spec 89, criterion 1 (A HALT NEVER DISCARDS A TREE), round 2 fix
        // (sdet-u89c1-sweep-terminal-discards-halted-tree): a worktree can exist, dirty, at
        // this exact "branch tip is an ancestor of run_branch, no spawn ever recorded" shape
        // for a REAL reason, not just the back-compat test above's clean one - a store
        // restored from an older snapshot (or this project's very first `rigger run`) whose
        // event log has not yet caught up to a worktree already sitting on disk. The
        // halted-commit recovery that would turn this dirt into a durable `wip` commit lives
        // in `run_single_stage` (src/conductor.rs), which `rigger run` reaches strictly AFTER
        // this sweep (`run_cli`) - so sweeping a dirty candidate here, before that recovery
        // ever runs, discards the tree outright rather than merely deferring its capture.
        // `SpawnFence::NoSpawn` alone (the back-compat test just above) must keep sweeping a
        // CLEAN worktree in this shape exactly as before; only DIRTY content changes the
        // outcome, regardless of the fence - PROVIDED the branch is one `declared_units`
        // names (round 3 fix,
        // `step_start_sweep_spares_a_live_units_empty_diff_worktree_but_reclaims_a_dead_
        // ancestor_leftover`): a dirty branch this run's own workflow does NOT declare is
        // still genuinely dead residue, not a halted spawn, and is swept exactly as before -
        // pinned by the second half of this test below.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);

        let dir = format!("{root}/rigger-wt-halted");
        Worktree::create(&repo_path, &dir, "rigger/u/halted", "").unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("halted-work.txt"),
            "abandoned mid-edit\n",
        )
        .unwrap();

        let mut declared_units = std::collections::HashSet::new();
        declared_units.insert("rigger/u/halted".to_string());
        let removed = sweep_terminal(
            &repo_path,
            &root,
            "rigger-run",
            &std::collections::HashSet::new(),
            &declared_units,
            &[],
        )
        .unwrap();
        assert_eq!(
            removed, 0,
            "a dirty candidate this workflow declares is spared, never force-removed"
        );
        assert!(
            std::path::Path::new(&dir).join("halted-work.txt").exists(),
            "the abandoned edit must survive the sweep untouched"
        );

        // The negative-space twin: the IDENTICAL dirty, no-spawn, empty-diff shape, but for a
        // branch this workflow does NOT declare - genuinely dead, unrelated residue (a prior
        // run's leftover registration, a hand-made fixture), not a halted spawn worth
        // protecting - is still reclaimed exactly as it was before this criterion.
        let orphan_dir = format!("{root}/rigger-wt-undeclared-orphan");
        Worktree::create(&repo_path, &orphan_dir, "rigger/u/undeclared-orphan", "").unwrap();
        std::fs::write(
            std::path::Path::new(&orphan_dir).join("stray.txt"),
            "unrelated debris\n",
        )
        .unwrap();
        let removed = sweep_terminal(
            &repo_path,
            &root,
            "rigger-run",
            &std::collections::HashSet::new(),
            &declared_units,
            &[],
        )
        .unwrap();
        assert_eq!(
            removed, 1,
            "a dirty candidate this workflow never declared is still reclaimed"
        );
        assert!(
            !std::path::Path::new(&orphan_dir).exists(),
            "the undeclared, unrelated worktree is gone"
        );
    }

    /// A SPECULATION LANE IS ITS UNIT'S: a lane's tree (`rigger-wt-<unit>-spec<lane>`, on
    /// `rigger/u/<unit>-spec<lane>`) answers each of the terminal sweep's questions as its unit's
    /// own tree does, since the lane works for its unit and its sessions are recorded as the
    /// unit's. A lane of a live unit is spared, a dirty lane of a unit the workflow declares is
    /// spared, and a lane whose unit's latest spawn is in flight is fenced, so a run held with a
    /// lane's tree in place finds the tree at its release; a lane of a unit none of them names is
    /// swept as any terminal tree is.
    #[test]
    fn sweep_terminal_reads_a_speculation_lanes_tree_as_its_units() {
        let set = |names: &[&str]| -> std::collections::HashSet<String> {
            names.iter().map(|name| name.to_string()).collect()
        };
        // Each row: the run's live unit branches, the workflow's declared ones, whether the unit's
        // latest spawn is in flight, whether the lane's tree holds uncommitted work, and whether
        // the sweep keeps the tree.
        type Row = (
            &'static str,
            &'static [&'static str],
            &'static [&'static str],
            bool,
            bool,
            bool,
        );
        let cases: [Row; 4] = [
            (
                "a lane of a live unit",
                &["rigger/u/held"],
                &[],
                false,
                true,
                true,
            ),
            (
                "a dirty lane of a unit the workflow declares",
                &[],
                &["rigger/u/held"],
                false,
                true,
                true,
            ),
            (
                "a lane whose unit's latest spawn is in flight",
                &[],
                &[],
                true,
                false,
                true,
            ),
            (
                "a dirty lane of a unit no run or workflow names",
                &[],
                &[],
                false,
                true,
                false,
            ),
        ];
        for (row, live, declared, in_flight, dirty, kept) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, _wt) = unit_wt(&repo_path, &root, "held-spec1");
            if dirty {
                std::fs::write(std::path::Path::new(&dir).join("refused.txt"), "refused\n")
                    .unwrap();
            }
            let events: Vec<Event> = if in_flight {
                vec![requested("held")]
            } else {
                Vec::new()
            };

            let mut lines = Vec::new();
            let removed = sweep_terminal_logged(
                &repo_path,
                &root,
                "rigger-run",
                &set(live),
                &set(declared),
                &events,
                &mut |line| lines.push(line.to_string()),
            )
            .unwrap();

            assert_eq!(
                exists(&dir),
                kept,
                "{row}: removed {removed}, said {lines:?}"
            );
            assert_eq!(removed, usize::from(!kept), "{row}");
        }
    }

    #[test]
    fn sweep_terminal_prints_evidence_for_a_kept_decision_but_not_for_a_removed_no_spawn_one() {
        // Spec 83, criterion 1: "each sweep decision is attributable from the log with its
        // evidence". Drives `sweep_terminal_logged` directly (the DI seam) so the printed
        // evidence text itself is an assertable fact: a FENCED (kept) worktree names WHY in
        // the log, while the ordinary NO-SPAWN removal (the ubiquitous common case, unrelated
        // to this fence) stays exactly as silent as it was before spec 83 - no new noise for
        // every routine integration.
        let (_repo, repo_path, root) = scratch_repo(true);
        unit_wt(&repo_path, &root, "fenced");
        unit_wt(&repo_path, &root, "nospawn");

        let (removed, lines) = sweep_logged(&repo_path, &root, &[requested("fenced")]);
        assert_eq!(removed, 1, "only the no-spawn worktree is reclaimed");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("kept") && l.contains("fenced") && l.contains("in flight")),
            "the fenced (kept) decision must be attributable from the log: {lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.contains("nospawn")),
            "the ordinary no-spawn removal stays silent, exactly as before spec 83: {lines:?}"
        );
    }

    #[test]
    fn sweep_terminal_prints_evidence_for_a_removed_terminal_spawn_decision() {
        // The counterpart: a MERGED branch whose latest spawn genuinely answered is REMOVED,
        // and that removal is ALSO attributable - the evidence line must fire on the
        // REMOVING arm, not just the KEPT one (this is what
        // `sweep_terminal_prints_evidence_for_a_kept_decision...` cannot pin alone: a
        // flipped condition that prints on the WRONG arm still passes that test's `nospawn`
        // exclusion since "answered" isn't "nospawn").
        let (_repo, repo_path, root) = scratch_repo(true);
        unit_wt(&repo_path, &root, "answered");

        let events = requested_with("answered", |id| SpawnResult::ok(id, "done"));
        let (removed, lines) = sweep_logged(&repo_path, &root, &events);
        assert_eq!(removed, 1);
        assert!(
            lines.iter().any(|l| l.contains("removing")
                && l.contains("answered")
                && l.contains("terminal")),
            "the removed decision must be attributable from the log: {lines:?}"
        );
    }

    #[test]
    fn sweep_terminal_reclaims_a_crash_left_terminal_units_per_unit_build_cache() {
        // Gap 19 CRASH-recovery path: a step process killed before it reached
        // `Worktree::remove` leaves its unit worktree STILL REGISTERED, so the graceful
        // reclamation never ran and its sibling per-unit build cache (`cargo-target-<slug>`)
        // is dead weight on disk. When the next step's sweep removes that still-registered
        // TERMINAL worktree it must also reclaim the sibling cache; an IN-FLIGHT unit's cache
        // (its worktree is kept) must be left untouched. (The DOMINANT graceful path, where
        // `Worktree::remove` reclaims the cache directly, is pinned by
        // `worktree_remove_reclaims_the_sibling_per_unit_cache`.)
        let (_repo, repo_path, root) = scratch_repo(true);
        done_and_live_units(&repo_path, &root);
        let done_cache = format!("{root}/{UNIT_CACHE_PREFIX}done");
        populate(&done_cache, &["incremental"]);
        let live_cache = format!("{root}/{UNIT_CACHE_PREFIX}live");
        populate(&live_cache, &[]);

        assert_eq!(
            sweep(&repo_path, &root, &[]),
            1,
            "exactly the terminal unit worktree is swept"
        );
        assert!(
            !exists(&done_cache),
            "the swept unit's per-unit build cache must be removed alongside its worktree"
        );
        assert!(
            exists(&live_cache),
            "an in-flight unit's build cache must be left untouched"
        );
    }

    #[test]
    fn sweep_terminal_reaps_a_process_rooted_in_a_terminal_worktree_before_removing_it() {
        // spec 79 inventory item 1: `sweep_terminal` (crash recovery) removed a terminal
        // worktree via a bare `git worktree remove --force` with no reap of its own - a build
        // or tool a killed step process left running inside it outlived the removed dir. Mirrors
        // `remove_reaps_a_process_rooted_inside_the_worktree_and_spares_one_outside`'s fixture
        // shape (SIGTERM-ignoring, so only the SIGKILL escalation ends it) but drives it through
        // `sweep_terminal` instead of `Worktree::remove`.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);

        let done_dir = format!("{root}/{UNIT_WORKTREE_PREFIX}sweepreap");
        Worktree::create(&repo_path, &done_dir, "rigger/u/sweepreap", "").unwrap();
        let done_path = std::path::Path::new(&done_dir).to_path_buf();

        assert_teardown_reaps_what_is_rooted_inside(
            &done_path,
            None,
            || {
                let removed = sweep_terminal(
                    &repo_path,
                    &root,
                    "rigger-run",
                    &std::collections::HashSet::new(),
                    &std::collections::HashSet::new(),
                    &[],
                )
                .unwrap();
                assert_eq!(removed, 1, "the terminal worktree is swept");
            },
            "sweep_terminal",
        );
        assert!(
            !done_path.exists(),
            "the terminal worktree is still removed once its rooted process is reaped"
        );
    }

    /// NO ITEM'S TREE IS SWEPT: a tree whose directory is named `rigger-item-...`, on any branch,
    /// and a tree on an item branch (`rigger/item/...`), under any name, survive the terminal
    /// sweep with their uncommitted file and the process working inside them, though each
    /// branch is in the run branch's history; a unit tree beside them is removed as before.
    #[test]
    fn sweep_terminal_sweeps_no_items_tree() {
        let (_repo, repo_path, root) = scratch_repo(true);
        // Each row: what the tree is, its directory's name under the root, and its branch.
        let rows: [(&str, &str, &str); 2] = [
            (
                "a rigger-item- directory on another branch",
                "rigger-item-0123456789abcdef",
                "rigger/other",
            ),
            (
                "a tree on an item branch under another name",
                "elsewhere",
                "rigger/item/x",
            ),
        ];
        let mut held = Vec::new();
        for (row, name, branch) in rows {
            let (dir, _wt) = wt_at(&repo_path, &root, name, branch);
            std::fs::write(std::path::Path::new(&dir).join("wip.txt"), "wip\n").unwrap();
            let child = OwnedChild::new(sleeper_in(std::path::Path::new(&dir)));
            let rooted = wait_until(|| {
                crate::reap::processes_rooted_under(std::path::Path::new(&dir))
                    .iter()
                    .any(|(pid, _)| *pid == child.id())
            });
            held.push((row, dir, child, rooted));
        }
        let (unit_dir, _unit) = unit_wt(&repo_path, &root, "done");

        let (removed, lines) = sweep_logged(&repo_path, &root, &[]);

        let survivors: Vec<(&str, bool, bool, bool, bool)> = held
            .iter_mut()
            .map(|(row, dir, child, rooted)| {
                let file = std::path::Path::new(dir.as_str()).join("wip.txt");
                (
                    *row,
                    *rooted,
                    exists(dir),
                    file.exists(),
                    matches!(child.child().try_wait(), Ok(None)),
                )
            })
            .collect();
        assert_eq!(
            survivors,
            rows.map(|(row, ..)| (row, true, true, true, true)),
            "(row, child rooted in its tree, tree, its file, child running); said {lines:?}"
        );
        assert_eq!(
            (removed, exists(&unit_dir)),
            (1, false),
            "only the unit tree is swept; said {lines:?}"
        );
    }

    /// THE LEFTOVER REVIEW TREES (spec 312): each review tree git lists under the scratch root goes
    /// with its branch, a commit on it or not, whatever its HEAD is on and whether or not its
    /// directory is still there, and so does a review branch no tree has checked out, each said in
    /// one line naming the files that differ. A tree git marks locked, one the caller keeps, one
    /// outside the root and the repository's own checkout stay with their branches, said with the
    /// reason; a removal git refuses is said too. Whatever became of the first, the review tree after
    /// it goes, no unit's tree does, and the terminal sweep then has nothing to say of any.
    #[test]
    fn remove_review_trees_removes_each_leftover_with_its_branch_and_says_what_stays() {
        #[derive(Clone, Copy, PartialEq)]
        enum Left {
            Clean,
            Changed,
            Locked,
            LockedDetached,
            Detached,
            DirGone,
            LinkLost,
            Kept,
            OutsideTheRoot,
            BranchAlone,
            BranchHeldByGit,
            BranchAloneHeldByGit,
            MainCheckout,
        }
        let rows = [
            ("a tree nothing changed", Left::Clean),
            ("a commit and uncommitted files", Left::Changed),
            ("a locked tree whose branch carries a commit", Left::Locked),
            ("a locked tree off its branch", Left::LockedDetached),
            ("a tree off its branch", Left::Detached),
            ("a tree gone from disk", Left::DirGone),
            ("a tree that lost its link", Left::LinkLost),
            ("a tree the caller keeps", Left::Kept),
            ("a tree outside the root", Left::OutsideTheRoot),
            ("a branch no tree has", Left::BranchAlone),
            (
                "a tree whose branch git will not delete",
                Left::BranchHeldByGit,
            ),
            (
                "a branch alone git will not delete",
                Left::BranchAloneHeldByGit,
            ),
            ("the repository's own checkout", Left::MainCheckout),
        ];
        let branch = "rigger/review/plan-0";
        let later = "rigger/review/z-0";
        for (row, left) in rows {
            let (_repo, repo_path, root) = scratch_repo(true);
            let elsewhere = tempfile::tempdir().unwrap();
            let elsewhere = elsewhere.path().canonicalize().unwrap();
            let run = |dir: &str, args: &[&str]| run_git(dir, args).unwrap().trim().to_string();
            let commit = |dir: &str| {
                std::fs::write(format!("{dir}/committed.txt"), "c\n").unwrap();
                run(dir, &["add", "committed.txt"]);
                run(dir, &["commit", "-q", "-m", "a re-planner's commit"]);
            };
            // The repository's own checkout lies under the root its row hands in.
            let (root, under) = match left {
                Left::MainCheckout => {
                    let above = std::path::Path::new(&repo_path).parent().unwrap();
                    let above = above.to_str().unwrap().to_string();
                    (above, format!("{repo_path}/trees"))
                }
                Left::OutsideTheRoot => (root, elsewhere.to_str().unwrap().to_string()),
                _ => (root.clone(), root),
            };
            let dir = if left == Left::MainCheckout {
                run(&repo_path, &["checkout", "-q", "-b", branch]);
                run(&repo_path, &["rev-parse", "--show-toplevel"])
            } else {
                wt_at(&repo_path, &under, "rigger-review-plan-0", branch).0
            };
            let (later_dir, _) = wt_at(&repo_path, &under, "rigger-review-z-0", later);
            let (unit_dir, _) = unit_wt(&repo_path, &under, "u");
            if !matches!(left, Left::Clean | Left::MainCheckout) {
                commit(&dir);
            }
            match left {
                Left::Changed => {
                    std::fs::create_dir(format!("{dir}/new")).unwrap();
                    std::fs::write(format!("{dir}/new/a\nb.txt"), "a\n").unwrap();
                }
                Left::Locked => drop(run(
                    &repo_path,
                    &["worktree", "lock", "--reason", "a person's lock", &dir],
                )),
                Left::LockedDetached => {
                    run(&dir, &["switch", "-q", "--detach"]);
                    run(&repo_path, &["worktree", "lock", &dir]);
                }
                Left::Detached => drop(run(&dir, &["switch", "-q", "--detach"])),
                Left::DirGone => std::fs::remove_dir_all(&dir).unwrap(),
                Left::LinkLost => std::fs::remove_file(format!("{dir}/.git")).unwrap(),
                Left::BranchAlone | Left::BranchAloneHeldByGit => {
                    drop(run(&repo_path, &["worktree", "remove", &dir]))
                }
                _ => {}
            }
            if matches!(left, Left::BranchHeldByGit | Left::BranchAloneHeldByGit) {
                let lock = format!("{repo_path}/.git/refs/heads/{branch}.lock");
                std::fs::write(lock, "").unwrap();
            }
            let tip = branch_tip(&repo_path, branch).unwrap();
            let later_tip = branch_tip(&repo_path, later).unwrap();
            let link_mark = git_mark_at(&repo_path, &dir).unwrap();

            let mut lines = Vec::new();
            let keep = |at: &str| {
                (left == Left::Kept && at == dir).then(|| "a process holds it".to_string())
            };
            remove_review_trees(&repo_path, &root, &keep, &mut |line| {
                lines.push(line.to_string())
            });

            let tree = format!("the review tree {dir} and its branch {branch} at {tip}");
            let lone = format!("the review branch {branch}");
            let refused = |deleted: Result<(), Error>| normalize_ws(&deleted.unwrap_err().0);
            // (the line said of the row's own, its directory there, its branch there)
            let (said, dir_stays, branch_stays) = match left {
                Left::Clean => (
                    format!("removed {tree}; no file differs in it"),
                    false,
                    false,
                ),
                Left::Changed => (
                    format!(
                        "removed {tree}; files that differ in it: committed.txt, new/a\\nb.txt"
                    ),
                    false,
                    false,
                ),
                Left::Detached | Left::DirGone => (
                    format!("removed {tree}; files that differ in it: committed.txt"),
                    false,
                    false,
                ),
                Left::LinkLost => (
                    format!(
                        "removed {tree}; what differs in it could not be read: git marks it `{}`",
                        link_mark.unwrap()
                    ),
                    false,
                    false,
                ),
                Left::Locked => (
                    format!("kept {tree}: git marks it `locked a person's lock`"),
                    true,
                    true,
                ),
                Left::LockedDetached => (format!("kept {tree}: git marks it `locked`"), true, true),
                Left::Kept => (format!("kept {tree}: a process holds it"), true, true),
                Left::OutsideTheRoot | Left::MainCheckout => (
                    format!(
                        "kept {lone} at {tip}: it is checked out at {dir}, which is no review \
                         tree under the scratch root {root}"
                    ),
                    true,
                    true,
                ),
                Left::BranchAlone => (
                    format!(
                        "deleted {lone} at {tip}, which no tree has checked out; files that \
                         differ in it: committed.txt"
                    ),
                    false,
                    false,
                ),
                Left::BranchHeldByGit => (
                    format!(
                        "could not remove {tree}: {}",
                        refused(Worktree::delete_branch(&repo_path, branch))
                    ),
                    false,
                    true,
                ),
                Left::BranchAloneHeldByGit => (
                    format!(
                        "could not delete {lone} at {tip}: {}",
                        refused(delete_branch_at(&repo_path, branch, &tip))
                    ),
                    false,
                    true,
                ),
            };
            let later_goes = left != Left::OutsideTheRoot;
            let last = if later_goes {
                format!(
                    "removed the review tree {later_dir} and its branch {later} at {later_tip}; \
                     no file differs in it"
                )
            } else {
                format!(
                    "kept the review branch {later} at {later_tip}: it is checked out at \
                     {later_dir}, which is no review tree under the scratch root {root}"
                )
            };
            // Each tree is judged before the branches no tree under the root has.
            let mut expected = vec![said, last];
            if matches!(
                left,
                Left::BranchAlone | Left::BranchAloneHeldByGit | Left::MainCheckout
            ) {
                expected.reverse();
            }
            assert_eq!(lines, expected, "{row}: the lines");
            let there = |branch: &str| branch_present(&repo_path, branch).unwrap();
            assert_eq!(
                (
                    exists(&dir),
                    there(branch),
                    exists(&later_dir),
                    there(later)
                ),
                (dir_stays, branch_stays, !later_goes, !later_goes),
                "{row}: (its directory, its branch, the later tree, the later branch)"
            );
            assert!(exists(&unit_dir), "{row}: a unit's tree is no review tree");
            run(&repo_path, &["worktree", "remove", &unit_dir]);
            assert_eq!(
                sweep_logged(&repo_path, &root, &[]),
                (0, Vec::new()),
                "{row}: the terminal sweep leaves every review tree to this removal"
            );
        }
    }

    /// A worktree list git cannot give is one line, and no review branch is touched on it.
    #[test]
    fn remove_review_trees_judges_nothing_where_git_refuses_the_list() {
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        let mut lines = Vec::new();
        remove_review_trees(nowhere, nowhere, &|_| None, &mut |line| {
            lines.push(line.to_string())
        });
        let refusal = checked_out_branches(nowhere).unwrap_err();
        assert_eq!(
            lines,
            [format!(
                "judged no review tree: {}",
                normalize_ws(&refusal.0)
            )]
        );
    }

    /// The item and its base as `history` makes them, in a repository of its own: the repository,
    /// the item's tip and the base's. The steps are parted by `; `, and each makes one commit, ten
    /// seconds after the last, or as many as an `@<seconds> ` before it says:
    ///
    /// - `base` and `item`: a commit of its own on the base, or on the item, cut at the base as it
    ///   stands at its first one; `orphan`: the first commit of an item with no history of the base's.
    /// - `squash` and `merge`: the base takes the item in one commit, or by a merge commit; with a
    ///   number, as the item's commit of that number left it, counted from 1.
    /// - `sync`: the item merges its base.
    /// - `aside`: a commit on another's branch, cut as the item is; `take`: the base merges that.
    /// - `set`: no commit; each word after it, `<key>=<value>`, is a setting of git's in the repository.
    ///
    /// The words after any other step are the files its commit also changes: `f=a.b` holds the lines
    /// `a` and `b`, `f-` is taken out, and `m@1` is the submodule `m` at the commit named by that digit
    /// alone, one `.gitmodules` tells git to ignore.
    fn item_history(history: &str) -> (tempfile::TempDir, String, String) {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        let made = run_git(p, &["log", "-1", "--format=%ct"]).unwrap();
        let now = std::cell::Cell::new(made.trim().parse::<i64>().unwrap());
        let git = |args: &[&str]| {
            let date = format!("@{} +0000", now.get());
            trimmed_stdout(&git_ok_at(p, &date, args))
        };
        git(&["checkout", "-q", "-b", "base"]);
        // The item's commits, in the order it made them.
        let mut states: Vec<String> = Vec::new();
        for step in history.split("; ") {
            let mut words = step.split(' ').peekable();
            let after = words.next_if(|word| word.starts_with('@'));
            let after = after.map_or(10, |seconds| seconds[1..].parse().unwrap());
            now.set(now.get() + after);
            let verb = words.next().unwrap();
            let state = words.next_if(|word| word.bytes().all(|b| b.is_ascii_digit()));
            let state = state.map_or(states.len(), |n| n.parse().unwrap());
            let on = match verb {
                "item" | "sync" | "orphan" => "item",
                "aside" => "aside",
                _ => "base",
            };
            match run_git(p, &["rev-parse", "--verify", "-q", on]) {
                Err(_) if verb == "orphan" => {
                    git(&["checkout", "-q", "--orphan", on]);
                    git(&["rm", "-r", "-q", "-f", "--ignore-unmatch", "."]);
                }
                Err(_) => drop(git(&["checkout", "-q", "-b", on, "base"])),
                Ok(_) => drop(git(&["checkout", "-q", on])),
            }
            let merge = |how: &str, from: &str| {
                git(&[
                    "merge",
                    "-q",
                    "--no-commit",
                    "--allow-unrelated-histories",
                    how,
                    from,
                ]);
            };
            match verb {
                "squash" => merge("--squash", &states[state - 1]),
                "merge" => merge("--no-ff", &states[state - 1]),
                "sync" => merge("--no-ff", "base"),
                "take" => merge("--no-ff", "aside"),
                "set" => {
                    for setting in words {
                        let (key, value) = setting.split_once('=').unwrap();
                        git(&["config", key, value]);
                    }
                    continue;
                }
                _ => assert!(
                    ["base", "item", "orphan", "aside"].contains(&verb),
                    "{step}"
                ),
            }
            let mut links = Vec::new();
            for file in words {
                if let Some((module, commit)) = file.split_once('@') {
                    let marked = format!(
                        "[submodule \"{module}\"]\n\tpath = {module}\n\turl = ./{module}\n\tignore = all\n"
                    );
                    std::fs::write(repo.path().join(".gitmodules"), marked).unwrap();
                    std::fs::create_dir_all(repo.path().join(module)).unwrap();
                    links.push(format!("160000,{},{module}", commit.repeat(40)));
                    continue;
                }
                let (file, lines) = file.split_once('=').unwrap_or((file, ""));
                let path = repo.path().join(file.trim_end_matches('-'));
                if path.is_dir() {
                    std::fs::remove_dir(&path).unwrap();
                } else if lines.is_empty() {
                    std::fs::remove_file(&path).unwrap();
                } else {
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(&path, lines.replace('.', "\n") + "\n").unwrap();
                }
            }
            git(&["add", "-A"]);
            for link in links {
                git(&["update-index", "--add", "--cacheinfo", &link]);
            }
            git(&["commit", "-q", "--allow-empty", "-m", step]);
            if on == "item" {
                states.push(git(&["rev-parse", "HEAD"]));
            }
        }
        let (tip, base) = (git(&["rev-parse", "item"]), git(&["rev-parse", "base"]));
        (repo, tip, base)
    }

    /// AN ITEM IS ON ITS BASE WHERE A COMMIT OF THE BASE MADE AFTER ITS TIP IS THE ITEM, AND THE BASE
    /// HOLDS NOTHING THE ITEM TOOK BACK: whatever the base did to the landed lines since, and not where
    /// the item only undid, after its landing, work the base took. Each row is a history
    /// ([`item_history`]), its commits dated in the order they happen.
    #[test]
    fn an_item_is_judged_by_the_commit_of_its_base_it_is_and_by_what_it_took_back() {
        use OnBase::{CannotTell, Landed, NoCommitIsIt, TookBack};
        let rows = [
            // The base's history holds the tip.
            ("a merge commit", "item a=1; base o=1; merge; base a=2", Landed),
            // A commit of the base is the item.
            ("a squash", "item a=1; squash", Landed),
            (
                "a squash whose lines the base then rewrote",
                "base f=a.b.c; item f=a.B.c; squash; base f=a.X.c",
                Landed,
            ),
            (
                "a squash made after the base moved past the item's last merge of it",
                "item a=1; base o=1; sync; item b=1; base o=2; squash",
                Landed,
            ),
            (
                "a squash carrying a fix committed on the item at its landing",
                "item a=1; base o=1; item a=2 b=1; squash",
                Landed,
            ),
            (
                "a squash the base made among other commits at the item's file",
                "base f=a.b.c.d.e; item f=a.b.c.d.E; base f=A.b.c.d.e; squash; base f=A.b.c.d.X",
                Landed,
            ),
            (
                "a rebase of several commits that touch separate files",
                "item a=1; item b=1; item c=1; base a=1; base b=1; base c=1",
                Landed,
            ),
            (
                "the second of two squashes of one item",
                "item a=1; squash; item b=1; squash",
                Landed,
            ),
            (
                "a second squash after a merge of the base, carrying a drop with other work",
                "item a=1 d=1; squash; sync; item d- b=1; squash",
                Landed,
            ),
            (
                "a second squash after a merge of the base, carrying a drop alone",
                "item a=1 d=1; squash; sync; item d-; squash",
                Landed,
            ),
            (
                "a file added, dropped and added again before the only squash, then deleted",
                "item a=1; item a-; item a=1; squash; base a-",
                Landed,
            ),
            (
                "a file added and dropped before the only squash",
                "item a=1 d=1; item d-; squash",
                Landed,
            ),
            (
                "a line rewritten twice before the only squash",
                "base f=a.b.c; item f=a.B.c; item f=a.C.c; squash",
                Landed,
            ),
            (
                "that line once the base rewrote it too",
                "base f=a.b.c; item f=a.B.c; item f=a.C.c; squash; base f=a.X.c",
                Landed,
            ),
            (
                "a file of the base edited and then deleted before the only squash",
                "base f=a.b.c; item f=a.B.c a=1; item f-; squash",
                Landed,
            ),
            (
                "a drop the base made by its own hand after the second squash",
                "item a=1 d=1; squash; item d-; item b=1; squash; base d-",
                Landed,
            ),
            (
                "a second squash that takes out alone a file the item left out of a merge of its base",
                "item a=1; squash; base r=1; sync r-; squash",
                Landed,
            ),
            // A commit of the base is the item at another path.
            (
                "a squash onto a file the base had renamed",
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; squash",
                Landed,
            ),
            (
                "a squash onto a file the base renamed before the item's last commit",
                "base f=a.b.c.d.e; item x=1; base f- g=a.b.c.d.e; item f=a.b.C.d.e x-; squash",
                Landed,
            ),
            (
                "a squash onto a file the base renamed by a merge commit",
                "base f=a.b.c.d.e; item f=a.b.C.d.e; aside f- g=a.b.c.d.e; take; squash",
                Landed,
            ),
            (
                "a squash onto a file the base renamed in two commits",
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base g=a.b.c.d.e; base f-; squash",
                Landed,
            ),
            (
                "a squash onto a file the base renamed, then gave the lines of to another",
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; \
                 base g=v.w.x.y.z h=a.b.c.d.e; squash",
                Landed,
            ),
            (
                "a squash of a new file into a directory the base had renamed",
                "set merge.directoryRenames=true; base d/f=a.b.c d/g=d.e.f; item d/new=1; \
                 base d/f- d/g- e/f=a.b.c e/g=d.e.f; squash",
                Landed,
            ),
            (
                "a squash of a new file below a directory the base had renamed",
                "set merge.directoryRenames=true; base d/f=a.b.c; item d/s/new=1; \
                 base d/f- e/f=a.b.c; squash",
                Landed,
            ),
            (
                "a squash of a directory the item renamed, with a file the base had added to it",
                "set merge.directoryRenames=true; base d/f=a.b.c d/g=d.e.f; \
                 item d/f- d/g- e/f=a.b.c e/g=d.e.f; base d/new=1; squash",
                Landed,
            ),
            (
                "a squash onto a file the base renamed once it had merged the item's rewrite of it",
                "base f=a.b.c.d.e; item f=V.W.X.d.e; merge; base f- g=V.W.X.d.e; \
                 item f=V.W.X.d.Z; squash",
                Landed,
            ),
            (
                "a squash onto a file the base had renamed, and then named as it was",
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; squash; \
                 base g- f=a.b.C.d.e",
                Landed,
            ),
            (
                "a second squash onto a file the base's merge of the item took under another name",
                "base o=1; item f=a.b.c.d.e; merge f- g=a.b.c.d.e; item f=a.b.C.d.e; squash",
                Landed,
            ),
            (
                "that squash, where the base then used the old name again",
                "base o=1; item f=a.b.c.d.e; merge f- g=a.b.c.d.e; item f=a.b.C.d.e; squash; \
                 base f=z",
                Landed,
            ),
            (
                "that one, where the base then took a later state of the item too",
                "base o=1; item f=a.b.c.d.e; item; merge 1 f- g=a.b.c.d.e; \
                 item f=a.b.C.d.e; squash; base f=z; merge 2",
                Landed,
            ),
            (
                "a squash onto a file the base renamed once item and base had each merged the other",
                "item; base f=a.b.c.d.e; item a=1; sync; merge 2; base f- g=a.b.c.d.e; \
                 item f=a.b.C.d.e; squash",
                Landed,
            ),
            (
                "a squash onto a renamed file whose name git quotes",
                "base é\"=a.b.c.d.e; item é\"=a.b.C.d.e; base é\"- ü\\=a.b.c.d.e; squash",
                Landed,
            ),
            // A setting of git's hides no path, a submodule's or one above the project.
            (
                "a squash, where git is set to tell only of paths below the directory it runs in",
                "set diff.relative=true; item a=1; squash; base a=2",
                Landed,
            ),
            (
                "a squash of a submodule's move alone, where git is told to ignore it",
                "base m@1; item m@2; squash; base o=1",
                Landed,
            ),
            (
                "a squash onto a submodule the base had renamed, where git is told to ignore it",
                "base m@1; item m@2; base m- n@1; squash",
                Landed,
            ),
            (
                "a submodule moved on and back before a second squash, where git is told to ignore it",
                "base m@1; item m@2; squash; item m@1 b=1; squash",
                TookBack,
            ),
            // No commit of the base made after the tip is the item.
            (
                "a commit made after the squash that deletes a file it added",
                "item a=1 d=1; squash; item d-; base a=2",
                NoCommitIsIt,
            ),
            (
                "a commit made after the squash that restores a line",
                "base f=a.b.c; item f=a.B.c a=1; squash; item f=a.b.c; base a=2",
                NoCommitIsIt,
            ),
            (
                "a commit made after the squash that undoes all of it",
                "base f=a.b.c; item f=a.B.c a=1; squash; item f=a.b.c a-; base o=1",
                NoCommitIsIt,
            ),
            (
                "a third run that undoes only the second of two squashed runs",
                "item a=1; squash; item b=1; squash; item b-; base a=2",
                NoCommitIsIt,
            ),
            (
                "a file added again after its deletion landed",
                "item a=1; squash; item a-; base a-; item a=1; base o=1",
                NoCommitIsIt,
            ),
            (
                "an item whose work never reached the base",
                "item a=1; base a=2; base o=1",
                NoCommitIsIt,
            ),
            (
                "an item with no change beside an empty commit of the base",
                "item; base",
                NoCommitIsIt,
            ),
            (
                "a squash carrying a fix the item never held",
                "item a=1; squash z=1",
                NoCommitIsIt,
            ),
            (
                "a commit git's merge of the item gives only with a conflict",
                "base f=a.b.c; item f=a.B.c; base f-; base f=a.B.c",
                NoCommitIsIt,
            ),
            (
                "a squash on another's branch, which the base merged with more",
                "item a=1; aside a=1; aside o=1; take",
                NoCommitIsIt,
            ),
            (
                "a squash the item has since merged, dated after that merge",
                "item a=1; @100 squash; @-50 sync",
                NoCommitIsIt,
            ),
            (
                "a squash dated one second before the tip",
                "item a=1; @-1 squash",
                NoCommitIsIt,
            ),
            (
                "a squash dated in the tip's own second",
                "item a=1; @0 squash",
                NoCommitIsIt,
            ),
            (
                "a squash dated one second after the tip",
                "item a=1; @1 squash",
                Landed,
            ),
            // The base holds work the item took back.
            (
                "a deletion followed by a second squash of later work",
                "item a=1 d=1; squash; item d-; item b=1; squash",
                TookBack,
            ),
            (
                "one commit adding two files, the base dropping one and the item both",
                "item d=1 e=1; squash; base d-; item d- e-; item b=1; squash",
                TookBack,
            ),
            (
                "that shape with a rewritten line in place of the dropped file",
                "base f=a.b.c; item f=a.B.c e=1; squash; base f=a.b.c; item f=a.C.c e-; \
                 item b=1; squash",
                TookBack,
            ),
            (
                "two pull requests squashed after the item dropped what the second brought",
                "item a=1; item b=1; item b-; squash 1; squash 2",
                TookBack,
            ),
            (
                "those two, the second taken by a merge commit",
                "item a=1; item b=1; item b-; squash 1; merge 2",
                TookBack,
            ),
            (
                "three states made before the base took the first two by merge commits",
                "item a=1; item b=1; item b-; merge 1; merge 2",
                TookBack,
            ),
            (
                "work taken back after a line git cannot tell of",
                "base f=a.b.c; item f=a.B.c x=1; item f=a.b.c; item b=1; item b-; \
                 squash; squash 3; base f=a.X.c",
                TookBack,
            ),
            (
                "work taken back before a line git cannot tell of",
                "base f=a.b.c; item x=1 b=1; item b-; item f=a.B.c; item f=a.b.c; \
                 squash; squash 1; base f=a.X.c",
                TookBack,
            ),
            // Git cannot tell whether it does.
            (
                "a line changed and put back before the only squash, which the base then rewrote",
                "base f=a.b.c; item f=a.B.c x=1; item f=a.b.c; squash; base f=a.X.c",
                CannotTell,
            ),
            (
                "an item whose own line never meets the base's, which a commit of the base is",
                "base o=1; orphan a=1; sync; squash",
                CannotTell,
            ),
        ];
        for (row, history, answer) in rows {
            let (repo, tip, base) = item_history(history);
            // A project below the top of its repository reads the same.
            let below = repo.path().join("below");
            std::fs::create_dir(&below).unwrap();
            for dir in [repo.path(), &below] {
                let judged = item_on_base(dir.to_str().unwrap(), &tip, &base).map_err(|e| e.0);
                assert_eq!(judged, Ok(answer), "{row}: {history}");
            }
        }
    }

    /// WHERE GIT GIVES NO ANSWER THE ITEM IS JUDGED BY NONE: an object the repository lacks, and a
    /// merge git refuses, of an item whose history is no part of the base's, are errors in git's words.
    #[test]
    fn an_item_git_cannot_judge_is_an_error_in_gits_words() {
        let (repo, tip, base) = item_history("base o=1; orphan a=1; base a=2");
        let p = repo.path().to_str().unwrap();
        let missing = "0123456789abcdef0123456789abcdef01234567";
        let rows = [
            (
                missing,
                git_failed(
                    &["merge-base", "--is-ancestor", missing, &base],
                    format!("fatal: Not a valid commit name {missing}"),
                ),
            ),
            (
                &tip,
                git_failed(
                    &["merge-tree", "--write-tree", &format!("{base}^"), &tip],
                    "fatal: refusing to merge unrelated histories",
                ),
            ),
        ];
        for (tip, refused) in rows {
            let judged = item_on_base(p, tip, &base).map_err(|e| e.0);
            assert_eq!(judged, Err(refused.0));
        }
        // A commit with no parent is asked of by no merge: here the base is one, at the item's file.
        let (repo, root, on_it) = item_history("base a=1; orphan a=2");
        let judged = item_on_base(repo.path().to_str().unwrap(), &on_it, &root);
        assert_eq!(judged.map_err(|e| e.0), Ok(OnBase::NoCommitIsIt));
    }

    /// NO COMMIT MADE ELSEWHERE IS MERGED: git is asked for no merge, which would leave the tree it
    /// writes among the repository's objects, over a base that gained commits at none of the item's
    /// paths, also once it deleted or renamed a file of the item's and changed others it added since, or
    /// that changed one of them together with a file it held all along and the item left as it was, or
    /// under its new name together with any other; and is asked for one where a commit changed a path of
    /// the item's alone, an earlier commit's of its own included, or the file under its new name.
    #[test]
    fn judging_an_item_merges_no_commit_of_the_base_made_elsewhere() {
        // Each row: the history, and whether git merges the item into a commit of it.
        let rows = [
            ("item a=1; base o=1; base o=2; base p=1; base o-", false),
            (
                "base f=a.b.c.d.e k=1; item f=a.b.C.d.e; base f- g=a.b.c.d.e; base o=1; base k=2",
                false,
            ),
            ("item a=1; base o=1; base d/a=1", false),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f-; base o=1; base o=2; base o=3 p=1",
                false,
            ),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; base o=1; base o=2",
                false,
            ),
            (
                "base f=a.b.c.d.e k=1; item f=a.b.C.d.e; base f- g=a.b.c.d.e; \
                 base g=A.b.c.d.e k=2",
                false,
            ),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; base g=A.b.c.d.e o=1",
                false,
            ),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e o=1; base g=A.b.c.d.e o-",
                false,
            ),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e g=1; base f- g=a.b.c.d.e; base o=1; base o=2",
                false,
            ),
            (
                "base x=a.b.c.d.e; item a=1; base x- y=a.b.c.d.e; base y=A.b.c.d.e",
                false,
            ),
            (
                "base e/f=a.b.c; item d/new=1; base e/f- e/g=a.b.c; base e/new=2",
                false,
            ),
            (
                "base d/f=a.b.c e/x=1; item d/new=1; base d/f- d/g=a.b.c; base e/new=2",
                false,
            ),
            (
                "base d/f=a.b.c d/g=1; item d/new=1; base d/f-; base e/x=1; base e/new=2",
                false,
            ),
            ("base k=1; item a=1; base o=1; base a=2 k=2", false),
            ("base k=1; item a=1; base o=1; base a=2 k-", false),
            ("item a=1; base o=1; base a=2", true),
            ("item a=1 b=1; squash; item b- c=1; base b=2", true),
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; base g=A.b.c.d.e",
                true,
            ),
        ];
        for (history, merges) in rows {
            let (repo, tip, base) = item_history(history);
            let p = repo.path().to_str().unwrap();
            let objects = || git(p, &["count-objects"]).unwrap();
            let before = objects();
            let judged = item_on_base(p, &tip, &base).map_err(|e| e.0);
            assert_eq!(judged, Ok(OnBase::NoCommitIsIt), "{history}");
            assert_eq!(objects() != before, merges, "{history}");
        }
    }

    /// EVER LANDED: an item has landed since its start when the base's history ever held its work (a
    /// fast-forward landing, a merge commit, a squash), a landing the base then rewrote or undid
    /// included, and not when it holds no commit of its own or its commits change nothing. A
    /// run on an item whose earlier work landed is judged by its own change, so one that only undoes
    /// that work has landed once the base undid it too; and what the base held before it took that
    /// work, or before the run started, is no landing of the run's, however like its item it was. A
    /// squash that also carried a merge of the base is a landing where git merges the work into it
    /// and changes nothing, whether the item or the pull request alone took the base in. Git cannot
    /// tell of one that kept part of the work alone, a line without its file's mode or a file emptied
    /// and not deleted among them, or that changed the lines the run did. An object the repository lacks
    /// is git's error.
    #[test]
    fn landed_since_reads_all_the_base_was_since_the_item_left() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        // The second every commit below is made in, so none is dated apart from another by chance.
        let made = run_git(p, &["log", "-1", "--format=%ct"]).unwrap();
        let now = std::cell::Cell::new(made.trim().parse::<u64>().unwrap());
        let git = |args: &[&str]| {
            let mut command = crate::subprocess::git_in(p).unwrap();
            command.env("GIT_COMMITTER_DATE", format!("@{} +0000", now.get()));
            let answer = finish_git(start_command(command, args), GitOutput::StdoutAndStderr);
            let text = |bytes| String::from_utf8(bytes).unwrap().trim().to_string();
            answer.map(text).map_err(text).unwrap()
        };
        let base = git(&["rev-parse", "HEAD"]);
        // A commit on `branch`, cut at `from`, writing `file` (or deleting it on `None`).
        let commit = |from: &str, branch: &str, file: &str, body: Option<&str>| {
            git(&["checkout", "-q", "-B", branch, from]);
            let path = repo.path().join(file);
            match body {
                Some(body) => std::fs::write(&path, body).unwrap(),
                None => std::fs::remove_file(&path).unwrap(),
            }
            git(&["add", "-A"]);
            git(&["commit", "-q", "-m", branch]);
            git(&["rev-parse", "HEAD"])
        };
        let ff = commit(&base, "ff", "ff.txt", Some("ff\n"));
        let ff_base = commit(&ff, "ff-base", "later.txt", Some("later\n"));
        let squashed = commit(&base, "sq", "sq.txt", Some("sq\n"));
        let squash_base = commit(&base, "sq-base", "sq.txt", Some("sq\n"));
        let unlanded = commit(&base, "un", "un.txt", Some("un\n"));
        let rewritten = commit(&base, "rw", "rw.txt", Some("one\n"));
        let rewrite_before = commit(&base, "rw-base", "before.txt", Some("before\n"));
        let rewrite_landed = commit(&rewrite_before, "rw-base", "rw.txt", Some("one\n"));
        let rewrite_base = commit(&rewrite_landed, "rw-base", "rw.txt", Some("two\n"));
        // The rewritten item's next run, which adds work the base never took.
        let resumed = commit(&rewritten, "rw", "more.txt", Some("more\n"));
        let undone = commit(&base, "dl", "dl.txt", Some("dl\n"));
        let undo_landed = commit(&base, "dl-base", "dl.txt", Some("dl\n"));
        let undo_base = commit(&undo_landed, "dl-base", "dl.txt", None);
        // An item that changes a line of a file its base then renames, and lands on the new name.
        let lines = |third: &str| format!("one\ntwo\n{third}\nfour\nfive\n");
        let named = commit(&base, "mv-base", "old.txt", Some(&lines("three")));
        let edited = commit(&named, "mv", "old.txt", Some(&lines("3")));
        git(&["checkout", "-q", "mv-base"]);
        git(&["mv", "old.txt", "new.txt"]);
        git(&["commit", "-q", "-m", "rename"]);
        let renamed = git(&["rev-parse", "HEAD"]);
        let moved_base = commit("HEAD", "mv-base", "new.txt", Some(&lines("3")));
        // A first run adds a file and changes a line, and its base takes both in one squash.
        let squash = |onto: &str, branch: &str, tip: &str| {
            git(&["checkout", "-q", "-B", branch, onto]);
            git(&["rm", "-q", "-r", "."]);
            git(&["checkout", "-q", tip, "--", "."]);
            git(&["commit", "-q", "-m", branch]);
            git(&["rev-parse", "HEAD"])
        };
        let added = commit(&named, "one", "drop.txt", Some("drop\n"));
        let first = commit(&added, "one", "old.txt", Some(&lines("3")));
        let first_squash = squash(&named, "one-base", &first);
        let first_base = commit(&first_squash, "one-base", "far.txt", Some("far\n"));
        // What a second run on that item leaves, and the base once it takes that too.
        let dropped = commit(&first, "drop", "drop.txt", None);
        let drop_base = squash(&first_squash, "drop-base", &dropped);
        let drop_readded = commit(&drop_base, "drop-base", "drop.txt", Some("drop\n"));
        let restored = commit(&first, "back", "old.txt", Some(&lines("three")));
        let restore_base = squash(&first_squash, "back-base", &restored);
        let all_undone = commit(&dropped, "none", "old.txt", Some(&lines("three")));
        let all_undone_base = squash(&first_squash, "none-base", &all_undone);
        let undone_filed = commit(&all_undone, "none", "more.txt", Some("more\n"));
        // A second run that deletes the file and adds one, and a base whose merge of it kept the file.
        let swapped = commit(&dropped, "swapped", "more.txt", Some("more\n"));
        let swapped_kept = commit(&first_squash, "kept-base", "more.txt", Some("more\n"));
        // A base that took neither run, changing another line of the file both changed.
        let ahead = lines("three").replace("one", "ONE");
        let neither_base = commit(&named, "neither-base", "old.txt", Some(&ahead));
        // A base that took both runs in one squash, then rewrote a line of them.
        let both = squash(&named, "both-base", &dropped);
        let both_base = commit(&both, "both-base", "old.txt", Some(&lines("drei")));
        // A base that took the first run with a line altered, put it right, then rewrote it.
        let altered = commit(&first, "altered", "old.txt", Some(&lines("three!")));
        let altered_base = squash(&named, "altered-base", &altered);
        let righted = commit(&altered_base, "altered-base", "old.txt", Some(&lines("3")));
        let righted_base = commit(&righted, "altered-base", "old.txt", Some(&lines("drei")));
        // The item once it took its landed squash back from the base, and a run's drop after that.
        git(&["checkout", "-q", "-B", "synced", &first]);
        git(&["merge", "-q", "--no-ff", "-m", "synced", &first_squash]);
        let synced = git(&["rev-parse", "HEAD"]);
        let synced_base = commit(&first_squash, "sync-base", "old.txt", Some(&lines("drei")));
        let synced_drop = commit(&synced, "synced", "drop.txt", None);
        // A second run that adds a file, or changes another line, squashed after the first; and a
        // third that only undoes it, before and after that is squashed too.
        let filed = commit(&first, "filed", "more.txt", Some("more\n"));
        let filed_base = squash(&first_squash, "filed-base", &filed);
        let unfiled = commit(&filed, "filed", "more.txt", None);
        let unfiled_base = squash(&filed_base, "unfiled-base", &unfiled);
        let relined = lines("3").replace("five", "5");
        let lined = commit(&first, "lined", "old.txt", Some(&relined));
        let lined_base = squash(&first_squash, "lined-base", &lined);
        let unlined = commit(&lined, "lined", "old.txt", Some(&lines("3")));
        let unlined_base = squash(&lined_base, "unlined-base", &unlined);
        // A base that took the first two runs in one squash, then rewrote a line of them.
        let added_both = squash(&named, "added-base", &filed);
        let added_base = commit(&added_both, "added-base", "old.txt", Some(&lines("drei")));
        // A base that took the second run's file alone, not the first run's work.
        let file_only = commit(&named, "file-only", "more.txt", Some("more\n"));
        // A base that merged the first two runs, squashed the third, then changed its line again.
        git(&["checkout", "-q", "-B", "merged-base", &named]);
        git(&["merge", "-q", "--no-ff", "-m", "one", &first]);
        git(&["merge", "-q", "--no-ff", "-m", "two", &lined]);
        let merged_base = git(&["rev-parse", "HEAD"]);
        let merged_restored = squash(&merged_base, "restored-base", &unlined);
        let merged_changed = commit(&merged_restored, "restored-base", "old.txt", Some(&relined));
        // A second run that takes in a file its base added and adds one of its own, the base taking
        // both runs in one squash, then changing its file.
        let ahead = commit(&named, "ahead-base", "far.txt", Some("far\n"));
        git(&["checkout", "-q", "-B", "caught-up", &first]);
        git(&["merge", "-q", "--no-ff", "-m", "caught up", &ahead]);
        let caught_up = commit("HEAD", "caught-up", "more.txt", Some("more\n"));
        let caught_up_landed = squash(&ahead, "ahead-base", &caught_up);
        let caught_up_base = commit(&caught_up_landed, "ahead-base", "far.txt", Some("on\n"));
        // A commit on `branch`, cut at `from`, that changes nothing.
        let idle = |from: &str, branch: &str| {
            git(&["checkout", "-q", "-B", branch, from]);
            git(&["commit", "-q", "--allow-empty", "-m", branch]);
            git(&["rev-parse", "HEAD"])
        };
        let empty = idle(&base, "empty");
        // A base that changes the line beside the first run's, then takes that run in a squash that
        // merged the two; and what each second run above leaves once squashed after it.
        let beside_first = lines("3").replace("four", "4");
        let beside_none = lines("three").replace("four", "4");
        let beside = commit(&named, "carried-base", "old.txt", Some(&beside_none));
        let renamed_beside = commit(&renamed, "renamed-base", "new.txt", Some(&beside_first));
        let settled = commit(&first, "settled", "old.txt", Some(&beside_first));
        let carried = squash(&beside, "carried-base", &settled);
        let carried_base = commit(&carried, "carried-base", "old.txt", Some(&lines("drei")));
        let settled_drop = commit(&settled, "settled", "drop.txt", None);
        let carried_drop = squash(&carried, "carried-drop", &settled_drop);
        let carried_none = squash(&carried, "carried-none", &beside);
        // The item once it took that squash back, a second run's file, and a base that changes the
        // line that brought before it takes the file.
        git(&["checkout", "-q", "-B", "retaken", &first]);
        git(&["merge", "-q", "--no-commit", "-s", "ours", &carried]);
        git(&["checkout", "-q", &settled, "--", "."]);
        git(&["commit", "-q", "-m", "retaken"]);
        let retaken = commit("HEAD", "retaken", "more.txt", Some("more\n"));
        let vier = lines("3").replace("four", "vier");
        let retaken_ahead = commit(&carried, "retaken-base", "old.txt", Some(&vier));
        let retaken_base = commit(&retaken_ahead, "retaken-base", "more.txt", Some("more\n"));
        // A base that changes, or deletes, the file a second run took in from it, before it takes
        // both runs in one squash.
        let far_moved = commit(&ahead, "far-base", "far.txt", Some("on\n"));
        let far_settled = commit(&caught_up, "far", "far.txt", Some("on\n"));
        let far_landed = squash(&far_moved, "far-base", &far_settled);
        let gone = commit(&ahead, "gone-base", "far.txt", None);
        let gone_settled = commit(&caught_up, "gone", "far.txt", None);
        let gone_landed = squash(&gone, "gone-base", &gone_settled);
        let gone_base = commit(&gone_landed, "gone-base", "more.txt", Some("other\n"));
        // A second run that only takes that file in, and its item once squashed, then rewritten, and
        // once a squash altered a line of it.
        git(&["checkout", "-q", "-B", "only-synced", &first]);
        git(&["merge", "-q", "--no-ff", "-m", "only synced", &ahead]);
        let only_synced = git(&["rev-parse", "HEAD"]);
        let only_settled = commit(&only_synced, "only-synced", "far.txt", Some("on\n"));
        let only_landed = squash(&far_moved, "only-base", &only_settled);
        let only_synced_base = commit(&only_landed, "only-base", "old.txt", Some(&lines("drei")));
        let only_changed = commit(
            &only_settled,
            "only-synced",
            "old.txt",
            Some(&lines("three!")),
        );
        let only_altered = squash(&far_moved, "only-altered", &only_changed);
        // Squashes a fix on the pull request changed: one leaves a line out, one is undone whole, and
        // one alters all that a run of one line did.
        let left_out = commit(&named, "left-out-base", "drop.txt", Some("drop\n"));
        let altered_undone = squash(&altered_base, "altered-undone-base", &named);
        let altered_alone = commit(&added, "alone-base", "old.txt", Some(&lines("three!")));
        // A run that changes a line and a binary file, and a base that changed the line beside it
        // with the run's own, and the binary file otherwise.
        let binary = commit(&named, "binary-base", "bin", Some("\0a\n"));
        let binary_line = commit(&binary, "binary", "old.txt", Some(&lines("3")));
        let binary_run = commit(&binary_line, "binary", "bin", Some("\0b\n"));
        let binary_alone = commit(&binary, "binary-alone", "bin", Some("\0b\n"));
        let binary_other = commit(&binary, "binary-base", "bin", Some("\0c\n"));
        let binary_base = commit(&binary_other, "binary-base", "old.txt", Some(&beside_first));
        // A commit on `branch`, cut at `from`, that makes `file` executable.
        let chmod = |from: &str, branch: &str, file: &str| {
            git(&["checkout", "-q", "-B", branch, from]);
            git(&["update-index", "--chmod=+x", file]);
            git(&["commit", "-q", "-m", branch]);
            git(&["reset", "-q", "--hard"]);
            git(&["rev-parse", "HEAD"])
        };
        let executable = chmod(&named, "executable", "old.txt");
        // A squash that took in a base which had changed another line of the file, then rewritten.
        let apart = lines("3").replace("one", "ONE");
        let joined = commit(&first, "joined", "old.txt", Some(&apart));
        let joined_base = squash(&neither_base, "joined-base", &joined);
        let joined_rewritten = commit(&joined_base, "joined-base", "old.txt", Some(&lines("drei")));
        // A run that changes two lines, of which the base that renamed the file took one.
        let twice = commit(&named, "twice", "old.txt", Some(&apart));
        // A run that changes a line and makes its file executable, on a base that took one of the
        // two; and one that deletes the file, on a base that only emptied it.
        let line_alone = commit(&named, "line-alone", "old.txt", Some(&lines("3")));
        let mode_alone = chmod(&named, "mode-alone", "old.txt");
        let line_and_mode = commit(&executable, "line-and-mode", "old.txt", Some(&lines("3")));
        let cleared = commit(&named, "cleared", "old.txt", None);
        let emptied = commit(&named, "emptied-base", "old.txt", Some(""));
        // A run that makes one file executable and changes a line of another, which the base changed
        // otherwise.
        let two_files = chmod(&binary, "two-files", "bin");
        let two_files = commit(&two_files, "two-files", "old.txt", Some(&lines("3")));
        let two_files_base = commit(&binary, "two-files-base", "old.txt", Some(&lines("drei")));
        // A run that sets the first line of a file and adds one, a base that then sets the last line
        // to what the first was, or to something else, and a second run that takes that in and puts
        // the first line back: the base squashes the first run alone.
        let ends = |first: &str, last: &str| format!("{first}\ntwo\nthree\nfour\nfive\n{last}\n");
        let put_back = |last: &str, set: &str| {
            let begun = commit(&base, "ends-base", "ends.txt", Some(&ends("v1", last)));
            let set_first = commit(&begun, "ends", "ends.txt", Some(&ends("v2", last)));
            let first_run = commit(&set_first, "ends", "more.txt", Some("more\n"));
            let moved = commit(&begun, "ends-base", "ends.txt", Some(&ends("v1", set)));
            git(&["checkout", "-q", "ends"]);
            git(&["merge", "-q", "--no-ff", "-m", "took it in", &moved]);
            let took_in = git(&["rev-parse", "HEAD"]);
            let back = commit(&took_in, "ends", "ends.txt", Some(&ends("v1", set)));
            let landed = squash(&moved, "ends-base", &took_in);
            let undone = squash(&landed, "ends-base", &back);
            (first_run, back, landed, undone)
        };
        let (ends_first, ends_back, ends_landed, ends_undone) = put_back("v2", "v1");
        let (apart_first, apart_back, apart_landed, _) = put_back("z2", "z1");
        // A base that changes a line a run, begun a second later, then changes too.
        let early = commit(&named, "early-base", "old.txt", Some(&lines("drei")));
        // A second later: a run deletes the file a landed run added, its base takes that, and a
        // third run adds the file again, which the base takes, then deletes.
        now.set(now.get() + 1);
        let retracted = commit(&undone, "again", "dl.txt", None);
        let retract_base = commit(&undo_landed, "again-base", "dl.txt", None);
        let readded = commit(&retracted, "again", "dl.txt", Some("dl\n"));
        let readd_landed = commit(&retract_base, "again-base", "dl.txt", Some("dl\n"));
        let readd_base = commit(&readd_landed, "again-base", "dl.txt", None);
        // And a second run whose file its squash altered, which a third run deletes.
        let late = commit(&first, "late", "more.txt", Some("more\n"));
        let late_base = commit(&first_squash, "late-base", "more.txt", Some("altered\n"));
        let unlate = commit(&late, "late", "more.txt", None);
        // And a second run that undoes part of the landed run, then a third that undoes the rest,
        // which its base has held since before either.
        let part = commit(&first, "part", "old.txt", Some(&lines("three")));
        let part_base = squash(&first_squash, "part-base", &part);
        let rest = commit(&part, "part", "drop.txt", None);
        let rest_base = squash(&part_base, "part-base", &rest);
        // And a run that takes in a base which had changed the first run's line otherwise, keeping the
        // item as it was, and adds a file, on a base that then took the first run alone.
        git(&["checkout", "-q", "-B", "kept", &first]);
        git(&["merge", "-q", "-s", "ours", "-m", "kept", &early]);
        let kept = commit("HEAD", "kept", "more.txt", Some("more\n"));
        let kept_landed = squash(&early, "kept-landed", &first);
        // And the run on the line its base changed a second before, and that line changed once more.
        let begun = idle(&named, "begun");
        let began = commit(&begun, "begun", "old.txt", Some(&lines("3")));
        let early_since = commit(&early, "early-base", "old.txt", Some(&lines("trois")));
        // And a run that undoes all of the first run, whose work its base had taken in a squash that
        // merged the line beside it, then undone.
        let undoing = idle(&first, "undoing");
        let undoing_done = squash(&undoing, "undoing", &all_undone);
        let missing = "0123456789abcdef0123456789abcdef01234567";
        let lacks = git_failed(
            &["merge-base", "--is-ancestor", missing, &base],
            format!("fatal: Not a valid commit name {missing}"),
        );
        // Each row: the item, the commit its run started at, its tip, the base, and the answer.
        use Landing::{CannotTell, NotThere, There};
        type Answer = Result<Landing, String>;
        let rows: [(&str, &str, &str, &str, Answer); 84] = [
            (
                "a zero-commit item",
                &base,
                &base,
                &base,
                Ok(NotThere),
            ),
            (
                "a zero-commit item whose base moved on",
                &base,
                &base,
                &squash_base,
                Ok(NotThere),
            ),
            (
                "a fast-forward landing",
                &base,
                &ff,
                &ff_base,
                Ok(There),
            ),
            (
                "a squash landing",
                &base,
                &squashed,
                &squash_base,
                Ok(There),
            ),
            (
                "an unlanded commit",
                &base,
                &unlanded,
                &squash_base,
                Ok(NotThere),
            ),
            (
                "a squash landing whose lines the base then rewrote",
                &base,
                &rewritten,
                &rewrite_base,
                Ok(There),
            ),
            (
                "that landing, judged by a run that started at the landed tip and added nothing",
                &rewritten,
                &rewritten,
                &rewrite_base,
                Ok(There),
            ),
            (
                "work added since to an item landed before",
                &rewritten,
                &resumed,
                &rewrite_base,
                Ok(NotThere),
            ),
            (
                "a squash landing whose added file the base then deleted",
                &base,
                &undone,
                &undo_base,
                Ok(There),
            ),
            (
                "a squash landing on a file the base had renamed",
                &named,
                &edited,
                &moved_base,
                Ok(There),
            ),
            (
                "a second run that only deletes a file the landed run added",
                &first,
                &dropped,
                &first_base,
                Ok(NotThere),
            ),
            (
                "that deletion once squashed",
                &first,
                &dropped,
                &drop_base,
                Ok(There),
            ),
            (
                "that deletion once squashed, its file then added again",
                &first,
                &dropped,
                &drop_readded,
                Ok(There),
            ),
            (
                "a second run that deletes that file and adds one, squashed with the deletion lost",
                &first,
                &swapped,
                &swapped_kept,
                Ok(CannotTell),
            ),
            (
                "a second run that only restores a line the landed run changed",
                &first,
                &restored,
                &first_base,
                Ok(NotThere),
            ),
            (
                "that restored line once squashed",
                &first,
                &restored,
                &restore_base,
                Ok(There),
            ),
            (
                "a second run that undoes all of the landed run",
                &first,
                &all_undone,
                &first_base,
                Ok(NotThere),
            ),
            (
                "that undoing once squashed",
                &first,
                &all_undone,
                &all_undone_base,
                Ok(There),
            ),
            (
                "a second run that undoes all of a run the base never took",
                &first,
                &all_undone,
                &neither_base,
                Ok(NotThere),
            ),
            (
                "two runs landed in one squash whose lines the base then rewrote",
                &first,
                &dropped,
                &both_base,
                Ok(There),
            ),
            (
                "a squash that altered a line of the item",
                &named,
                &first,
                &altered_base,
                Ok(CannotTell),
            ),
            (
                "that squash once the base put the line right, then rewrote it",
                &named,
                &first,
                &righted_base,
                Ok(There),
            ),
            (
                "an item that took its squash back from a base that then rewrote it",
                &first,
                &synced,
                &synced_base,
                Ok(There),
            ),
            (
                "a deletion made after the item took its squash back",
                &first,
                &synced_drop,
                &first_base,
                Ok(NotThere),
            ),
            (
                "that later deletion once squashed",
                &first,
                &synced_drop,
                &drop_base,
                Ok(There),
            ),
            (
                "that later deletion once squashed, its file then added again",
                &first,
                &synced_drop,
                &drop_readded,
                Ok(There),
            ),
            (
                "a third run that only deletes a file the second landed run added",
                &filed,
                &unfiled,
                &filed_base,
                Ok(NotThere),
            ),
            (
                "that second run's file deleted by the third once squashed",
                &filed,
                &unfiled,
                &unfiled_base,
                Ok(There),
            ),
            (
                "a third run that only restores a line the second landed run changed",
                &lined,
                &unlined,
                &lined_base,
                Ok(NotThere),
            ),
            (
                "that second run's line restored by the third once squashed",
                &lined,
                &unlined,
                &unlined_base,
                Ok(There),
            ),
            (
                "two runs that each added work landed in one squash whose lines the base then rewrote",
                &first,
                &filed,
                &added_base,
                Ok(There),
            ),
            (
                "two runs, the second taking its base in, landed in one squash on it",
                &first,
                &caught_up,
                &caught_up_base,
                Ok(There),
            ),
            (
                "a second run whose file the base took without the first run's work",
                &first,
                &filed,
                &file_only,
                Ok(CannotTell),
            ),
            (
                "a third run that only restores a line the second merged run changed",
                &lined,
                &unlined,
                &merged_base,
                Ok(NotThere),
            ),
            (
                "that merged run's line restored by the third once squashed, then changed again",
                &lined,
                &unlined,
                &merged_changed,
                Ok(There),
            ),
            (
                "a third run that adds again the file the second landed run deleted",
                &retracted,
                &readded,
                &retract_base,
                Ok(NotThere),
            ),
            (
                "a third run that adds again a file its base deleted before the run began",
                &retracted,
                &readded,
                &undo_base,
                Ok(NotThere),
            ),
            (
                "that file added again once squashed, then deleted",
                &retracted,
                &readded,
                &readd_base,
                Ok(There),
            ),
            (
                "a third run that only deletes a file the second run's squash altered",
                &late,
                &unlate,
                &late_base,
                Ok(CannotTell),
            ),
            (
                "a third run that undoes the rest of the landed run",
                &part,
                &rest,
                &part_base,
                Ok(NotThere),
            ),
            (
                "that rest undone once squashed",
                &part,
                &rest,
                &rest_base,
                Ok(There),
            ),
            (
                "an unlanded commit that changes nothing",
                &base,
                &empty,
                &squash_base,
                Ok(NotThere),
            ),
            (
                "a base that changed the line beside the run's",
                &named,
                &first,
                &beside,
                Ok(NotThere),
            ),
            (
                "a squash that carried a merge of that base",
                &named,
                &first,
                &carried,
                Ok(CannotTell),
            ),
            (
                "that squash once the base rewrote the run's line",
                &named,
                &first,
                &carried_base,
                Ok(CannotTell),
            ),
            (
                "a second run's deletion, on the squash that carried that merge",
                &first,
                &dropped,
                &carried,
                Ok(NotThere),
            ),
            (
                "that deletion once squashed after it",
                &first,
                &dropped,
                &carried_drop,
                Ok(CannotTell),
            ),
            (
                "a second run that undoes all of the run that squash landed",
                &first,
                &all_undone,
                &carried,
                Ok(NotThere),
            ),
            (
                "that undoing once squashed after it",
                &first,
                &all_undone,
                &carried_none,
                Ok(CannotTell),
            ),
            (
                "an undoing begun after its base had undone that run",
                &undoing,
                &undoing_done,
                &carried_none,
                Ok(NotThere),
            ),
            (
                "a second run on an item that took that squash back, its base moved on",
                &first,
                &retaken,
                &retaken_ahead,
                Ok(NotThere),
            ),
            (
                "that second run once squashed",
                &first,
                &retaken,
                &retaken_base,
                Ok(CannotTell),
            ),
            (
                "a second run that took its base in, the base then changing the file that brought",
                &first,
                &caught_up,
                &far_moved,
                Ok(NotThere),
            ),
            (
                "that run once squashed after the change",
                &first,
                &caught_up,
                &far_landed,
                Ok(There),
            ),
            (
                "that run squashed after its base deleted the file, its own file then rewritten",
                &first,
                &caught_up,
                &gone_base,
                Ok(There),
            ),
            (
                "a squash that left one of the run's changes out",
                &named,
                &first,
                &left_out,
                Ok(CannotTell),
            ),
            (
                "a base that changed the run's line otherwise, and left its other file as it was",
                &named,
                &first,
                &early,
                Ok(NotThere),
            ),
            (
                "a squash that altered a line of the run, all of it then undone",
                &named,
                &first,
                &altered_undone,
                Ok(CannotTell),
            ),
            (
                "a squash that altered all a run of one line did",
                &added,
                &first,
                &altered_alone,
                Ok(CannotTell),
            ),
            (
                "a squash that carried a merge beside a file git merges no lines of",
                &binary,
                &binary_run,
                &binary_base,
                Ok(CannotTell),
            ),
            (
                "a run's change to a file git merges no lines of, which the base changed otherwise",
                &binary,
                &binary_alone,
                &binary_other,
                Ok(CannotTell),
            ),
            (
                "an unlanded change to a file the base renamed",
                &named,
                &edited,
                &renamed,
                Ok(NotThere),
            ),
            (
                "a squash that carried a merge of a base that renamed the file",
                &named,
                &edited,
                &renamed_beside,
                Ok(CannotTell),
            ),
            (
                "an unlanded change of a file's mode on a base that changed its lines",
                &named,
                &executable,
                &neither_base,
                Ok(NotThere),
            ),
            (
                "a line its base changed before the run began",
                &begun,
                &began,
                &early,
                Ok(NotThere),
            ),
            (
                "that line changed again by the base since",
                &begun,
                &began,
                &early_since,
                Ok(CannotTell),
            ),
            (
                "a run that only took in what its base changed, on an item whose work never landed",
                &first,
                &only_synced,
                &far_moved,
                Ok(NotThere),
            ),
            (
                "that item once squashed, its line then rewritten",
                &first,
                &only_synced,
                &only_synced_base,
                Ok(There),
            ),
            (
                "that item once a squash altered a line of it",
                &first,
                &only_synced,
                &only_altered,
                Ok(CannotTell),
            ),
            (
                "a second run that kept its item's line over its base's, which took the first run alone",
                &first,
                &kept,
                &kept_landed,
                Ok(NotThere),
            ),
            (
                "a second run that deletes a file of a run the base never took",
                &first,
                &dropped,
                &neither_base,
                Ok(NotThere),
            ),
            (
                "a second run that undoes a landed one and adds a file, part of the undoing taken",
                &first,
                &undone_filed,
                &drop_base,
                Ok(CannotTell),
            ),
            (
                "a squash that carried a merge of a base that changed another line of the file",
                &named,
                &first,
                &joined_base,
                Ok(There),
            ),
            (
                "that squash once the base rewrote the run's line in it",
                &named,
                &first,
                &joined_rewritten,
                Ok(There),
            ),
            (
                "a squash into a file the base had renamed that left one of the run's lines out",
                &named,
                &twice,
                &moved_base,
                Ok(CannotTell),
            ),
            (
                "a run's line without the mode the run gave its file",
                &named,
                &line_and_mode,
                &line_alone,
                Ok(CannotTell),
            ),
            (
                "a run's mode for its file without the line the run changed there",
                &named,
                &line_and_mode,
                &mode_alone,
                Ok(CannotTell),
            ),
            (
                "a file the run deleted that the base only emptied",
                &named,
                &cleared,
                &emptied,
                Ok(CannotTell),
            ),
            (
                "a squash that altered one of the run's files, took another and left the third out",
                &named,
                &filed,
                &altered_base,
                Ok(CannotTell),
            ),
            (
                "a base that changed the run's line otherwise, and left its other file's mode as it was",
                &binary,
                &two_files,
                &two_files_base,
                Ok(NotThere),
            ),
            (
                "a second run that puts back a line, on a base that took the first run alone",
                &ends_first,
                &ends_back,
                &ends_landed,
                Ok(NotThere),
            ),
            (
                "that line put back once squashed",
                &ends_first,
                &ends_back,
                &ends_undone,
                Ok(There),
            ),
            (
                "the same second run, its base having changed its own line to something else",
                &apart_first,
                &apart_back,
                &apart_landed,
                Ok(NotThere),
            ),
            (
                "an object the repository lacks",
                &base,
                missing,
                &base,
                Err(lacks.0),
            ),
        ];
        // A project below the top of its repository reads the same.
        let below = repo.path().join("below");
        std::fs::create_dir(&below).unwrap();
        for (row, start, tip, on, landed) in rows {
            let ever = landed_since(below.to_str().unwrap(), start, tip, on).map_err(|e| e.0);
            assert_eq!(ever, landed, "{row}");
        }
    }

    /// WHAT BROUGHT EACH PIECE: the first commit of the base that took a piece in, by a squash of the
    /// whole item, a squash a piece in either order, a merge commit or a fast-forward, whatever the
    /// base did since; for a piece whose lines a later one rewrote or took out before it was there, the
    /// commit that brought that one; and none for a piece git does not show there. Each row is a history
    /// ([`item_history`]); the branch asked of, the base or, for one fast-forwarded to it, the item;
    /// each piece as the commit of the item it was made on, counted from 1, 0 where the item was cut and
    /// none where that is not known, and the one it landed as; and the step that brought each.
    #[test]
    fn each_piece_is_brought_by_the_first_commit_of_the_base_that_took_it_in() {
        type Made = (Option<usize>, usize);
        const ONE: &[Made] = &[(Some(0), 1)];
        const TWO: &[Made] = &[(Some(0), 1), (Some(1), 2)];
        const THREE: &[Made] = &[(Some(0), 1), (Some(1), 2), (Some(2), 3)];
        type Row<'a> = (&'a str, &'a str, &'a [Made], &'a [Option<&'a str>]);
        let rows: [Row; 54] = [
            ("item a=1; base o=1", "base", ONE, &[None]),
            (
                "item a=1; item b=1; squash; base o=1",
                "base",
                TWO,
                &[Some("squash"), Some("squash")],
            ),
            (
                "item a=1; squash 1; base o=1; item b=1; squash 2",
                "base",
                TWO,
                &[Some("squash 1"), Some("squash 2")],
            ),
            (
                "item a=1; item b=1; base b=1; base o=1; base a=1",
                "base",
                TWO,
                &[Some("base a=1"), Some("base b=1")],
            ),
            // The base rewrote the first's line before it took the second.
            (
                "item a=1; squash 1; base a=2; item b=1; base b=1",
                "base",
                TWO,
                &[Some("squash 1"), Some("base b=1")],
            ),
            // One piece alone was taken, the first and the last.
            (
                "item a=1; item b=1; squash 1",
                "base",
                TWO,
                &[Some("squash 1"), None],
            ),
            (
                "item a=1; item b=1; base b=1",
                "base",
                TWO,
                &[None, Some("base b=1")],
            ),
            // The base undid the work, or rewrote it, since.
            (
                "item a=1; item b=1; squash; base a- b=2",
                "base",
                TWO,
                &[Some("squash"), Some("squash")],
            ),
            (
                "item a=1; base o=1; item b=1; merge; base o=2",
                "base",
                TWO,
                &[Some("merge"), Some("merge")],
            ),
            (
                "item a=1; merge 1; item b=1; merge 2",
                "base",
                TWO,
                &[Some("merge 1"), Some("merge 2")],
            ),
            // Squashed first, and merged with the next piece after.
            (
                "item a=1; squash 1; base o=1; item b=1; merge 2",
                "base",
                TWO,
                &[Some("squash 1"), Some("merge 2")],
            ),
            // Both squashed, the second over the first's line, and the item merged after.
            (
                "item a=1; item a=2; squash; base o=1; item b=1; merge 3",
                "base",
                THREE,
                &[Some("squash"), Some("squash"), Some("merge 3")],
            ),
            (
                "item a=1; item b=1",
                "item",
                TWO,
                &[Some("item a=1"), Some("item b=1")],
            ),
            // A piece of two commits, the last of which changes nothing.
            (
                "item a=1; item; item b=1",
                "item",
                &[(Some(0), 2), (Some(2), 3)],
                &[Some("item"), Some("item b=1")],
            ),
            // A later piece rewrote an earlier one's line, or took it out, before the base had it.
            (
                "item a=1; item a=2; squash",
                "base",
                TWO,
                &[Some("squash"), Some("squash")],
            ),
            (
                "item a=1 d=1; item d-; squash",
                "base",
                TWO,
                &[Some("squash"), Some("squash")],
            ),
            (
                "item a=1; item a-; item b=1; squash",
                "base",
                THREE,
                &[Some("squash"); 3],
            ),
            (
                "item a=1; item a=2; squash",
                "base",
                &[(Some(1), 2), (Some(0), 1)],
                &[Some("squash"), Some("squash")],
            ),
            // A piece that only undid another's, on a base that took neither, and then the next.
            ("item a=1; item a-; base o=2", "base", TWO, &[None, None]),
            (
                "item a=1; item a-; base o=2; item b=3; squash",
                "base",
                THREE,
                &[Some("squash"); 3],
            ),
            // So where the base came to hold that line by its own hand after.
            (
                "item a=1; item a=2; squash; base a=1",
                "base",
                TWO,
                &[Some("squash"), Some("squash")],
            ),
            // Each was there by itself before the other was.
            (
                "item a=1; base a=1; item a=2; base a=2",
                "base",
                TWO,
                &[Some("base a=1"), Some("base a=2")],
            ),
            (
                "item a=1 d=1; squash 1; item d-; base d-",
                "base",
                TWO,
                &[Some("squash 1"), Some("base d-")],
            ),
            // The third rewrote the first's line; the second, taken alone first, has its own place.
            (
                "item a=1; item b=1; item a=2; base b=1; squash",
                "base",
                THREE,
                &[Some("squash"), Some("base b=1"), Some("squash")],
            ),
            // A rewritten piece whose rewriting the base has not got.
            (
                "item a=1; item a=2; item b=1; base b=1",
                "base",
                THREE,
                &[None, None, Some("base b=1")],
            ),
            // The third rewrote the first's line, and the base took the third alone before the rest.
            (
                "item a=1; item b=1; item a=2; base a=2; base b=1",
                "base",
                THREE,
                &[Some("base a=2"), Some("base b=1"), Some("base a=2")],
            ),
            (
                "item a=1; item b=1; item a=2; base a=2; base o=1; squash",
                "base",
                THREE,
                &[Some("base a=2"), Some("squash"), Some("base a=2")],
            ),
            // So where each rewrote the one before it; where the base took a part of the first's work no
            // later one rewrote; and where it did not.
            (
                "item c=1; item a=1; item a=2; item a=3; base a=3",
                "base",
                &[(Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[Some("base a=3"); 3],
            ),
            (
                "item c=1; item a=1 b=1; item a=2; base b=1; base a=2",
                "base",
                &[(Some(1), 2), (Some(2), 3)],
                &[Some("base a=2"); 2],
            ),
            (
                "item a=1 b=1; item a=2; base a=2",
                "base",
                TWO,
                &[None, Some("base a=2")],
            ),
            // A piece that is not asked of was taken back before the base had the item: one that landed
            // before a piece and the one that rewrote it, and one that landed between them, in their file.
            (
                "item a=1; item b=1; item b=2; item a-; squash",
                "base",
                &[(Some(1), 2), (Some(2), 3)],
                &[Some("squash"); 2],
            ),
            (
                "base f=a.b.c.d.e; item f=A.b.c.d.e; item f=A.b.c.d.E; item f=X.b.c.d.E; \
                 item f=X.b.c.d.e; squash",
                "base",
                &[(Some(0), 1), (Some(2), 3)],
                &[Some("squash"); 2],
            ),
            // The base changed the line of an earlier run's piece it had taken, and then took this run's.
            (
                "item a=1; squash 1; base a=2; item b=1; item b=2; base b=2",
                "base",
                &[(Some(1), 2), (Some(2), 3)],
                &[Some("base b=2"); 2],
            ),
            // The last rewrote lines of two before it: in two files, in one, taken before the rest, and
            // where the one in between is not asked of or wrote more than was rewritten.
            (
                "item c=1; item a=1; item b=1; item a=2 b=2; item c-; squash",
                "base",
                &[(Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[Some("squash"); 3],
            ),
            (
                "base f=a.b.c.d.e.f.g; item c=1; item f=A.b.c.d.e.f.g; item f=A.b.c.d.e.f.G; \
                 item f=X.b.c.d.e.f.Y; item c-; squash",
                "base",
                &[(Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[Some("squash"); 3],
            ),
            (
                "item a=1; item b=1; item c=1; item a=2 b=2; base a=2 b=2; base c=1",
                "base",
                &[(Some(0), 1), (Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[
                    Some("base a=2 b=2"),
                    Some("base a=2 b=2"),
                    Some("base c=1"),
                    Some("base a=2 b=2"),
                ],
            ),
            (
                "item c=1; item a=1; item b=1; item a=2 b=2; item c-; squash",
                "base",
                &[(Some(1), 2), (Some(3), 4)],
                &[Some("squash"); 2],
            ),
            (
                "item c=1; item a=1; item b=1 o=1; item a=2 b=2; base a=2 b=2; base o=1",
                "base",
                &[(Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[Some("base a=2 b=2"), Some("base o=1"), Some("base a=2 b=2")],
            ),
            // And where that one was rewritten in part itself, or took a file of an earlier one's away.
            (
                "item a=1; item b=1; item a=2 b=2; item b=3; base a=2 b=3",
                "base",
                &[(Some(0), 1), (Some(1), 2), (Some(2), 3), (Some(3), 4)],
                &[Some("base a=2 b=3"); 4],
            ),
            (
                "item a=1 b=1; item a- c=2; base c=2; base b=1",
                "base",
                TWO,
                &[Some("base b=1"), Some("base c=2")],
            ),
            // The second rewrote a line another had changed since the first, which git cannot merge onto
            // the first's, and the third rewrote the first's other line.
            (
                "item a=1 b=1; item a=5; item a=2; item b=3; base a=1 b=3",
                "base",
                &[(Some(0), 1), (Some(2), 3), (Some(3), 4)],
                &[Some("base a=1 b=3"), None, Some("base a=1 b=3")],
            ),
            (
                "base f=a.b.c.d.e; item f=A.b.c.d.E; item f=P.b.c.d.E; item f=Q.b.c.d.E; \
                 item f=Q.b.c.d.F; base f=A.b.c.d.F",
                "base",
                &[(Some(0), 1), (Some(2), 3), (Some(3), 4)],
                &[Some("base f=A.b.c.d.F"), None, Some("base f=A.b.c.d.F")],
            ),
            // The base held what the second made of the first before either was made.
            (
                "item c=1; base a=2 b=1; item a=1 b=1; item a=2; base o=1",
                "base",
                &[(Some(1), 2), (Some(2), 3)],
                &[None; 2],
            ),
            // What the last was made on is not known, and so not what it changed.
            (
                "item c=1; item a=1; item a=2; item a=3; base a=3",
                "base",
                &[(Some(1), 2), (Some(2), 3), (None, 4)],
                &[None; 3],
            ),
            // What the second took back of the first is no rewriting of the second's.
            (
                "item a=1 b=1; item b- c=1; base a=1 b=1 c=1",
                "base",
                TWO,
                &[Some("base a=1 b=1 c=1"), None],
            ),
            // A base that altered the piece's own line on its way in.
            (
                "base f=a.b.c; item f=a.B.c; base f=a.X.c",
                "base",
                ONE,
                &[None],
            ),
            (
                "base f=a.b.c.d.e; item f=a.b.c.d.E; base f=A.b.c.d.e; squash; base f=A.b.c.d.X",
                "base",
                ONE,
                &[Some("squash")],
            ),
            // The item took its landed work back from the base between two pieces.
            (
                "item a=1; squash 1; base o=1; sync; item b=1; squash 3",
                "base",
                &[(Some(0), 1), (Some(2), 3)],
                &[Some("squash 1"), Some("squash 3")],
            ),
            // The base had made the third's change by itself before that piece was begun.
            (
                "item b=1; base a=1; item c=1; item a=1; squash",
                "base",
                THREE,
                &[Some("squash"); 3],
            ),
            // So, in a file it changed elsewhere before it took the item.
            (
                "base f=a.b.c.d.e; item b=1; base f=A.b.c.d.e; item c=1; item f=A.b.c.d.e; \
                 base f=A.b.c.d.E; squash",
                "base",
                THREE,
                &[Some("squash"); 3],
            ),
            // The base renamed the piece's file, and took its change under the new name.
            (
                "base f=a.b.c.d.e; item f=a.b.C.d.e; base f- g=a.b.c.d.e; base g=a.b.C.d.e; base o=1",
                "base",
                ONE,
                &[Some("base g=a.b.C.d.e")],
            ),
            // A forge whose clock runs behind dated its squash before the work.
            (
                "item a=1; @-100 squash; base o=1",
                "base",
                ONE,
                &[Some("@-100 squash")],
            ),
            // What a piece was made on is not known.
            (
                "item a=1; item b=1; squash",
                "base",
                &[(None, 1), (None, 2)],
                &[Some("squash"); 2],
            ),
            ("item a=1; item b=1; squash", "base", &[], &[]),
        ];
        for (history, on, made, brought) in rows {
            let (repo, tip, _) = item_history(history);
            let p = repo.path().to_str().unwrap();
            let steps = git(p, &["log", "--format=%H %s", "--all"]).unwrap();
            let called = |commit: &String| {
                let step = steps
                    .lines()
                    .find_map(|line| line.strip_prefix(commit.as_str()));
                step.unwrap().trim_start().to_string()
            };
            let states = git(p, &["rev-list", "--first-parent", "--reverse", &tip]).unwrap();
            let states: Vec<&str> = states.lines().collect();
            // The commit the item was cut at is the one before the first a step of its own made.
            let own = |commit: &&str| called(&commit.to_string()).starts_with("item");
            let cut = states.iter().position(own).unwrap() - 1;
            let state = |n: usize| states[cut + n].to_string();
            let pieces: Vec<PieceWork> = (made.iter())
                .map(|(from, tip)| PieceWork {
                    from: from.map(state),
                    tip: state(*tip),
                })
                .collect();
            let places = places(p, &pieces, on).map_err(|e| e.0).unwrap();
            let places: Vec<Option<String>> = (places.iter())
                .map(|place| place.as_ref().map(called))
                .collect();
            let brought: Vec<Option<String>> = (brought.iter())
                .map(|step| step.map(str::to_string))
                .collect();
            assert_eq!(places, brought, "{history}, on {on}");
        }
    }

    /// A PIECE LANDED OVER ANOTHER IS A MERGE WHOSE FIRST PARENT IS ITS OWN WORK, as rigger lands one: on a
    /// base fast-forwarded to it, what brought the other is that merge, the first commit of the base's own
    /// line that holds it; and an object the repository lacks is an error in git's words.
    #[test]
    fn a_piece_under_a_merge_is_brought_by_that_merge() {
        let (repo, tip, _) = item_history("item a=1; aside b=1");
        let p = repo.path().to_str().unwrap();
        let at = |rev: &str| git(p, &["rev-parse", rev]).unwrap().trim().to_string();
        // The second piece's landing: the work `b` on its own line, the first piece merged into it.
        git(p, &["checkout", "-q", "aside"]).unwrap();
        git(
            p,
            &[
                "-c",
                "user.name=u",
                "-c",
                "user.email=u@u",
                "merge",
                "-q",
                "--no-ff",
                "-m",
                "land",
                "item",
            ],
        )
        .unwrap();
        let landed = at("aside");
        let pieces = [
            (format!("{tip}^"), tip.clone()),
            (tip.clone(), landed.clone()),
        ];
        let pieces = pieces.map(|(from, tip)| PieceWork {
            from: Some(at(&from)),
            tip,
        });
        let places_on = |on: &str| places(p, &pieces, on).map_err(|e| e.0);
        assert_eq!(
            places_on("aside"),
            Ok(vec![Some(landed.clone()), Some(landed)])
        );

        let missing = "0123456789abcdef0123456789abcdef01234567";
        let lacks = in_history(p, &tip, missing).unwrap_err();
        assert_eq!(places_on(missing), Err(lacks.0));
    }

    /// The step of a history ([`item_history`]) that made each commit of the repository at `p`, by commit.
    fn steps_of(p: &str) -> std::collections::HashMap<String, String> {
        let steps = git(p, &["log", "--format=%H %s", "--all"]).unwrap();
        let steps = steps.lines().filter_map(|line| line.split_once(' '));
        steps
            .map(|(commit, step)| (commit.to_string(), step.to_string()))
            .collect()
    }

    /// The commit that `step` of a history made in the repository at `p`.
    fn commit_by(p: &str, step: &str) -> String {
        let made = steps_of(p).into_iter().find(|(_, of)| of == step);
        made.unwrap_or_else(|| panic!("no step {step}")).0
    }

    /// A FILE KEEPS ITS NAMES ALONG THE BASE'S OWN LINE: each it had, with the commit that gave it, whether
    /// that renamed it by itself, by a squash or by a merge. One written where another was renamed away is a
    /// file of its own, one written where a deleted one stood is that one again, and a copy is no rename.
    #[test]
    fn a_file_is_followed_through_each_name_the_base_gave_it() {
        type Row<'a> = (&'a str, &'a str, &'a [(&'a str, Option<&'a str>)]);
        let rows: [Row; 11] = [
            ("base f=a.b.c; base f=a.b.C", "f", &[("f", None)]),
            ("base f=a.b.c", "never", &[("never", None)]),
            (
                "base f=a.b.c; base o=1; base f- g=a.b.c; base g=a.b.C",
                "g",
                &[("g", Some("base f- g=a.b.c")), ("f", None)],
            ),
            ("base f=a.b.c; base f- g=a.b.c", "f", &[("f", None)]),
            (
                "base f=a.b.c; base f- g=a.b.c; base f=x.y.z; base f=x.y.Z",
                "f",
                &[("f", Some("base f=x.y.z"))],
            ),
            (
                "base f=a.b.c; base f- g=a.b.c; base g- f=a.b.c",
                "f",
                &[
                    ("f", Some("base g- f=a.b.c")),
                    ("g", Some("base f- g=a.b.c")),
                    ("f", None),
                ],
            ),
            ("base f=a.b.c; base f-; base f=a.b.C", "f", &[("f", None)]),
            (
                "base e=a.b.c; base e- f=a.b.c; base f-; base f=x.y.z",
                "f",
                &[("f", Some("base e- f=a.b.c")), ("e", None)],
            ),
            ("base f=a.b.c; base h=a.b.c", "h", &[("h", None)]),
            (
                "base f=a.b.c; item f- g=a.b.c; item g=a.b.c.d; base o=1; merge",
                "g",
                &[("g", Some("merge")), ("f", None)],
            ),
            (
                "base f=a.b.c; item f- g=a.b.c; base o=1; squash",
                "g",
                &[("g", Some("squash")), ("f", None)],
            ),
        ];
        for (history, path, named) in rows {
            let history = format!("{history}; item");
            let (repo, ..) = item_history(&history);
            let p = repo.path().to_str().unwrap();
            let named = named.iter().map(|(path, step)| Named {
                path: path.to_string(),
                since: step.map(|step| commit_by(p, step)),
            });
            let named: Vec<Named> = named.collect();
            assert_eq!(
                InRepo(p).names("base", path),
                Some(named),
                "{path} of {history}"
            );
            assert_eq!(
                InRepo(p).names("gone", path),
                None,
                "a base git does not hold"
            );
        }
        assert_eq!(InRepo("").names("base", "f"), None, "no repository");
    }

    /// WHAT EACH COMMIT OF THE BASE'S OWN LINE CHANGED after one of its commits, the oldest first: every file
    /// by its path after, a renamed one's path before too and a deleted one's alone; of a merge or a squash,
    /// what it brought, and nothing of the commits the branch had for itself. It cannot be told of a commit
    /// the base does not hold, nor of a base or a repository git does not.
    #[test]
    fn each_commit_of_the_base_tells_the_files_it_changed() {
        type Changed<'a> = &'a [(Option<&'a str>, &'a str)];
        // (a history, the step to tell from, what each later commit of the base changed)
        type Row<'a> = (&'a str, &'a str, &'a [(&'a str, Changed<'a>)]);
        let rows: [Row; 5] = [
            ("base f=a.b.c", "base f=a.b.c", &[]),
            (
                "base f=a.b.c g=u.v.w; base f=a.b.C; base f- g- h=a.b.C",
                "base f=a.b.c g=u.v.w",
                &[
                    ("base f=a.b.C", &[(None, "f")]),
                    ("base f- g- h=a.b.C", &[(None, "g"), (Some("f"), "h")]),
                ],
            ),
            (
                "base f=a.b.c; base f=a.b.C; base f- h=a.b.C",
                "base f=a.b.C",
                &[("base f- h=a.b.C", &[(Some("f"), "h")])],
            ),
            (
                "base f=a.b.c; item f- g=a.b.c; item g=a.b.c.d k=x; item k-; base o=1; merge",
                "base f=a.b.c",
                &[("base o=1", &[(None, "o")]), ("merge", &[(Some("f"), "g")])],
            ),
            (
                "base f=a.b.c; item f- g=a.b.c; item g=a.b.c.d; base o=1; squash",
                "base o=1",
                &[("squash", &[(Some("f"), "g")])],
            ),
        ];
        for (history, since, changed) in rows {
            let (repo, ..) = item_history(&format!("{history}; item z=1"));
            let p = repo.path().to_str().unwrap();
            git(p, &["config", "diff.renameLimit", "1"]).unwrap();
            git(p, &["config", "log.showSignature", "true"]).unwrap();
            let step = |(step, files): &(&str, Changed)| {
                let file = |(was, path): &(Option<&str>, &str)| {
                    (was.map(str::to_string), path.to_string())
                };
                Touched {
                    by: commit_by(p, step),
                    files: files.iter().map(file).collect(),
                }
            };
            let expected: Vec<Touched> = changed.iter().map(step).collect();
            let since = commit_by(p, since);
            let in_tree = InTree { repo: p, tree: "" };
            let by_path = |told: Option<Vec<Touched>>| {
                told.map(|mut told| {
                    let files = told.iter_mut().map(|step| &mut step.files);
                    files.for_each(|files| files.sort_by(|a, b| a.1.cmp(&b.1)));
                    told
                })
            };
            for told in [
                InRepo(p).touched("base", &since),
                in_tree.touched("base", &since),
            ] {
                assert_eq!(by_path(told), Some(expected.clone()), "{history}");
            }
            let of_the_item = commit_by(p, "item z=1");
            let untold = [
                ("base", &*of_the_item),
                ("base", "0000000000000000000000000000000000000000"),
                ("gone", &since),
            ];
            for (base, since) in untold {
                assert_eq!(InRepo(p).touched(base, since), None, "{base} {since}");
            }
            assert_eq!(InRepo("").touched("base", &since), None, "no repository");
        }
    }

    /// A file that was moved and edited is followed however many others that commit moved and edited, and
    /// whatever limit this clone's git is set to look for renames within.
    #[test]
    fn a_rename_is_followed_whatever_limit_git_is_set_to() {
        let first = "base f=a.b.c.d.e.f h=u.v.w.x.y.z";
        let moved = "base f- h- g=a.b.c.d.e.F i=u.v.w.x.y.Z";
        let (repo, ..) = item_history(&format!("{first}; {moved}; item"));
        let p = repo.path().to_str().unwrap();
        git(p, &["config", "diff.renameLimit", "1"]).unwrap();
        for (path, before) in [("g", "f"), ("i", "h")] {
            let named = [(path, Some(commit_by(p, moved))), (before, None)].map(|(path, since)| {
                let path = path.to_string();
                Named { path, since }
            });
            assert_eq!(InRepo(p).names("base", path), Some(named.to_vec()));
        }
    }

    /// WHAT REACHED A FILE after a commit of a branch: each commit of its own that changed the file, under
    /// whichever name; of a merge, those it brought since that changed it, and itself only where it made the
    /// change; nothing of what a merged branch did and undid, or brought back from before that commit; and
    /// whether the branch deleted the file. It cannot be told of a commit the branch does not hold.
    #[test]
    fn what_reached_a_file_is_every_commit_since_that_changed_it() {
        // (the history, the branch, the file, the step after which, the steps, whether it is gone)
        type Row<'a> = (
            &'a str,
            &'a str,
            &'a str,
            &'a str,
            Option<(&'a [&'a str], bool)>,
        );
        let rows: [Row; 17] = [
            (
                "base f=a.b.c; base f=A.b.c; base o=1; base f=A.B.c; item",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["base f=A.b.c", "base f=A.B.c"], false)),
            ),
            (
                "base f=a.b.c; base f=A.b.c; item",
                "base",
                "f",
                "base f=A.b.c",
                Some((&[], false)),
            ),
            (
                "base f=a.b.c.d.e.f.g; item f=A.b.c.d.e.f.g; item o=1; item f=A.B.c.d.e.f.g; \
                 base f=a.b.c.d.e.f.G; merge",
                "base",
                "f",
                "base f=a.b.c.d.e.f.g",
                Some((
                    &[
                        "item f=A.b.c.d.e.f.g",
                        "item f=A.B.c.d.e.f.g",
                        "base f=a.b.c.d.e.f.G",
                    ],
                    false,
                )),
            ),
            (
                "base f=a.b.c; item f=A.b.c; item f=B.b.c; squash",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["squash"], false)),
            ),
            (
                "base f=a.b.c; item f=A.b.c; item f=B.b.c",
                "item",
                "f",
                "base f=a.b.c",
                Some((&["item f=A.b.c", "item f=B.b.c"], false)),
            ),
            (
                "base f=a.b.c; item f=A.b.c; item f=a.b.c o=1; merge",
                "base",
                "f",
                "base f=a.b.c",
                Some((&[], false)),
            ),
            (
                "base f=a.b.c; item f=A.b.c; item f=a.b.c o=1; merge 2; item f=a.B.c; merge 3",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["item f=a.B.c"], false)),
            ),
            (
                "base f=a.b.c; item o=1; merge f=a.X.c",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["merge f=a.X.c"], false)),
            ),
            (
                "base f=a.b.c; item o=1; base f=A.b.c; sync",
                "item",
                "f",
                "base f=A.b.c",
                Some((&[], false)),
            ),
            (
                "base f=a.b.c; item o=1; base f=A.b.c; sync",
                "item",
                "f",
                "base f=a.b.c",
                Some((&["base f=A.b.c"], false)),
            ),
            // The branch knew the file by the name the base had taken from it.
            (
                "base f=a.b.c.d.e; item f=A.b.c.d.e; base f- g=a.b.c.d.e; merge; base g=A.b.c.d.E",
                "base",
                "g",
                "base f=a.b.c.d.e",
                Some((
                    &[
                        "item f=A.b.c.d.e",
                        "base f- g=a.b.c.d.e",
                        "base g=A.b.c.d.E",
                    ],
                    false,
                )),
            ),
            // Another file has that name now.
            (
                "base f=a.b.c; base f- g=a.b.c; base f=x.y.z; aside g=a.b.C; aside f=x.y.Z; take; item",
                "base",
                "g",
                "base f=a.b.c",
                Some((&["base f- g=a.b.c", "aside g=a.b.C"], false)),
            ),
            (
                "base f=a.b.c; base f- g=a.b.c; base f=x.y.z; base f=x.y.Z; item",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["base f=x.y.z", "base f=x.y.Z"], false)),
            ),
            (
                "base f=a.b.c; base f-; item",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["base f-"], true)),
            ),
            (
                "base f=a.b.c; base f-; base f=a.b.C; item",
                "base",
                "f",
                "base f=a.b.c",
                Some((&["base f-", "base f=a.b.C"], false)),
            ),
            (
                "base f=a.b.c; item",
                "base",
                "never",
                "base f=a.b.c",
                Some((&[], false)),
            ),
            ("base f=a.b.c; item o=1", "base", "f", "item o=1", None),
        ];
        for (history, on, path, since, expected) in rows {
            let (repo, ..) = item_history(history);
            let p = repo.path().to_str().unwrap();
            let line = InRepo(p);
            let named = line.names(on, path).unwrap();
            let steps = steps_of(p);
            let read = line
                .reached(on, &commit_by(p, since), &named)
                .map(|reached| {
                    let mut read: Vec<&str> =
                        (reached.commits.iter()).map(|of| &*steps[of]).collect();
                    read.sort();
                    (read, reached.is_gone)
                });
            let expected = expected.map(|(steps, is_gone)| {
                let mut steps = steps.to_vec();
                steps.sort();
                (steps, is_gone)
            });
            assert_eq!(read, expected, "{path} on {on} since {since}: {history}");
            let lacked = "1".repeat(40);
            assert_eq!(line.reached(on, &lacked, &named), None, "{history}");
        }
    }

    /// WHOSE A COMMIT IS: a piece's are those of its own line back to what it was made on, and none of the
    /// base's that it merged in; of one made on what is not known, the last alone; and the commit that took
    /// a piece back off its run's branch is that piece's too. A piece changed a file where what it landed
    /// differs there from what it was made on, which cannot be told where either is not known.
    #[test]
    fn a_commit_is_of_the_piece_whose_own_line_it_is_on() {
        let first = "base f=a.b.c.d.e.f.g";
        let history = format!(
            "{first}; item f=A.b.c.d.e.f.g; base f=a.b.c.d.e.f.G; sync; item f=A.b.c.D.e.f.G; item o=1"
        );
        let (repo, tip, _) = item_history(&history);
        let p = repo.path().to_str().unwrap();
        let of = |step: &str| commit_by(p, step);
        let (one, two) = (of("item f=A.b.c.D.e.f.G"), of("item o=1"));
        let message = format!("rigger: compensate u {}", takes_back(&two));
        let revert = ["commit", "-q", "--allow-empty", "-m", &message];
        let undone = {
            git_ok_at(p, "@2000000000 +0000", &["checkout", "-q", "item"]);
            git_ok_at(p, "@2000000000 +0000", &revert);
            git(p, &["rev-parse", "HEAD"]).unwrap().trim().to_string()
        };
        assert_ne!(undone, tip, "premise");
        let commits = [
            of("item f=A.b.c.d.e.f.g"),
            of("base f=a.b.c.d.e.f.G"),
            one.clone(),
            two.clone(),
            undone,
        ];
        let work = |from: Option<&String>, tip: &String| PieceWork {
            from: from.cloned(),
            tip: tip.clone(),
        };
        let start = of(first);
        let works = [
            work(Some(&start), &one),
            work(Some(&one), &two),
            work(None, &two),
            work(Some(&start), &"1".repeat(40)),
        ];
        let line = InRepo(p);
        let made = line.made("item", &start, &commits, &works);
        let expected = [vec![0], vec![], vec![0], vec![1, 2], vec![1, 2]];
        assert_eq!(made, Some(expected.to_vec()));
        assert_eq!(line.made("gone", &start, &commits, &works), None);

        let named = line.names("item", "f").unwrap();
        let changed = works.each_ref().map(|work| line.changed(work, &named));
        assert_eq!(changed, [Some(true), Some(false), None, None]);
    }

    /// A base may hold a piece it is not shown to where it changed the piece's line otherwise, and where git
    /// cannot judge the piece; it does not where it left that line as it was.
    #[test]
    fn a_base_may_hold_a_piece_whose_lines_it_changed() {
        let (repo, tip, _) = item_history("base f=a.b.c.d.e; item f=A.b.c.d.e; base f=a.b.c.d.E");
        let p = repo.path().to_str().unwrap();
        let work = |tip: &str| PieceWork {
            from: Some(commit_by(p, "base f=a.b.c.d.e")),
            tip: tip.to_string(),
        };
        let line = InRepo(p);
        assert!(!line.may_hold("base", &work(&tip)));
        assert!(line.may_hold("base", &work(&"1".repeat(40))));
        let (repo, tip, _) = item_history("base f=a.b.c.d.e; item f=A.b.c.d.e; base f=X.b.c.d.e");
        let p = repo.path().to_str().unwrap();
        let from = Some(commit_by(p, "base f=a.b.c.d.e"));
        assert!(InRepo(p).may_hold("base", &PieceWork { from, tip }));
    }

    /// WHAT OF A RUN'S WORK IS ON THE MAIN LINE ([`InRepo`]) is read off the base it recorded: the commit that
    /// brought each piece its records say landed that this clone has and that base holds. A base the clone lacks, and a repository that is none, cannot tell; a base that names an item is
    /// no main line, so nothing is there.
    #[test]
    fn what_of_a_runs_work_is_on_the_main_line_is_read_off_its_base() {
        use crate::test_support::{commit_tree, git_ok, git_out, temp_git_project_with_commit};
        use rigger_domain::ledger::TYPE_UNIT_INTEGRATED;
        use serde_json::json;
        let repo = temp_git_project_with_commit();
        let root = repo.path();
        git_ok(root, &["branch", "-M", "main"]);
        let head = || git_out(root, &["rev-parse", "HEAD"]);
        let commit = |file: &str| {
            std::fs::write(root.join(file), file).unwrap();
            commit_tree(root);
            head()
        };
        let start = head();
        git_ok(root, &["checkout", "-qb", "work"]);
        let (one, two) = (commit("one"), commit("two"));
        git_ok(root, &["checkout", "-q", "main"]);
        git_ok(root, &["merge", "-q", "--no-ff", "--no-edit", &one]);
        let merge = head();

        let lacked = "1".repeat(40);
        let piece = |unit: &str, commit: &str| Brought {
            unit: unit.to_string(),
            commit: commit.to_string(),
        };
        let run = |base: &str| -> Vec<Event> {
            let started = rigger_domain::run::RunStarted {
                run: "r".to_string(),
                base: base.to_string(),
                ..Default::default()
            };
            let landed = |(unit, commit): (&str, &String)| {
                let body = json!({"id": unit, "commit": commit}).to_string();
                Event::new(TYPE_UNIT_INTEGRATED, body.into_bytes())
            };
            let landings = [("lacked", &lacked), ("u", &one), ("v", &two)].map(landed);
            [vec![started.to_event().unwrap()], landings.to_vec()].concat()
        };
        let here = root.to_str().unwrap();
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        // (the case, the repository, the base the run recorded, the pieces that base holds)
        let rows = [
            ("merged", here, "main", Some(vec![piece("u", &merge)])),
            ("a base the clone lacks", here, "origin/main", None),
            ("an item", here, "rigger/item/x", Some(Vec::new())),
            ("no base recorded", here, "", None),
            ("no repository", nowhere, "main", None),
            ("none named", "", "main", None),
        ];
        let in_a_tree = |repo| InTree { repo, tree: here };
        for (row, repo, base, brought) in rows {
            assert_eq!(in_a_tree(repo).brought(&run(base)), brought, "{row}");
            assert_eq!(InRepo(repo).brought(&run(base)), brought, "{row}");
        }

        // (the case, the repository, a commit, one that may be in its history)
        let rows = [
            ("before it", here, &merge, &start, Some(true)),
            ("itself", here, &merge, &merge, Some(true)),
            ("after it", here, &start, &merge, Some(false)),
            ("on a branch apart", here, &merge, &two, Some(false)),
            ("one the clone lacks", here, &merge, &lacked, None),
            ("none named", "", &merge, &start, None),
        ];
        for (row, repo, commit, earlier, held) in rows {
            assert_eq!(in_a_tree(repo).holds(commit, earlier), held, "{row}");
            assert_eq!(InRepo(repo).holds(commit, earlier), held, "{row}");
        }
    }

    /// Text git tells again after a rename, `name` in it so no two files hold the same.
    fn told_again(name: &str) -> Vec<u8> {
        format!("a line of {name}, long enough for git to find the file again\n")
            .repeat(4)
            .into_bytes()
    }

    /// Rename the file at `from` under `root` to `to`, and add a line to it.
    fn rename_edited(root: &std::path::Path, from: &str, to: &str) {
        let held = std::fs::read(root.join(from)).unwrap();
        write_at(root, to, &[&held[..], b"one more line\n"].concat());
        std::fs::remove_file(root.join(from)).unwrap();
    }

    /// WHAT A PIECE LEAVES CHANGED is every file that is not as it was where its branch began, committed or
    /// not and tracked or not, by its path now and whether it was there, a renamed one having been, whatever
    /// limit the clone sets to git's search for renames; but
    /// neither a deleted one, nor one git ignores, nor one changed back, nor what another piece landed on
    /// the run's branch meanwhile. Reading it leaves the tree and its index as they were.
    #[test]
    fn what_a_piece_leaves_changed_is_read_from_where_its_branch_began() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        for name in ["kept", "gone", "before", "old", "back"] {
            write_at(repo.path(), name, &told_again(name));
        }
        git(&repo_path, &["config", "diff.renameLimit", "1"]).unwrap();
        write_at(repo.path(), ".gitignore", b"ignored\n");
        git_commit_all(&repo_path, "base");
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/changed");
        let changed = || -> Vec<(String, bool)> {
            let changed = wt.left_changed().unwrap().into_iter();
            changed.map(|file| (file.path, file.was_there)).collect()
        };
        assert_eq!(changed(), [], "nothing is changed yet");

        write_at(&wt_path, "kept", b"another\n");
        write_at(&wt_path, "added", b"one\n");
        write_at(&wt_path, "back", b"changed\n");
        git_commit_all(wt_path.to_str().unwrap(), "committed");
        write_at(repo.path(), "of another", b"other\n");
        git_commit_all(&repo_path, "another piece");
        write_at(&wt_path, "back", &told_again("back"));
        std::fs::remove_file(wt_path.join("gone")).unwrap();
        rename_edited(&wt_path, "before", "after");
        rename_edited(&wt_path, "old", "new");
        write_at(&wt_path, "ignored", b"x\n");
        std::fs::create_dir(wt_path.join("dir")).unwrap();
        write_at(&wt_path, "dir/new one", b"new\n");

        let status = || git(wt_path.to_str().unwrap(), &["status", "--porcelain"]).unwrap();
        let before = status();
        let left = ["added", "after", "dir/new one", "kept", "new"];
        let was_there = [false, true, false, true, true];
        let left: Vec<(String, bool)> = (left.iter().zip(was_there))
            .map(|(path, was)| (path.to_string(), was))
            .collect();
        assert_eq!(changed(), left);
        assert_eq!(status(), before, "its index is as it was");
        wt.remove().unwrap();
    }

    /// EVERY PATH A PIECE CHANGED by a commit of its branch, from where that began: a file it deleted and the
    /// path one had before it was renamed among them, but nothing the tree holds outside that commit, nor
    /// what another piece landed on the run's branch meanwhile.
    #[test]
    fn what_a_piece_changed_holds_what_it_deleted_and_renamed() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        for name in ["kept", "gone", "old", "same"] {
            write_at(repo.path(), name, &told_again(name));
        }
        git_commit_all(&repo_path, "base");
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/touched");
        let at = wt_path.to_str().unwrap();
        let began = head_sha_of(at);
        write_at(&wt_path, "kept", b"another\n");
        std::fs::remove_file(wt_path.join("gone")).unwrap();
        git_commit_all(at, "first");
        let first = head_sha_of(at);
        write_at(&wt_path, "added", b"one\n");
        rename_edited(&wt_path, "old", "new");
        git_commit_all(at, "second");
        write_at(repo.path(), "of another", b"other\n");
        git_commit_all(&repo_path, "another piece");
        write_at(&wt_path, "same", b"not in a commit\n");

        // (the commit, the paths it changed from where the branch began)
        let rows: [(&str, &[&str]); 3] = [
            (&began, &[]),
            (&first, &["gone", "kept"]),
            ("HEAD", &["added", "gone", "kept", "new", "old"]),
        ];
        for (to, paths) in rows {
            let mut changed: Vec<String> = wt.changed_by(to).unwrap().into_iter().collect();
            changed.sort();
            assert_eq!(changed, paths, "{to}");
        }
        assert!(wt.changed_by("nowhere").is_err());
        wt.remove().unwrap();
    }

    /// What was renamed between two commits is told both ways, and as one rename where a file had another name
    /// between them; of a commit the repository lacks, and with no repository, it cannot be told.
    #[test]
    fn what_was_renamed_between_two_commits_is_told_either_way() {
        let repo = init_repo();
        let at = repo.path().to_str().unwrap();
        for name in ["first", "kept"] {
            write_at(repo.path(), name, &told_again(name));
        }
        git_commit_all(at, "base");
        let began = head_sha_of(at);
        rename_edited(repo.path(), "first", "second");
        git_commit_all(at, "once");
        rename_edited(repo.path(), "second", "third");
        git_commit_all(at, "twice");
        let pairs = |was: &str, now: &str| Some(vec![(was.to_string(), now.to_string())]);
        let rows = [
            (at, [&*began, "HEAD"], pairs("first", "third")),
            (at, ["HEAD", &began], pairs("third", "first")),
            (at, ["HEAD~1", "HEAD"], pairs("second", "third")),
            (at, ["HEAD", "HEAD"], Some(vec![])),
            (at, ["nowhere", "HEAD"], None),
            ("", [&began, "HEAD"], None),
        ];
        for (repo, [from, to], moved) in rows {
            assert_eq!(InRepo(repo).moved(from, to), moved, "{from} to {to}");
            let in_tree = InTree { repo, tree: "" };
            assert_eq!(in_tree.moved(from, to), moved, "{from} to {to}, a writer's");
        }
    }

    /// WHAT EACH STEP TO A WRITER'S TREE RENAMED ([`InTree`]), the latest first, whatever limit the clone sets to
    /// git's search for renames: what its tree did since the last piece that landed in it, what each of
    /// those pieces did, and what its run began with that the base did not hold. A piece that landed beside
    /// it is no step of its, and where there is no tree the run's checkout is read. Git cannot tell it where
    /// the run named no commit it began at or a base this clone lacks, or where git fails on the tree.
    #[test]
    fn a_writers_tree_tells_what_each_step_to_it_renamed() {
        use rigger_domain::ledger::TYPE_UNIT_INTEGRATED;
        use serde_json::json;
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        // Each step renames both files of the one before it, `a<n>` and `b<n>`, to those of `n + 1`.
        let step = |root: &std::path::Path, n: u32| {
            for name in ["a", "b"] {
                rename_edited(root, &format!("{name}{n}"), &format!("{name}{}", n + 1));
            }
        };
        let lands = |n: u32| {
            step(repo.path(), n);
            git_commit_all(&repo_path, &format!("step {n}"));
            git(&repo_path, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_string()
        };
        for name in ["a0", "b0"] {
            write_at(repo.path(), name, &told_again(name));
        }
        git(&repo_path, &["config", "diff.renameLimit", "1"]).unwrap();
        git_commit_all(&repo_path, "base");
        git(&repo_path, &["branch", "base"]).unwrap();
        let (begun, one, two) = (lands(0), lands(1), lands(2));
        let (wt_path, wt) = temp_wt(&repo_path, "rigger/u/renamed");
        let beside = lands(3);
        step(&wt_path, 3);

        let run = |base: &str, base_tip: &str, landed: &[(&str, &String)]| -> Vec<Event> {
            let started = rigger_domain::run::RunStarted {
                run: "r".to_string(),
                base: base.to_string(),
                base_tip: base_tip.to_string(),
                ..Default::default()
            };
            let landed = landed.iter().map(|(unit, commit)| {
                let body = json!({"id": unit, "commit": commit}).to_string();
                Event::new(TYPE_UNIT_INTEGRATED, body.into_bytes())
            });
            [started.to_event().unwrap()]
                .into_iter()
                .chain(landed)
                .collect()
        };
        let landed = [("one", &one), ("two", &two), ("beside", &beside)];
        let tree = wt_path.to_str().unwrap();
        let renames = |by: &str, from: u32, to: u32| Renames {
            by: Some(by.to_string()).filter(|by| !by.is_empty()),
            files: (["a", "b"].iter())
                .map(|name| (format!("{name}{from}"), format!("{name}{to}")))
                .collect(),
        };
        let none = |by: &str| Renames {
            files: vec![],
            ..renames(by, 0, 0)
        };
        // (the case, the run's records, the tree, what each step renamed)
        let rows = [
            (
                "two pieces landed in it",
                run("base", &begun, &landed),
                tree,
                Some(vec![
                    renames("", 3, 4),
                    renames("two", 2, 3),
                    renames("one", 1, 2),
                    renames("", 0, 1),
                ]),
            ),
            (
                "nothing landed",
                run("base", &begun, &[]),
                tree,
                Some(vec![renames("", 1, 4), renames("", 0, 1)]),
            ),
            (
                "begun where the base is, one of its pieces landed before",
                run("base", "base", &[("before", &begun), ("one", &one)]),
                tree,
                Some(vec![
                    renames("", 2, 4),
                    renames("one", 1, 2),
                    renames("before", 0, 1),
                    none(""),
                ]),
            ),
            (
                "no base named",
                run("", &begun, &landed[..1]),
                tree,
                Some(vec![renames("", 2, 4), renames("one", 1, 2)]),
            ),
            (
                "no tree",
                run("base", &begun, &landed[1..]),
                "",
                Some(vec![
                    none(""),
                    renames("beside", 3, 4),
                    renames("two", 1, 3),
                    renames("", 0, 1),
                ]),
            ),
            (
                "no commit it began at",
                run("base", "", &landed),
                tree,
                None,
            ),
            (
                "a base the clone lacks",
                run("gone", &begun, &landed),
                tree,
                None,
            ),
        ];
        let in_tree = |tree| InTree {
            repo: &repo_path,
            tree,
        };
        for (row, run, tree, renamed) in &rows {
            assert_eq!(in_tree(tree).renamed(run), *renamed, "{row}");
            assert_eq!(
                InRepo(&repo_path).renamed(run),
                None,
                "{row}: it shows no tree"
            );
        }
        let nested = wt_path.join("nested");
        std::fs::create_dir(&nested).unwrap();
        git(nested.to_str().unwrap(), &["init", "-q"]).unwrap();
        assert_eq!(
            in_tree(tree).renamed(&rows[0].1),
            None,
            "git fails on the tree"
        );
        wt.remove().unwrap();
    }

    /// A CONFLICT IS READ LINE BY LINE, AND NO LINE SHOWS A LANDING: where git cannot merge the run's
    /// change of a file into the base's file by itself, git cannot tell when the base changed each
    /// place the run did, however like the run, or shows part of the run's change at one of them. The
    /// work is not there when the base left a place the run changed as it was and shows none of the
    /// run's changes, as where it changed only the line beside. It is there only where git merges
    /// the run's change in and changes nothing.
    #[test]
    fn landed_since_reads_a_file_git_cannot_merge_line_by_line() {
        use Landing::{CannotTell, NotThere, There};
        // Each row: the file, a word a line, as the run began, as the run left it, and as the base
        // holds it (none where empty), and what `landed_since` answers.
        let rows: [(&str, &str, &str, Landing); 50] = [
            // The base changed the line beside the run's, below and above, with the run's and without.
            ("a b c d e", "a b C d e", "a b C D e", CannotTell),
            ("a b c d e", "a b C d e", "a B C d e", CannotTell),
            ("a b c d e", "a b C d e", "a b c D e", NotThere),
            ("a b c d e", "a b C d e", "a B c d e", NotThere),
            // It changed a line further off, which git merges by itself, with the run's and without.
            ("a b c d e", "a b C d e", "A b C d e", There),
            ("a b c d e", "a b C d e", "A b c d e", NotThere),
            // Of two lines the run changed, the base changed the first alone, the last alone, both.
            ("a b c d e", "a B C d e", "a B c d e", CannotTell),
            ("a b c d e", "a B C d e", "a b C d e", CannotTell),
            ("a b c d e", "a B C d e", "a B C D e", CannotTell),
            // Of two lines the run made one, the base made that one of the first alone, the last alone.
            ("a b c d", "a X d", "a X c d", CannotTell),
            ("a b c d", "a X d", "a b X d", CannotTell),
            // The base changed the run's line otherwise, and added nothing of the run's.
            ("a b c", "a B c", "a X c", CannotTell),
            // Both add lines at one place, in either order, and the base alone.
            ("a b", "a R S b", "a X R S b", CannotTell),
            ("a b", "a R S b", "a R S X b", CannotTell),
            ("a b", "a R S b", "a X b", CannotTell),
            // The run's lines with one between them, in another order, and with one missing.
            ("a b", "a R S b", "a R X S b", CannotTell),
            ("a b", "a R S b", "a S R b", CannotTell),
            ("a b", "a R S b", "a S X b", CannotTell),
            // A line added between two: the base changed the line on either side of it, or further.
            ("a b c d", "a b R c d", "a b C d", CannotTell),
            ("a b c d", "a b R c d", "a B c d", CannotTell),
            ("a b c d", "a b R c d", "a b c D", NotThere),
            ("a b c d", "a b R c d", "A b c d", NotThere),
            ("a b c d", "a b R c d", "a b R C d", CannotTell),
            // A line that holds no word, which the base added among others, or beside another change.
            ("a b", "a } b", "a X } b", CannotTell),
            ("a b", "a } b", "a } B", CannotTell),
            // A deletion: the base deleted more, or put another line in its place, or beside it.
            ("a b c d", "a c d", "a d", CannotTell),
            ("a b c d", "a c d", "a X c d", CannotTell),
            ("a b c d", "a c d", "a C d", CannotTell),
            // Two places: one made and one untouched, one made and one changed otherwise, neither
            // made and one untouched, neither made and both changed.
            ("a b c d e", "A b c d E", "A b c d e", CannotTell),
            ("a b c d e", "A b c d E", "A b c d X", CannotTell),
            ("a b c d e", "A b c d E", "X b c d e", NotThere),
            ("a b c d e", "A b c d E", "X b c d Y", CannotTell),
            // Two places, one untouched. The other shows the run's line beside the base's own, one of
            // the run's two lines, the run's lines the other way round, and a line of the run's that
            // holds no word, or one that does in no ASCII letter, among others.
            ("a b c d e", "A b c d E", "A X c d e", CannotTell),
            ("a b c d e", "a R S b c d E", "a R b c d e", CannotTell),
            ("a b c d e", "a R S b c d E", "a X S R b c d e", CannotTell),
            ("a b c d e", "a } b c d E", "a X } b c d e", NotThere),
            ("a b c d e", "a é b c d E", "a X é b c d e", CannotTell),
            // Two places, one untouched. The other is lines the run deleted: all of them gone, one of
            // them gone, and none, the base having changed the line beside them.
            ("a b c d e f", "a d e F", "a X d e f", CannotTell),
            ("a b c d e f", "a d e F", "a c d e f", CannotTell),
            ("a b c d e f", "a d e F", "a b c X e f", NotThere),
            // One base change over several of the run's: a line fewer, one line for two, the two in the
            // other order; and the run's line beside others in a wider rewrite of the same place.
            ("a b c d e", "a X c X e", "a X e", CannotTell),
            ("a b c d e", "a X c X e", "a X Z e", CannotTell),
            ("a b c d e", "a X c Y e", "a Y X e", CannotTell),
            ("a b c d", "a X d", "a X C d", CannotTell),
            ("a b c d e", "a b N d e", "a N Z Y e", CannotTell),
            // A file the run added, with more after it, with a line altered, and not there at all.
            ("", "R S", "R S X", CannotTell),
            ("", "R S", "R X", CannotTell),
            ("", "R S", "", NotThere),
            // A file the run deleted, which the base then changed.
            ("a b", "", "a B", CannotTell),
            // A change the base never touched.
            ("a b c", "a B c", "a b c", NotThere),
        ];
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        let root = run_git(p, &["rev-parse", "HEAD"]).unwrap();
        let commit = |from: &str, words: &str| {
            run_git(p, &["checkout", "-q", "--detach", from]).unwrap();
            let file = repo.path().join("f");
            let body: String = words.split(' ').map(|word| format!("{word}\n")).collect();
            match words {
                "" => drop(std::fs::remove_file(&file)),
                _ => std::fs::write(&file, body).unwrap(),
            }
            run_git(p, &["add", "-A"]).unwrap();
            run_git(p, &["commit", "-q", "--allow-empty", "-m", "words"]).unwrap();
            run_git(p, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_string()
        };
        for (start, run, base, landing) in rows {
            let start_at = commit(root.trim(), start);
            let (tip, on) = (commit(&start_at, run), commit(&start_at, base));
            let answer = landed_since(p, &start_at, &tip, &on).map_err(|e| e.0);
            assert_eq!(answer, Ok(landing), "{start:?} to {run:?} on {base:?}");
        }
    }

    /// WHEN THE BASE WAS LAST BROUGHT UP TO DATE: the latest of when its ref last moved, when a
    /// fetch from any worktree last found its branch where it stands, and when the clone was made. A
    /// fetch that failed, that asked for another branch, or that asked another remote, whose branch
    /// of the same name may stand where the base did, tells nothing of the base, nor does one that
    /// found elsewhere the branch a local base follows. A local base that follows none is told of by
    /// its own record alone, and git keeps no time for a base that is no ref, or whose record is gone.
    #[test]
    fn a_base_was_brought_up_to_date_when_git_last_saw_it_move_or_found_it_where_it_stands() {
        const EPOCH: u64 = 1_700_000_000;
        // The clone's own time, and what each step below is: the time it is made at, in seconds
        // since that, the tree it is made in, its git arguments, where `<dir>` stands for the
        // directory that holds every tree, and whether git does it.
        type Step<'a> = (u64, &'a str, &'a [&'a str], bool);
        let upstream: Step = (
            10,
            "up",
            &["commit", "-q", "--allow-empty", "-m", "on"],
            true,
        );
        let fetch: &[&str] = &["fetch", "-q", "origin"];
        let quiet: &[&str] = &["fetch", "-q", "--no-write-fetch-head", "origin"];
        let expire: &[&str] = &["reflog", "expire", "--expire=now", "--all"];
        // A fork, cloned as the clone was, whose branch stands where the clone's base then did.
        let fork: Step = (0, "clone", &["remote", "add", "fork", "../fork"], true);
        let from_fork: &[&str] = &["fetch", "-q", "fork"];
        // A host reached over ssh that is this one, for an address naming a user and a host.
        let to_itself = "sh -c 'eval \"$1\"'";
        let ssh: &[&str] = &["config", "core.sshCommand", to_itself];
        let ssh_kind: &[&str] = &["config", "ssh.variant", "simple"];
        let at_host = |address: &'static [&'static str]| {
            vec![
                (0, "clone", ssh, true),
                (0, "clone", ssh_kind, true),
                (0, "clone", address, true),
                (20, "clone", fetch, true),
            ]
        };
        let rows: Vec<(&str, Vec<Step>, &str, Option<u64>)> = vec![
            ("never fetched since cloned", vec![], "origin/main", Some(0)),
            (
                "a fetch that moved it, in its ref's record alone",
                vec![upstream, (20, "clone", quiet, true)],
                "origin/main",
                Some(20),
            ),
            (
                "a fetch that brought nothing",
                vec![(20, "clone", fetch, true)],
                "origin/main",
                Some(20),
            ),
            (
                "the remote's own name for its base",
                vec![(20, "clone", fetch, true)],
                "origin",
                Some(20),
            ),
            (
                "a later fetch of another branch alone",
                vec![
                    upstream,
                    (20, "clone", fetch, true),
                    (30, "clone", &["fetch", "-q", "origin", "side"], true),
                ],
                "origin/main",
                Some(20),
            ),
            (
                "a fetch of another branch that stands at the base's commit",
                vec![(20, "clone", &["fetch", "-q", "origin", "twin"], true)],
                "origin/main",
                Some(0),
            ),
            (
                "a fetch of the branch whose name ends the base's",
                vec![(20, "clone", &["fetch", "-q", "origin", "main"], true)],
                "origin/of/main",
                Some(0),
            ),
            (
                "a fetch that failed",
                vec![(20, "clone", &["fetch", "-q", "origin", "gone"], false)],
                "origin/main",
                Some(0),
            ),
            (
                "a fetch of a fork that stands where the clone's copy does, its remote having moved on",
                vec![upstream, fork, (20, "clone", from_fork, true)],
                "origin/main",
                Some(0),
            ),
            (
                "a fetch of the fork that wrote over the record of one from the base's own remote",
                vec![
                    fork,
                    (20, "clone", fetch, true),
                    (30, "clone", from_fork, true),
                ],
                "origin/main",
                Some(0),
            ),
            (
                "a fetch of a fork whose address differs from the base's own in a directory's name alone",
                vec![
                    (0, "up", &["clone", "-q", ".", "../one@host/up"], true),
                    (0, "up", &["clone", "-q", ".", "../two@host/up"], true),
                    (0, "clone", &["remote", "set-url", "origin", "../one@host/up"], true),
                    (0, "clone", &["remote", "add", "fork", "../two@host/up"], true),
                    (20, "clone", from_fork, true),
                ],
                "origin/main",
                Some(0),
            ),
            (
                "the fork's own branch, once fetched",
                vec![
                    fork,
                    (20, "clone", from_fork, true),
                    (30, "clone", from_fork, true),
                ],
                "fork/main",
                Some(30),
            ),
            (
                "a remote whose address names a user, and ends in its .git and a slash",
                at_host(&["remote", "set-url", "origin", "git@localhost:../up/.git/"]),
                "origin/main",
                Some(20),
            ),
            (
                "a remote whose address names a scheme and a user, and ends in a slash",
                at_host(&[
                    "remote",
                    "set-url",
                    "origin",
                    "ssh://git:word@localhost<dir>/up/",
                ]),
                "origin/main",
                Some(20),
            ),
            (
                "a fetch from a linked worktree, after the clone's own",
                vec![(20, "clone", fetch, true), (30, "linked", fetch, true)],
                "origin/main",
                Some(30),
            ),
            (
                "a fetch from a linked worktree, before the clone's own",
                vec![(20, "linked", fetch, true), (30, "clone", fetch, true)],
                "origin/main",
                Some(30),
            ),
            (
                "a change of what the remote's name stands for",
                vec![(20, "clone", &["remote", "set-head", "origin", "main"], true)],
                "origin/main",
                Some(0),
            ),
            (
                "a remote with no name for its base, never fetched",
                vec![(20, "clone", &["remote", "set-head", "origin", "-d"], true)],
                "origin/main",
                None,
            ),
            (
                "a local base that moved",
                vec![(
                    20,
                    "clone",
                    &["commit", "-q", "--allow-empty", "-m", "here"],
                    true,
                )],
                "main",
                Some(20),
            ),
            (
                "a local base a fetch found where it stands",
                vec![(20, "clone", fetch, true)],
                "main",
                Some(20),
            ),
            (
                "a local base left behind by a fetch",
                vec![upstream, (20, "clone", fetch, true)],
                "main",
                Some(0),
            ),
            (
                "a local base a fetch of a fork found where it stands",
                vec![upstream, fork, (20, "clone", from_fork, true)],
                "main",
                Some(0),
            ),
            (
                "a local base that follows a branch of another name",
                vec![
                    (
                        10,
                        "clone",
                        &["branch", "-q", "--track", "trunk", "origin/main"],
                        true,
                    ),
                    (20, "clone", fetch, true),
                ],
                "trunk",
                Some(20),
            ),
            (
                "a local base that follows no branch",
                vec![
                    (0, "clone", &["branch", "-q", "--unset-upstream"], true),
                    (20, "clone", fetch, true),
                ],
                "main",
                Some(0),
            ),
            (
                "a local base whose own record is gone",
                vec![(
                    20,
                    "clone",
                    &["reflog", "expire", "--expire=now", "main"],
                    true,
                )],
                "main",
                None,
            ),
            ("a base that is no ref", vec![], "main~0", None),
            (
                "a base that is a tag, of which git keeps a record too",
                vec![(20, "clone", &["-c", "core.logAllRefUpdates=always", "tag", "mark"], true)],
                "mark",
                None,
            ),
            ("a base that does not resolve", vec![], "gone", None),
            (
                "a record that is gone",
                vec![(20, "clone", expire, true)],
                "origin/main",
                None,
            ),
        ];
        for (row, steps, base, at) in rows {
            let dir = tempfile::tempdir().unwrap();
            let git = |(second, tree, args, done): Step| {
                let tree = dir.path().join(tree);
                let mut command = crate::subprocess::git_in(&tree).unwrap();
                command.env("GIT_COMMITTER_DATE", format!("@{} +0000", EPOCH + second));
                let held = dir.path().to_str().unwrap();
                let args: Vec<String> = args.iter().map(|a| a.replace("<dir>", held)).collect();
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let answer = finish_git(start_command(command, &args), GitOutput::StdoutAndStderr);
                assert_eq!(answer.is_ok(), done, "{row}: git {args:?}: {answer:?}");
                let fetched = run_git(
                    tree.to_str().unwrap(),
                    &["rev-parse", "--git-path", "FETCH_HEAD"],
                );
                let fetched = tree.join(fetched.unwrap().trim());
                if args[0] == "fetch" && fetched.exists() {
                    let file = std::fs::File::options().write(true).open(fetched).unwrap();
                    file.set_modified(
                        std::time::UNIX_EPOCH + std::time::Duration::from_secs(EPOCH + second),
                    )
                    .unwrap();
                }
            };
            std::fs::create_dir(dir.path().join("up")).unwrap();
            crate::test_support::init_repo(dir.path().join("up"));
            for args in [
                &["branch", "-M", "main"][..],
                &["branch", "twin"],
                &["branch", "of/main"],
                &["checkout", "-q", "-b", "side"],
                &["commit", "-q", "--allow-empty", "-m", "side"],
                &["checkout", "-q", "main"],
            ] {
                git((0, "up", args, true));
            }
            for clone in ["../clone", "../fork"] {
                git((0, "up", &["clone", "-q", ".", clone], true));
            }
            git((
                0,
                "clone",
                &["worktree", "add", "-q", "--detach", "../linked"],
                true,
            ));
            steps.into_iter().for_each(git);
            let clone = dir.path().join("clone");
            let answer = last_brought_up_to_date(clone.to_str().unwrap(), base).map_err(|e| e.0);
            let expected = at.map(|second| {
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(EPOCH + second)
            });
            assert_eq!(answer, Ok(expected), "{row}");
        }
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        let ask = [
            "rev-parse",
            "--verify",
            "--quiet",
            "--symbolic-full-name",
            "main",
        ];
        let words = run_git(nowhere, &ask).unwrap_err();
        assert_eq!(
            last_brought_up_to_date(nowhere, "main").map_err(|e| e.0),
            Err(git_failed(&ask, words.trim()).0),
            "a directory holding no repository"
        );
    }

    /// A branch gained a commit since a time where its own log shows one it held at no move made
    /// before that second, whenever the commit was written; where the log starts later or is gone,
    /// where a commit it had when the log starts is dated in that second or after.
    #[test]
    fn a_branch_gained_a_commit_since_a_time_by_its_own_log_and_else_by_its_commits_dates() {
        const EPOCH: u64 = 1_700_000_000;
        /// The second the branch is asked about.
        const ASKED: u64 = 50;
        // (the second it is run at, git's arguments, on `item`, cut at 10, one commit made at 20)
        type Step = (u64, &'static [&'static str]);
        const COMMIT: &[&str] = &["commit", "-q", "--allow-empty", "-m", "c"];
        const FORGET: &[&str] = &["reflog", "expire", "--expire=all", "refs/heads/item"];
        const AWAY: &[&str] = &["checkout", "-q", "--detach"];
        const DELETE: &[&str] = &["branch", "-D", "item"];
        let rows: Vec<(&str, Vec<Step>, bool)> = vec![
            ("nothing since", vec![], false),
            ("a commit the second before", vec![(49, COMMIT)], false),
            ("a commit in that second", vec![(50, COMMIT)], true),
            ("a commit the second after", vec![(51, COMMIT)], true),
            (
                "an old commit brought onto it since",
                vec![(60, &["merge", "-q", "--ff-only", "old"])],
                true,
            ),
            (
                "moved back to where it was cut",
                vec![(60, &["reset", "-q", "--hard", "main"])],
                false,
            ),
            (
                "a commit taken off it before and put back since",
                vec![
                    (30, &["reset", "-q", "--hard", "main"]),
                    (60, &["reset", "-q", "--hard", "item@{1}"]),
                ],
                true,
            ),
            (
                "a move since dated before it",
                vec![(60, COMMIT), (40, COMMIT)],
                true,
            ),
            ("no log, its commits older", vec![(60, FORGET)], false),
            (
                "no log, a commit the second before",
                vec![(49, COMMIT), (60, FORGET)],
                false,
            ),
            (
                "no log, a commit in that second",
                vec![(50, COMMIT), (60, FORGET)],
                true,
            ),
            (
                "deleted and restored since, its commits older",
                vec![(60, AWAY), (60, DELETE), (61, &["branch", "item", "HEAD"])],
                false,
            ),
            (
                "deleted since and restored with a later commit",
                vec![
                    (60, AWAY),
                    (60, COMMIT),
                    (60, DELETE),
                    (61, &["branch", "item", "HEAD"]),
                ],
                true,
            ),
            (
                "deleted and restored since, then an old commit brought onto it",
                vec![
                    (60, AWAY),
                    (60, DELETE),
                    (61, &["checkout", "-q", "-b", "item"]),
                    (62, &["merge", "-q", "--ff-only", "old"]),
                ],
                true,
            ),
        ];
        let at = |second| std::time::UNIX_EPOCH + std::time::Duration::from_secs(EPOCH + second);
        for (row, steps, gained) in rows {
            let dir = tempfile::tempdir().unwrap();
            let p = dir.path().to_str().unwrap();
            let git = |(second, args): Step| {
                let mut command = crate::subprocess::git_in(p).unwrap();
                command.env("GIT_COMMITTER_DATE", format!("@{} +0000", EPOCH + second));
                let answer = finish_git(start_command(command, args), GitOutput::StdoutAndStderr);
                answer.unwrap_or_else(|e| {
                    panic!("{row}: git {args:?}: {}", String::from_utf8_lossy(&e))
                });
            };
            let made: [Step; 9] = [
                (0, &["init", "-q", "-b", "main"]),
                (0, &["config", "user.email", "t@example.com"]),
                (0, &["config", "user.name", "t"]),
                (0, COMMIT),
                (10, &["checkout", "-q", "-b", "item"]),
                (20, COMMIT),
                // A commit written before the second asked about, on no branch of the item's.
                (20, &["checkout", "-q", "-b", "old"]),
                (30, &["commit", "-q", "--allow-empty", "-m", "old"]),
                (30, &["checkout", "-q", "item"]),
            ];
            made.into_iter().chain(steps).for_each(git);
            let tip = branch_tip(p, "item").unwrap();
            // Half a second on: git keeps whole seconds alone.
            let asked = at(ASKED) + std::time::Duration::from_millis(500);
            let answer = gained_since(p, "item", &tip, asked).map_err(|e| e.0);
            assert_eq!(answer, Ok(gained), "{row}");
        }
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        let ask = [
            "log",
            "-g",
            "--date=unix",
            "--format=%gd %H",
            "refs/heads/item",
            "--",
        ];
        let words = run_git(nowhere, &ask).unwrap_err();
        assert_eq!(
            gained_since(nowhere, "item", "HEAD", at(ASKED)).map_err(|e| e.0),
            Err(git_failed(&ask, words).0),
            "a directory holding no repository"
        );
    }

    /// THE REMOVAL: a clean tree no process holds goes; one holding an untracked file (with a
    /// configured `status.showUntrackedFiles=no` too) and a locked one stay in git's words; one a
    /// process holds stays, answering its pid, and the process runs on; one whose directory is
    /// gone loses its registration alone. The item's branch stays in every row.
    #[test]
    fn remove_clean_worktree_at_removes_only_a_clean_unheld_tree() {
        #[derive(Clone, Copy)]
        enum Done {
            Nothing,
            Untracked,
            UntrackedUnshown,
            Locked,
            Held,
            Gone,
        }
        let rows: [(&str, Done); 6] = [
            ("a clean tree", Done::Nothing),
            ("a tree holding an untracked file", Done::Untracked),
            (
                "the same with status.showUntrackedFiles=no in the repository's config",
                Done::UntrackedUnshown,
            ),
            ("a locked tree", Done::Locked),
            ("a tree a child process holds", Done::Held),
            ("a tree whose directory is gone", Done::Gone),
        ];
        let item = "rigger/item/x";
        for (row, done) in rows {
            let (_repo, repo_path, root) = scratch_repo(false);
            let (dir, _wt) = wt_at(&repo_path, &root, "rigger-item-0123456789abcdef", item);
            let mut child = None;
            match done {
                Done::Nothing => {}
                Done::Untracked => std::fs::write(format!("{dir}/wip.txt"), "wip\n").unwrap(),
                Done::UntrackedUnshown => {
                    run_git(&repo_path, &["config", "status.showUntrackedFiles", "no"]).unwrap();
                    std::fs::write(format!("{dir}/wip.txt"), "wip\n").unwrap();
                }
                Done::Locked => {
                    run_git(&repo_path, &["worktree", "lock", &dir]).unwrap();
                }
                Done::Held => {
                    let held = OwnedChild::new(sleeper_in(std::path::Path::new(&dir)));
                    let id = held.id();
                    assert!(
                        wait_until(|| rigger_process::holders::processes_holding(
                            std::path::Path::new(&dir)
                        )
                        .contains(&id)),
                        "{row}: the child holds the tree"
                    );
                    child = Some(held);
                }
                Done::Gone => std::fs::remove_dir_all(&dir).unwrap(),
            }

            let answer = remove_clean_worktree_at(&repo_path, &dir).map_err(|e| e.0);

            let running = child
                .as_mut()
                .map(|c| matches!(c.child().try_wait(), Ok(None)));
            let pid = child.as_ref().map(OwnedChild::id);
            let refused = |words: &str| {
                Err(git_failed(
                    &[
                        "-c",
                        "status.showUntrackedFiles=normal",
                        "worktree",
                        "remove",
                        &dir,
                    ],
                    words,
                )
                .0)
            };
            let untracked = format!(
                "fatal: '{dir}' contains modified or untracked files, use --force to delete it\n"
            );
            let locked =
                "fatal: cannot remove a locked working tree;\nuse 'remove -f -f' to override or unlock first\n";
            let registered = Some(item.to_string());
            // (answer, its directory there, the branch git lists there, the child running)
            let expected: (Result<Vec<u32>, String>, bool, Option<String>, Option<bool>) =
                match done {
                    Done::Nothing | Done::Gone => (Ok(Vec::new()), false, None, None),
                    Done::Untracked | Done::UntrackedUnshown => {
                        (refused(&untracked), true, registered, None)
                    }
                    Done::Locked => (refused(locked), true, registered, None),
                    Done::Held => (Ok(pid.into_iter().collect()), true, registered, Some(true)),
                };
            assert_eq!(
                (
                    answer,
                    exists(&dir),
                    registered_branch_at(&repo_path, &dir).unwrap(),
                    running,
                ),
                expected,
                "{row}"
            );
            assert!(
                branch_present(&repo_path, item).unwrap(),
                "{row}: the item's branch stays"
            );
        }
    }

    /// `delete_branch_at` deletes a branch only at the judged tip: another tip and no branch stay,
    /// each named beside the judged tip; a branch a tree holds, and a directory holding no
    /// repository, stay in git's words.
    #[test]
    fn delete_branch_at_deletes_only_the_judged_tip() {
        #[derive(Clone, Copy)]
        enum Branch {
            AtTheTip,
            AtAnotherTip,
            Absent,
            HeldByATree,
            NoRepository,
        }
        let rows: [(&str, Branch); 5] = [
            ("the judged tip", Branch::AtTheTip),
            ("another tip", Branch::AtAnotherTip),
            ("no branch", Branch::Absent),
            ("a branch a tree holds", Branch::HeldByATree),
            ("a directory holding no repository", Branch::NoRepository),
        ];
        let item = "rigger/item/x";
        for (row, branch) in rows {
            let (repo, repo_path, root) = scratch_repo(false);
            let judged = run_git(&repo_path, &["rev-parse", "HEAD"])
                .unwrap()
                .trim()
                .to_string();
            let plain = tempfile::tempdir().unwrap();
            let mut at = repo_path.clone();
            let mut other = String::new();
            let mut tree = String::new();
            match branch {
                Branch::AtTheTip => {
                    run_git(&repo_path, &["branch", item]).unwrap();
                }
                Branch::AtAnotherTip => {
                    run_git(&repo_path, &["branch", item]).unwrap();
                    std::fs::write(repo.path().join("more.txt"), "more\n").unwrap();
                    run_git(&repo_path, &["add", "-A"]).unwrap();
                    run_git(&repo_path, &["commit", "-q", "-m", "more"]).unwrap();
                    other = run_git(&repo_path, &["rev-parse", "HEAD"])
                        .unwrap()
                        .trim()
                        .to_string();
                    run_git(&repo_path, &["branch", "-f", item, &other]).unwrap();
                }
                Branch::Absent => {}
                Branch::HeldByATree => tree = wt_at(&repo_path, &root, "tree", item).0,
                Branch::NoRepository => at = plain.path().to_str().unwrap().to_string(),
            }

            let answer = delete_branch_at(&at, item, &judged).map_err(|e| e.0);

            let read = [
                "rev-parse",
                "--verify",
                "--quiet",
                "refs/heads/rigger/item/x",
            ];
            let expected: (Result<(), String>, Option<bool>) = match branch {
                Branch::AtTheTip => (Ok(()), Some(false)),
                Branch::AtAnotherTip => (
                    Err(format!("{item} reads {other}, not the judged tip {judged}")),
                    Some(true),
                ),
                Branch::Absent => (
                    Err(format!(
                        "{item} reads no branch, not the judged tip {judged}"
                    )),
                    Some(false),
                ),
                Branch::HeldByATree => (
                    Err(git_failed(
                        &["branch", "-D", item],
                        format!(
                            "error: cannot delete branch '{item}' used by worktree at '{tree}'\n"
                        ),
                    )
                    .0),
                    Some(true),
                ),
                Branch::NoRepository => (
                    Err(git_failed(&read, run_git(&at, &read).unwrap_err().trim()).0),
                    None,
                ),
            };
            let present = (!matches!(branch, Branch::NoRepository))
                .then(|| branch_present(&repo_path, item).unwrap());
            assert_eq!((answer, present), expected, "{row}");
        }
    }

    /// `checked_out_branches` answers the branch of every entry git lists, short form: the main
    /// checkout's, a linked tree's, and that of an entry git marks prunable and of one it marks
    /// locked; a detached tree adds none; a directory holding no repository is git's error.
    #[test]
    fn checked_out_branches_lists_the_branch_of_every_entry_git_lists() {
        #[derive(Clone, Copy)]
        enum Tree {
            None,
            Linked,
            Prunable,
            Locked,
            Detached,
            NoRepository,
        }
        // Each row: the case, the second tree, the mark git gives it, and whether its branch is
        // listed beside the main checkout's.
        let rows: [(&str, Tree, Option<&str>, bool); 6] = [
            ("the main checkout alone", Tree::None, None, false),
            ("a linked tree", Tree::Linked, None, true),
            (
                "an entry git marks prunable",
                Tree::Prunable,
                Some("prunable"),
                true,
            ),
            (
                "an entry git marks locked",
                Tree::Locked,
                Some("locked"),
                true,
            ),
            ("a detached tree", Tree::Detached, None, false),
            (
                "a directory holding no repository",
                Tree::NoRepository,
                None,
                false,
            ),
        ];
        let unit = "rigger/u/held";
        let list = ["worktree", "list", "--porcelain"];
        for (row, tree, mark, listed) in rows {
            let (_repo, repo_path, root) = scratch_repo(false);
            let main = current_branch(&repo_path).unwrap().unwrap();
            let plain = tempfile::tempdir().unwrap();
            let mut at = repo_path.clone();
            let dir = format!("{root}/tree");
            if matches!(tree, Tree::Linked | Tree::Prunable | Tree::Locked) {
                wt_at(&repo_path, &root, "tree", unit);
            }
            match tree {
                Tree::None | Tree::Linked => {}
                Tree::Prunable => std::fs::remove_file(format!("{dir}/.git")).unwrap(),
                Tree::Locked => {
                    run_git(&repo_path, &["worktree", "lock", &dir]).unwrap();
                }
                Tree::Detached => {
                    run_git(&repo_path, &["worktree", "add", "--detach", &dir]).unwrap();
                }
                Tree::NoRepository => at = plain.path().to_str().unwrap().to_string(),
            }

            let answer = checked_out_branches(&at)
                .map(|branches| {
                    let mut branches: Vec<String> = branches.into_iter().collect();
                    branches.sort();
                    branches
                })
                .map_err(|e| e.0);

            let marked = git_mark_at(&repo_path, &dir)
                .unwrap()
                .map(|mark| mark_word(&mark).to_string());
            let expected = match tree {
                Tree::NoRepository => Err(git_failed(&list, run_git(&at, &list).unwrap_err()).0),
                _ => {
                    let mut branches = vec![main];
                    if listed {
                        branches.push(unit.to_string());
                    }
                    branches.sort();
                    Ok(branches)
                }
            };
            assert_eq!(
                (answer, marked.as_deref()),
                (expected, mark),
                "{row}: (the branches, the mark git gives the second tree)"
            );
        }
    }

    /// `Worktree::remove` on the unit worktree `slug` must reclaim its populated
    /// `{prefix}{slug}` sibling WITH the worktree, while removing the review worktree
    /// `rigger-review-{panel}` - which owns no such sibling - must leave an unrelated
    /// `{prefix}unrelated` dir under the same scratch root alone.
    fn assert_remove_reclaims_the_unit_sibling(prefix: &str, slug: &str, file: &str, panel: &str) {
        let (_repo, repo_path, root) = scratch_repo(false);
        let (unit_dir, unit) = unit_wt(&repo_path, &root, slug);
        let sibling = format!("{root}/{prefix}{slug}");
        populate(&sibling, &[file]);
        let (_, review) = wt_at(
            &repo_path,
            &root,
            &format!("rigger-review-{panel}"),
            &format!("rigger/rev/{panel}"),
        );
        let bystander = format!("{root}/{prefix}unrelated");
        populate(&bystander, &[]);

        unit.remove().unwrap();
        assert!(
            !exists(&unit_dir),
            "the unit worktree is gone after remove()"
        );
        assert!(
            !exists(&sibling),
            "removing the unit worktree must reclaim its sibling {prefix}{slug}, leaked at {sibling}"
        );

        review.remove().unwrap();
        assert!(
            exists(&bystander),
            "removing a review worktree (which owns no {prefix} sibling) must not touch an \
             unrelated {prefix} dir"
        );
    }

    /// `Worktree::remove` on the worktree `name` (on `branch`) must reclaim the store-fence
    /// sibling a fenced courier left populated - a live sqlite store with its WAL sibling -
    /// derived one suffix (`gate::STORE_FENCE_SUFFIX`) past the unit's `cargo-target-<slug>`
    /// cache for a unit worktree (`cache_slug`), or past the worktree dir itself otherwise.
    fn assert_remove_reclaims_the_store_fence(name: &str, branch: &str, cache_slug: Option<&str>) {
        let (_repo, repo_path, root) = scratch_repo(false);
        let (dir, wt) = wt_at(&repo_path, &root, name, branch);
        let base = match cache_slug {
            Some(slug) => {
                let cache = format!("{root}/{UNIT_CACHE_PREFIX}{slug}");
                populate(&cache, &[]);
                cache
            }
            None => dir,
        };
        let fence_dir = format!("{base}{}", crate::gate::STORE_FENCE_SUFFIX);
        populate(&fence_dir, &["events.db", "events.db-wal"]);

        wt.remove().unwrap();

        assert!(
            !exists(&fence_dir),
            "removing the worktree must reclaim its store-fence sibling too, leaked at {fence_dir}"
        );
    }

    crate::test_cases! {
        /// Gap 19 DOMINANT graceful path: `Worktree::remove` is what the conductor's
        /// `run_stage` calls to tear a unit's worktree down at stage-end (on integrate / park
        /// / err). It must reclaim the unit's sibling per-unit build cache
        /// (`cargo-target-<slug>`, a plain dir git never tracks) WITH the worktree, or every
        /// gracefully-terminated unit leaks a multi-gigabyte cache.
        worktree_remove_reclaims_the_sibling_per_unit_cache:
            assert_remove_reclaims_the_unit_sibling(
                UNIT_CACHE_PREFIX,
                "graceful",
                "built.rlib",
                "panel-0",
            );
        /// Spec 113, THE GATE SCRATCH ROOT HAS ONE LIFECYCLE: every gate that runs for a unit
        /// is handed a THIRD per-unit scratch sibling - `rigger-gate-<slug>` - alongside the
        /// build cache. It must be reclaimed on the SAME dominant graceful path, or every
        /// gracefully-terminated unit leaks whatever its gates left there exactly as an
        /// un-reclaimed cache would.
        worktree_remove_also_reclaims_the_sibling_gate_scratch_root:
            assert_remove_reclaims_the_unit_sibling(
                UNIT_GATE_SCRATCH_PREFIX,
                "gated",
                "rerun.list",
                "panel-1",
            );
        /// The review build cache (`review-target-<slug>`), which holds the cache of each reviewer
        /// of a unit, is that unit's too: it goes on the SAME dominant graceful path, or every
        /// reviewed unit leaks the reviewers' reproduction builds.
        worktree_remove_also_reclaims_the_sibling_review_cache:
            assert_remove_reclaims_the_unit_sibling(
                UNIT_REVIEW_CACHE_PREFIX,
                "reviewed",
                "probe.rlib",
                "panel-2",
            );
        /// Ground (b) of the u3 reject (adv-u3-fence-dir-leaks-forever-uncleaned): the gate
        /// store fence (spec 70 criterion 3) creates a SECOND per-unit scratch sibling next to
        /// the `cargo-target-<slug>` cache - `cargo-target-<slug>-store-fence`, a live sqlite
        /// events.db a fenced courier subprocess opened during this unit's own test gate
        /// (gate::ExecRunner::run derives its name from target_dir, main.rs's
        /// require_store_dir creates it). It must be reclaimed by the SAME authority, on the
        /// SAME dominant graceful path `Worktree::remove` already reclaims the cache sibling on.
        worktree_remove_also_reclaims_the_store_fence_sibling:
            assert_remove_reclaims_the_store_fence(
                &format!("{UNIT_WORKTREE_PREFIX}fenced"),
                "rigger/u/fenced",
                Some("fenced"),
            );
        /// Spec 70 criterion 3, widened (u4 round 2 fix for
        /// adv-u3c70-reclaim-shares-the-same-exclusion-fix-fence-alone-leaks): every
        /// standalone review stage's EXHAUSTIVE gate pass leaves a live sqlite events.db (plus
        /// WAL/SHM) sibling of the review worktree, so `Worktree::remove` - which runs for a
        /// review worktree too - must reclaim this kind's fence sibling as well.
        worktree_remove_also_reclaims_a_review_worktrees_store_fence_sibling:
            assert_remove_reclaims_the_store_fence(
                "rigger-review-fanout-stage-0",
                "rigger/review/fanout-0",
                None,
            );
    }

    /// Each `(dir, expected)` of `cases` maps through the sibling derivation `derive`.
    fn assert_sibling_derivation(
        derive: fn(&str) -> Option<String>,
        cases: &[(&str, Option<&str>)],
    ) {
        for (dir, expected) in cases {
            assert_eq!(derive(dir), expected.map(str::to_string), "{dir}");
        }
    }

    crate::test_cases! {
        /// Spec 70 criterion 3, widened (u4 round 2 fix for
        /// adv-u3c70-store-fence-half-wired-review-worktree-call-site-unfenced): the dir-driven
        /// derivation authority for a review worktree's fence sibling, parallel to
        /// `unit_cache_sibling`'s cache derivation for a unit worktree. A `rigger-wt-*` unit
        /// worktree - already fenced via its non-empty target_dir - and the empty
        /// worktree-less path own no fence sibling HERE (they map to None), so nothing
        /// double-fences or tries to reclaim a sibling this function never derived.
        review_fence_sibling_maps_a_review_worktree_to_its_fence_sibling_and_ignores_the_rest:
            assert_sibling_derivation(
                review_fence_sibling,
                &[
                    (
                        "/scratch/rigger-review-panel-0",
                        Some("/scratch/rigger-review-panel-0-store-fence"),
                    ),
                    ("/scratch/rigger-wt-unit-7", None),
                    ("", None),
                ],
            );
        /// The single derivation authority (Gap 19): a `rigger-wt-<slug>` unit worktree maps to
        /// its `cargo-target-<slug>` sibling under the SAME parent; anything that is not a unit
        /// worktree - a `rigger-review-*` review worktree, the shared `cargo-target` dir, or the
        /// empty worktree-less path - owns no per-unit cache and maps to None (so its gate
        /// inherits the shared target and nothing tries to reclaim a cache it never had).
        unit_cache_sibling_maps_a_unit_worktree_to_its_cache_and_ignores_the_rest:
            assert_sibling_derivation(
                unit_cache_sibling,
                &[
                    ("/scratch/rigger-wt-unit-7", Some("/scratch/cargo-target-unit-7")),
                    ("/scratch/rigger-review-panel-0", None),
                    ("/scratch/cargo-target", None),
                    ("", None),
                ],
            );
    }

    // Periphery layer (SDET), spec 38 criterion 1: direct API/contract tests for the ONE
    // new public function this unit adds, `reclaim_worktree_on_branch` (the branch-keyed
    // half of the resume-path teardown `gc_integrated_branches` drives). The run()-level
    // integration test `branch_gc_removes_a_lingering_worktree_before_reclaiming_the_branch_on_resume`
    // drives it only TRANSITIVELY and seeds NO cargo-target sibling, so it cannot pin the
    // cache-sibling reclaim nor the no-op / stale-registration boundaries the API promises.
    // These three tests exercise the function AT ITS OWN EDGES.

    /// A unit worktree `rigger-wt-{slug}` on `rigger/u/{slug}` in its own temp parent, holding
    /// one committed file of prior window work; returns the parent, the dir and the branch.
    fn committed_unit_wt(repo_path: &str, slug: &str) -> (tempfile::TempDir, String, String) {
        let parent = tempfile::tempdir().unwrap();
        let branch = format!("rigger/u/{slug}");
        let (wt_dir, wt) = wt_at(
            repo_path,
            parent.path().to_str().unwrap(),
            &format!("rigger-wt-{slug}"),
            &branch,
        );
        std::fs::write(
            std::path::Path::new(&wt_dir).join("work.rs"),
            "fn work() {}\n",
        )
        .unwrap();
        wt.commit("rigger: prior window work").unwrap();
        (parent, wt_dir, branch)
    }

    /// Precondition: `wt_dir` is still registered on `branch` and holds it, so a bare
    /// `branch -D` refuses - the exact arm a reclaim must clear first.
    fn assert_branch_held_by(repo_path: &str, branch: &str, wt_dir: &str) {
        assert_eq!(
            registered_worktree_for(repo_path, branch).as_deref(),
            Some(wt_dir),
            "precondition: the worktree registration lingers on the branch"
        );
        assert!(
            Worktree::delete_branch(repo_path, branch).is_err(),
            "precondition: git refuses to delete a branch a worktree registration holds"
        );
    }

    /// `reclaim_worktree_on_branch` under the work root `root` deregisters whatever held
    /// `branch`, leaving it deletable.
    fn assert_reclaim_frees_the_branch(repo_path: &str, branch: &str, root: &str) {
        reclaim_worktree_on_branch(repo_path, branch, root).unwrap();
        assert_eq!(
            registered_worktree_for(repo_path, branch),
            None,
            "the lingering registration is gone so it no longer holds the branch"
        );
        assert!(
            Worktree::delete_branch(repo_path, branch).is_ok(),
            "with the registration gone the branch is finally deletable - the point of the \
             ordered teardown"
        );
    }

    #[test]
    fn reclaim_worktree_on_branch_deregisters_the_lingering_worktree_reclaims_its_cache_and_frees_the_branch(
    ) {
        // Happy path: a step process killed between its UnitIntegrated emit and
        // Worktree::remove leaves a worktree STILL registered on the integrated unit's
        // branch WITH its multi-gigabyte `cargo-target-<slug>` sibling on disk. The reclaim
        // must (a) deregister the worktree, (b) tear the dir down, (c) reclaim the sibling
        // cache, and (d) leave the branch DELETABLE - git refuses `branch -D` while a
        // worktree holds the branch, so a reclaim that skipped the teardown would strand it.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (parent, wt_dir, branch) = committed_unit_wt(&repo_path, "lingered");
        let cache = unit_cache_sibling(&wt_dir).expect("a unit worktree owns a cache sibling");
        populate(&cache, &["built.rlib"]);
        assert_branch_held_by(&repo_path, &branch, &wt_dir);

        assert_reclaim_frees_the_branch(&repo_path, &branch, parent.path().to_str().unwrap());
        assert!(
            !exists(&wt_dir),
            "the lingering worktree dir is torn down off disk"
        );
        assert!(
            !exists(&cache),
            "the sibling per-unit build cache is reclaimed alongside the worktree, leaked at {cache}"
        );
    }

    #[test]
    fn reclaim_worktree_on_branch_reaps_a_process_rooted_in_the_lingering_worktree_before_removing_it(
    ) {
        // spec 79 inventory item: `reclaim_worktree_on_branch`'s own doc comment claimed "the
        // owning process is already dead on this path, so no process reap is needed" - the spec
        // Goal names this claim WRONG. It tears down the lingering worktree through
        // `clear_worktree_dir`, which (like every other inventoried removal site) must reap
        // whatever is rooted inside first: the process that abandoned this worktree may
        // have LEFT a build or tool still running behind it, so "the owning process is dead"
        // does not mean nothing is rooted in the dir. Fixing `clear_worktree_dir` transitively
        // covers this call site.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let branch = "rigger/u/lingered-reap";

        let parent = tempfile::tempdir().unwrap();
        let parent_path = parent.path().canonicalize().unwrap();
        let parent_str = parent_path.to_str().unwrap().to_string();
        let wt_dir = parent_path
            .join("rigger-wt-lingered-reap")
            .to_str()
            .unwrap()
            .to_string();
        let wt = Worktree::create(&repo_path, &wt_dir, branch, &parent_str).unwrap();
        std::fs::write(
            std::path::Path::new(&wt_dir).join("work.rs"),
            "fn work() {}\n",
        )
        .unwrap();
        wt.commit("rigger: prior window work").unwrap();
        let wt_path = std::path::Path::new(&wt_dir).to_path_buf();

        assert_teardown_reaps_what_is_rooted_inside(
            &wt_path,
            None,
            || {
                reclaim_worktree_on_branch(&repo_path, branch, &parent_str).unwrap();
            },
            "reclaim_worktree_on_branch",
        );
        assert!(
            !wt_path.exists(),
            "the lingering worktree is still torn down once its rooted process is reaped"
        );
    }

    #[test]
    fn reclaim_worktree_on_branch_is_a_no_op_that_spares_an_unrelated_in_flight_worktree() {
        // The graceful no-op path AND branch-keyed matching: the reclaim is called once per
        // integrated unit, so it must (a) do NOTHING but succeed when the target branch has
        // no lingering worktree (the dominant path, where Worktree::remove already ran), and
        // (b) NEVER tear down an UNRELATED in-flight unit's still-registered worktree or its
        // cache. A reclaim keyed on anything but the branch would strand a live unit.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();

        // The target: an integrated unit's branch carrying committed work whose worktree was
        // already removed gracefully - only the branch remains, no worktree lingers.
        let done_branch = "rigger/u/done";
        {
            let seed = tempfile::tempdir().unwrap();
            let d = seed
                .path()
                .join("rigger-wt-done")
                .to_str()
                .unwrap()
                .to_string();
            let wt = Worktree::create(&repo_path, &d, done_branch, "").unwrap();
            std::fs::write(std::path::Path::new(&d).join("done.rs"), "fn done() {}\n").unwrap();
            wt.commit("rigger: prior window work").unwrap();
            wt.remove().unwrap();
        }
        assert!(
            branch_exists(&repo_path, done_branch),
            "precondition: the target branch exists with no worktree on it"
        );
        assert_eq!(
            registered_worktree_for(&repo_path, done_branch),
            None,
            "precondition: no worktree lingers on the target branch"
        );

        // An UNRELATED in-flight unit: its worktree is still registered on ITS OWN branch,
        // with a populated per-unit cache, exactly as a live concurrent unit leaves it.
        let inflight = tempfile::tempdir().unwrap();
        let other_dir = inflight
            .path()
            .join("rigger-wt-inflight")
            .to_str()
            .unwrap()
            .to_string();
        let other = Worktree::create(&repo_path, &other_dir, "rigger/u/inflight", "").unwrap();
        std::fs::write(
            std::path::Path::new(&other_dir).join("wip.rs"),
            "fn wip() {}\n",
        )
        .unwrap();
        other.commit("rigger: in-flight").unwrap();
        let other_cache = unit_cache_sibling(&other_dir).unwrap();
        std::fs::create_dir_all(&other_cache).unwrap();

        // Reclaiming the target (no worktree on it) is a graceful no-op, not an error.
        reclaim_worktree_on_branch(&repo_path, done_branch, "").unwrap();

        assert!(
            branch_exists(&repo_path, done_branch),
            "the no-op reclaim leaves the worktree-less target branch untouched"
        );
        // The unrelated in-flight unit's worktree, registration, and cache are all intact.
        assert!(
            std::path::Path::new(&other_dir).exists(),
            "an unrelated in-flight worktree dir must not be torn down"
        );
        assert_eq!(
            registered_worktree_for(&repo_path, "rigger/u/inflight").as_deref(),
            Some(other_dir.as_str()),
            "an unrelated unit's worktree registration must be left in place"
        );
        assert!(
            std::path::Path::new(&other_cache).exists(),
            "an unrelated in-flight unit's per-unit cache must be left intact"
        );
    }

    #[test]
    fn reclaim_worktree_on_branch_prunes_a_stale_registration_whose_dir_was_deleted_and_frees_the_branch(
    ) {
        // The residue-that-no-longer-occupies-disk edge the doc-comment calls out: a temp
        // cleaner (or a crash) deletes the worktree DIR but git's registration for it
        // lingers, so git STILL treats the branch as checked out and refuses `branch -D`.
        // The reclaim must prune that dangling registration (clear_worktree_dir's
        // `git worktree prune`) so the branch stops being held - a reclaim that only removed
        // the dir off disk, without pruning, would leave the branch permanently un-deletable.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let (parent, wt_dir, branch) = committed_unit_wt(&repo_path, "vanished");

        // The dir vanishes WITHOUT deregistration; the registration dangles on.
        std::fs::remove_dir_all(&wt_dir).unwrap();
        assert_branch_held_by(&repo_path, &branch, &wt_dir);

        assert_reclaim_frees_the_branch(&repo_path, &branch, parent.path().to_str().unwrap());
    }

    #[test]
    fn unit_gate_scratch_sibling_maps_a_unit_worktree_to_its_gate_scratch_root_and_ignores_the_rest(
    ) {
        // Spec 113, THE GATE SCRATCH ROOT IS HANDED GENERICALLY: the one generic sibling
        // helper `unit_sibling` maps a `rigger-wt-<slug>` unit worktree to its
        // `rigger-gate-<slug>` sibling under the SAME parent - the root every gate of that unit
        // is handed as `RIGGER_GATE_SCRATCH`; anything that is not a unit worktree (a review
        // worktree, the root itself, the worktree-less path) owns no such root and maps to None.
        assert_eq!(
            unit_sibling("/scratch/rigger-wt-unit-7", UNIT_GATE_SCRATCH_PREFIX),
            Some("/scratch/rigger-gate-unit-7".to_string())
        );
        assert_eq!(
            unit_sibling("/scratch/rigger-review-panel-0", UNIT_GATE_SCRATCH_PREFIX),
            None
        );
        assert_eq!(
            unit_sibling("/scratch/rigger-gate-unit-7", UNIT_GATE_SCRATCH_PREFIX),
            None
        );
        assert_eq!(unit_sibling("", UNIT_GATE_SCRATCH_PREFIX), None);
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

    #[test]
    fn create_adopts_a_branch_still_checked_out_in_a_prior_processes_worktree() {
        // Driver-process disposability (Gap 12): a killed `rigger run` leaves its
        // worktree REGISTERED with the branch checked out. A later process derives a
        // DIFFERENT dir for the same branch under the same work root; git refuses a second
        // checkout, so `create` must ADOPT the surviving registration (returning ITS dir
        // with the committed work present) instead of failing - and when the registered dir
        // was deleted out from under git, it must prune and re-create.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let branch = "rigger/u/unit-adopt";
        let root = tempfile::tempdir().unwrap();
        let root_path = root.path().canonicalize().unwrap();
        let root_s = root_path.to_str().unwrap();

        // Process 1: create, commit, and do NOT remove - the process "died".
        let dir1 = root_path.join("rigger-wt-first");
        let wt1 = Worktree::create(&repo_path, dir1.to_str().unwrap(), branch, root_s).unwrap();
        std::fs::write(dir1.join("inflight.txt"), "wave-1 work\n").unwrap();
        wt1.commit("rigger: in-flight work").unwrap();

        // Process 2: same branch, different dir. Must ADOPT dir1, not fail.
        let dir2 = root_path.join("rigger-wt-second");
        let wt2 = Worktree::create(&repo_path, dir2.to_str().unwrap(), branch, root_s).unwrap();
        assert_eq!(
            wt2.dir,
            dir1.to_str().unwrap(),
            "create adopts the surviving registration's dir rather than colliding"
        );
        assert!(
            std::path::Path::new(&wt2.dir).join("inflight.txt").exists(),
            "the adopted worktree carries the in-flight committed work"
        );

        // Process 3: the registered dir vanishes without deregistration (a temp
        // cleaner). create must prune the stale registration and re-create at the
        // requested dir, with the branch's committed work checked out.
        std::fs::remove_dir_all(&dir1).unwrap();
        let dir3 = root_path.join("rigger-wt-third");
        let wt3 = Worktree::create(&repo_path, dir3.to_str().unwrap(), branch, root_s).unwrap();
        assert_eq!(
            wt3.dir,
            dir3.to_str().unwrap(),
            "a stale registration is pruned and the requested dir is used"
        );
        assert!(
            dir3.join("inflight.txt").exists(),
            "the re-created worktree checks out the branch's committed work"
        );
        wt3.remove().unwrap();
    }

    /// Where [`held_elsewhere`] checks its branch out: a tree under rigger's work root, a tree
    /// outside it, or the repository's main checkout.
    #[derive(Clone, Copy)]
    enum Held {
        Under,
        Outside,
        Main,
    }

    /// The branch [`held_elsewhere`] checks out.
    const HELD_BRANCH: &str = "rigger/u/unit-held";

    /// A repository whose [`HELD_BRANCH`] is checked out at `at`, a tree holding work in
    /// `work.txt`, and rigger's work root `root`, resolved.
    struct HeldElsewhere {
        repo: tempfile::TempDir,
        root: std::path::PathBuf,
        at: std::path::PathBuf,
        _places: [tempfile::TempDir; 2],
    }

    impl HeldElsewhere {
        fn repo(&self) -> &str {
            self.repo.path().to_str().unwrap()
        }

        fn root(&self) -> &str {
            self.root.to_str().unwrap()
        }

        fn at(&self) -> &str {
            self.at.to_str().unwrap()
        }

        /// The work at `at`, or `None` once nothing is there.
        fn work(&self) -> Option<String> {
            std::fs::read_to_string(self.at.join("work.txt")).ok()
        }

        /// Whether git still lists a worktree at `at`.
        fn listed(&self) -> bool {
            let listed =
                run_git(self.repo(), &["worktree", "list", "--porcelain"]).unwrap_or_default();
            listed
                .lines()
                .any(|line| line == format!("worktree {}", self.at()))
        }

        /// Lock the tree at `at`, as a person does.
        fn lock(&self) {
            run_git(
                self.repo(),
                &["worktree", "lock", "--reason", "a person's lock", self.at()],
            )
            .unwrap();
        }
    }

    /// [`HELD_BRANCH`] checked out where `held` says, its tree holding work.
    fn held_elsewhere(held: Held) -> HeldElsewhere {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let places = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let root = places[0].path().canonicalize().unwrap();
        let at = match held {
            Held::Under => root.join("held"),
            Held::Outside => places[1].path().canonicalize().unwrap().join("held"),
            Held::Main => repo.path().canonicalize().unwrap(),
        };
        let at_s = at.to_str().unwrap();
        match held {
            Held::Main => run_git(&repo_path, &["checkout", "-q", "-b", HELD_BRANCH]),
            Held::Under | Held::Outside => run_git(
                &repo_path,
                &["worktree", "add", "-q", "-b", HELD_BRANCH, at_s],
            ),
        }
        .unwrap();
        std::fs::write(at.join("work.txt"), "work\n").unwrap();
        HeldElsewhere {
            repo,
            root,
            at,
            _places: places,
        }
    }

    /// A row of a table over [`held_elsewhere`]: its name, where the branch is checked out, and
    /// what is done to that tree before the call under test.
    type HeldRow = (&'static str, Held, fn(&HeldElsewhere));

    /// A tree git marks `prunable` with its dir still there: its link to the repository is gone.
    fn unlink(h: &HeldElsewhere) {
        std::fs::remove_file(h.at.join(".git")).unwrap();
    }

    /// A create takes over the tree its branch is already checked out in only when that tree is
    /// a usable directory under its work root. A branch checked out outside the root (a person's
    /// tree, the main checkout) or in a tree git marks locked or prunable is an error naming where,
    /// and the tree, its work and its registration stay.
    #[test]
    fn create_takes_a_branch_checked_out_elsewhere_only_from_a_usable_tree_under_its_work_root() {
        let rows: [HeldRow; 5] = [
            ("a tree outside the work root", Held::Outside, |_| {}),
            ("the main checkout", Held::Main, |_| {}),
            ("a locked tree", Held::Under, HeldElsewhere::lock),
            ("a locked tree whose dir is gone", Held::Under, |h| {
                h.lock();
                std::fs::remove_dir_all(&h.at).unwrap();
            }),
            ("a prunable tree whose dir is there", Held::Under, unlink),
        ];
        let mut violations = Vec::new();
        for (row, held, spoil) in rows {
            let h = held_elsewhere(held);
            spoil(&h);
            let present = h.at.exists();
            let dir = h.root.join(format!("{UNIT_WORKTREE_PREFIX}unit-held"));
            match Worktree::create(h.repo(), dir.to_str().unwrap(), HELD_BRANCH, h.root()) {
                Ok(wt) => violations.push(format!("{row}: the create took the tree at {}", wt.dir)),
                Err(e) if !e.0.contains(h.at()) => {
                    violations.push(format!("{row}: the error does not say where: {}", e.0))
                }
                Err(_) => {}
            }
            if present && h.work().as_deref() != Some("work\n") {
                violations.push(format!("{row}: the work at {} is gone", h.at()));
            }
            if !h.listed() {
                violations.push(format!("{row}: the registration at {} is gone", h.at()));
            }
            if dir.exists() {
                violations.push(format!("{row}: a worktree was made at {}", dir.display()));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A reclaim takes down the tree its branch is checked out in only when that tree is
    /// rigger's to take. A tree outside the work root (a person's tree, the main checkout) or one
    /// git marks locked or prunable is an error naming where, and the tree, its work, its
    /// registration and the branch stay.
    #[test]
    fn reclaim_worktree_on_branch_takes_nothing_from_a_tree_where_rigger_may_not_take_it() {
        let rows: [HeldRow; 4] = [
            ("a tree outside the work root", Held::Outside, |_| {}),
            ("the main checkout", Held::Main, |_| {}),
            ("a locked tree", Held::Under, HeldElsewhere::lock),
            ("a prunable tree whose dir is there", Held::Under, unlink),
        ];
        let mut violations = Vec::new();
        for (row, held, spoil) in rows {
            let h = held_elsewhere(held);
            spoil(&h);
            match reclaim_worktree_on_branch(h.repo(), HELD_BRANCH, h.root()) {
                Ok(_) => violations.push(format!("{row}: the reclaim took the tree")),
                Err(e) if !e.0.contains(h.at()) => {
                    violations.push(format!("{row}: the error does not say where: {}", e.0))
                }
                Err(_) => {}
            }
            if h.work().as_deref() != Some("work\n") {
                violations.push(format!("{row}: the work at {} is gone", h.at()));
            }
            if !h.listed() {
                violations.push(format!("{row}: the registration at {} is gone", h.at()));
            }
            if !branch_exists(h.repo(), HELD_BRANCH) {
                violations.push(format!("{row}: the branch is gone"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// The recovery a hold names for a tree git marks `locked` at `at` in `repo`.
    fn locked_recovery(repo: &str, at: &str) -> String {
        let link = std::path::Path::new(at).join(".git");
        format!(
            "if git's add there was cut off, `git -C {repo} worktree remove --force --force {at}` \
             removes that tree and its registration; when git answers that {} does not exist, \
             `git -C {repo} worktree unlock {at}` and then `git -C {repo} worktree prune` remove \
             the registration and keep the files, which rigger may then clear as a leftover\n\
             if a person locked it, `git -C {repo} worktree unlock {at}` lifts the lock and keeps \
             the tree and its work",
            link.display()
        )
    }

    /// The recovery a hold names for a tree git marks `prunable` at `at` in `repo`.
    fn prunable_recovery(repo: &str, at: &str) -> String {
        format!(
            "`git -C {repo} worktree prune` removes that registration and keeps the files at {at} \
             (it removes every registration git marks prunable); rigger may then clear what is \
             left there as a leftover, so copy out anything worth keeping first"
        )
    }

    /// A tree whose add git did not finish: git locks the entry before it writes anything else.
    fn add_cut_off(h: &HeldElsewhere) {
        let admin = h.repo.path().join(".git").join("worktrees").join("held");
        std::fs::write(admin.join("locked"), "initializing").unwrap();
    }

    /// A HOLD ON A TREE GIT MARKS NAMES GIT'S OWN COMMANDS THAT RECOVER IT: a create that finds
    /// the unit's dir, or another tree on its branch under the work root, marked `locked` (an add
    /// git did not finish, a lock a person set) or `prunable` (a remove git did not finish) fails
    /// naming the mark, the path and the commands that recover that path, and once the commands
    /// the row's case calls for have run, the next create goes through.
    #[test]
    fn a_create_held_on_a_tree_git_marks_names_the_commands_that_recover_it() {
        // Each row: the case, whether the marked tree is the unit's own dir (else the unit's dir
        // is another path under the root), what marks it, the mark's first word, and the
        // commands the case calls for.
        type Row = (
            &'static str,
            bool,
            fn(&HeldElsewhere),
            &'static str,
            &'static [&'static [&'static str]],
        );
        const REMOVE: &[&str] = &["worktree", "remove", "--force", "--force", "{at}"];
        const UNLOCK: &[&str] = &["worktree", "unlock", "{at}"];
        const PRUNE: &[&str] = &["worktree", "prune"];
        let rows: [Row; 6] = [
            (
                "an add cut off at the unit's dir",
                true,
                add_cut_off,
                "locked",
                &[REMOVE],
            ),
            (
                "an add cut off before it linked the tree at the unit's dir",
                true,
                |h| {
                    add_cut_off(h);
                    unlink(h);
                },
                "locked",
                &[UNLOCK, PRUNE],
            ),
            (
                "a person's lock at the unit's dir",
                true,
                HeldElsewhere::lock,
                "locked",
                &[UNLOCK],
            ),
            (
                "a person's lock on the branch's tree under the root",
                false,
                HeldElsewhere::lock,
                "locked",
                &[UNLOCK],
            ),
            (
                "a remove cut off at the unit's dir",
                true,
                unlink,
                "prunable",
                &[PRUNE],
            ),
            (
                "a remove cut off on the branch's tree under the root",
                false,
                unlink,
                "prunable",
                &[PRUNE],
            ),
        ];
        let mut violations = Vec::new();
        for (row, at_dir, spoil, mark, commands) in rows {
            let h = held_elsewhere(Held::Under);
            spoil(&h);
            let unit_dir = h.root.join(format!("{UNIT_WORKTREE_PREFIX}unit-held"));
            let dir = if at_dir {
                h.at().to_string()
            } else {
                unit_dir.to_str().unwrap().to_string()
            };
            let (repo, at) = (h.repo(), h.at());
            let held = match Worktree::create(repo, &dir, HELD_BRANCH, h.root()) {
                Ok(wt) => {
                    violations.push(format!("{row}: the create took the tree at {}", wt.dir));
                    continue;
                }
                Err(e) => e.0,
            };
            let (first, rest) = held.split_once('\n').unwrap_or((&held, ""));
            if !first.starts_with(&format!("a worktree git marks `{mark}"))
                || !first.ends_with(&format!(
                    "` is registered at {at}: nothing there is cleared or adopted"
                ))
            {
                violations.push(format!(
                    "{row}: the first line does not name the mark and where: {first}"
                ));
            }
            let recovery = if mark == "locked" {
                locked_recovery(repo, at)
            } else {
                prunable_recovery(repo, at)
            };
            if rest != recovery {
                violations.push(format!(
                    "{row}: the recovery reads {rest:?}, not {recovery:?}"
                ));
            }
            for command in commands {
                let args: Vec<&str> = command
                    .iter()
                    .map(|arg| if *arg == "{at}" { at } else { arg })
                    .collect();
                let named = format!("`git -C {repo} {}`", args.join(" "));
                if !held.contains(&named) {
                    violations.push(format!("{row}: the hold does not name {named}"));
                }
                if let Err(e) = run_git(repo, &args) {
                    violations.push(format!("{row}: {named} failed: {e}"));
                }
            }
            match Worktree::create(repo, &dir, HELD_BRANCH, h.root()) {
                Ok(wt) if worktree_on_branch(&wt.dir, HELD_BRANCH).unwrap_or(false) => {}
                Ok(wt) => violations.push(format!(
                    "{row}: the recovered tree at {} is off the branch",
                    wt.dir
                )),
                Err(e) => violations.push(format!(
                    "{row}: the create after the recovery failed: {}",
                    e.0
                )),
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// EVERY PRUNE READS GIT'S MARKS FIRST: a discard, a create over a tree whose dir is gone and a
    /// reclaim of such a tree's branch each drop the registration they prune, and keep the
    /// registration and work of another tree git marks `prunable` while its dir is still there.
    #[test]
    fn every_prune_keeps_a_tree_git_marks_prunable_with_its_dir_there() {
        // Each row: the case, whether the other tree's dir is deleted first, and the call on it.
        type Row = (
            &'static str,
            bool,
            fn(&str, &str, &str) -> Result<(), Error>,
        );
        const OTHER: &str = "rigger/u/other";
        let rows: [Row; 4] = [
            ("a discard of another tree", false, |repo, dir, root| {
                Worktree::discard(repo, dir, OTHER, root)
            }),
            (
                "a discard of a tree whose dir is gone",
                true,
                |repo, dir, root| Worktree::discard(repo, dir, OTHER, root),
            ),
            (
                "a create over a tree whose dir is gone",
                true,
                |repo, dir, root| Worktree::create(repo, dir, OTHER, root).map(drop),
            ),
            (
                "a reclaim of a branch whose tree is gone",
                true,
                |repo, _, root| reclaim_worktree_on_branch(repo, OTHER, root).map(drop),
            ),
        ];
        let mut violations = Vec::new();
        for (row, gone, call) in rows {
            let h = held_elsewhere(Held::Under);
            unlink(&h);
            let other = h.root.join("other");
            let dir = other.to_str().unwrap();
            Worktree::create(h.repo(), dir, OTHER, h.root()).unwrap();
            if gone {
                std::fs::remove_dir_all(&other).unwrap();
            }
            if let Err(e) = call(h.repo(), dir, h.root()) {
                violations.push(format!("{row}: the call failed: {}", e.0));
            }
            let listed = run_git(h.repo(), &["worktree", "list", "--porcelain"]).unwrap();
            if !gone && listed.lines().any(|line| line == format!("worktree {dir}")) {
                violations.push(format!("{row}: the discarded tree is still registered"));
            }
            if !h.listed() || h.work().as_deref() != Some("work\n") {
                violations.push(format!(
                    "{row}: the prunable tree lost its registration or its work:\n{listed}"
                ));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A DISCARD KEEPS A TREE GIT MARKS LOCKED: a throwaway's tree a person locked, or whose add git
    /// did not finish, its tree there or gone and its path spelled as git lists it or as it resolves
    /// through a link git lists, is an error naming the mark, the path as the discard was given it
    /// and the commands that recover it, and nothing there is reaped or removed: the tree and its
    /// work when there, its registration and its branch stay.
    #[test]
    fn a_discard_keeps_a_tree_git_marks_locked() {
        // Each row: the case, and what is done to the tree, answering the path the discard is at.
        type Row = (&'static str, fn(&HeldElsewhere) -> String);
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut rows: Vec<Row> = vec![
            ("a person's lock", |h| {
                h.lock();
                h.at().to_string()
            }),
            ("an add cut off", |h| {
                add_cut_off(h);
                h.at().to_string()
            }),
            ("a person's lock, its tree deleted", |h| {
                h.lock();
                std::fs::remove_dir_all(&h.at).unwrap();
                h.at().to_string()
            }),
            ("an add cut off, its tree cleared", |h| {
                add_cut_off_then_cleared(h);
                h.at().to_string()
            }),
        ];
        #[cfg(unix)]
        rows.push((
            "a person's lock, the tree moved behind a link git lists",
            |h| {
                h.lock();
                let moved = h.root.join("held-moved");
                std::fs::rename(&h.at, &moved).unwrap();
                std::os::unix::fs::symlink(&moved, &h.at).unwrap();
                moved.to_str().unwrap().to_string()
            },
        ));
        let mut violations = Vec::new();
        for (row, spoil) in rows {
            let h = held_elsewhere(Held::Under);
            let dir = spoil(&h);
            let present = std::path::Path::new(&dir).exists();
            let (repo, at) = (h.repo(), h.at());
            match Worktree::discard(repo, &dir, HELD_BRANCH, h.root()) {
                Ok(()) => violations.push(format!("{row}: the discard went through")),
                Err(e) => {
                    let (first, rest) = e.0.split_once('\n').unwrap_or((&e.0, ""));
                    if !first.starts_with("a worktree git marks `locked")
                        || !first.ends_with(&format!(
                            "` is registered at {dir}: nothing there is cleared or adopted"
                        ))
                    {
                        violations.push(format!(
                            "{row}: the first line does not name the mark and where: {first}"
                        ));
                    }
                    let recovery = locked_recovery(repo, &dir);
                    if rest != recovery {
                        violations.push(format!(
                            "{row}: the recovery reads {rest:?}, not {recovery:?}"
                        ));
                    }
                }
            }
            let work = std::fs::read_to_string(std::path::Path::new(&dir).join("work.txt"));
            if present && work.ok().as_deref() != Some("work\n") {
                violations.push(format!("{row}: the work at {dir} is gone"));
            }
            if !h.listed() {
                violations.push(format!("{row}: the registration at {at} is gone"));
            }
            if !branch_exists(repo, HELD_BRANCH) {
                violations.push(format!("{row}: the branch is gone"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A DISCARD CLEARS A THROWAWAY'S TREE GIT MARKS PRUNABLE: a throwaway tree whose remove git did
    /// not finish after it deleted the tree's link, its tree still there, holds nothing kept, so the
    /// discard takes it off disk, drops its registration and deletes its branch, and a create at the
    /// same path then succeeds. Another tree git marks prunable with its dir there keeps its
    /// registration and its work.
    #[test]
    fn a_discard_clears_a_throwaway_tree_git_marks_prunable() {
        let h = held_elsewhere(Held::Under);
        unlink(&h);
        let (repo, at) = (h.repo(), h.at());
        let other = h.root.join("other");
        let other_dir = other.to_str().unwrap();
        Worktree::create(repo, other_dir, "rigger/u/other", h.root()).unwrap();
        std::fs::write(other.join("work.txt"), "other work\n").unwrap();
        std::fs::remove_file(other.join(".git")).unwrap();

        if let Err(e) = Worktree::discard(repo, at, HELD_BRANCH, h.root()) {
            panic!(
                "the discard of a throwaway git marks prunable failed: {}",
                e.0
            );
        }
        let mut violations = Vec::new();
        if std::path::Path::new(at).exists() {
            violations.push("the throwaway's tree is still on disk".to_string());
        }
        if h.listed() {
            violations.push("the throwaway's registration is still listed".to_string());
        }
        if branch_exists(repo, HELD_BRANCH) {
            violations.push("the throwaway's branch is still there".to_string());
        }
        let listed = run_git(repo, &["worktree", "list", "--porcelain"]).unwrap_or_default();
        if !listed
            .lines()
            .any(|line| line == format!("worktree {other_dir}"))
        {
            violations.push(format!(
                "the other prunable tree lost its registration:\n{listed}"
            ));
        }
        if std::fs::read_to_string(other.join("work.txt"))
            .ok()
            .as_deref()
            != Some("other work\n")
        {
            violations.push("the other prunable tree lost its work".to_string());
        }
        if let Err(e) = Worktree::create(repo, at, HELD_BRANCH, h.root()) {
            violations.push(format!("a create at the same path failed: {}", e.0));
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// AFTER GIT REFUSES A REMOVE, ITS LIST READ AGAIN DECIDES: any tree git lists is kept, marked
    /// or not; a throwaway is kept only under a `locked` mark, and one git lists unmarked or marks
    /// `prunable` (a mark set since the first read) is taken off disk; nothing listed is a
    /// leftover either way.
    #[test]
    fn a_refusal_keeps_any_tree_git_lists_and_a_throwaway_only_under_a_lock() {
        const LOCKED: &str = "locked a person's lock";
        const PRUNABLE: &str = "prunable gitdir file points to non-existent location";
        // Each row: what git's list read again says, whether the tree is a throwaway, and what
        // the removal does.
        let rows: [(Option<Option<&str>>, bool, AfterRefusal<'_>); 8] = [
            (Some(Some(LOCKED)), false, AfterRefusal::KeepMarked(LOCKED)),
            (
                Some(Some(PRUNABLE)),
                false,
                AfterRefusal::KeepMarked(PRUNABLE),
            ),
            (Some(None), false, AfterRefusal::KeepRefused),
            (None, false, AfterRefusal::Leftover),
            (Some(Some(LOCKED)), true, AfterRefusal::KeepMarked(LOCKED)),
            (
                Some(Some(PRUNABLE)),
                true,
                AfterRefusal::ClearThrowaway { unmarked: false },
            ),
            (
                Some(None),
                true,
                AfterRefusal::ClearThrowaway { unmarked: true },
            ),
            (None, true, AfterRefusal::Leftover),
        ];
        let violations: Vec<String> = rows
            .into_iter()
            .filter_map(|(relisted, throwaway, want)| {
                let got = after_refusal(relisted, throwaway);
                (got != want).then(|| {
                    format!("{relisted:?}, a throwaway: {throwaway}: {got:?}, not {want:?}")
                })
            })
            .collect();
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A DISCARD ANSWERS A REFUSAL FROM GIT BY GIT'S LIST READ AGAIN: a throwaway tree git lists
    /// unmarked yet refuses to remove (its `.git` names another tree's registration) is taken off
    /// disk, its registration dropped and its branch deleted, with one line saying what git
    /// answered, and the tree beside it keeps its work; a tree another repository registers at
    /// the same path stays, its work and registration with it, the discard is the error, and
    /// nothing is said.
    #[test]
    fn a_discard_removes_a_throwaway_git_lists_but_refuses_and_keeps_another_repositorys_tree() {
        // Each row: the case, what is done at the tree (answering the repository whose list
        // names it while it is kept), and whether the discard takes it off disk.
        type Row = (&'static str, fn(&HeldElsewhere) -> String, bool);
        let rows: [Row; 2] = [
            (
                "a tree git lists but refuses",
                |h| {
                    let other = h.root.join("other");
                    let other_dir = other.to_str().unwrap();
                    Worktree::create(h.repo(), other_dir, "rigger/u/other", h.root()).unwrap();
                    std::fs::write(other.join("work.txt"), "other work\n").unwrap();
                    let admin = run_git(other_dir, &["rev-parse", "--absolute-git-dir"]).unwrap();
                    std::fs::write(h.at.join(".git"), format!("gitdir: {}\n", admin.trim_end()))
                        .unwrap();
                    h.repo().to_string()
                },
                true,
            ),
            (
                "a tree another repository registers",
                |h| {
                    let other = h.root.join("other-repo");
                    std::fs::create_dir_all(&other).unwrap();
                    let other_repo = other.to_str().unwrap();
                    run_git(other_repo, &["init", "-q"]).unwrap();
                    run_git(other_repo, &["commit", "-q", "--allow-empty", "-m", "seed"]).unwrap();
                    run_git(h.repo(), &["worktree", "remove", "--force", h.at()]).unwrap();
                    run_git(
                        other_repo,
                        &["worktree", "add", "-q", "-b", "theirs", h.at()],
                    )
                    .unwrap();
                    std::fs::write(h.at.join("work.txt"), "work\n").unwrap();
                    other_repo.to_string()
                },
                false,
            ),
        ];
        let mut violations = Vec::new();
        for (row, plant, removed) in rows {
            let h = held_elsewhere(Held::Under);
            let registers = plant(&h);
            let (repo, at) = (h.repo(), h.at());
            // The line a removal says, over git's own refusal of the removal the discard runs,
            // asked first on the same tree, so it is held to what this git version says.
            let says = removed.then(|| {
                let refused = git(repo, &["worktree", "remove", "--force", at])
                    .expect_err("git refuses to remove the tree");
                let answer: Vec<&str> = refused.0.lines().skip(1).map(str::trim).collect();
                let answer = answer.into_iter().filter(|line| !line.is_empty());
                let answer = answer.collect::<Vec<_>>().join("; ");
                assert!(!answer.is_empty(), "{row}: git says why it refuses");
                format!(
                    "rigger: git refused to remove the throwaway worktree at {at}, which it lists \
                     unmarked, so its dir is removed: {answer}"
                )
            });
            let mut said = Vec::new();
            let discarded = Worktree::discard_logged(repo, at, HELD_BRANCH, h.root(), &mut |l| {
                said.push(l.to_string())
            });
            if discarded.is_ok() != removed {
                violations.push(format!("{row}: the discard answers {discarded:?}"));
            }
            if h.work().is_some() == removed {
                violations.push(format!("{row}: its work is kept: {}", !removed));
            }
            let listed = run_git(&registers, &["worktree", "list", "--porcelain"])
                .unwrap_or_default()
                .lines()
                .any(|line| line == format!("worktree {at}"));
            if listed == removed {
                violations.push(format!("{row}: its registration is kept: {listed}"));
            }
            if removed && branch_exists(repo, HELD_BRANCH) {
                violations.push(format!("{row}: its branch is still there"));
            }
            let one_line = matches!((&says, said.as_slice()), (Some(says), [line]) if line == says);
            if (removed && !one_line) || (!removed && !said.is_empty()) {
                violations.push(format!("{row}: it says {said:?}"));
            }
            let other = h.root.join("other").join("work.txt");
            if removed && std::fs::read_to_string(&other).ok().as_deref() != Some("other work\n") {
                violations.push(format!("{row}: the other tree lost its work"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// An add git did not finish at `at`, cut off before it checked out a branch there, whose tree
    /// a clear then removed (a throwaway's discard, the orphan sweep): git keeps the entry locked
    /// and naming no branch.
    fn add_cut_off_then_cleared(h: &HeldElsewhere) {
        run_git(h.at(), &["switch", "-q", "--detach"]).unwrap();
        add_cut_off(h);
        std::fs::remove_dir_all(&h.at).unwrap();
    }

    /// A HOLD ON A LOCKED ENTRY WITH NOTHING AT THE UNIT'S DIR NAMES GIT'S OWN COMMANDS THAT
    /// RECOVER IT: a create at a dir whose tree was cleared while git still lists it locked, the
    /// branch there or not and the dir spelled as git lists it or through a link, fails naming the
    /// mark, the path and the commands that recover it, and once the remove it names has run, the
    /// next create goes through.
    #[test]
    fn a_create_at_a_cleared_dir_git_marks_locked_names_the_commands_that_recover_it() {
        // Each row: the case, whether the branch is kept, and how the unit's dir is spelled.
        type Row = (&'static str, bool, fn(&HeldElsewhere) -> String);
        #[allow(unused_mut)]
        let mut rows: Vec<Row> = vec![
            ("the branch kept, the dir as git lists it", true, |h| {
                h.at().to_string()
            }),
            ("the branch gone, the dir as git lists it", false, |h| {
                h.at().to_string()
            }),
        ];
        #[cfg(unix)]
        rows.push((
            "the branch kept, the dir through a link to the root",
            true,
            |h| {
                let link = h._places[1].path().join("root-link");
                std::os::unix::fs::symlink(&h.root, &link).unwrap();
                link.join("held").to_str().unwrap().to_string()
            },
        ));
        let mut violations = Vec::new();
        for (row, keep_branch, spell) in rows {
            let h = held_elsewhere(Held::Under);
            add_cut_off_then_cleared(&h);
            if !keep_branch {
                run_git(h.repo(), &["branch", "-q", "-D", HELD_BRANCH]).unwrap();
            }
            let dir = spell(&h);
            let repo = h.repo();
            let held = match Worktree::create(repo, &dir, HELD_BRANCH, h.root()) {
                Ok(wt) => {
                    violations.push(format!("{row}: the create made a tree at {}", wt.dir));
                    continue;
                }
                Err(e) => e.0,
            };
            let (first, rest) = held.split_once('\n').unwrap_or((&held, ""));
            let named = format!(
                "a worktree git marks `locked initializing` is registered at {dir}: nothing there \
                 is cleared or adopted"
            );
            if first != named {
                violations.push(format!(
                    "{row}: the first line reads {first:?}, not {named:?}"
                ));
            }
            let recovery = locked_recovery(repo, &dir);
            if rest != recovery {
                violations.push(format!(
                    "{row}: the recovery reads {rest:?}, not {recovery:?}"
                ));
            }
            let remove = ["worktree", "remove", "--force", "--force", dir.as_str()];
            if let Err(e) = run_git(repo, &remove) {
                violations.push(format!("{row}: the remove failed: {e}"));
            }
            match Worktree::create(repo, &dir, HELD_BRANCH, h.root()) {
                Ok(wt) if worktree_on_branch(&wt.dir, HELD_BRANCH).unwrap_or(false) => {}
                Ok(wt) => violations.push(format!(
                    "{row}: the recovered tree at {} is off the branch",
                    wt.dir
                )),
                Err(e) => violations.push(format!(
                    "{row}: the create after the recovery failed: {}",
                    e.0
                )),
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    #[test]
    fn create_heals_a_leftover_dir_at_the_deterministic_path() {
        // Resume self-heal (Gap 12, spec 06:48): with a DETERMINISTIC dir, a POPULATED dir can
        // sit at the fixed path that is NOT a registered worktree (a plain directory, or a tree
        // whose registration git's prune removed), while the unit's durable BRANCH survives.
        // The old per-process-uuid design made this collision IMPOSSIBLE; determinism must
        // not trade self-healing for a permanent wedge. `create` must REMOVE the
        // unregistered leftover and check the branch out afresh - never hard-fail
        // `git worktree add` (exit 128) on every subsequent resume that re-derives the same
        // path (adv-u4det-leftover-hardfail-confirmed-nonselfhealing).
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/u/unit-leftover";
        let dir = format!("{root}/rigger-wt-unit-leftover");

        // Establish the durable branch checkpoint with committed work, then remove the
        // worktree dir (registration gone) - the branch ref survives.
        let wt1 = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        std::fs::write(
            std::path::Path::new(&dir).join("carried.txt"),
            "checkpoint\n",
        )
        .unwrap();
        wt1.commit("rigger: checkpoint work").unwrap();
        wt1.remove().unwrap();
        assert!(
            !std::path::Path::new(&dir).exists(),
            "precondition: the deterministic dir is gone after remove"
        );
        assert!(
            Worktree::branch_has_work(&repo_path, branch).unwrap(),
            "precondition: the durable branch still carries the checkpoint work"
        );

        // Plant a POPULATED leftover at the deterministic path that is NOT a registered
        // worktree.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("leftover.txt"), "torn\n").unwrap();
        assert!(
            !worktree_on_branch(&dir, branch).unwrap(),
            "precondition: the leftover is not this branch's registered worktree (fast path can't adopt)"
        );
        assert!(
            registered_worktree_for(&repo_path, branch).is_none(),
            "precondition: no worktree is registered for the branch (fallback can't adopt)"
        );

        // `create` must HEAL rather than hard-fail exit 128.
        let wt2 = Worktree::create(&repo_path, &dir, branch, "")
            .expect("create must self-heal a leftover dir, not wedge on `git worktree add`");
        assert_eq!(
            wt2.dir, dir,
            "the healed worktree uses the requested deterministic dir"
        );
        assert!(
            std::path::Path::new(&dir).join("carried.txt").exists(),
            "the healed worktree checks out the branch's committed checkpoint work"
        );
        assert!(
            !std::path::Path::new(&dir).join("leftover.txt").exists(),
            "the unregistered leftover residue is removed, not merged into the fresh checkout"
        );
        wt2.remove().unwrap();
    }

    /// A unit whose branch is gone (a branch reclaim deleted it along with its worktree) and
    /// whose deterministic path holds a plain leftover directory - a store directory nested in
    /// it - is created afresh off HEAD: the leftover is cleared, never a `git worktree add -b`
    /// refused with "already exists" on every relaunch that re-derives the same path.
    #[test]
    fn create_clears_a_leftover_dir_when_the_units_branch_is_gone() {
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/u/unit-gone";
        let dir = format!("{root}/rigger-wt-unit-gone");
        let store = std::path::Path::new(&dir).join(".rigger").join("store");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("events.db"), "torn\n").unwrap();
        assert!(
            !branch_exists(&repo_path, branch),
            "precondition: the unit's branch is gone"
        );

        let wt = Worktree::create(&repo_path, &dir, branch, "").expect(
            "create must clear a leftover dir when the unit's branch is gone, not fail \
             `git worktree add -b` on it",
        );
        assert!(
            worktree_on_branch(&dir, branch).unwrap(),
            "the unit's worktree is checked out on its branch at its deterministic path"
        );
        assert!(
            !store.exists(),
            "the leftover's nested store directory is cleared, never carried into the checkout"
        );
        wt.remove().unwrap();
    }

    /// A TREE LEFT OFF ITS BRANCH KEEPS ITS WORK AND COMMITS NOTHING UNTIL IT IS BACK: a unit's
    /// worktree whose HEAD was moved off the unit's branch (a detach, a rebase stopped mid-way, a
    /// switch to another branch) with work still uncommitted has every commit refused, the
    /// refusal naming where its HEAD stands in git's own words (`git status`'s first line) and
    /// ending on the fact that commits made while HEAD is off the branch are not on it and will
    /// not land, with nothing staged and the branch where it was; `create` adopts the tree as it
    /// stands with its work, never clears it to re-add the branch; and once its HEAD is back on
    /// the branch the checkpoint commits that work onto the branch.
    #[test]
    fn a_tree_left_off_its_branch_keeps_its_work_and_commits_nothing_until_it_is_back() {
        const BRANCH: &str = "rigger/u/unit-off";
        // Each row: how the HEAD leaves the branch, and how it comes back.
        let cases: [(&[&str], &[&str]); 3] = [
            (&["checkout", "-q", "--detach"], &["switch", "-q", BRANCH]),
            (&["rebase", "-x", "false", "HEAD~1"], &["rebase", "--abort"]),
            (
                &["switch", "-q", "-c", "elsewhere"],
                &["switch", "-q", BRANCH],
            ),
        ];
        type Commit = fn(&Worktree, &str) -> Result<String, StepError>;
        for (leave, back) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-off");
            let at = |file: &str| std::path::Path::new(&dir).join(file);
            std::fs::write(at("f.txt"), "committed\n").unwrap();
            wt.commit("unit work").unwrap();
            let tip = run_git(&repo_path, &["rev-parse", BRANCH]).unwrap();
            // A stopped rebase ends its command with a failure, which is the point.
            let _ = run_git_with_status(&dir, leave);
            std::fs::write(at("late.txt"), "late\n").unwrap();
            // Where git's own status says the HEAD stands, as this git version words it.
            let status = long_status(&dir).unwrap();
            let stands = status.lines().next().unwrap_or_default().trim();
            assert!(
                !stands.is_empty(),
                "{leave:?}: git's status says where HEAD stands"
            );

            let why = commit_refusal(&dir, BRANCH)
                .unwrap()
                .unwrap_or_else(|| panic!("{leave:?}: a commit off the branch is refused"));
            assert!(
                why.contains(&format!(
                    "HEAD is not on the unit's branch {BRANCH} (git status: {stands})"
                )),
                "{leave:?}: the refusal names where HEAD stands in git's words: {why}"
            );
            assert!(
                why.ends_with(&format!(
                    ") - commits made while HEAD is off {BRANCH} are not on it and will not land"
                )),
                "{leave:?}: the refusal states that commits made off the branch never land: {why}"
            );
            for commit in [Worktree::commit as Commit, Worktree::commit_checkpoint] {
                match commit(&wt, "rigger: unit-off attempt 1") {
                    Err(StepError::Refused(e)) => assert_eq!(e, why, "{leave:?}"),
                    other => panic!("{leave:?}: a commit off the branch is refused: {other:?}"),
                }
            }
            assert_eq!(
                run_git(&dir, &["status", "--porcelain"]).unwrap(),
                "?? late.txt\n",
                "{leave:?}: the refused commit staged nothing"
            );
            assert_eq!(
                run_git(&repo_path, &["rev-parse", BRANCH]).unwrap(),
                tip,
                "{leave:?}: the branch did not move"
            );

            let adopted = Worktree::create(&repo_path, &dir, BRANCH, "").unwrap();
            assert_eq!(
                adopted.dir, dir,
                "{leave:?}: the tree is adopted where it is"
            );
            assert!(
                at("late.txt").exists(),
                "{leave:?}: the adopted tree keeps its work"
            );
            assert!(
                head_off_branch(&dir, BRANCH).unwrap().is_some(),
                "{leave:?}: the tree is adopted as it stands, its HEAD where it was left"
            );

            run_git(&dir, back).unwrap();
            assert_eq!(commit_refusal(&dir, BRANCH).unwrap(), None, "{leave:?}");
            adopted
                .commit_checkpoint("rigger: unit-off attempt 2")
                .unwrap();
            assert_eq!(
                run_git(&repo_path, &["show", &format!("{BRANCH}:late.txt")]).unwrap(),
                "late\n",
                "{leave:?}: back on the branch, the checkpoint carries the work onto it"
            );
            adopted.remove().unwrap();
        }
    }

    /// Keep the tree of `wt` aside, answering the kept ref and the commit it holds, or `None`
    /// when the tree holds nothing its branch lacks.
    fn keep(wt: &Worktree) -> Result<Option<(String, String)>, Error> {
        let unit = wt.branch.strip_prefix("rigger/u/").unwrap();
        let kept = wt.keep_tree_aside(&format!("wip({unit}): kept"))?;
        Ok(kept.map(|kept| (kept.reference, kept.commit)))
    }

    /// [`keep`], which must succeed.
    fn keep_aside(wt: &Worktree) -> Option<(String, String)> {
        keep(wt).unwrap()
    }

    /// The parents of `commit` in `repo`, first to last.
    fn parents_of(repo: &str, commit: &str) -> Vec<String> {
        let line = run_git(repo, &["rev-list", "--parents", "-n1", commit]).unwrap();
        line.split_whitespace()
            .skip(1)
            .map(str::to_string)
            .collect()
    }

    /// A TREE GIT REFUSED IS KEPT ASIDE AS IT STANDS: the keep commits every path `git add -A`
    /// would stage onto the unit's kept ref (`rigger/kept/<unit>`), on one commit whose one
    /// parent is the tree's HEAD, and never moves the unit's branch, whatever stopped the
    /// checkpoint and wherever HEAD stands: a hook that refuses every commit, a detached HEAD or
    /// another branch with a commit of its own, a rebase or a merge stopped on its conflict, a
    /// lock on the tree's index or on the keep's own. A merge in progress is no parent, so the
    /// kept commit never records it as finished. A clean tree whose HEAD holds commits the
    /// branch lacks is kept as HEAD itself, and a clean tree at the branch's tip keeps nothing.
    /// The tree's own index keeps its bytes, and the keep's own index and its lock are gone after.
    #[test]
    fn a_tree_git_refused_is_kept_aside_as_it_stands() {
        const BRANCH: &str = "rigger/u/unit-keep";
        const KEPT: &str = "rigger/kept/unit-keep";
        fn write(dir: &str, file: &str, text: &str) {
            let path = std::path::Path::new(dir).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        fn git_dir(dir: &str) -> std::path::PathBuf {
            let at = run_git(dir, &["rev-parse", "--absolute-git-dir"]).unwrap();
            std::path::PathBuf::from(at.trim())
        }
        fn commit_own(dir: &str, file: &str) {
            write(dir, file, &format!("{file}\n"));
            run_git(dir, &["add", file]).unwrap();
            run_git(dir, &["commit", "-qm", file]).unwrap();
        }
        fn run_side(repo: &str) {
            write(repo, "unit.txt", "run\n");
            run_git(repo, &["add", "unit.txt"]).unwrap();
            run_git(repo, &["commit", "-qm", "run side"]).unwrap();
        }
        /// How the kept commit stands to the tree's HEAD.
        #[derive(Clone, Copy, PartialEq, Debug)]
        enum Kept {
            /// A new commit whose one parent is HEAD.
            ChildOfHead,
            /// HEAD itself.
            Head,
            /// Nothing is kept.
            Nothing,
        }
        // Each row: what leaves the unit's tree in its state (given the tree and the repo), then
        // each path the kept commit holds with text its content carries, and how it stands to
        // HEAD.
        type Row = (
            &'static str,
            fn(&str, &str),
            &'static [(&'static str, &'static str)],
            Kept,
        );
        let cases: [Row; 10] = [
            (
                "a hook that refuses every commit",
                |dir, repo| {
                    for hook in ["pre-commit", "prepare-commit-msg", "commit-msg"] {
                        let path = std::path::Path::new(repo).join(".git/hooks").join(hook);
                        std::fs::write(&path, "#!/bin/sh\nexit 1\n").unwrap();
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::PermissionsExt;
                            let mut mode = std::fs::metadata(&path).unwrap().permissions();
                            mode.set_mode(0o755);
                            std::fs::set_permissions(&path, mode).unwrap();
                        }
                    }
                    assert!(
                        run_git_with_status(dir, &["commit", "-q", "--allow-empty", "-m", "x"])
                            .is_err(),
                        "the hook refuses a commit in the tree"
                    );
                    write(dir, "unit.txt", "refused\n");
                },
                &[("unit.txt", "refused\n")],
                Kept::ChildOfHead,
            ),
            (
                "an untracked file in a subdirectory",
                |dir, _| write(dir, "deep/er/new.txt", "new\n"),
                &[("deep/er/new.txt", "new\n"), ("unit.txt", "committed\n")],
                Kept::ChildOfHead,
            ),
            (
                "a detached HEAD with a commit of its own",
                |dir, _| {
                    run_git(dir, &["checkout", "-q", "--detach"]).unwrap();
                    commit_own(dir, "detached.txt");
                    write(dir, "late.txt", "late\n");
                },
                &[("detached.txt", "detached.txt\n"), ("late.txt", "late\n")],
                Kept::ChildOfHead,
            ),
            (
                "another branch with a commit of its own",
                |dir, _| {
                    run_git(dir, &["checkout", "-q", "-b", "elsewhere"]).unwrap();
                    commit_own(dir, "other.txt");
                    write(dir, "late.txt", "late\n");
                },
                &[("other.txt", "other.txt\n"), ("late.txt", "late\n")],
                Kept::ChildOfHead,
            ),
            (
                "a rebase stopped on its conflict, a pick not yet replayed",
                |dir, repo| {
                    commit_own(dir, "second.txt");
                    run_side(repo);
                    assert!(
                        run_git_with_status(dir, &["rebase", "-q", "rigger-run"]).is_err(),
                        "the rebase stops on its conflict"
                    );
                },
                &[("unit.txt", "<<<<<<< "), ("unit.txt", "run\n")],
                Kept::ChildOfHead,
            ),
            (
                "a merge left with its conflict",
                |dir, repo| {
                    run_side(repo);
                    assert!(
                        run_git_with_status(dir, &["merge", "-q", "rigger-run"]).is_err(),
                        "the merge stops on its conflict"
                    );
                },
                &[("unit.txt", "<<<<<<< "), ("unit.txt", "run\n")],
                Kept::ChildOfHead,
            ),
            (
                "a lock on the tree's index",
                |dir, _| {
                    write(dir, "locked.txt", "locked\n");
                    std::fs::write(git_dir(dir).join("index.lock"), "").unwrap();
                },
                &[("locked.txt", "locked\n")],
                Kept::ChildOfHead,
            ),
            (
                "a lock a cut-off keep left on its own index",
                |dir, _| {
                    write(dir, "stray.txt", "stray\n");
                    std::fs::write(git_dir(dir).join("rigger-kept-index.lock"), "").unwrap();
                },
                &[("stray.txt", "stray\n")],
                Kept::ChildOfHead,
            ),
            (
                "a clean detached HEAD with a commit of its own",
                |dir, _| {
                    run_git(dir, &["checkout", "-q", "--detach"]).unwrap();
                    commit_own(dir, "clean.txt");
                },
                &[("clean.txt", "clean.txt\n")],
                Kept::Head,
            ),
            ("nothing the branch lacks", |_, _| {}, &[], Kept::Nothing),
        ];
        for (row, leave, holds, kept_as) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-keep");
            write(&dir, "unit.txt", "committed\n");
            wt.commit("unit work").unwrap();
            leave(&dir, &repo_path);
            let tip = run_git(&repo_path, &["rev-parse", BRANCH]).unwrap();
            let head = run_git(&dir, &["rev-parse", "HEAD"]).unwrap();
            let index = git_dir(&dir).join("index");
            let before = std::fs::read(&index).unwrap();

            let kept = keep_aside(&wt);
            assert_eq!(
                run_git(&repo_path, &["rev-parse", BRANCH]).unwrap(),
                tip,
                "{row}: the unit's branch does not move"
            );
            match (kept_as, kept) {
                (Kept::Nothing, kept) => {
                    assert_eq!(kept, None, "{row}: nothing is kept");
                    assert!(!ref_resolves(&repo_path, KEPT), "{row}: no kept ref");
                }
                (_, None) => panic!("{row}: the tree is kept"),
                (kept_as, Some((reference, commit))) => {
                    assert_eq!(reference, KEPT, "{row}: the kept ref");
                    assert_eq!(
                        run_git(&repo_path, &["rev-parse", KEPT]).unwrap().trim(),
                        commit,
                        "{row}: the kept ref holds the kept commit"
                    );
                    if kept_as == Kept::Head {
                        assert_eq!(commit, head.trim(), "{row}: HEAD itself is kept");
                    } else {
                        assert_eq!(
                            parents_of(&repo_path, &commit),
                            [head.trim().to_string()],
                            "{row}: the kept commit's one parent is HEAD"
                        );
                    }
                    for (path, text) in holds {
                        let content =
                            run_git(&repo_path, &["show", &format!("{KEPT}:{path}")]).unwrap();
                        assert!(
                            content.contains(text),
                            "{row}: the kept commit holds {path} with {text:?}: {content:?}"
                        );
                    }
                }
            }
            assert_eq!(
                std::fs::read(&index).unwrap(),
                before,
                "{row}: the tree's own index keeps its bytes"
            );
            for own in ["rigger-kept-index", "rigger-kept-index.lock"] {
                assert!(
                    !git_dir(&dir).join(own).exists(),
                    "{row}: the keep's {own} is gone"
                );
            }
            let _ = std::fs::remove_file(git_dir(&dir).join("index.lock"));
            wt.remove().unwrap();
        }
    }

    /// A SECOND KEEP SETS THE FIRST ASIDE, AND A KEEP GIT CANNOT FINISH NAMES ITS STEP: a unit's
    /// tree kept again while its kept ref holds an earlier commit moves that commit to
    /// `rigger/orphaned/<unit>-<its 12-char sha>` before the kept ref takes the new one, so no
    /// kept tree is lost; and a keep whose ref git cannot write fails on a first line naming the
    /// step, the branch and the ref, with no sha, the same line each time it fails.
    #[test]
    fn a_second_keep_sets_the_first_aside_and_a_failed_keep_names_its_step() {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (dir, wt) = unit_wt(&repo_path, &root, "unit-again");
        let path = std::path::Path::new(&dir);
        std::fs::write(path.join("one.txt"), "one\n").unwrap();
        let (_, first) = keep_aside(&wt).expect("the first tree is kept");
        std::fs::write(path.join("two.txt"), "two\n").unwrap();
        let (kept, second) = keep_aside(&wt).expect("the second tree is kept");
        assert_eq!(
            run_git(&repo_path, &["rev-parse", &kept]).unwrap().trim(),
            second,
            "the kept ref holds the second keep"
        );
        let aside = format!("rigger/orphaned/unit-again-{}", &first[..12]);
        assert_eq!(
            run_git(&repo_path, &["rev-parse", &aside]).unwrap().trim(),
            first,
            "the first keep stands at {aside}"
        );
        wt.remove().unwrap();

        let (dir, wt) = unit_wt(&repo_path, &root, "unit-stuck");
        run_git(&repo_path, &["branch", "rigger/kept/unit-stuck/blocker"]).unwrap();
        let failures: Vec<String> = ["a.txt", "b.txt"]
            .into_iter()
            .map(|file| {
                std::fs::write(std::path::Path::new(&dir).join(file), "x\n").unwrap();
                keep(&wt).unwrap_err().0
            })
            .collect();
        let first_lines: Vec<&str> = failures.iter().map(|f| f.lines().next().unwrap()).collect();
        assert_eq!(
            first_lines,
            ["keeping the tree of rigger/u/unit-stuck on rigger/kept/unit-stuck failed"; 2],
            "the failed keep names its step the same way each time: {failures:?}"
        );
        wt.remove().unwrap();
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

    /// A REPEATED KEEP OF THE SAME TREE KEEPS THE SAME COMMIT: a keep made again over the tree an
    /// earlier keep already holds, on the same HEAD (a drive cut off between the keep and its
    /// charge, then relaunched), answers the commit the kept ref holds, whenever that commit was
    /// made, and sets nothing aside, so no copy stands where no reaper reaches it.
    #[test]
    fn a_repeated_keep_of_the_same_tree_keeps_the_same_commit() {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (dir, wt) = unit_wt(&repo_path, &root, "unit-twice");
        std::fs::write(std::path::Path::new(&dir).join("work.txt"), "work\n").unwrap();
        let (kept, first) = keep_aside(&wt).expect("the tree is kept");
        let tree = run_git(&repo_path, &["rev-parse", &format!("{first}^{{tree}}")]).unwrap();
        let parent = run_git(&repo_path, &["rev-parse", &format!("{first}^")]).unwrap();
        let earlier = std::process::Command::new("git")
            .current_dir(&repo_path)
            .env("GIT_AUTHOR_DATE", "2001-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2001-01-01T00:00:00Z")
            .args([
                "commit-tree",
                tree.trim(),
                "-p",
                parent.trim(),
                "-m",
                "kept",
            ])
            .output()
            .unwrap();
        let earlier = String::from_utf8(earlier.stdout)
            .unwrap()
            .trim()
            .to_string();
        assert_ne!(
            earlier, first,
            "premise: the planted keep is another commit"
        );
        run_git(
            &repo_path,
            &["update-ref", &format!("refs/heads/{kept}"), &earlier],
        )
        .unwrap();

        assert_eq!(
            keep_aside(&wt),
            Some((kept.clone(), earlier.clone())),
            "the repeated keep answers the commit the kept ref holds"
        );
        assert_eq!(
            held_refs(&repo_path).unwrap(),
            [(kept, earlier)],
            "nothing is set aside"
        );
        wt.remove().unwrap();
    }

    /// A HELD REF CHECKED OUT IS NEVER MOVED OR DELETED: while a worktree has a kept ref checked
    /// out (a person inspecting a kept tree, in a tree of their own or the repository's own
    /// checkout), a new keep lands aside under its own name, setting it aside copies it, and
    /// neither the unit's integration nor branch collection removes it, so the person's
    /// checkout keeps the branch it stands on. The aside copy, once checked out too, is left
    /// the same way.
    #[test]
    fn a_held_ref_checked_out_is_never_moved_or_deleted() {
        const KEPT: &str = "rigger/kept/unit-look";
        const BRANCH: &str = "rigger/u/unit-look";
        // Each row: where the person checks the kept ref out (given the repo and a spare dir),
        // answering that checkout's dir.
        type Row = (&'static str, fn(&str, &str) -> String);
        let cases: [Row; 2] = [
            ("a tree of the person's own", |repo, spare| {
                run_git(repo, &["worktree", "add", "-q", spare, KEPT]).unwrap();
                spare.to_string()
            }),
            ("the repository's own checkout", |repo, _| {
                run_git(repo, &["checkout", "-q", KEPT]).unwrap();
                repo.to_string()
            }),
        ];
        for (row, check_out) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-look");
            std::fs::write(std::path::Path::new(&dir).join("one.txt"), "one\n").unwrap();
            let (_, looked_at) = keep_aside(&wt).expect("the tree is kept");
            let spare = tempfile::tempdir().unwrap();
            let spare = spare.path().join("look");
            let at = check_out(&repo_path, spare.to_str().unwrap());
            let stands = |at: &str, held: &str, what: &str| {
                assert_eq!(
                    run_git(at, &["symbolic-ref", "HEAD"]).unwrap().trim(),
                    format!("refs/heads/{held}"),
                    "{row}, {what}: the checkout stands on {held}"
                );
                assert_eq!(
                    run_git(&repo_path, &["rev-parse", held]).unwrap().trim(),
                    looked_at,
                    "{row}, {what}: {held} holds the commit checked out"
                );
            };

            std::fs::write(std::path::Path::new(&dir).join("two.txt"), "two\n").unwrap();
            let (landed, again) = keep_aside(&wt).expect("the second tree is kept");
            stands(&at, KEPT, "after a second keep");
            assert_eq!(
                landed,
                orphaned_ref("unit-look", &again),
                "{row}: the second keep lands aside under its own name"
            );
            assert_eq!(
                run_git(&repo_path, &["rev-parse", &landed]).unwrap().trim(),
                again,
                "{row}: the second keep's ref holds it"
            );
            let aside = set_kept_aside(&repo_path, BRANCH).unwrap();
            stands(&at, KEPT, "after setting it aside");
            let copy = orphaned_ref("unit-look", &looked_at);
            assert_eq!(
                aside.as_ref(),
                Some(&copy),
                "{row}: setting it aside copies it"
            );
            let copy_dir = tempfile::tempdir().unwrap();
            let copy_at = copy_dir.path().join("copy");
            let copy_at = copy_at.to_str().unwrap();
            run_git(&repo_path, &["worktree", "add", "-q", copy_at, &copy]).unwrap();
            let recorded = [Kept {
                reference: KEPT.to_string(),
                commit: looked_at.clone(),
            }];
            reap_keeps(&repo_path, BRANCH, &recorded).unwrap();
            stands(&at, KEPT, "after the unit's integration");
            stands(copy_at, &copy, "after the unit's integration");
            reap_held_refs(&repo_path, KEPT).unwrap();
            stands(&at, KEPT, "after branch collection");
            stands(copy_at, &copy, "after branch collection");
            wt.remove().unwrap();
        }
    }

    /// A UNIT'S INTEGRATION REAPS ITS OWN KEEPS AND SETS ASIDE THE REST: every keep the unit's
    /// record names goes, by its commit, wherever it stands (still on the kept ref, set aside by
    /// a later keep, or landed aside while the kept ref was checked out); a kept ref whose tip is
    /// no recorded keep (a person's commit on it, a keep no record names) is set aside rather
    /// than deleted; and another lineage's ref sharing the unit's prefix stays.
    #[test]
    fn a_unit_integration_reaps_its_own_keeps_and_sets_aside_the_rest() {
        const BRANCH: &str = "rigger/u/unit-r";
        fn commit_on(repo: &str, parent: &str, message: &str) -> String {
            let tree = format!("{parent}^{{tree}}");
            let commit = run_git(repo, &["commit-tree", &tree, "-p", parent, "-m", message]);
            commit.unwrap().trim().to_string()
        }
        fn kept((reference, commit): (String, String)) -> Kept {
            Kept { reference, commit }
        }
        fn write(dir: &str, name: &str) {
            std::fs::write(std::path::Path::new(dir).join(name), format!("{name}\n")).unwrap()
        }
        // Each row, given the repo and the unit's tree: the keeps the unit's record names, and
        // the held refs its integration leaves.
        type Row = (
            &'static str,
            fn(&str, &str, &Worktree) -> (Vec<Kept>, Vec<(String, String)>),
        );
        let cases: [Row; 5] = [
            ("a keep set aside by a later keep", |repo, dir, wt| {
                write(dir, "one.txt");
                let one = kept(keep_aside(wt).unwrap());
                write(dir, "two.txt");
                let two = kept(keep_aside(wt).unwrap());
                assert!(
                    ref_present(
                        repo,
                        &format!("refs/heads/{}", orphaned_ref("unit-r", &one.commit))
                    )
                    .unwrap(),
                    "precondition: the first keep stands aside"
                );
                (vec![one, two], vec![])
            }),
            (
                "a keep landed aside while the kept ref was checked out",
                |repo, dir, wt| {
                    write(dir, "one.txt");
                    let one = kept(keep_aside(wt).unwrap());
                    let spare = tempfile::tempdir().unwrap();
                    let spare = spare.path().join("look");
                    let spare = spare.to_str().unwrap();
                    run_git(repo, &["worktree", "add", "-q", spare, &one.reference]).unwrap();
                    write(dir, "two.txt");
                    let two = kept(keep_aside(wt).unwrap());
                    assert_eq!(
                        two.reference,
                        orphaned_ref("unit-r", &two.commit),
                        "precondition: the second keep lands aside"
                    );
                    run_git(repo, &["worktree", "remove", "--force", spare]).unwrap();
                    (vec![one, two], vec![])
                },
            ),
            ("a person's commit on the kept ref", |repo, dir, wt| {
                write(dir, "one.txt");
                let one = kept(keep_aside(wt).unwrap());
                let theirs = commit_on(repo, &one.commit, "a person's commit");
                run_git(
                    repo,
                    &[
                        "update-ref",
                        &format!("refs/heads/{}", one.reference),
                        &theirs,
                    ],
                )
                .unwrap();
                let aside = orphaned_ref("unit-r", &theirs);
                (vec![one], vec![(aside, theirs)])
            }),
            ("a keep no record names", |_, dir, wt| {
                write(dir, "one.txt");
                let one = kept(keep_aside(wt).unwrap());
                let aside = orphaned_ref("unit-r", &one.commit);
                (vec![], vec![(aside, one.commit)])
            }),
            (
                "another lineage's ref sharing the prefix",
                |repo, dir, wt| {
                    let other = commit_on(repo, "HEAD", "another lineage's keep");
                    let theirs = orphaned_ref("unit-r", &other);
                    run_git(
                        repo,
                        &["update-ref", &format!("refs/heads/{theirs}"), &other],
                    )
                    .unwrap();
                    write(dir, "one.txt");
                    let one = kept(keep_aside(wt).unwrap());
                    (vec![one], vec![(theirs, other)])
                },
            ),
        ];
        for (row, set_up) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-r");
            let (keeps, left) = set_up(&repo_path, &dir, &wt);
            wt.remove().unwrap();

            reap_keeps(&repo_path, BRANCH, &keeps).unwrap();

            assert_eq!(held_refs(&repo_path).unwrap(), left, "{row}");
        }
    }

    /// A LANE'S KEEP HOLDS ITS WORK WHEN ITS BRANCH GOES WITH ITS TREE: a speculation lane's tree
    /// is kept on its own kept ref as a unit's is ([`Worktree::keep_tree_aside`]), and a clean tree
    /// at its branch's tip is kept as that tip, since the lane's branch is deleted with its tree.
    /// A lane whose HEAD left its branch, the tip outside HEAD's history, keeps that tip as the
    /// keep's second parent, clean or not, so every commit the lane made stays reachable from the
    /// kept ref once its branch is deleted; a HEAD whose history holds the tip is the one parent.
    #[test]
    fn a_lanes_keep_holds_its_work_when_its_branch_goes_with_its_tree() {
        /// Where the lane's HEAD stands at its keep.
        #[derive(Clone, Copy, PartialEq)]
        enum Head {
            /// On the branch, at its tip.
            Tip,
            /// Detached at the commit the lane's work sits on.
            Base,
            /// Detached past the tip, on a commit of its own.
            Past,
        }
        // Each row: where HEAD stands and whether the lane's tree holds work outside its last
        // commit.
        let cases = [
            ("a clean tree at its branch's tip", Head::Tip, false),
            ("a tree with work outside a commit", Head::Tip, true),
            (
                "a clean tree detached at the lane's base",
                Head::Base,
                false,
            ),
            (
                "a tree with work outside a commit, detached at the lane's base",
                Head::Base,
                true,
            ),
            (
                "a tree with work outside a commit, detached past the tip",
                Head::Past,
                true,
            ),
        ];
        for (row, stands, dirty) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-lane-spec1");
            let at = std::path::Path::new(&dir);
            std::fs::write(at.join("unit.txt"), "committed\n").unwrap();
            wt.commit("lane work").unwrap();
            match stands {
                Head::Tip => {}
                Head::Base => run_git(&dir, &["checkout", "-q", "--detach", "HEAD~1"])
                    .map(drop)
                    .unwrap(),
                Head::Past => {
                    run_git(&dir, &["checkout", "-q", "--detach"]).unwrap();
                    std::fs::write(at.join("past.txt"), "past\n").unwrap();
                    run_git(&dir, &["add", "past.txt"]).unwrap();
                    run_git(&dir, &["commit", "-qm", "past"]).unwrap();
                }
            }
            if dirty {
                std::fs::write(at.join("late.txt"), "late\n").unwrap();
            }
            let tip = run_git(&repo_path, &["rev-parse", &wt.branch]).unwrap();
            let tip = tip.trim();
            let head = run_git(&dir, &["rev-parse", "HEAD"]).unwrap();
            let head = head.trim();

            let kept = wt.keep_lane_aside("wip(unit-lane): lane 1").unwrap();

            let kept = kept.unwrap_or_else(|| panic!("{row}: the lane's work is kept"));
            assert_eq!(kept.reference, "rigger/kept/unit-lane-spec1", "{row}");
            assert_eq!(
                run_git(&repo_path, &["rev-parse", &kept.reference])
                    .unwrap()
                    .trim(),
                kept.commit,
                "{row}: the kept ref holds the kept commit"
            );
            match (stands, dirty) {
                (Head::Tip, false) => assert_eq!(kept.commit, tip, "{row}: the tip itself is kept"),
                (Head::Base, _) => assert_eq!(
                    parents_of(&repo_path, &kept.commit),
                    [head, tip],
                    "{row}: HEAD, then the tip HEAD's history lacks"
                ),
                _ => assert_eq!(parents_of(&repo_path, &kept.commit), [head], "{row}"),
            }
            if dirty {
                let late = run_git(&repo_path, &["show", &format!("{}:late.txt", kept.commit)]);
                assert_eq!(late.unwrap(), "late\n", "{row}");
            }
            wt.remove().unwrap();
            Worktree::delete_branch(&repo_path, &wt.branch).unwrap();
            assert!(
                in_history(&repo_path, tip, &kept.reference).unwrap(),
                "{row}: the lane's commits stay reachable from its kept ref once its branch is gone"
            );
        }
    }

    /// A GROUP'S OWN KEEPS GO ONCE ANOTHER LANE SETTLES IT: dropping the keeps a speculation group
    /// made deletes each ref one names while it holds that keep and sets aside one holding another
    /// commit, and reads no other ref: the unit's own kept ref, holding a keep the group did not
    /// make, stays as it stands.
    #[test]
    fn dropping_a_groups_keeps_reads_only_the_refs_they_name() {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (dir, unit) = unit_wt(&repo_path, &root, "unit-g");
        std::fs::write(std::path::Path::new(&dir).join("one.txt"), "one\n").unwrap();
        let (own, earlier) = keep_aside(&unit).expect("the unit's earlier keep");
        unit.remove().unwrap();
        let mut keeps = Vec::new();
        for lane in ["unit-g-spec1", "unit-g-spec2"] {
            let (dir, wt) = unit_wt(&repo_path, &root, lane);
            std::fs::write(std::path::Path::new(&dir).join("lane.txt"), "lane\n").unwrap();
            keeps.push(wt.keep_lane_aside("wip(unit-g): lane").unwrap().unwrap());
            wt.remove().unwrap();
        }
        let moved = &keeps[1];
        let theirs = run_git(
            &repo_path,
            &[
                "commit-tree",
                &format!("{}^{{tree}}", moved.commit),
                "-p",
                &moved.commit,
                "-m",
                "theirs",
            ],
        )
        .unwrap();
        let theirs = theirs.trim().to_string();
        let full = format!("refs/heads/{}", moved.reference);
        run_git(&repo_path, &["update-ref", &full, &theirs]).unwrap();

        drop_keeps(&repo_path, &keeps).unwrap();

        assert_eq!(
            held_refs(&repo_path).unwrap(),
            [
                (own, earlier),
                (orphaned_ref("unit-g-spec2", &theirs), theirs.clone()),
            ],
            "the group's keep goes, a person's commit stands aside, the unit's own keep stays"
        );
    }

    /// A HELD REF IS READ BY ITS FULL NAME: a tag or a remote's ref with the same short name as a
    /// held ref leaves it listed under its own name and reaped as one HEAD holds, the other ref
    /// left as it stands.
    #[test]
    fn a_held_ref_beside_a_same_named_ref_is_listed_and_reaped_by_its_own_name() {
        const KEPT: &str = "rigger/kept/unit-twin";
        // Each row: the ref with the held ref's short name planted beside it.
        let cases = [
            ("a tag", "refs/tags/rigger/kept/unit-twin"),
            ("a remote's ref", "refs/remotes/rigger/kept/unit-twin"),
        ];
        for (row, twin) in cases {
            let (_repo, repo_path, _root) = scratch_repo(true);
            let head = run_git(&repo_path, &["rev-parse", "HEAD"]).unwrap();
            let head = head.trim();
            run_git(
                &repo_path,
                &["update-ref", &format!("refs/heads/{KEPT}"), head],
            )
            .unwrap();
            run_git(&repo_path, &["update-ref", twin, head]).unwrap();
            assert_eq!(
                held_refs(&repo_path).unwrap(),
                [(KEPT.to_string(), head.to_string())],
                "{row}: the held ref is listed by its own name"
            );
            assert_eq!(
                reap_held_refs(&repo_path, "HEAD").unwrap(),
                [KEPT],
                "{row}: the held ref is reaped by its own name"
            );
            assert!(
                run_git(&repo_path, &["rev-parse", "--verify", "-q", twin]).is_ok(),
                "{row}: the other ref stays"
            );
        }
    }

    /// WORK KEPT ASIDE COMES BACK (spec 202): what a unit's kept tree holds comes back into the tree
    /// recreated from the unit's branch, uncommitted and over what the branch holds since, the
    /// commits its HEAD had off the branch included, and the branch never moves. The checkpoint then
    /// commits it, or refuses what conflicts, whether the keep held the conflict or the branch
    /// changed the same lines since. A tree with work of its own is left as it is, and a keep
    /// that is gone brings nothing back.
    #[test]
    fn work_kept_aside_comes_back_into_the_tree_made_again_from_its_branch() {
        const BRANCH: &str = "rigger/u/unit-back";
        fn write(dir: &str, file: &str, text: &str) {
            std::fs::write(std::path::Path::new(dir).join(file), text).unwrap();
        }
        fn commit(dir: &str, file: &str, text: &str) {
            write(dir, file, text);
            run_git(dir, &["add", file]).unwrap();
            run_git(dir, &["commit", "-qm", file]).unwrap();
        }
        /// What the checkpoint makes of the tree that came back.
        #[derive(Debug, PartialEq)]
        enum Taken {
            Committed,
            Refused,
            NothingToCommit,
        }
        struct Row {
            name: &'static str,
            /// How the tree was left, given it and the repo, before its work was kept, and what
            /// the tree made again from the branch holds before that work comes back.
            left: fn(&str, &str),
            since: fn(&str),
            /// Whether the keep is there to come back.
            gone: bool,
            /// What `a.txt`, which the branch holds as `committed`, and `b.txt` then hold.
            holds: [Option<&'static str>; 2],
            taken: Taken,
        }
        let merged = "<<<<<<< HEAD\ncommitted\n=======\nrun\n>>>>>>> ";
        let rows = [
            Row {
                name: "an edit and a new file",
                left: |dir, _| {
                    write(dir, "a.txt", "edited\n");
                    write(dir, "b.txt", "new\n");
                },
                since: |_| {},
                gone: false,
                holds: [Some("edited\n"), Some("new\n")],
                taken: Taken::Committed,
            },
            Row {
                name: "a commit made off the branch and an edit past it",
                left: |dir, _| {
                    run_git(dir, &["checkout", "-q", "--detach"]).unwrap();
                    commit(dir, "b.txt", "off\n");
                    write(dir, "a.txt", "edited\n");
                },
                since: |_| {},
                gone: false,
                holds: [Some("edited\n"), Some("off\n")],
                taken: Taken::Committed,
            },
            Row {
                name: "a new file in a tree that switched to the run branch",
                left: |dir, _| {
                    run_git(dir, &["checkout", "-q", "--detach", "rigger-run"]).unwrap();
                    write(dir, "b.txt", "new\n");
                },
                since: |_| {},
                gone: false,
                holds: [Some("committed\n"), Some("new\n")],
                taken: Taken::Committed,
            },
            Row {
                name: "a merge left with its conflict",
                left: |dir, repo| {
                    commit(repo, "a.txt", "run\n");
                    run_git_with_status(dir, &["merge", "-q", "rigger-run"]).unwrap_err();
                },
                since: |_| {},
                gone: false,
                holds: [Some(merged), None],
                taken: Taken::Refused,
            },
            Row {
                name: "an edit whose branch went on with another file",
                left: |dir, _| write(dir, "a.txt", "edited\n"),
                since: |dir| commit(dir, "b.txt", "since\n"),
                gone: false,
                holds: [Some("edited\n"), Some("since\n")],
                taken: Taken::Committed,
            },
            Row {
                name: "an edit of a line the branch changed since",
                left: |dir, _| write(dir, "a.txt", "edited\n"),
                since: |dir| commit(dir, "a.txt", "since\n"),
                gone: false,
                holds: [Some("<<<<<<< HEAD\nsince\n=======\nedited\n>>>>>>> "), None],
                taken: Taken::Refused,
            },
            Row {
                name: "a tree with work of its own",
                left: |dir, _| write(dir, "a.txt", "edited\n"),
                since: |dir| write(dir, "b.txt", "own\n"),
                gone: false,
                holds: [Some("committed\n"), Some("own\n")],
                taken: Taken::Committed,
            },
            Row {
                name: "a keep that is gone",
                left: |dir, _| write(dir, "a.txt", "edited\n"),
                since: |_| {},
                gone: true,
                holds: [Some("committed\n"), None],
                taken: Taken::NothingToCommit,
            },
        ];
        for row in rows {
            let name = row.name;
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-back");
            commit(&dir, "a.txt", "committed\n");
            (row.left)(&dir, &repo_path);
            let (reference, held) = keep_aside(&wt).expect(name);
            wt.remove().unwrap();
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-back");
            (row.since)(&dir);
            let tip = run_git(&repo_path, &["rev-parse", BRANCH]).unwrap();
            let commit = match row.gone {
                true => "0123456789012345678901234567890123456789".to_string(),
                false => held,
            };
            let back = wt.bring_back(&Kept { reference, commit }).unwrap();
            assert_eq!(back, !row.gone, "{name}: whether the tree holds it");
            let now = run_git(&repo_path, &["rev-parse", BRANCH]).unwrap();
            assert_eq!(now, tip, "{name}: the branch does not move");
            for (file, holds) in ["a.txt", "b.txt"].into_iter().zip(row.holds) {
                let text = std::fs::read_to_string(std::path::Path::new(&dir).join(file)).ok();
                // A conflict's last line names the side it came from, by a commit no row knows.
                let text = text.map(|text| match text.split_once(">>>>>>> ") {
                    Some((conflict, _)) => format!("{conflict}>>>>>>> "),
                    None => text,
                });
                assert_eq!(text.as_deref(), holds, "{name}: {file}");
            }
            let taken = match wt.commit_checkpoint("checkpoint") {
                Ok(commit) if commit.is_empty() => Taken::NothingToCommit,
                Ok(_) => Taken::Committed,
                Err(StepError::Refused(_)) => Taken::Refused,
                Err(e) => panic!("{name}: {e:?}"),
            };
            assert_eq!(taken, row.taken, "{name}: what the checkpoint makes of it");
            wt.remove().unwrap();
        }
    }

    /// A MERGE KEPT ASIDE IS STILL A CONFLICT: a tree kept while its merge of the run branch stood
    /// conflicted leaves the unit's branch without that merge, so the tree recreated from the
    /// branch meets the same conflict when it merges again, and both marker checks still refuse
    /// it: the commit guard while the conflict stands, the merge finalize once the marker text is
    /// staged as a resolution.
    #[test]
    fn a_merge_kept_aside_is_still_a_conflict_when_its_tree_is_recreated() {
        let (_repo, repo_path, root) = scratch_repo(true);
        let (dir, wt) = unit_wt(&repo_path, &root, "unit-merge");
        std::fs::write(std::path::Path::new(&dir).join("unit.txt"), "unit\n").unwrap();
        wt.commit("unit work").unwrap();
        std::fs::write(std::path::Path::new(&repo_path).join("unit.txt"), "run\n").unwrap();
        run_git(&repo_path, &["add", "unit.txt"]).unwrap();
        run_git(&repo_path, &["commit", "-qm", "run side"]).unwrap();
        let conflict = |wt: &Worktree, what: &str| match wt.merge_into_worktree("checkpoint") {
            Ok(MergeOutcome::Conflict(paths)) => assert_eq!(paths, ["unit.txt"], "{what}"),
            Ok(MergeOutcome::Ready(commit)) => panic!("{what}: the merge is ready at {commit:?}"),
            Err(e) => panic!("{what}: {e:?}"),
        };
        conflict(&wt, "the first merge conflicts");
        keep_aside(&wt).expect("the conflicted tree is kept");
        wt.remove().unwrap();

        let (dir, wt) = unit_wt(&repo_path, &root, "unit-merge");
        conflict(
            &wt,
            "the tree recreated from the branch meets the same conflict",
        );
        assert!(
            matches!(
                wt.commit_checkpoint("checkpoint"),
                Err(StepError::Refused(_))
            ),
            "the commit guard refuses the conflicted tree"
        );
        run_git(&dir, &["add", "unit.txt"]).unwrap();
        conflict(
            &wt,
            "the finalize refuses marker text staged as a resolution",
        );
        wt.remove().unwrap();
    }

    /// A tree the create-misread table plants: the tree's dir and its registration (admin)
    /// directory.
    struct Plant {
        dir: std::path::PathBuf,
        admin: std::path::PathBuf,
    }

    /// Take every access to `path` away (mode 000), returning it for [`full_access`].
    #[cfg(unix)]
    fn unreadable(path: &std::path::Path) -> Option<std::path::PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        Some(path.to_path_buf())
    }

    /// Give `path` back its owner's full access, after a row took it away.
    fn full_access(path: &std::path::Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        #[cfg(not(unix))]
        let _ = path;
    }

    /// CREATE NEVER CLEARS OR ADOPTS A TREE IT CANNOT READ AS UNREGISTERED: a tree holding
    /// uncommitted work at the unit's dir whose registration git marks unusable, or that git or the
    /// filesystem cannot read, makes `create` fail, and the tree, its work and its registration
    /// stay as they were. Every row's violations are gathered, so a red run names
    /// each row that fails.
    #[test]
    fn create_leaves_a_tree_it_cannot_read_as_unregistered_as_it_stands() {
        const BRANCH: &str = "rigger/u/unit-misread";
        // Each row: what the tree's state is, whether the unit's branch exists, whether the
        // tree is added on that branch (else detached at HEAD), and what puts the tree in its
        // state, returning any path it made unreadable.
        type Row = (
            &'static str,
            bool,
            bool,
            fn(&Plant) -> Option<std::path::PathBuf>,
        );
        let rows: &[Row] = &[
            #[cfg(unix)]
            (
                "a registration marker the heal cannot read (a link to itself)",
                true,
                false,
                |p| {
                    let commondir = p.admin.join("commondir");
                    std::fs::remove_file(&commondir).unwrap();
                    std::os::unix::fs::symlink("commondir", &commondir).unwrap();
                    backdate(&p.admin, 120);
                    None
                },
            ),
            // git leaves an entry it cannot read out of its list, saying nothing.
            #[cfg(unix)]
            (
                "a registration no one can read, old enough to heal",
                true,
                false,
                |p| {
                    backdate(&p.admin, 120);
                    unreadable(&p.admin)
                },
            ),
            #[cfg(unix)]
            (
                "a registrations directory no one can read",
                true,
                false,
                |p| unreadable(p.admin.parent().unwrap()),
            ),
            (
                "a registration git marks prunable, the tree still there",
                true,
                false,
                |p| {
                    std::fs::remove_file(p.dir.join(".git")).unwrap();
                    None
                },
            ),
            #[cfg(unix)]
            (
                "a registration whose path cannot be resolved (a link to itself on the way)",
                true,
                false,
                |p| {
                    let place = p.dir.parent().unwrap();
                    std::os::unix::fs::symlink("loop", place.join("loop")).unwrap();
                    let respelled = place.join("loop").join("..").join("wt").join(".git");
                    std::fs::write(p.admin.join("gitdir"), format!("{}\n", respelled.display()))
                        .unwrap();
                    std::fs::remove_file(p.dir.join(".git")).unwrap();
                    None
                },
            ),
            // git locks the entry before it writes anything else, so an add cut off keeps the
            // lock, with HEAD a placeholder until the checkout.
            (
                "an add git has not finished, detached at its placeholder HEAD",
                true,
                false,
                |p| {
                    std::fs::write(p.admin.join("locked"), "initializing").unwrap();
                    std::fs::write(p.admin.join("HEAD"), format!("{}\n", "0".repeat(40))).unwrap();
                    None
                },
            ),
            (
                "an add git has not finished, on the unit's branch",
                true,
                true,
                |p| {
                    std::fs::write(p.admin.join("locked"), "initializing").unwrap();
                    None
                },
            ),
            // With the branch gone, a tree registered at the path is no leftover of it.
            (
                "a registered tree, its unit's branch gone",
                false,
                false,
                |_| None,
            ),
        ];
        let mut violations = Vec::new();
        for (state, branch_present, on_branch, put) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap();
            let place = tempfile::tempdir().unwrap();
            let dir = place.path().join("wt");
            let dir_s = dir.to_str().unwrap();
            if *branch_present {
                run_git(repo_path, &["branch", BRANCH]).unwrap();
            }
            let at: &[&str] = if *on_branch {
                &[BRANCH]
            } else {
                &["--detach", "HEAD"]
            };
            run_git(
                repo_path,
                &[&["worktree", "add", "-q", dir_s][..], at].concat(),
            )
            .unwrap();
            std::fs::write(dir.join("work.txt"), "work\n").unwrap();
            let plant = Plant {
                dir: dir.clone(),
                admin: repo.path().join(".git").join("worktrees").join("wt"),
            };
            let denied = put(&plant);
            let created = Worktree::create(repo_path, dir_s, BRANCH, "");
            if let Some(path) = denied {
                full_access(&path);
            }
            if created.is_ok() {
                violations.push(format!("{state}: create returned a worktree"));
            }
            if std::fs::read_to_string(dir.join("work.txt"))
                .ok()
                .as_deref()
                != Some("work\n")
            {
                violations.push(format!("{state}: the tree's uncommitted work is gone"));
            }
            if !plant.admin.is_dir() {
                violations.push(format!("{state}: the tree's registration is gone"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// Where a worktree git lists at a path no one can resolve sits, beside a unit's create.
    #[derive(Clone, Copy, Debug)]
    enum Unresolvable {
        /// Outside the work root on another branch, the unit's own tree registered at its path.
        Unrelated,
        /// Outside the work root on another branch, a leftover holding work at the unit's path.
        UnrelatedBesideALeftover,
        /// Outside the work root on the unit's branch, a leftover holding work at the unit's path.
        OnTheUnitsBranch,
        /// Under the work root on another branch, the unit's own tree registered at its path.
        UnderTheRoot,
        /// Under the work root on another branch, the unit's own tree registered at its path and
        /// listed by git ahead of it.
        UnderTheRootListedAfter,
    }

    /// A WORKTREE NO ONE CAN RESOLVE HOLDS A CREATE ONLY WHEN IT COULD BE THE UNIT'S: one naming
    /// the unit's branch, or listed under the work root, makes `create` fail naming it; any other
    /// is passed over, so the unit's own registered tree is adopted beside it, but a leftover at
    /// the unit's path is never cleared on it. Which of the two git lists first decides nothing.
    /// The unit's work and every registration stay.
    #[test]
    #[cfg(unix)]
    fn create_is_held_by_a_worktree_no_one_can_resolve_only_when_it_could_be_the_units() {
        const BRANCH: &str = "rigger/u/unit-unresolved";
        let rows = [
            (Unresolvable::Unrelated, true),
            (Unresolvable::UnrelatedBesideALeftover, false),
            (Unresolvable::OnTheUnitsBranch, false),
            (Unresolvable::UnderTheRoot, false),
            (Unresolvable::UnderTheRootListedAfter, false),
        ];
        let mut violations = Vec::new();
        for (row, adopts) in rows {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap();
            let place = tempfile::tempdir().unwrap();
            let place = place.path().canonicalize().unwrap();
            let root = place.join("r");
            std::fs::create_dir_all(&root).unwrap();
            let root_s = root.to_str().unwrap();
            let dir = root.join(format!("{UNIT_WORKTREE_PREFIX}unit-unresolved"));
            let dir_s = dir.to_str().unwrap();
            // git lists linked worktrees sorted by path: each sealed tree's path sorts before the
            // unit's, so git lists it first, but the last row's, which sorts after it.
            let (sealed, its_branch) = match row {
                Unresolvable::Unrelated | Unresolvable::UnrelatedBesideALeftover => {
                    (place.join("a"), "other")
                }
                Unresolvable::OnTheUnitsBranch => (place.join("a"), BRANCH),
                Unresolvable::UnderTheRoot => (root.join("a"), "other"),
                Unresolvable::UnderTheRootListedAfter => (root.join("z"), "other"),
            };
            match row {
                Unresolvable::Unrelated
                | Unresolvable::UnderTheRoot
                | Unresolvable::UnderTheRootListedAfter => {
                    Worktree::create(repo_path, dir_s, BRANCH, root_s).unwrap();
                }
                Unresolvable::UnrelatedBesideALeftover => {
                    run_git(repo_path, &["branch", "-q", BRANCH]).unwrap();
                    std::fs::create_dir_all(&dir).unwrap();
                }
                Unresolvable::OnTheUnitsBranch => std::fs::create_dir_all(&dir).unwrap(),
            }
            std::fs::write(dir.join("work.txt"), "work\n").unwrap();
            let at = sealed.join("wt");
            run_git(
                repo_path,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    its_branch,
                    at.to_str().unwrap(),
                ],
            )
            .unwrap();
            let admin = repo.path().join(".git").join("worktrees").join("wt");
            let denied = unreadable(&sealed);

            let created = Worktree::create(repo_path, dir_s, BRANCH, root_s);
            if let Some(path) = denied {
                full_access(&path);
            }

            match (&created, adopts) {
                (Ok(wt), true) if wt.dir == dir_s => {}
                (Ok(wt), _) => {
                    violations.push(format!("{row:?}: create returned the tree at {}", wt.dir))
                }
                (Err(e), true) => violations.push(format!("{row:?}: create failed: {}", e.0)),
                (Err(e), false) if !e.0.contains(at.to_str().unwrap()) => violations.push(format!(
                    "{row:?}: the error does not name {}: {}",
                    at.display(),
                    e.0
                )),
                (Err(_), false) => {}
            }
            if std::fs::read_to_string(dir.join("work.txt"))
                .ok()
                .as_deref()
                != Some("work\n")
            {
                violations.push(format!("{row:?}: the work at the unit's path is gone"));
            }
            if !admin.is_dir() {
                violations.push(format!("{row:?}: the sealed tree's registration is gone"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A TREE IS READY FOR THE CHECKPOINT ONLY WITH NOTHING LEFT UNFINISHED AND NOTHING THE COMMIT
    /// REFUSES: an unfinished merge, cherry-pick (an empty one git stopped on included), revert or
    /// rebase is a refusal, as is conflict-marker text the commit would carry; a clean tree, and
    /// one with uncommitted work the checkpoint sweeps, is none. Each refusal names the tree, and
    /// the read leaves the index's bytes as they were, even over a tracked file whose stat git
    /// would refresh in the index.
    #[test]
    fn a_tree_is_ready_for_the_checkpoint_only_with_nothing_unfinished_and_nothing_refused() {
        const BRANCH: &str = "rigger/u/unit-stop";
        // A git step that may end in the failure that stops its operation, which is the point.
        fn step(dir: &str, args: &[&str]) {
            let _ = run_git_with_status(dir, args);
        }
        fn write(dir: &str, file: &str, text: &str) {
            std::fs::write(std::path::Path::new(dir).join(file), text).unwrap();
        }
        // Each row: what leaves the unit's tree in its state, and the start of every refusal
        // expected, in order.
        type Row = (&'static str, fn(&str), &'static [&'static str]);
        let cases: [Row; 8] = [
            ("clean", |_| {}, &[]),
            (
                "a tracked file touched, its text unchanged",
                |dir| backdate(&std::path::Path::new(dir).join("unit.txt"), 3600),
                &[],
            ),
            (
                "uncommitted work",
                |dir| {
                    write(dir, "unit.txt", "edited\n");
                    write(dir, "new.txt", "new\n");
                },
                &[],
            ),
            (
                "conflict markers",
                |dir| {
                    write(
                        dir,
                        "unit.txt",
                        "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
                    )
                },
                &["refusing to commit in "],
            ),
            (
                "merge",
                |dir| step(dir, &["merge", "-q", "--no-ff", "--no-commit", "side"]),
                &["a merge is in progress in "],
            ),
            (
                "empty cherry-pick",
                |dir| step(dir, &["cherry-pick", "empty"]),
                &["a cherry-pick is in progress in "],
            ),
            (
                "revert",
                |dir| {
                    write(dir, "unit.txt", "second\n");
                    step(dir, &["commit", "-qam", "second"]);
                    step(dir, &["revert", "--no-edit", "HEAD~1"]);
                },
                &["a revert is in progress in "],
            ),
            (
                "rebase",
                |dir| step(dir, &["rebase", "-x", "false", "HEAD~1"]),
                &["a rebase is in progress in ", "refusing to commit in "],
            ),
        ];
        for (row, leave, expected) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            for args in [
                &["checkout", "-q", "-b", "side"][..],
                &["commit", "-q", "--allow-empty", "-m", "side"],
                &["checkout", "-q", "-b", "empty"],
                &["commit", "-q", "--allow-empty", "-m", "empty"],
                &["checkout", "-q", "rigger-run"],
            ] {
                run_git(&repo_path, args).unwrap();
            }
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-stop");
            write(&dir, "unit.txt", "committed\n");
            wt.commit("unit work").unwrap();
            leave(&dir);
            let index = git(&dir, &["rev-parse", "--git-path", "index"]).unwrap();
            let index = std::path::Path::new(&dir).join(index.trim());
            let before = std::fs::read(&index).unwrap();

            let refusals = checkpoint_refusals(&dir, BRANCH).unwrap();
            assert_eq!(refusals.len(), expected.len(), "{row}: {refusals:?}");
            for (refusal, start) in refusals.iter().zip(expected) {
                assert!(refusal.starts_with(start), "{row}: {refusal}");
                assert!(
                    refusal.contains(&dir),
                    "{row}: the refusal names the tree: {refusal}"
                );
            }
            assert_eq!(
                std::fs::read(&index).unwrap(),
                before,
                "{row}: the read leaves the index as it was"
            );
        }
    }

    /// A PRODUCER'S TREE IS READY ONLY WITH NO WORK OF ITS OUTPUT OUTSIDE A COMMIT, by the scope
    /// the plan landing takes: work under its output no commit records is one refusal naming its
    /// paths and saying to commit it; work outside it - a changed tracked file, a staged or
    /// untracked one - never lands, so alone it is no refusal, and beside work in the output a
    /// second line names its paths and says it never lands, stays out of the commit and may be
    /// taken out of the tree. A clean tree, one whose work is committed and one holding only a
    /// file git ignores are none. A nested output (`docs/specs/`) under a parent git tracks
    /// nothing in is read by its own scope, never by the parent git's status names alone: a plan
    /// in it is work in the output, named by the output, and work beside it in that parent is
    /// work outside it, named by its own path or its first directory beside the output, never by
    /// the parent that holds the output too, which a session told to take it out of the tree
    /// would take its plan out with. The read leaves the index's bytes as they were.
    #[test]
    fn a_producers_tree_is_ready_only_with_no_output_work_outside_a_commit() {
        fn write(dir: &str, file: &str, text: &str) {
            let path = std::path::Path::new(dir).join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        // Each row: the stage's output, what leaves the producer's tree in its state, then the
        // uncommitted paths in that output and outside it the refusals name.
        type Row = (
            &'static str,
            &'static str,
            fn(&str),
            &'static [&'static str],
            &'static [&'static str],
        );
        let cases: [Row; 11] = [
            ("clean", "specs/", |_| {}, &[], &[]),
            (
                "committed work",
                "specs/",
                |dir| {
                    write(dir, "specs/plan.md", "planned\n");
                    run_git(dir, &["add", "specs/plan.md"]).unwrap();
                    run_git(dir, &["commit", "-qm", "plan"]).unwrap();
                },
                &[],
                &[],
            ),
            (
                "an ignored file",
                "specs/",
                |dir| write(dir, "scratch.log", "noise\n"),
                &[],
                &[],
            ),
            (
                "a staged plan",
                "specs/",
                |dir| {
                    write(dir, "specs/plan.md", "planned\n");
                    run_git(dir, &["add", "specs/plan.md"]).unwrap();
                },
                &["specs/plan.md"],
                &[],
            ),
            (
                "an untracked plan",
                "specs/",
                |dir| write(dir, "specs/plan.md", "planned\n"),
                &["specs/"],
                &[],
            ),
            (
                "a changed file outside the output",
                "specs/",
                |dir| write(dir, "unit.txt", "edited\n"),
                &[],
                &["unit.txt"],
            ),
            (
                "a staged file outside the output",
                "specs/",
                |dir| {
                    write(dir, "spec.md", "planned\n");
                    run_git(dir, &["add", "spec.md"]).unwrap();
                },
                &[],
                &["spec.md"],
            ),
            (
                "a plan beside leftovers",
                "specs/",
                |dir| {
                    write(dir, "specs/plan.md", "planned\n");
                    write(dir, "unit.txt", "edited\n");
                    write(dir, "notes.txt", "scratch\n");
                },
                &["specs/"],
                &["notes.txt", "unit.txt"],
            ),
            (
                "a plan in a nested output whose parent is wholly untracked",
                "docs/specs/",
                |dir| write(dir, "docs/specs/plan.md", "planned\n"),
                &["docs/specs/"],
                &[],
            ),
            (
                "work beside a nested output in its wholly untracked parent",
                "docs/specs/",
                |dir| write(dir, "docs/scratch.md", "scratch\n"),
                &[],
                &["docs/scratch.md"],
            ),
            (
                "a plan beside work in a nested output's wholly untracked parent",
                "docs/specs/",
                |dir| {
                    write(dir, "docs/specs/plan.md", "planned\n");
                    write(dir, "docs/scratch.md", "scratch\n");
                    write(dir, "docs/notes/deep/note.md", "noted\n");
                },
                &["docs/specs/"],
                &["docs/notes/", "docs/scratch.md"],
            ),
        ];
        for (row, output, leave, inside, outside) in cases {
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-plan");
            write(&dir, "unit.txt", "committed\n");
            write(&dir, ".gitignore", "*.log\n");
            wt.commit("unit work").unwrap();
            leave(&dir);
            let index = git(&dir, &["rev-parse", "--git-path", "index"]).unwrap();
            let index = std::path::Path::new(&dir).join(index.trim());
            let before = std::fs::read(&index).unwrap();

            let refusals = own_commits_refusals(&dir, output).unwrap();
            let mut expected = Vec::new();
            if !inside.is_empty() {
                expected.push(format!(
                    "{dir} holds work in {output} that no commit records: {} - the conductor lands \
                     only the commits made there, so commit this work for it to reach the run \
                     branch",
                    inside.join(", ")
                ));
                if !outside.is_empty() {
                    expected.push(format!(
                        "{dir} also holds work outside {output} that no commit records: {} - it \
                         never lands, and a commit touching it is refused as outside the stage's \
                         output, so leave it out of the commit; it may be taken out of the tree",
                        outside.join(", ")
                    ));
                }
            }
            assert_eq!(refusals, expected, "{row}");
            assert_eq!(
                std::fs::read(&index).unwrap(),
                before,
                "{row}: the read leaves the index as it was"
            );
        }
    }

    /// The status a producer's hold or failure carries is git's own, its hints off, and at most
    /// [`TREE_STATUS_LINES`] lines with the rest counted.
    #[test]
    fn a_trees_status_is_gits_own_in_at_most_its_lines() {
        for (case, files, cut) in [("a short status", 3, false), ("a long status", 60, true)] {
            let repo = init_repo();
            let dir = repo.path().to_str().unwrap();
            for n in 0..files {
                std::fs::write(repo.path().join(format!("f{n:02}.txt")), "x").unwrap();
            }
            let status = tree_status(dir);
            let lines: Vec<&str> = status.lines().collect();
            assert!(lines[0].starts_with("On branch "), "{case}: {status}");
            assert!(
                !status.contains("(use \""),
                "{case}: no hint names a command: {status}"
            );
            if cut {
                assert_eq!(lines.len(), TREE_STATUS_LINES + 1, "{case}: {status}");
                let last = lines[TREE_STATUS_LINES];
                assert!(
                    last.starts_with('(') && last.ends_with(" more lines)"),
                    "{case}: {status}"
                );
            } else {
                for n in 0..files {
                    assert!(status.contains(&format!("f{n:02}.txt")), "{case}: {status}");
                }
            }
        }
    }

    /// THE CHECKS READ A TREE THE SAME WHATEVER ITS USER'S GIT CONFIGURATION SAYS: under each
    /// setting below, an untracked file is uncommitted work naming its directory and makes the
    /// tree dirty, a conflict is refused in a commit, and a detached HEAD is named in git's own
    /// first line of a long status, which carries no colour codes.
    #[test]
    fn the_checks_read_a_tree_the_same_under_any_git_configuration() {
        const BRANCH: &str = "rigger/u/unit-config";
        const ESCAPE: char = '\u{1b}';
        let settings = [
            ("status.showUntrackedFiles", "no"),
            ("status.showUntrackedFiles", "all"),
            ("status.short", "true"),
            ("color.ui", "always"),
            ("color.status", "always"),
            ("color.grep", "always"),
            ("grep.lineNumber", "true"),
            ("grep.column", "true"),
            ("grep.patternType", "perl"),
        ];
        let mut violations = Vec::new();
        for (key, value) in settings {
            let row = format!("{key}={value}");
            let (_repo, repo_path, root) = scratch_repo(true);
            let (dir, wt) = unit_wt(&repo_path, &root, "unit-config");
            std::fs::write(std::path::Path::new(&dir).join("unit.txt"), "committed\n").unwrap();
            wt.commit("unit work").unwrap();
            run_git(&repo_path, &["config", key, value]).unwrap();

            std::fs::create_dir_all(std::path::Path::new(&dir).join("specs")).unwrap();
            std::fs::write(
                std::path::Path::new(&dir).join("specs/plan.md"),
                "planned\n",
            )
            .unwrap();
            let uncommitted = uncommitted_paths(&dir).unwrap();
            if uncommitted != ["specs/"] {
                violations.push(format!("{row}: the uncommitted paths read {uncommitted:?}"));
            }
            if !path_is_dirty(&dir).unwrap() {
                violations.push(format!(
                    "{row}: a tree holding an untracked file reads clean"
                ));
            }

            std::fs::write(
                std::path::Path::new(&dir).join("unit.txt"),
                "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
            )
            .unwrap();
            if commit_refusal(&dir, BRANCH).unwrap().is_none() {
                violations.push(format!("{row}: a commit of a conflict is not refused"));
            }

            run_git(&dir, &["checkout", "-q", "--detach"]).unwrap();
            match head_off_branch(&dir, BRANCH).unwrap() {
                Some(on) if on.starts_with("HEAD detached at ") => {}
                on => violations.push(format!("{row}: a detached HEAD is read as {on:?}")),
            }
            let status = tree_status(&dir);
            if !status.starts_with("HEAD detached at ") || status.contains(ESCAPE) {
                violations.push(format!("{row}: the tree's status reads {status:?}"));
            }
        }
        assert!(violations.is_empty(), "{}", violations.join("\n"));
    }

    /// A READ DECIDING THE CLEAR THAT GOES UNANSWERED CLEARS NOTHING: when git cannot say whether
    /// the unit's branch exists (no repository path, a path that is not there, a configuration git
    /// refuses), or which worktrees are registered (a registration list git refuses), or the
    /// filesystem cannot say whether the branch's registered worktree is there, `create`
    /// fails with that read's error and leaves what sits at the unit's path as it was - a plain
    /// directory, or a registered worktree of the branch, each holding an uncommitted file - and
    /// every registration as it was.
    #[test]
    #[cfg(unix)]
    fn create_clears_nothing_when_a_read_deciding_the_clear_goes_unanswered() {
        use std::os::unix::fs::PermissionsExt;
        #[derive(Debug, Clone, Copy)]
        enum Unanswered {
            NoRepositoryPath,
            PathNotThere,
            RefusedConfiguration,
            /// The branch read answers that the branch exists, and the read of where it is
            /// registered fails: another worktree's admin entry holds a `locked` directory, which
            /// `git worktree list` refuses.
            Registration,
            /// The branch is checked out in a worktree elsewhere whose parent directory denies
            /// every access, so whether that worktree is there cannot be read.
            RegisteredDir,
        }
        // Each row: which read goes unanswered and why, and whether the unit's path holds a
        // registered worktree of the branch (else a plain directory).
        let cases = [
            (Unanswered::NoRepositoryPath, false),
            (Unanswered::NoRepositoryPath, true),
            (Unanswered::PathNotThere, false),
            (Unanswered::PathNotThere, true),
            (Unanswered::RefusedConfiguration, false),
            (Unanswered::RefusedConfiguration, true),
            (Unanswered::Registration, false),
            (Unanswered::RegisteredDir, false),
        ];
        for (why, registered) in cases {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let root = scratch_root(&repo_path, "", None);
            let branch = "rigger/u/unit-unanswered";
            let dir = format!("{root}/rigger-wt-unit-unanswered");
            if registered {
                Worktree::create(&repo_path, &dir, branch, "").unwrap();
            } else {
                std::fs::create_dir_all(&dir).unwrap();
            }
            let work = std::path::Path::new(&dir).join("work.txt");
            std::fs::write(&work, "uncommitted\n").unwrap();
            let config = repo.path().join(".git").join("config");
            let kept_config = std::fs::read(&config).unwrap();
            let elsewhere = tempfile::tempdir().unwrap();
            let sealed = elsewhere.path().join("sealed");
            let mut named = branch.to_string();
            let asked = match why {
                Unanswered::NoRepositoryPath => String::new(),
                Unanswered::PathNotThere => format!("{repo_path}/not-there"),
                Unanswered::RefusedConfiguration => {
                    std::fs::write(&config, [kept_config.as_slice(), b"[broken\n"].concat())
                        .unwrap();
                    repo_path.clone()
                }
                Unanswered::Registration => {
                    run_git(&repo_path, &["branch", branch]).unwrap();
                    let other = format!("{root}/rigger-wt-other");
                    run_git(
                        &repo_path,
                        &["worktree", "add", "-q", "-b", "other", &other],
                    )
                    .unwrap();
                    let admin = repo.path().join(".git/worktrees/rigger-wt-other");
                    std::fs::create_dir(admin.join("locked")).unwrap();
                    // The first read the refused list leaves unanswered is whether a worktree
                    // is registered at the unit's path.
                    named = dir.clone();
                    repo_path.clone()
                }
                Unanswered::RegisteredDir => {
                    let held = sealed.join("held");
                    let held = held.to_str().unwrap();
                    run_git(&repo_path, &["worktree", "add", "-q", "-b", branch, held]).unwrap();
                    named = held.to_string();
                    std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o000))
                        .unwrap();
                    repo_path.clone()
                }
            };
            let registrations = || {
                std::fs::read_dir(repo.path().join(".git").join("worktrees"))
                    .map(|entries| {
                        entries
                            .flatten()
                            .map(|entry| entry.file_name())
                            .collect::<std::collections::BTreeSet<_>>()
                    })
                    .unwrap_or_default()
            };
            let registered_before = registrations();

            let made = Worktree::create(&asked, &dir, branch, &root);
            std::fs::write(&config, &kept_config).unwrap();
            if sealed.exists() {
                std::fs::set_permissions(&sealed, std::fs::Permissions::from_mode(0o755)).unwrap();
            }

            let Err(err) = made else {
                panic!("{why:?}, registered {registered}: create must fail on an unanswered read");
            };
            assert!(
                err.0.contains(&named),
                "{why:?}, registered {registered}: the error names what could not be read: {}",
                err.0
            );
            assert_eq!(
                registrations(),
                registered_before,
                "{why:?}, registered {registered}: every registration survives"
            );
            assert_eq!(
                std::fs::read_to_string(&work).ok().as_deref(),
                Some("uncommitted\n"),
                "{why:?}, registered {registered}: the file at the unit's path survives"
            );
            if registered {
                assert!(
                    worktree_on_branch(&dir, branch).unwrap(),
                    "{why:?}: the registered worktree is still checked out on its branch"
                );
            }
        }
    }

    /// AN ANCESTRY READ ANSWERS OR FAILS: [`in_history`] answers yes for a commit the descendant
    /// holds, no for one it does not, and an error - never a no - when git cannot answer, whether a
    /// rev does not resolve or no repository sits at the path.
    #[test]
    fn an_ancestry_read_answers_yes_no_or_fails() {
        #[derive(Debug, Clone, Copy)]
        enum Ask {
            Held,
            NotHeld,
            UnknownRev,
            NoRepository,
        }
        // Each row: what is asked, and the answer (`None` for an error).
        let cases = [
            (Ask::Held, Some(true)),
            (Ask::NotHeld, Some(false)),
            (Ask::UnknownRev, None),
            (Ask::NoRepository, None),
        ];
        for (ask, want) in cases {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let base = head_sha_of(&repo_path);
            run_git(&repo_path, &["commit", "--allow-empty", "-q", "-m", "next"]).unwrap();
            let tip = head_sha_of(&repo_path);
            let (dir, ancestor, descendant) = match ask {
                Ask::Held => (repo_path.clone(), base, tip),
                Ask::NotHeld => (repo_path.clone(), tip, base),
                Ask::UnknownRev => (repo_path.clone(), "0".repeat(40), tip),
                Ask::NoRepository => (format!("{repo_path}/not-there"), base, tip),
            };
            let answer = in_history(&dir, &ancestor, &descendant);
            assert_eq!(answer.as_ref().ok().copied(), want, "{ask:?}: {answer:?}");
        }
    }

    /// A BRANCH NAME READ ANSWERS OR FAILS (spec 165): [`branch_name_is_valid`] answers git's yes
    /// and its no, and an error naming the arguments - never a yes or a no - when git cannot answer.
    #[test]
    fn a_branch_name_read_answers_yes_no_or_fails() {
        let repo = init_repo();
        let there = repo.path().to_str().unwrap().to_string();
        let gone = format!("{there}/not-there");
        let failed = format!(
            "git check-ref-format refs/heads/rigger/item/x failed\n\
             fatal: cannot change to '{gone}': No such file or directory"
        );
        // Each row: the repository, the name, and the answer.
        let rows = [
            (&there, "rigger/item/x", Ok(true)),
            (&there, "rigger/item/a..b", Ok(false)),
            (&there, "rigger/item/x.lock", Ok(false)),
            (&gone, "rigger/item/x", Err(failed)),
        ];
        for (repo, name, want) in rows {
            let answer = branch_name_is_valid(repo, name).map_err(|e| e.0);
            assert_eq!(answer, want, "{name} in {repo}");
        }
    }

    /// Whether this process's effective user is uid 0, who reads a file or a directory whatever
    /// its mode: the owner of a file this process makes is its effective user.
    #[cfg(unix)]
    fn effective_user_is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let made = tempfile::NamedTempFile::new().unwrap();
        made.as_file().metadata().unwrap().uid() == 0
    }

    /// A COMMIT'S FILE AGAINST A TEXT (spec 313): [`holds_text`] answers yes where the file a commit
    /// holds is the text, where the two differ only in whether their lines end in LF or CRLF, and
    /// where git would store that file for the text through the path's clean filter; no for any
    /// other text, a missing last line end included; none where the commit holds no file there;
    /// and an error where git cannot read.
    #[test]
    fn holds_text_reads_two_texts_as_one_where_only_line_ends_or_a_clean_filter_part_them() {
        let repo = init_repo();
        let p = repo.path().to_str().unwrap();
        for (file, text) in [
            (".gitattributes", "stamped.md ident\n"),
            ("lf.md", "one\ntwo\n"),
            ("crlf.md", "one\r\ntwo\r\n"),
            ("stamped.md", "$Id$\n"),
        ] {
            std::fs::write(repo.path().join(file), text).unwrap();
        }
        run_git(p, &["config", "core.autocrlf", "false"]).unwrap();
        run_git(p, &["add", "."]).unwrap();
        run_git(p, &["commit", "-q", "-m", "the texts"]).unwrap();
        let rows = [
            ("lf.md", "one\ntwo\n", Some(true)),
            ("lf.md", "one\r\ntwo\r\n", Some(true)),
            ("crlf.md", "one\ntwo\n", Some(true)),
            ("crlf.md", "one\r\ntwo\r\n", Some(true)),
            ("stamped.md", "$Id: 0123456789 $\n", Some(true)),
            ("lf.md", "$Id: 0123456789 $\n", Some(false)),
            ("lf.md", "one\nthree\n", Some(false)),
            ("lf.md", "one\ntwo", Some(false)),
            ("lf.md", "", Some(false)),
            ("absent.md", "one\ntwo\n", None),
        ];
        for (path, text, expected) in rows {
            assert_eq!(
                holds_text(p, "HEAD", path, text).unwrap(),
                expected,
                "{path} against {text:?}"
            );
        }
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        assert!(
            holds_text(nowhere, "HEAD", "lf.md", "one\n").is_err(),
            "no repository to read is no absent copy"
        );
    }

    /// What a row of [`uncommitted_files_lists_each_path_once_with_its_blob_or_fails`] expects.
    #[derive(Clone, Copy)]
    enum Uncommitted {
        /// Each listed path in git's order, whether it is `untracked`, and its blob: the object
        /// the revision names, which the row's repository commits, or none.
        Lists(&'static [(&'static str, bool, Option<&'static str>)]),
        /// An error, these its words below the line naming the read and the tree.
        Fails(&'static str),
    }

    /// THE UNCOMMITTED FILES OF A TREE (spec 171): [`uncommitted_files`] lists each path git's
    /// status names under the pathspecs once, in git's order, an untracked or ignored one
    /// `untracked`, with the blob id git would store for the file standing there, through
    /// `core.autocrlf`, or none where no file stands. Rename and copy detection is off whatever
    /// `status.renames` says, so a rename lists its source and its destination and a copy its
    /// destination. A read it cannot vouch for is an error naming what failed, never a listing: a
    /// status git refuses, a warning beside git's records, a link, a file git cannot hash, a path
    /// that is not UTF-8.
    #[test]
    fn uncommitted_files_lists_each_path_once_with_its_blob_or_fails() {
        use Uncommitted::{Fails, Lists};
        const UNDER_D: &[&str] = &[":(glob)d/*.md"];
        // Each row: its name, what it does to the seeded tree, answering a path it took all
        // access to away from, the pathspecs it reads, and what the read answers.
        type Row = (
            &'static str,
            fn(&std::path::Path) -> Option<std::path::PathBuf>,
            &'static [&'static str],
            Uncommitted,
        );
        let rows: &[Row] = &[
            ("a clean tree", |_| None, UNDER_D, Lists(&[])),
            (
                "a modified, a staged, an untracked and an ignored file",
                |root| {
                    std::fs::write(root.join("d/a.md"), "one edited\n").unwrap();
                    std::fs::write(root.join("d/b.md"), "two staged\n").unwrap();
                    run_git(root.to_str().unwrap(), &["add", "d/b.md"]).unwrap();
                    std::fs::write(root.join("d/new.md"), "new\n").unwrap();
                    std::fs::write(root.join("d/ignored.md"), "ignored\n").unwrap();
                    std::fs::write(root.join(".git/info/exclude"), "d/ignored.md\n").unwrap();
                    None
                },
                UNDER_D,
                Lists(&[
                    ("d/a.md", false, Some("HEAD:twin/edited.md")),
                    ("d/b.md", false, Some("HEAD:twin/staged.md")),
                    ("d/new.md", true, Some("HEAD:twin/new.md")),
                    ("d/ignored.md", true, Some("HEAD:twin/ignored.md")),
                ]),
            ),
            (
                "a file in an ignored directory, listed by its own path",
                |root| {
                    std::fs::create_dir(root.join("kept")).unwrap();
                    std::fs::write(root.join("kept/x.md"), "ignored\n").unwrap();
                    std::fs::write(root.join(".git/info/exclude"), "kept\n").unwrap();
                    None
                },
                &[":(glob)kept/*.md"],
                Lists(&[("kept/x.md", true, Some("HEAD:twin/ignored.md"))]),
            ),
            (
                "a deleted tracked file, the one path listed",
                |root| {
                    std::fs::remove_file(root.join("d/gone.md")).unwrap();
                    None
                },
                UNDER_D,
                Lists(&[("d/gone.md", false, None)]),
            ),
            (
                "a staged git mv",
                |root| {
                    run_git(root.to_str().unwrap(), &["mv", "d/c.md", "d/moved.md"]).unwrap();
                    None
                },
                UNDER_D,
                Lists(&[
                    ("d/c.md", false, None),
                    ("d/moved.md", false, Some("HEAD:d/c.md")),
                ]),
            ),
            (
                "a staged copy of an unchanged file under status.renames=copies",
                |root| {
                    let dir = root.to_str().unwrap();
                    run_git(dir, &["config", "status.renames", "copies"]).unwrap();
                    std::fs::copy(root.join("d/a.md"), root.join("d/copy.md")).unwrap();
                    run_git(dir, &["add", "d/copy.md"]).unwrap();
                    None
                },
                UNDER_D,
                Lists(&[("d/copy.md", false, Some("HEAD:d/a.md"))]),
            ),
            // The one state git's status reports a copy in: its source is staged modified too.
            (
                "a staged copy of a file staged modified under status.renames=copies",
                |root| {
                    let dir = root.to_str().unwrap();
                    run_git(dir, &["config", "status.renames", "copies"]).unwrap();
                    std::fs::copy(root.join("d/a.md"), root.join("d/copy.md")).unwrap();
                    std::fs::write(root.join("d/a.md"), "one edited\n").unwrap();
                    run_git(dir, &["add", "d/a.md", "d/copy.md"]).unwrap();
                    None
                },
                UNDER_D,
                Lists(&[
                    ("d/a.md", false, Some("HEAD:twin/edited.md")),
                    ("d/copy.md", false, Some("HEAD:d/a.md")),
                ]),
            ),
            (
                "an edited file outside the pathspecs, and one a directory below them",
                |root| {
                    std::fs::write(root.join("out.md"), "out edited\n").unwrap();
                    std::fs::create_dir(root.join("d/sub")).unwrap();
                    std::fs::write(root.join("d/sub/x.md"), "new\n").unwrap();
                    None
                },
                UNDER_D,
                Lists(&[]),
            ),
            // git's status gives the path two records, `D ` and `??`.
            (
                "a file removed from the index and still in the tree",
                |root| {
                    run_git(root.to_str().unwrap(), &["rm", "-q", "--cached", "d/a.md"]).unwrap();
                    None
                },
                UNDER_D,
                Lists(&[("d/a.md", false, Some("HEAD:d/a.md"))]),
            ),
            (
                "a tracked file whose directory became a file",
                |root| {
                    std::fs::remove_dir_all(root.join("e")).unwrap();
                    std::fs::write(root.join("e"), "no directory\n").unwrap();
                    None
                },
                &["e/only.md"],
                Lists(&[("e/only.md", false, None)]),
            ),
            (
                "an untracked CRLF file under core.autocrlf=true",
                |root| {
                    run_git(root.to_str().unwrap(), &["config", "core.autocrlf", "true"]).unwrap();
                    std::fs::write(root.join("d/crlf.md"), "lf one\r\nlf two\r\n").unwrap();
                    None
                },
                UNDER_D,
                Lists(&[("d/crlf.md", true, Some("HEAD:twin/lf.md"))]),
            ),
            (
                "one glob over an absent directory alone",
                |_| None,
                &[":(glob)d/absent/*.md"],
                Fails("warning: could not open directory 'd/absent/': No such file or directory"),
            ),
            (
                "a pathspec git refuses, so its status answers nothing",
                |_| None,
                &[":(nosuch)d"],
                Fails(
                    "git --no-optional-locks status --porcelain -z --untracked-files=normal \
                     --untracked-files=all --ignored=traditional --no-renames -- :(nosuch)d failed\n\
                     fatal: Invalid pathspec magic 'nosuch' in ':(nosuch)d'",
                ),
            ),
            #[cfg(unix)]
            (
                "an untracked link to a file",
                |root| {
                    std::os::unix::fs::symlink("../notes.txt", root.join("d/link.md")).unwrap();
                    None
                },
                UNDER_D,
                Fails("d/link.md is a symbolic link"),
            ),
            #[cfg(unix)]
            (
                "an untracked dangling link",
                |root| {
                    std::os::unix::fs::symlink("nowhere", root.join("d/dangling.md")).unwrap();
                    None
                },
                UNDER_D,
                Fails("d/dangling.md is a symbolic link"),
            ),
            // Linux alone holds any bytes in a file name.
            #[cfg(target_os = "linux")]
            (
                "an untracked file whose name is not UTF-8",
                |root| {
                    use std::os::unix::ffi::OsStrExt;
                    let name = std::ffi::OsStr::from_bytes(b"\xff.md");
                    std::fs::write(root.join("d").join(name), "new\n").unwrap();
                    None
                },
                UNDER_D,
                Fails("git lists the path d/\u{fffd}.md, which is not UTF-8"),
            ),
        ];
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut rows = rows.to_vec();
        // uid 0 reads through a mode that grants nothing, so neither read fails for it.
        #[cfg(unix)]
        if !effective_user_is_root() {
            let denied: [Row; 2] = [
                (
                    "an unreadable directory under a pathspec",
                    |root| unreadable(&root.join("sealed")),
                    &[":(glob)sealed/*.md"],
                    Fails("warning: could not open directory 'sealed/': Permission denied"),
                ),
                (
                    "a modified tracked file with mode 000",
                    |root| {
                        std::fs::write(root.join("d/a.md"), "one edited\n").unwrap();
                        unreadable(&root.join("d/a.md"))
                    },
                    UNDER_D,
                    Fails(
                        "git hash-object -- d/a.md failed\n\
                         fatal: could not open 'd/a.md' for reading: Permission denied",
                    ),
                ),
            ];
            rows.extend(denied);
        }
        for (row, plant, pathspecs, want) in rows {
            let repo = init_repo();
            let root = repo.path();
            let dir = root.to_str().unwrap();
            for (file, text) in [
                ("d/a.md", "one\n"),
                ("d/b.md", "two\n"),
                ("d/c.md", "three\n"),
                ("d/gone.md", "gone\n"),
                ("d/kept.md", "kept\n"),
                ("e/only.md", "only\n"),
                ("twin/edited.md", "one edited\n"),
                ("twin/staged.md", "two staged\n"),
                ("twin/new.md", "new\n"),
                ("twin/ignored.md", "ignored\n"),
                ("twin/lf.md", "lf one\nlf two\n"),
                ("out.md", "out\n"),
                ("notes.txt", "notes\n"),
            ] {
                std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
                std::fs::write(root.join(file), text).unwrap();
            }
            git_commit_all(root, "seed");
            // Left untracked: git lists nothing of a directory it cannot open.
            std::fs::create_dir(root.join("sealed")).unwrap();
            std::fs::write(root.join("sealed/x.md"), "new\n").unwrap();
            let sealed = plant(root);

            let listed = uncommitted_files(dir, pathspecs);
            if let Some(sealed) = sealed {
                full_access(&sealed);
            }

            let listed = listed
                .map(|files| {
                    let fields = |file: UncommittedFile| (file.path, file.untracked, file.blob);
                    files.into_iter().map(fields).collect::<Vec<_>>()
                })
                .map_err(|e| e.0);
            let want = match want {
                Lists(files) => Ok(files
                    .iter()
                    .map(|(path, untracked, blob)| {
                        let id = |rev| git(dir, &["rev-parse", rev]).unwrap().trim().to_string();
                        (path.to_string(), *untracked, blob.map(id))
                    })
                    .collect()),
                Fails(what) => Err(format!(
                    "reading the uncommitted files of {dir} failed\n{what}"
                )),
            };
            assert_eq!(listed, want, "{row}");
        }
    }

    /// A LINK AT A WORKTREE'S PATH IS REMOVED AS A LINK: making or discarding a worktree at a path
    /// a symlink occupies decides by the path's own metadata, never by following the link. A
    /// dangling link is cleared like any leftover; a link to a directory or to another registered
    /// worktree is removed as a link, and its target, the file the target holds and the target's
    /// registration all survive.
    #[test]
    #[cfg(unix)]
    fn a_link_at_a_worktree_path_is_removed_as_a_link() {
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Link {
            Dangling,
            ToDirectory,
            ToWorktree,
        }
        #[derive(Debug, Clone, Copy, PartialEq)]
        enum Step {
            CreateOnNewBranch,
            CreateOnBranch,
            Discard,
        }
        let links = [Link::Dangling, Link::ToDirectory, Link::ToWorktree];
        let steps = [Step::CreateOnNewBranch, Step::CreateOnBranch, Step::Discard];
        for (link, step) in links.into_iter().flat_map(|l| steps.map(|s| (l, s))) {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let root = scratch_root(&repo_path, "", None);
            std::fs::create_dir_all(&root).unwrap();
            let branch = "rigger/u/unit-linked";
            let dir = format!("{root}/rigger-wt-unit-linked");
            let elsewhere = tempfile::tempdir().unwrap();
            let target = elsewhere.path().join("target");
            match link {
                Link::Dangling => {}
                Link::ToDirectory => std::fs::create_dir(&target).unwrap(),
                Link::ToWorktree => {
                    let at = target.to_str().unwrap();
                    run_git(&repo_path, &["worktree", "add", "-q", "-b", "other", at]).unwrap();
                }
            }
            let kept = target.join("kept.txt");
            if link != Link::Dangling {
                std::fs::write(&kept, "kept\n").unwrap();
            }
            if step != Step::CreateOnNewBranch {
                run_git(&repo_path, &["branch", branch]).unwrap();
            }
            std::os::unix::fs::symlink(&target, &dir).unwrap();

            let done = match step {
                Step::Discard => Worktree::discard(&repo_path, &dir, branch, &root),
                _ => Worktree::create(&repo_path, &dir, branch, &root).map(|_| ()),
            };

            assert!(done.is_ok(), "{link:?}, {step:?}: {done:?}");
            let at_path = std::fs::symlink_metadata(&dir);
            if step == Step::Discard {
                assert!(at_path.is_err(), "{link:?}: the link is gone");
            } else {
                assert!(
                    at_path.is_ok_and(|m| m.is_dir()),
                    "{link:?}, {step:?}: a directory, not the link, stands at the path"
                );
                assert!(
                    worktree_on_branch(&dir, branch).unwrap(),
                    "{link:?}, {step:?}: the worktree at the path is on its branch"
                );
            }
            if link != Link::Dangling {
                assert_eq!(
                    std::fs::read_to_string(&kept).ok().as_deref(),
                    Some("kept\n"),
                    "{link:?}, {step:?}: the file the link's target holds survives"
                );
            }
            if link == Link::ToWorktree {
                assert_eq!(
                    registered_worktree_for(&repo_path, "other").as_deref(),
                    target.to_str(),
                    "{link:?}, {step:?}: the target's registration survives"
                );
            }
        }
    }

    /// A DISCARD WITH NO REPOSITORY CLEARS NOTHING: an empty repository path names no
    /// repository to deregister a worktree from, so `discard` fails and leaves what sits at its
    /// path as it was - a plain directory, or a registered worktree of the branch, each holding
    /// an uncommitted file - never removing it on git's refusal alone.
    #[test]
    fn discard_with_no_repository_path_clears_nothing() {
        // Each row: whether the path holds a registered worktree of the branch (else a plain
        // directory).
        for registered in [false, true] {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let root = scratch_root(&repo_path, "", None);
            let branch = "rigger/review/unit-unrepo";
            let dir = format!("{root}/rigger-review-unit-unrepo");
            if registered {
                Worktree::create(&repo_path, &dir, branch, "").unwrap();
            } else {
                std::fs::create_dir_all(&dir).unwrap();
            }
            let work = std::path::Path::new(&dir).join("work.txt");
            std::fs::write(&work, "uncommitted\n").unwrap();

            let discarded = Worktree::discard("", &dir, branch, &root);

            assert!(
                discarded.is_err(),
                "registered {registered}: a discard with no repository fails"
            );
            assert_eq!(
                std::fs::read_to_string(&work).ok().as_deref(),
                Some("uncommitted\n"),
                "registered {registered}: the file at the path survives"
            );
            if registered {
                assert!(
                    registered_worktree_for(&repo_path, branch).is_some(),
                    "the worktree's registration survives"
                );
            }
        }
    }

    /// THE LEFTOVER CLEAR REAPS FIRST: on either arm of `create` that clears a leftover at the
    /// unit's path - its branch kept, or gone with its worktree - a process still rooted in the
    /// leftover is reaped under the scratch root the caller resolved (it ignores SIGTERM, so
    /// only the SIGKILL escalation ends it) while one rooted at the repository survives, and
    /// the worktree is then made on its branch.
    #[test]
    fn create_reaps_a_process_rooted_in_a_leftover_before_clearing_it() {
        // Each row: whether the unit's branch is kept (else gone with its worktree).
        for kept in [true, false] {
            let repo = init_repo();
            let repo_path = repo.path().to_str().unwrap().to_string();
            let root = scratch_root(&repo_path, "", None);
            let branch = "rigger/u/unit-reaped";
            let dir = format!("{root}/rigger-wt-unit-reaped");
            if kept {
                run_git(&repo_path, &["branch", branch]).unwrap();
            }
            std::fs::create_dir_all(&dir).unwrap();
            let mut made = None;

            assert_teardown_reaps_what_is_rooted_inside(
                std::path::Path::new(&dir),
                Some(repo.path()),
                || made = Some(Worktree::create(&repo_path, &dir, branch, &root)),
                "Worktree::create",
            );

            let wt = made
                .unwrap()
                .unwrap_or_else(|e| panic!("branch kept {kept}: create fails: {}", e.0));
            assert!(
                worktree_on_branch(&dir, branch).unwrap(),
                "branch kept {kept}: the worktree is made on its branch at the cleared path"
            );
            wt.remove().unwrap();
        }
    }

    #[test]
    fn create_adopts_the_deterministic_dir_via_a_path_lookup() {
        // Gap 12 (spec 06:48): with a DETERMINISTIC dir, a second process computes the
        // SAME path for the branch. `create` must adopt that existing worktree by a
        // direct PATH LOOKUP on the requested dir (it is already this branch's worktree)
        // - never failing on the double-checkout, never needing to parse the porcelain
        // worktree list to discover where the branch lives. The adopted worktree carries
        // the prior process's committed work.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/u/unit-det";
        // Deterministic dir - the same string both processes derive, no uuid.
        let dir = format!("{root}/rigger-wt-unit-det");

        // Process 1: create the deterministic worktree and commit work.
        let wt1 = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        std::fs::write(std::path::Path::new(&dir).join("work.txt"), "det\n").unwrap();
        wt1.commit("rigger: process 1 work").unwrap();

        // Process 2: SAME deterministic dir + branch. It must adopt the existing dir (a
        // path lookup), returning that exact dir with the committed work present.
        let wt2 = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        assert_eq!(
            wt2.dir, dir,
            "create adopts the requested deterministic dir directly"
        );
        assert!(
            std::path::Path::new(&wt2.dir).join("work.txt").exists(),
            "the adopted deterministic worktree carries the committed work"
        );
        wt2.remove().unwrap();
    }

    #[test]
    fn create_branch_at_points_a_new_ref_at_a_prior_branchs_tip_without_touching_it() {
        // Spec 88, ADOPTION KEYS ON THE CRITERION: the conductor seeds a FRESH unit's own
        // branch as a NEW ref at a prior (differently-named) unit's tip - never a rename -
        // so the prior branch name stays resolvable, and `Worktree::create`'s existing
        // adopt-by-path-lookup machinery then reuses the new ref exactly like any other
        // unit branch that already carries committed work.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let prior_branch = "rigger/u/prior-unit";
        let dir = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let prior_wt =
            Worktree::create(&repo_path, dir.to_str().unwrap(), prior_branch, "").unwrap();
        std::fs::write(dir.join("checkpoint.txt"), "prior work\n").unwrap();
        prior_wt.commit("rigger: prior unit checkpoint").unwrap();
        let prior_tip = run_git(&repo_path, &["rev-parse", prior_branch])
            .unwrap()
            .trim()
            .to_string();
        prior_wt.remove().unwrap();

        let new_branch = "rigger/u/new-unit";
        assert!(
            !branch_exists(&repo_path, new_branch),
            "precondition: the new unit's branch does not exist yet"
        );

        let tip = Worktree::create_branch_at(&repo_path, new_branch, prior_branch).unwrap();
        assert_eq!(
            tip, prior_tip,
            "the new ref's tip is the prior branch's tip at the moment of creation"
        );
        assert!(
            branch_exists(&repo_path, new_branch),
            "the new branch ref now exists"
        );
        assert!(
            branch_exists(&repo_path, prior_branch),
            "the prior branch name stays resolvable - a new ref, never a rename"
        );

        // `Worktree::create` then adopts the new ref exactly as any branch with prior work.
        let dir2 = std::env::temp_dir().join(format!("rigger-wt-{}", uuid::Uuid::new_v4()));
        let adopted = Worktree::create(&repo_path, dir2.to_str().unwrap(), new_branch, "").unwrap();
        assert!(
            dir2.join("checkpoint.txt").exists(),
            "the adopted worktree checks out the prior unit's committed work"
        );
        adopted.remove().unwrap();
    }

    #[test]
    fn create_branch_at_refuses_to_clobber_an_already_existing_branch() {
        // The caller (the conductor's adoption check) is responsible for guarding this
        // with `branch_exists` first - this test pins that `create_branch_at` itself never
        // silently re-points an existing ref (which would discard whatever that branch
        // already carries as a durable checkpoint).
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["branch", "rigger/u/prior"]).unwrap();
        run_git(&repo_path, &["branch", "rigger/u/existing"]).unwrap();

        let err = Worktree::create_branch_at(&repo_path, "rigger/u/existing", "rigger/u/prior")
            .expect_err("create_branch_at must fail rather than clobber an existing branch");
        assert!(
            !err.to_string().is_empty(),
            "the failure surfaces git's own refusal"
        );
    }

    #[test]
    fn worktree_on_branch_matches_only_this_branchs_own_checkout() {
        // The fast-path adoption arm (Gap 12) is a PATH LOOKUP on the dir's OWN HEAD, not a
        // `git worktree list` porcelain parse. Pin the predicate directly so a mutation of
        // the fast path is caught (the flagship adopt test alone stays green with the fast
        // path deleted, because the porcelain fallback adopts the same registered dir -
        // adv-u4det-adopt-test-nondiscriminating). It must be TRUE only for a dir that IS
        // this branch's worktree, and FALSE for an absent dir, a bare non-worktree dir, and
        // a worktree on a DIFFERENT branch.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/u/unit-fastpath";
        let dir = format!("{root}/rigger-wt-unit-fastpath");

        // Absent dir: no worktree to adopt.
        assert!(
            !worktree_on_branch(&dir, branch).unwrap(),
            "an absent dir is not a worktree on the branch"
        );

        // A bare, populated NON-worktree dir: it holds no `.git`, so it is no worktree whatever
        // repository encloses it, and the fast path must NOT adopt it - this is exactly the
        // leftover the fallback must defend against.
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(std::path::Path::new(&dir).join("x.txt"), "y\n").unwrap();
        assert!(
            !worktree_on_branch(&dir, branch).unwrap(),
            "a bare leftover dir (no `.git`) is not this branch's worktree"
        );
        std::fs::remove_dir_all(&dir).unwrap();

        // The real worktree on the branch: matched by path lookup.
        let wt = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        assert!(
            worktree_on_branch(&dir, branch).unwrap(),
            "the dir that IS this branch's worktree matches by its own HEAD"
        );

        // A worktree checked out on a DIFFERENT branch is not matched for `branch`.
        let other_dir = format!("{root}/rigger-wt-other");
        let other = Worktree::create(&repo_path, &other_dir, "rigger/u/other", "").unwrap();
        assert!(
            !worktree_on_branch(&other_dir, branch).unwrap(),
            "a worktree on another branch does not match this branch's path lookup"
        );

        // A tree whose registration is gone: git cannot read its HEAD, so the lookup fails
        // rather than answer that it is not this branch's worktree.
        let gone_dir = format!("{root}/rigger-wt-gone");
        run_git(
            &repo_path,
            &["worktree", "add", "-q", "--detach", &gone_dir],
        )
        .unwrap();
        let admin = std::path::Path::new(&repo_path).join(".git/worktrees/rigger-wt-gone");
        std::fs::remove_dir_all(admin).unwrap();
        assert!(
            worktree_on_branch(&gone_dir, branch).is_err(),
            "a tree whose HEAD git cannot read fails the lookup"
        );
        std::fs::remove_dir_all(&gone_dir).unwrap();
        wt.remove().unwrap();
        other.remove().unwrap();
    }

    #[test]
    fn discard_resets_a_throwaway_review_worktree_to_the_current_head() {
        // adv-u4det-review-adopt-staleness: a review worktree's deterministic branch/dir
        // must never ADOPT a stale checkpoint. A review step that crashed after creating the
        // throwaway worktree leaves the branch pinned at the OLD base HEAD; a naive `create`
        // would adopt it and review STALE code once the base advanced. `discard` + `create`
        // must instead tear down the leftover and recreate off the CURRENT HEAD.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        run_git(&repo_path, &["checkout", "-b", "rigger-run"]).unwrap();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/review/stage-0";
        let dir = format!("{root}/rigger-review-stage-0");

        // A prior review step created the throwaway worktree off the base HEAD, then CRASHED
        // (no cleanup): the branch + dir survive, pinned at the OLD head.
        let stale = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        let old_head = git(&dir, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        drop(stale); // the Rust struct is gone but the worktree registration + dir survive.

        // The base advances (a sibling unit integrates onto the run branch).
        run_git(
            &repo_path,
            &["commit", "--allow-empty", "-q", "-m", "sibling integrated"],
        )
        .unwrap();
        let new_head = run_git(&repo_path, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_ne!(
            old_head, new_head,
            "precondition: the base advanced past the stale review worktree"
        );

        // The resumed review step discards the stale scaffolding and recreates off HEAD.
        Worktree::discard(&repo_path, &dir, branch, "").unwrap();
        assert!(
            !branch_exists(&repo_path, branch),
            "discard deletes the throwaway review branch"
        );
        let fresh = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        let fresh_head = git(&fresh.dir, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            fresh_head, new_head,
            "the recreated review worktree reflects the CURRENT base HEAD, not the stale one"
        );
        fresh.remove().unwrap();
        Worktree::delete_branch(&repo_path, branch).unwrap();
    }

    #[test]
    fn discard_also_reclaims_the_review_worktrees_store_fence_sibling() {
        // adv-u4c70r2-discard-path-leaks-review-fence-sibling (u4 round 2 fix): `discard`
        // is the FOURTH teardown path a review worktree goes through -
        // `review_only_worktree` calls it unconditionally before `create()` on every
        // standalone-review-stage attempt, the crash-resume path this function's own doc
        // comment describes ("a resumed review step recomputes the same path and reclaims
        // it instead of leaking a fresh worktree each process"). `remove` and
        // `reclaim_worktree_on_branch` already reclaim a fence sibling via
        // `reclaim_cache_sibling`; `discard` did not, so a process that crashed after a
        // fenced gate wrote a real events.db into `<dir>-store-fence` left it orphaned with
        // no teardown path guaranteed to ever reclaim it - populated here exactly as a real
        // fenced courier would leave it (a live sqlite store with a WAL sibling).
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let root = scratch_root(&repo_path, "", None);
        let branch = "rigger/review/discard-fence-0";
        let dir = format!("{root}/rigger-review-discard-fence-0");

        let stale = Worktree::create(&repo_path, &dir, branch, "").unwrap();
        drop(stale); // the Rust struct is gone but the worktree registration + dir survive.

        let fence_dir = format!("{dir}{}", crate::gate::STORE_FENCE_SUFFIX);
        std::fs::create_dir_all(&fence_dir).unwrap();
        std::fs::write(std::path::Path::new(&fence_dir).join("events.db"), "x").unwrap();
        std::fs::write(std::path::Path::new(&fence_dir).join("events.db-wal"), "x").unwrap();

        Worktree::discard(&repo_path, &dir, branch, "").unwrap();

        assert!(
            !std::path::Path::new(&fence_dir).exists(),
            "discard must reclaim the review worktree's store-fence sibling too, leaked at {fence_dir}"
        );
    }

    /// THE BRANCH A HEAD IS ON IS READ OR FAILS: [`current_branch`] names the branch a tree's
    /// HEAD is on (an unborn one included), answers none for a detached HEAD, and is an error -
    /// never a detached HEAD - when git cannot read the HEAD.
    #[test]
    fn the_branch_a_head_is_on_is_read_or_fails() {
        #[derive(Debug, PartialEq)]
        enum Read {
            Branch(String),
            Detached,
            Failed,
        }
        // Each row: the HEAD's state, what puts a fresh repository's tree in it (returning the
        // path read), and the read wanted.
        type Row = (&'static str, fn(&str) -> String, Read);
        let rows: &[Row] = &[
            (
                "on a branch",
                |repo| {
                    run_git(repo, &["checkout", "-q", "-b", "topic"]).unwrap();
                    repo.to_string()
                },
                Read::Branch("topic".into()),
            ),
            (
                "on a branch with no commit yet",
                |repo| {
                    run_git(repo, &["checkout", "-q", "--orphan", "unborn"]).unwrap();
                    repo.to_string()
                },
                Read::Branch("unborn".into()),
            ),
            (
                "detached",
                |repo| {
                    run_git(repo, &["checkout", "-q", "--detach"]).unwrap();
                    repo.to_string()
                },
                Read::Detached,
            ),
            (
                "a tree whose registration is gone",
                |repo| {
                    let dir = format!("{repo}/wt");
                    run_git(repo, &["worktree", "add", "-q", "--detach", &dir]).unwrap();
                    let admin = std::path::Path::new(repo).join(".git/worktrees/wt");
                    std::fs::remove_dir_all(admin).unwrap();
                    dir
                },
                Read::Failed,
            ),
            ("no repository path", |_| String::new(), Read::Failed),
        ];
        for (state, put, want) in rows {
            let repo = init_repo();
            let at = put(repo.path().to_str().unwrap());
            let read = match current_branch(&at) {
                Ok(Some(branch)) => Read::Branch(branch),
                Ok(None) => Read::Detached,
                Err(_) => Read::Failed,
            };
            assert_eq!(read, *want, "{state}");
        }
    }

    #[test]
    fn remove_reaps_a_process_rooted_inside_the_worktree_and_spares_one_outside() {
        // spec 23 done-when: tearing a worktree down first REAPS every process whose cwd is
        // inside it (SIGTERM then SIGKILL after a grace), so nothing outlives the removed dir -
        // proven with a child that IGNORES SIGTERM (only the SIGKILL escalation can end it). A
        // second child rooted OUTSIDE the worktree, at the repo root, is proven STILL alive:
        // the reap is scoped strictly to the dir being removed and never reaches the repo root.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        // Mirror production: the worktree lives under `<repo>/.rigger/tmp/`.
        let scratch = repo.path().join(".rigger").join("tmp");
        std::fs::create_dir_all(&scratch).unwrap();
        let wt_dir = scratch.join("rigger-wt-reaptest");
        let wt = Worktree::create(
            &repo_path,
            wt_dir.to_str().unwrap(),
            "rigger/u/reaptest",
            "",
        )
        .unwrap();

        assert_teardown_reaps_what_is_rooted_inside(
            &wt_dir,
            Some(repo.path()),
            || wt.remove().unwrap(),
            "Worktree::remove",
        );
        assert!(
            !wt_dir.exists(),
            "the worktree dir is removed after its rooted processes are reaped"
        );
    }

    /// Register the unit worktree `slug` under `root` and return its git admin entry
    /// (`<git-common-dir>/worktrees/rigger-wt-<slug>`).
    fn admin_entry(repo_path: &str, root: &str, slug: &str) -> std::path::PathBuf {
        unit_wt(repo_path, root, slug);
        std::path::Path::new(repo_path)
            .join(".git")
            .join("worktrees")
            .join(format!("{UNIT_WORKTREE_PREFIX}{slug}"))
    }

    /// A repo holding a HEALTHY registered unit worktree whose admin entry the healing must
    /// leave completely alone, next to a `doomed` one each test corrupts.
    struct HealFixture {
        _repo: tempfile::TempDir,
        repo_path: String,
        root: String,
        healthy_dir: String,
        healthy_admin: std::path::PathBuf,
        doomed_admin: std::path::PathBuf,
    }

    impl HealFixture {
        fn new() -> Self {
            let (repo, repo_path, root) = scratch_repo(false);
            let healthy_admin = admin_entry(&repo_path, &root, "healthy");
            let doomed_admin = admin_entry(&repo_path, &root, "doomed");
            HealFixture {
                _repo: repo,
                healthy_dir: format!("{root}/{UNIT_WORKTREE_PREFIX}healthy"),
                repo_path,
                root,
                healthy_admin,
                doomed_admin,
            }
        }

        /// Backdate the corrupted doomed entry past the heal grace period (spec 103 criterion
        /// 4: a freshly-corrupted entry this young survives the heal on purpose, since it
        /// could be a live in-flight add), then `create` on a fresh branch must prune ONLY
        /// that entry and SUCCEED, leaving the healthy worktree registered and untouched.
        fn assert_create_heals(&self, corruption: &str) {
            backdate(&self.doomed_admin, 120);
            let new_dir = format!("{}/{UNIT_WORKTREE_PREFIX}fresh", self.root);
            let created = Worktree::create(&self.repo_path, &new_dir, "rigger/u/fresh", "");
            assert!(
                created.is_ok(),
                "create must self-heal {corruption} before adding: {:?}",
                created.err()
            );
            assert!(
                std::path::Path::new(&new_dir).join(".git").exists(),
                "the freshly added worktree is a real checkout"
            );
            assert!(
                !self.doomed_admin.exists(),
                "the admin entry with {corruption} is pruned by the healing"
            );
            assert!(
                self.healthy_admin.is_dir(),
                "a healthy registered worktree is NEVER pruned by the healing"
            );
            let list = run_git(&self.repo_path, &["worktree", "list", "--porcelain"]).unwrap();
            assert!(
                list.contains(&self.healthy_dir),
                "the healthy worktree stays registered after healing"
            );
        }
    }

    #[test]
    fn create_self_heals_a_corrupt_worktree_admin_entry_and_spares_healthy_ones() {
        // Spec 51 criterion 4: a lifecycle killed mid-`git worktree remove` can leave a
        // half-removed admin entry under `<git-common-dir>/worktrees/<name>/` whose
        // `commondir` marker is truncated to ZERO length. git reads EVERY admin entry
        // up-front on any worktree command, so one such entry makes EVERY later
        // `git worktree add` hard-fail (`failed to read .git/worktrees/<name>/commondir`,
        // exit 128) - and `git worktree prune` does NOT clear it (it hits the same read) -
        // permanently wedging the run until an operator deletes the entry by hand. `create`
        // must detect and prune ONLY the provably-corrupt entry before adding, so the next
        // add succeeds, while leaving a HEALTHY registered worktree completely untouched.
        let fx = HealFixture::new();
        assert!(
            fx.healthy_admin.is_dir(),
            "precondition: the healthy worktree has a registered admin entry"
        );

        // A CORRUPT admin entry: truncate its `commondir` to zero length - the exact residue
        // a SIGKILL mid `git worktree remove` leaves.
        std::fs::write(fx.doomed_admin.join("commondir"), b"").unwrap();
        assert_eq!(
            std::fs::metadata(fx.doomed_admin.join("commondir"))
                .unwrap()
                .len(),
            0,
            "precondition: the doomed entry's commondir is zero-length"
        );
        // The corruption blocks git entirely: even enumerating worktrees fails now, which
        // is why git's own prune cannot recover and self-healing on disk is required.
        assert!(
            run_git(
                &fx.repo_path,
                &[
                    "worktree",
                    "add",
                    &format!("{}/probe", fx.root),
                    "-b",
                    "probe"
                ]
            )
            .is_err(),
            "precondition: the corrupt entry makes a bare `git worktree add` hard-fail"
        );

        fx.assert_create_heals("a zero-length commondir marker");
    }

    #[test]
    fn create_heals_a_zero_length_gitdir_marker_the_commondir_case_leaves_untested() {
        // PERIPHERY contract test for the PUBLIC `Worktree::create` self-heal boundary
        // (spec 51 criterion 4). The implementer's unit test proves the healing for ONE
        // operand of `admin_entry_state` - a zero-length `commondir`. That helper
        // deems an entry corrupt when EITHER marker (`commondir` OR `gitdir`) is missing or
        // zero-length, so the `gitdir` operand is a DISTINCT arm of `create`'s documented
        // contract that no unit test reaches: had the healing checked `commondir` alone, a
        // `gitdir`-truncated entry would slip through. A `git worktree remove` killed a step
        // earlier can truncate `gitdir` just as readily as `commondir`. Unlike a zero-length
        // `commondir` (which wedges git outright), a zero-length `gitdir` does NOT wedge a
        // bare `git worktree add`, and a bare add never prunes the stale entry - so the entry
        // surviving-vs-pruned is the observable that pins the `gitdir` arm, and only
        // `create`'s explicit healing prunes it. Proven end-to-end through the public
        // `create`, never by calling the private helper.
        let fx = HealFixture::new();
        std::fs::write(fx.doomed_admin.join("gitdir"), b"").unwrap();
        assert_eq!(
            std::fs::metadata(fx.doomed_admin.join("gitdir"))
                .unwrap()
                .len(),
            0,
            "precondition: the doomed entry's gitdir marker is zero-length"
        );
        assert!(
            fx.doomed_admin.is_dir(),
            "precondition: the doomed admin entry is present before the heal"
        );

        fx.assert_create_heals("a zero-length gitdir marker");
    }

    #[test]
    fn create_heals_a_fully_missing_marker_not_just_a_truncated_one() {
        // PERIPHERY contract test for the PUBLIC `Worktree::create` self-heal boundary
        // (spec 51 criterion 4). The implementer's unit test corrupts a marker by
        // TRUNCATING it to zero length; `admin_entry_state` also treats a marker
        // whose metadata read ERRORS - a fully ABSENT file - as corrupt (the
        // `map_or(true, ..)` arm). A `git worktree remove` killed after it has already
        // unlinked a marker leaves exactly this residue, so the missing-file branch is a
        // DISTINCT arm of `create`'s contract that the truncation case leaves untested: had
        // the healing keyed on `len() == 0` of a readable file alone, a missing marker would
        // slip through. A bare `git worktree add` tolerates a missing `commondir` and never
        // prunes the stale entry, so the entry surviving-vs-pruned pins the missing-file arm
        // and only `create`'s explicit healing removes it.
        let fx = HealFixture::new();
        std::fs::remove_file(fx.doomed_admin.join("commondir")).unwrap();
        assert!(
            std::fs::metadata(fx.doomed_admin.join("commondir")).is_err(),
            "precondition: the doomed entry's commondir marker is fully absent"
        );
        assert!(
            fx.doomed_admin.is_dir(),
            "precondition: the doomed admin entry is present before the heal"
        );

        fx.assert_create_heals("a MISSING marker");
    }

    #[test]
    fn heal_never_prunes_a_locked_admin_entry() {
        // Spec 103 criterion 4: git itself writes an admin entry as mkdir, `locked`,
        // `gitdir`, `HEAD`, `commondir` (NOT atomically), so a scan landing mid-write can
        // observe `locked` present with `commondir` still missing - indistinguishable from
        // the OLD provably-corrupt-and-abandoned shape unless the heal honors the SAME
        // marker git's own `worktree prune` already refuses to touch. Without this guard a
        // batch-mate's in-flight `git worktree add` gets deleted out from under it mid-write
        // (the production signature: `fatal: failed to read .git/worktrees/<name>/
        // commondir`, gap 57, `checkin94-gap57-root-fix-moves-to-spec-103`).
        let (_repo, repo_path, root) = scratch_repo(false);
        let doomed_admin = admin_entry(&repo_path, &root, "inflight");
        // Simulate the mid-write window: `locked` present, `commondir` gone - exactly what
        // a real in-flight `git worktree add` looks like before its own last write, and
        // backdated well past the grace period so ONLY the lock, not the age, saves it.
        std::fs::write(doomed_admin.join("locked"), b"").unwrap();
        std::fs::remove_file(doomed_admin.join("commondir")).unwrap();
        backdate(&doomed_admin, 120);
        assert!(
            doomed_admin.join("locked").exists(),
            "precondition: the entry carries git's own locked marker"
        );

        heal_corrupt_worktree_admin(&repo_path, &mut |line| panic!("a line for a lock: {line}"));

        assert!(
            doomed_admin.is_dir(),
            "a locked admin entry must survive the heal even though its commondir marker \
             is missing and it is well past the grace period - git's own worktree prune \
             honors the same marker"
        );
    }

    #[test]
    fn heal_never_prunes_an_admin_entry_younger_than_the_grace_period() {
        // Spec 103 criterion 4: an admin entry with no `locked` marker can still be a live
        // add observed between two of git's non-atomic writes (an unlucky read right after
        // `locked` is removed but before `commondir` lands), so a freshly-touched entry
        // survives even with a missing marker - only an entry that has sat corrupt for a
        // while is provably abandoned.
        let (_repo, repo_path, root) = scratch_repo(false);
        let doomed_admin = admin_entry(&repo_path, &root, "toosoon");
        std::fs::remove_file(doomed_admin.join("commondir")).unwrap();
        // Left exactly as `Worktree::create` just touched it - fresh, well inside the
        // grace period. No `backdate` call: that is the whole point of this scenario.
        let mut said = Vec::new();

        heal_corrupt_worktree_admin(&repo_path, &mut |line| said.push(line.to_string()));

        assert!(
            doomed_admin.is_dir(),
            "an admin entry younger than the grace period must survive the heal even \
             though its commondir marker is missing"
        );
        assert_eq!(
            said,
            [format!(
                "rigger: left worktree admin entry {} in place: its commondir or gitdir marker \
                 is missing or empty, but it is not proven older than the 60 s grace \
                 (HEAL_GRACE_PERIOD) git may still be writing it in, so a later heal removes it",
                doomed_admin.display()
            )],
            "the skip is said, naming the bound and its constant"
        );
    }

    #[test]
    fn concurrent_worktree_creates_in_one_repository_all_succeed_across_50_rounds() {
        // Spec 103 criterion 4: the ORIGINAL race this whole mechanism exists to close.
        // `run_wave` spawns one real OS thread per concurrent unit in a wave and each
        // calls `Worktree::create` independently against the SAME shared repository - a
        // heal scan on one thread could delete a sibling's in-flight `git worktree add`
        // admin entry mid-write. Drive that EXACT shape directly: two threads, 50 rounds,
        // disjoint branches/dirs, one shared repo, and require every round to succeed on
        // both threads with none tripping the corrupt-admin-read failure.
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let root = scratch_root(&repo_path, "", None);

        assert_concurrent_creates_succeed(
            &repo_path,
            &format!("{root}/{UNIT_WORKTREE_PREFIX}"),
            50,
            "",
        );
    }

    #[test]
    fn concurrent_ensure_present_on_a_deleted_worktree_never_races_create() {
        // Spec 64 criterion 3, adjudication round 4
        // (adv-u3c3r4-concurrent-lens-ensure-present-races-worktree-create,
        // sdet-u3c3r4-concurrent-lenses-race-ensure-present-on-the-same-worktree, UPHELD):
        // the review tier's lens fan-out (`run_review_agents_concurrently`) runs REAL
        // concurrent OS threads that all share ONE `&Worktree` reference and each calls
        // `ensure_present` independently before its own spawn. `Worktree::create`'s own doc
        // comment above states its mutation path does not support concurrent callers ("two
        // processes that both see the branch absent still race the underlying `git worktree
        // add -b`"), and there was no lock anywhere enforcing that. This drives that EXACT
        // shape directly against the mechanism: N real threads sharing one `Worktree` whose
        // dir was deleted out from under git, all calling `ensure_present` at once. Every
        // call must succeed - none may observe the underlying `git worktree add`/adopt race
        // (a torn admin-dir read, an `already exists`, or any other transient git failure).
        let repo = init_repo();
        let repo_path = repo.path().to_str().unwrap().to_string();
        let root = scratch_root(&repo_path, "", None);
        let dir = format!("{root}/{UNIT_WORKTREE_PREFIX}racer");
        let wt = Worktree::create(&repo_path, &dir, "rigger/u/racer", "").unwrap();

        // Out-of-band deletion: the exact scenario `ensure_present` exists to self-heal -
        // the dir is gone but the branch (the durable checkpoint) still exists.
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(
            !std::path::Path::new(&dir).exists(),
            "premise: the out-of-band deletion must actually remove it, or this test proves \
             nothing"
        );

        // N concurrent callers sharing the SAME `&Worktree`, matching the lens fan-out's own
        // sharing of one `wt: Option<&Worktree>` reference across threads (as many
        // as the declared width; eight here to widen the race window).
        let results: Vec<Result<(), Error>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..8).map(|_| s.spawn(|| wt.ensure_present())).collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });

        for (i, r) in results.iter().enumerate() {
            assert!(
                r.is_ok(),
                "every concurrent ensure_present call must succeed - call {i} raced the \
                 underlying git mutation: {r:?}"
            );
        }
        assert!(
            std::path::Path::new(&dir).is_dir(),
            "the worktree must exist after the concurrent re-assert: {dir}"
        );
        assert!(
            worktree_on_branch(&dir, "rigger/u/racer").unwrap(),
            "the restored worktree must be checked out on its own branch, not left in a \
             half-recreated state"
        );
    }
}
