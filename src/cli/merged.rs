//! What git shows of a run's work on its base (spec 218), and whether that is merged (spec 206): the
//! one judgement `rigger status` and the dashboard take the release-ready handoff back on.

use crate::cli::*;
use rigger::worktree::Landing;
use std::cell::RefCell;
use std::collections::HashMap;

/// What decides what git shows of a run's work on its base: the run's item, the commit it was at
/// when the run started, its tip, and the commit its base is at.
#[derive(Debug, PartialEq, Eq)]
struct ItemAt {
    item: String,
    start: String,
    tip: String,
    base: String,
}

impl ItemAt {
    /// Where the item of the run whose events are `run` stands in the repository at `repo`, and
    /// where `base` does as last fetched: at the item's branch, or, once that is deleted, at the
    /// last commit the run landed ([`conductor::last_landed_commit`]). A run that recorded no start
    /// reads as started at its tip. `None` when the repository does not hold the base or the tip.
    fn of(
        repo: &str,
        run: &[Event],
        base: &str,
    ) -> Result<Option<ItemAt>, rigger::worktree::Error> {
        let commit = |rev: &str| rigger::worktree::ref_commit(repo, rev);
        let item = conductor::current_run_item(run);
        let tip = match commit(&format!("refs/heads/{item}"))? {
            Some(tip) => Some(tip),
            None => match conductor::last_landed_commit(run) {
                Some(landed) => commit(&landed)?,
                None => None,
            },
        };
        let (Some(tip), Some(base)) = (tip, commit(base)?) else {
            return Ok(None);
        };
        let start = runscope::current_run_base_tip(run).unwrap_or_else(|| tip.clone());
        Ok(Some(ItemAt {
            item,
            start,
            tip,
            base,
        }))
    }

    /// What git shows of the item's work on its base in the repository at `repo`: of its run's own
    /// ([`rigger::worktree::landed_since`]), or, for a run that added nothing to an item already
    /// moved or recorded no start, whatever moved the item
    /// ([`rigger::worktree::landed_branch_tip`]).
    fn landing(&self, repo: &str) -> Result<Landing, rigger::worktree::Error> {
        let own = rigger::worktree::landed_since(repo, &self.start, &self.tip, &self.base)?;
        let moved = || rigger::worktree::landed_branch_tip(repo, &self.item, &self.base);
        Ok(match own {
            Landing::NotThere | Landing::CannotTell if moved().is_some() => Landing::There,
            own => own,
        })
    }
}

/// The last answer for each repository and where the item and the base stood when it was given, so
/// a dashboard polled every 1.5 s walks a base's history again only once one of them moved.
#[derive(Default)]
pub(crate) struct Landings(RefCell<HashMap<String, (ItemAt, Landing)>>);

impl Landings {
    /// Whether the work of the run whose events are `run` is merged into `base` in the repository
    /// at `repo` ([`Self::landing`]). What git cannot tell is a no, so the run is offered as it
    /// always was.
    pub(crate) fn merged(&self, repo: &str, run: &[Event], base: &str) -> bool {
        self.landing(repo, run, base) == Landing::There
    }

    /// What git shows of the work of the run whose events are `run` on `base` in the repository at
    /// `repo`. A `base` that names an item ([`ledger::names_an_item`]) is no main line, so the work
    /// is not there; and git cannot tell where the repository does not hold the base or the work, or
    /// git fails.
    fn landing(&self, repo: &str, run: &[Event], base: &str) -> Landing {
        if ledger::names_an_item(base) {
            return Landing::NotThere;
        }
        match ItemAt::of(repo, run, base) {
            Ok(Some(at)) => self.judged(repo, at, |at| at.landing(repo)),
            Ok(None) | Err(_) => Landing::CannotTell,
        }
    }

