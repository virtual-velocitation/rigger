#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{git_ok_with_identity, git_out, init_repo, landed_run};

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

    /// Whether a run's work is merged where the log or the repository says less than all of it: a
    /// run that recorded no start and one that added nothing to an item earlier work moved are read
    /// off the item's own history; a deleted item is read as its last landed commit; and a base that
    /// is the item itself or does not resolve, a commit git does not hold, and a directory holding no
    /// repository each leave the run unmerged.
    #[test]
    fn a_run_is_merged_only_where_git_shows_its_own_work_on_the_base() {
        let (moved, start, tip) = fast_forwarded(true);
        let (still, cut, _) = fast_forwarded(false);
        let (gone, gone_start, gone_tip) = fast_forwarded(true);
        git_ok_with_identity(gone.path(), &["branch", "-q", "-D", ITEM]);
        let nowhere = tempfile::tempdir().unwrap();
        // (the case, the repository, the run, its base, whether its work is merged)
        type Case<'a> = (&'a str, &'a tempfile::TempDir, Vec<Event>, &'a str, bool);
        let cases: [Case; 10] = [
            (
                "an item its run moved",
                &moved,
                landed_run("main", &start, &tip),
                "main",
                true,
            ),
            (
                "no start recorded, on an item that moved",
                &moved,
                landed_run("main", "", &tip),
                "main",
                true,
            ),
            (
                "no start recorded, on an item that never moved",
                &still,
                landed_run("main", "", &cut),
                "main",
                false,
            ),
            (
                "nothing added to an item that moved before the run",
                &moved,
                landed_run("main", &tip, &tip),
                "main",
                true,
            ),
            (
                "the item itself as its base",
                &moved,
                landed_run(ITEM, &start, &tip),
                ITEM,
                false,
            ),
            (
                "a base that does not resolve",
                &moved,
                landed_run("gone", &start, &tip),
                "gone",
                false,
            ),
            (
                "a deleted item, its landed commit on the base",
                &gone,
                landed_run("main", &gone_start, &gone_tip),
                "main",
                true,
            ),
            (
                "a deleted item whose landed commit git does not hold",
                &gone,
                landed_run("main", &gone_start, "abc"),
                "main",
                false,
            ),
            (
                "a deleted item whose run landed no commit",
                &gone,
                landed_run("main", &gone_start, conductor::REVIEW_ONLY_NO_ARTIFACT),
                "main",
                false,
            ),
            (
                "no repository",
                &nowhere,
                landed_run("main", &start, &tip),
                "main",
                false,
            ),
        ];
        for (case, repo, run, base, merged) in cases {
            let repo = repo.path().to_str().unwrap();
            assert_eq!(
                Landings::default().merged(repo, &run, base),
                merged,
                "{case}"
            );
        }
    }

    /// The base's history is walked once for a repository while its item and its base stand where
    /// they stood, again once either moved, and again after a walk git could not finish.
    #[test]
    fn a_landing_is_judged_again_only_once_its_item_or_its_base_moved() {
        let at = |tip: &str, base: &str| ItemAt {
            item: ITEM.to_string(),
            start: "s".to_string(),
            tip: tip.to_string(),
            base: base.to_string(),
        };
        let yes = || Some(Ok(true));
        let no = || Some(Ok(false));
        let fault = || Some(Err(rigger::worktree::Error("no answer".to_string())));
        // (the repository, where its item stands, what a walk answers, none where none is made, the
        // answer given)
        type Poll<'a> = (
            &'a str,
            ItemAt,
            Option<Result<bool, rigger::worktree::Error>>,
            bool,
        );
        let polls: [Poll; 11] = [
            ("one", at("t1", "b1"), no(), false),
            ("one", at("t1", "b1"), None, false),
            ("two", at("t1", "b1"), yes(), true),
            ("one", at("t1", "b1"), None, false),
            ("one", at("t1", "b2"), yes(), true),
            ("one", at("t1", "b2"), None, true),
            ("one", at("t2", "b2"), no(), false),
            ("two", at("t1", "b1"), None, true),
            ("one", at("t3", "b2"), fault(), false),
            ("one", at("t3", "b2"), yes(), true),
            ("one", at("t3", "b2"), None, true),
        ];
        let landings = Landings::default();
        for (poll, (repo, at, walk, answer)) in polls.into_iter().enumerate() {
            let (walks, mut walked) = (walk.is_some(), false);
            let given = landings.judged(repo, at, |_| {
                walked = true;
                walk.unwrap_or(Ok(false))
            });
            assert_eq!((walked, given), (walks, answer), "poll {poll}");
        }
    }
}