    /// The answer held for `repo` while its item stands `at` where it stood, else `judge`'s, held
    /// from then on unless git could not give one.
    fn judged(
        &self,
        repo: &str,
        at: ItemAt,
        judge: impl FnOnce(&ItemAt) -> Result<Landing, rigger::worktree::Error>,
    ) -> Landing {
        let mut held = self.0.borrow_mut();
        if let Some((_, landing)) = held.get(repo).filter(|(stood, _)| *stood == at) {
            return *landing;
        }
        let Ok(landing) = judge(&at) else {
            return Landing::CannotTell;
        };
        held.insert(repo.to_string(), (at, landing));
        landing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{git_ok_with_identity, git_out, init_repo, landed_run};
    use rigger::worktree::Landing::{self, CannotTell, NotThere, There};

    const ITEM: &str = "rigger/item/x";

    /// A repository whose base `main` holds, by fast-forward, the item of `specs/x.md` with the one
    /// commit its run made when `works`, and none otherwise, `main` then moving on: with the commit
    /// the item was cut at and the item's tip.
    fn fast_forwarded(works: bool) -> (tempfile::TempDir, String, String) {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| git_ok_with_identity(dir.path(), args);
        init_repo(dir.path());
        git(&["branch", "-M", "main"]);
        let start = git_out(dir.path(), &["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "-b", ITEM]);
        if works {
            git(&["commit", "-q", "--allow-empty", "-m", "work"]);
        }
        let tip = git_out(dir.path(), &["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "main"]);
        git(&["merge", "-q", "--ff-only", ITEM]);
        git(&["commit", "-q", "--allow-empty", "-m", "the base moves on"]);
        (dir, start, tip)
    }

    /// What git shows of a run's work where the log or the repository says less than all of it: a
    /// run that recorded no start and one that added nothing to an item earlier work moved are read
    /// off the item's own history; a deleted item is read as its last landed commit; a base that
    /// names an item, the run's own or another, holds none of it; and of a base that does not
    /// resolve, a commit git does not hold, and a directory holding no repository, git cannot tell.
    /// The run is merged where the work is there, and nowhere else.
    #[test]
    fn a_run_is_merged_only_where_git_shows_its_own_work_on_the_base() {
        let (moved, start, tip) = fast_forwarded(true);
        let (still, cut, _) = fast_forwarded(false);
        let (gone, gone_start, gone_tip) = fast_forwarded(true);
        git_ok_with_identity(gone.path(), &["branch", "-q", "-D", ITEM]);
        git_ok_with_identity(moved.path(), &["branch", "-q", "behind", &start]);
        let other = "rigger/item/y";
        git_ok_with_identity(moved.path(), &["branch", "-q", other, "main"]);
        let nowhere = tempfile::tempdir().unwrap();
        // (the case, the repository, the run, its base, what git shows of its work there)
        type Case<'a> = (&'a str, &'a tempfile::TempDir, Vec<Event>, &'a str, Landing);
        let cases: [Case; 12] = [
            (
                "an item its run moved",
                &moved,
                landed_run("main", &start, &tip),
                "main",
                There,
            ),
            (
                "an item its run moved, on a base that never took it",
                &moved,
                landed_run("behind", &start, &tip),
                "behind",
                NotThere,
            ),
            (
                "no start recorded, on an item that moved",
                &moved,
                landed_run("main", "", &tip),
                "main",
                There,
            ),
            (
                "no start recorded, on an item that never moved",
                &still,
                landed_run("main", "", &cut),
                "main",
                NotThere,
            ),
            (
                "nothing added to an item that moved before the run",
                &moved,
                landed_run("main", &tip, &tip),
                "main",
                There,
            ),
            (
                "the item itself as its base",
                &moved,
                landed_run(ITEM, &start, &tip),
                ITEM,
                NotThere,
            ),
            (
                "another item, which holds the work, as its base",
                &moved,
                landed_run(other, &start, &tip),
                other,
                NotThere,
            ),
            (
                "a base that does not resolve",
                &moved,
                landed_run("gone", &start, &tip),
                "gone",
                CannotTell,
            ),
            (
                "a deleted item, its landed commit on the base",
                &gone,
                landed_run("main", &gone_start, &gone_tip),
                "main",
                There,
            ),
            (
                "a deleted item whose landed commit git does not hold",
                &gone,
                landed_run("main", &gone_start, "abc"),
                "main",
                CannotTell,
            ),
            (
                "a deleted item whose run landed no commit",
                &gone,
                landed_run("main", &gone_start, conductor::REVIEW_ONLY_NO_ARTIFACT),
                "main",
                CannotTell,
            ),
            (
                "no repository",
                &nowhere,
                landed_run("main", &start, &tip),
                "main",
                CannotTell,
            ),
        ];
        for (case, repo, run, base, landing) in cases {
            let repo = repo.path().to_str().unwrap();
            let landings = Landings::default();
            assert_eq!(landings.landing(repo, &run, base), landing, "{case}");
            assert_eq!(
                landings.merged(repo, &run, base),
                landing == There,
                "{case}"
            );
        }
    }

    /// The base's history is walked once for a repository while its item and its base stand where
    /// they stood, whatever the walk answered, again once either moved, and again after a walk git
    /// could not finish, of which git cannot tell.
    #[test]
    fn a_landing_is_judged_again_only_once_its_item_or_its_base_moved() {
        let at = |tip: &str, base: &str| ItemAt {
            item: ITEM.to_string(),
            start: "s".to_string(),
            tip: tip.to_string(),
            base: base.to_string(),
        };
        let yes = || Some(Ok(There));
        let no = || Some(Ok(NotThere));
        let unclear = || Some(Ok(CannotTell));
        let fault = || Some(Err(rigger::worktree::Error("no answer".to_string())));
        // (the repository, where its item stands, what a walk answers, none where none is made, the
        // answer given)
        type Poll<'a> = (
            &'a str,
            ItemAt,
            Option<Result<Landing, rigger::worktree::Error>>,
            Landing,
        );
        let polls: [Poll; 13] = [
            ("one", at("t1", "b1"), no(), NotThere),
            ("one", at("t1", "b1"), None, NotThere),
            ("two", at("t1", "b1"), yes(), There),
            ("one", at("t1", "b1"), None, NotThere),
            ("one", at("t1", "b2"), yes(), There),
            ("one", at("t1", "b2"), None, There),
            ("one", at("t2", "b2"), no(), NotThere),
            ("two", at("t1", "b1"), None, There),
            ("one", at("t3", "b2"), fault(), CannotTell),
            ("one", at("t3", "b2"), yes(), There),
            ("one", at("t3", "b2"), None, There),
            ("one", at("t3", "b3"), unclear(), CannotTell),
            ("one", at("t3", "b3"), None, CannotTell),
        ];
        let landings = Landings::default();
        for (poll, (repo, at, walk, answer)) in polls.into_iter().enumerate() {
            let (walks, mut walked) = (walk.is_some(), false);
            let given = landings.judged(repo, at, |_| {
                walked = true;
                walk.unwrap_or(Ok(NotThere))
            });
            assert_eq!((walked, given), (walks, answer), "poll {poll}");
        }
    }
}
