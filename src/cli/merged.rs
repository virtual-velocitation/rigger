//! Whether a run's work has landed, the one judgement `rigger status`, the dashboard and the end of
//! `rigger run` (spec 318) withhold the release-ready handoff on: its landing is on record (spec 311),
//! or git shows its item merged (spec 206); and what git shows of a run's work on its base (spec 218):
//! of its item, and of what the run's own pieces landed, which `rigger status` tells and `rigger watch`
//! records once the whole of it is there, with the commit that brought each piece
//! ([`Landings::record_found`]).

use crate::cli::{
    conductor, hand_over, handed_stamp, joined_with_archive, ledger, on_the_run, runscope, Archive,
    Event, HandOver, KeptStore, Res, StoreLocation, StoreSelection,
};
use rigger::worktree::{Error, Landing};
use rigger_domain::run::landing::{self, Landed, Shown};
use rigger_domain::run::RunStarted;
use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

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
    /// last commit the run landed ([`landing::last_landed_commit`]). A run that recorded no start
    /// reads as started at its tip. `None` when the repository does not hold the base or the tip.
    fn of(repo: &str, run: &[Event], base: &str) -> Result<Option<ItemAt>, Error> {
        let commit = |rev: &str| rigger::worktree::ref_commit(repo, rev);
        let item = conductor::current_run_item(run);
        let tip = match commit(&format!("refs/heads/{item}"))? {
            Some(tip) => Some(tip),
            None => match landing::last_landed_commit(run) {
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
    fn landing(&self, repo: &str) -> Result<Landing, Error> {
        let own = rigger::worktree::landed_since(repo, &self.start, &self.tip, &self.base)?;
        let moved = || rigger::worktree::landed_branch_tip(repo, &self.item, &self.base);
        Ok(match own {
            Landing::NotThere if moved().is_some() => Landing::There,
            own => own,
        })
    }
}

/// The last answer for each repository, and for each run looked for by its id, with where the work and
/// the base stood when it was given, so a dashboard asked for `/api/state` over and over, or a watch,
/// walks a base's history again only once one of them moved. The threads of a dashboard's streams share it.
#[derive(Default)]
pub(crate) struct Landings(Mutex<HashMap<String, (ItemAt, Landing)>>);

/// Whether the landing of the run whose events are `run` is on record, among its own records or, for a
/// done run, among `decisions` ([`landing::of`]). Decisions that cannot be read are a no.
pub(crate) fn on_record<E>(
    run: &[Event],
    decisions: impl FnOnce() -> Result<Vec<Event>, E>,
) -> bool {
    let landing = landing::of(run, decisions, || Shown::Nothing);
    matches!(landing, Ok(landing::Landing::Found(_)))
}

impl Landings {
    /// Whether the work of the run whose events are `run` has landed: git shows it merged into `base`
    /// in the repository at `repo`, or else its landing is `on_record`, found by rigger or recorded by
    /// hand, asked only where git does not show it.
    fn landed(
        &self,
        repo: &str,
        run: &[Event],
        base: &str,
        on_record: impl FnOnce() -> bool,
    ) -> bool {
        self.merged(repo, run, base) || on_record()
    }

    /// How a person lands the work of the run whose events are `run` ([`hand_over`]), or `None` once it
    /// has [`Self::landed`].
    pub(crate) fn to_land(
        &self,
        repo: &str,
        run: &[Event],
        base: &str,
        on_record: impl FnOnce() -> bool,
    ) -> Option<HandOver> {
        (!self.landed(repo, run, base, on_record)).then(|| hand_over(repo, base))
    }

    /// Whether the work of the run whose events are `run` is merged into `base` in the repository
    /// at `repo` ([`Self::landing`]). What git cannot tell is a no.
    fn merged(&self, repo: &str, run: &[Event], base: &str) -> bool {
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

    /// What git shows, in the repository at `repo`, of the whole work of the done run whose events are
    /// `run` on the base it recorded ([`Self::whole_work`]), `as_of` answering when that base was last
    /// brought up to date, asked only where the work is not shown there. A base that names an item
    /// ([`ledger::names_an_item`]) is no main line, so the work is not there; and git cannot tell where
    /// it does not hold the base or the work, the run recorded no base, or git fails.
    pub(crate) fn shown(
        &self,
        repo: &str,
        run: &[Event],
        as_of: impl FnOnce(&str) -> Option<std::time::SystemTime>,
    ) -> Shown {
        let base = runscope::current_run_base(run).unwrap_or_default();
        if ledger::names_an_item(&base) {
            return Shown::NotThere(as_of(&base));
        }
        match self.whole_work(repo, run, &base) {
            Ok(None) => Shown::Nothing,
            Ok(Some((Landing::There, commit))) => Shown::There(commit),
            Ok(Some((Landing::NotThere, _))) => Shown::NotThere(as_of(&base)),
            Ok(Some((Landing::CannotTell, _))) | Err(_) => Shown::CannotTell(as_of(&base)),
        }
    }

    /// [`Self::shown`] with when the base was last brought up to date in the repository at `repo`.
    pub(crate) fn shown_as_of(&self, repo: &str, run: &[Event]) -> Shown {
        let as_of = |base: &str| rigger::worktree::last_brought_up_to_date(repo, base).ok()?;
        self.shown(repo, run, as_of)
    }

    /// What git shows on `base` of what the run whose events are `run` landed itself, with the commit
    /// `base` is at; `None` where that is nothing: it landed no commit, or none that its item did not
    /// hold, or as it was, when it started. It is judged at each commit a piece landed that no other of
    /// them holds, and never at the item's tip, which may hold work that is not the run's or lack some
    /// that is: the whole is there only where all of them are.
    fn whole_work(
        &self,
        repo: &str,
        run: &[Event],
        base: &str,
    ) -> Result<Option<(Landing, String)>, Error> {
        let landed: Vec<String> = landing::landed_commits(run).collect();
        if landed.is_empty() {
            return Ok(None);
        }
        let lacks = |what: &str| Error(format!("the run recorded no {what} this repository holds"));
        let start = runscope::current_run_base_tip(run).ok_or_else(|| lacks("start"))?;
        let mut args = vec!["merge-base", "--independent", &start];
        args.extend(landed.iter().map(String::as_str));
        let last = rigger::worktree::git_output(repo, &args, rigger::worktree::GitOutput::Stdout)
            .map_err(|e| Error(String::from_utf8_lossy(&e).into_owned()))?;
        let last = String::from_utf8_lossy(&last).into_owned();
        let holds = |commit: &str| rigger::worktree::object_id(repo, &format!("{commit}^{{tree}}"));
        let began = holds(&start)?;
        let mut works = Vec::new();
        for commit in last.lines().filter(|commit| *commit != start) {
            if holds(commit)? != began {
                works.push(commit);
            }
        }
        if works.is_empty() {
            return Ok(None);
        }
        let commit = rigger::worktree::ref_commit(repo, base)?.ok_or_else(|| lacks("base"))?;
        let at = ItemAt {
            item: conductor::current_run_item(run),
            start,
            tip: works.join(" "),
            base: commit.clone(),
        };
        let run = runscope::current_run_id(run).unwrap_or_default();
        let landing = self.judged(&run, at, |at| {
            let mut whole = Landing::There;
            for work in &works {
                match rigger::worktree::landed_since(repo, &at.start, work, &at.base)? {
                    Landing::There => {}
                    Landing::NotThere => return Ok(Landing::NotThere),
                    Landing::CannotTell => whole = Landing::CannotTell,
                }
            }
            Ok(whole)
        });
        Ok(Some((landing, commit)))
    }

    /// LOOK FOR EVERY DONE RUN NOT YET FOUND, whichever clone's, on the base that run recorded, in the
    /// repository of the store at `loc`, and record the landing of each whose whole work is there, with
    /// what [`brought`](rigger::worktree::brought) each of its pieces ([`rigger::run_store::record_landing`]). A
    /// run is judged done by the log and the episode archive beside it, where an ended run's plan is, so
    /// an archive that cannot be read, or is not that log's, is an error. `store` is what the watch reads
    /// the log through.
    pub(super) fn record_found(
        &self,
        store: &mut KeptStore,
        loc: &StoreLocation,
        selection: &StoreSelection,
    ) -> Res {
        let done = runscope::landing::DONE_TYPES;
        let done = rigger::eventstore::TypeSelection::Only(&done);
        let (awaited, events) = store.over(loc, selection, handed_stamp(), |store| {
            let awaited = landing::read_awaited(store, conductor::STREAM)?;
            let events = match awaited.first() {
                None => Vec::new(),
                Some(first) => store.read_stream_typed(conductor::STREAM, first.revision, done)?,
            };
            Ok((awaited, events))
        })?;
        if awaited.is_empty() {
            return Ok(());
        }
        let (events, archive) =
            joined_with_archive(&loc.record(), selection, events, None, |store| {
                store.read_stream_typed(conductor::STREAM, 0, done)
            });
        if let Archive::Unreadable { reason } = archive {
            return Err(reason.into());
        }
        let repo = loc.repo_root();
        for start in &awaited {
            let Some(RunStarted { run, .. }) = start.decode() else {
                continue;
            };
            let records = runscope::live::records_of(&events, &run);
            if !runscope::live::is_done(&records) {
                continue;
            }
            if let Shown::There(commit) = self.shown(&repo, &records, |_| None) {
                let base = runscope::current_run_base(&records).unwrap_or_default();
                // Where git fails it names none: a reader asks git of a piece it does not name.
                let pieces =
                    rigger::worktree::brought(&repo, &records, &commit).unwrap_or_default();
                let landed = Landed {
                    run,
                    base,
                    commit,
                    pieces,
                };
                on_the_run(|_, store| {
                    Ok(rigger::run_store::record_landing(store, start, &landed)?)
                })?;
            }
        }
        Ok(())
    }

    /// The answer held for `of`, a repository or a run, while its work stands `at` where it stood, else
    /// `judge`'s, held from then on unless git could not give one.
    fn judged(
        &self,
        of: &str,
        at: ItemAt,
        judge: impl FnOnce(&ItemAt) -> Result<Landing, Error>,
    ) -> Landing {
        // A judgement that panicked left what is held as it was before it.
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, landing)) = held.get(of).filter(|(stood, _)| *stood == at) {
            return *landing;
        }
        let Ok(landing) = judge(&at) else {
            return Landing::CannotTell;
        };
        held.insert(of.to_string(), (at, landing));
        landing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{
        git_ok_with_identity, git_out, init_repo, landed_by_hand, landed_run,
    };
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

    /// A done run git does not show merged has landed where a decision records its landing; decisions
    /// that cannot be read, or that record none of it, leave what git shows.
    #[test]
    fn decisions_that_cannot_be_read_leave_what_git_shows_of_a_landing() {
        let (repo, start, tip) = fast_forwarded(true);
        git_ok_with_identity(repo.path(), &["branch", "-q", "behind", &start]);
        let repo = repo.path().to_str().unwrap();
        let by_hand = |run| Ok(vec![landed_by_hand(run, "behind")]);
        // (the base, the decisions, whether the run has landed)
        let cases = [
            ("behind", by_hand("r1"), true),
            ("behind", by_hand("r0"), false),
            ("behind", Err("the record does not answer"), false),
            ("main", Err("the record does not answer"), true),
        ];
        for (base, decisions, landed) in cases {
            let run = landed_run(base, &start, &tip);
            let case = format!("{base}: {decisions:?}");
            let answer =
                Landings::default().landed(repo, &run, base, || on_record(&run, || decisions));
            assert_eq!(answer, landed, "{case}");
        }
    }

    /// What git shows of the whole work of a done run, by what its pieces landed: it is there, at the
    /// base's commit, only once every piece's is, one a hand landed from a branch of its own included,
    /// whatever became of the item; a run whose pieces left its item as it was has nothing to land;
    /// and where the log or the repository cannot say, git cannot tell. Only of work not shown there is
    /// it asked when the base was brought up to date.
    #[test]
    fn a_runs_work_is_there_only_once_all_its_pieces_landed_is() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| git_ok_with_identity(dir.path(), args);
        let at = |rev: &str| git_out(dir.path(), &["rev-parse", rev]);
        let commit = |on: &str, from: &str, change: &dyn Fn()| {
            git(&["checkout", "-q", "-B", on, from]);
            change();
            git(&["add", "-A"]);
            git(&["commit", "-q", "--allow-empty", "-m", on]);
            at("HEAD")
        };
        let write = |file: &'static str| {
            let path = dir.path().join(file);
            move || std::fs::write(&path, "work\n").unwrap()
        };
        let remove = |file: &'static str| {
            let path = dir.path().join(file);
            move || std::fs::remove_file(&path).unwrap()
        };
        let nothing = || {};
        init_repo(dir.path());
        let start = commit("began", "HEAD", &nothing);
        let a = commit(ITEM, "began", &write("a"));
        let b = commit(ITEM, ITEM, &write("b"));
        let undone = commit("undone", &a, &remove("a"));
        let by_hand = commit("by-hand", "began", &write("c"));
        // The bases, each holding by a squash the files it is named for.
        let empty = commit("none", "began", &nothing);
        let only_a = commit("a", "none", &write("a"));
        let both = commit("ab", "a", &write("b"));
        commit("c", "none", &write("c"));
        let all = commit("abc", "ab", &write("c"));
        // The item with the second piece dropped from it by hand, which a base then took whole.
        commit(ITEM, &b, &remove("b"));
        git(&["branch", "rigger/item/y", "ab"]);
        assert_ne!(empty, start, "premise");

        let run = |base: &str, start: &str, landed: &[&str]| {
            let mut run = landed_run(base, start, landed[0]);
            for commit in &landed[1..] {
                run.extend(landed_run(base, start, commit).pop());
            }
            run
        };
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(7);
        let not_there = || Shown::NotThere(Some(when));
        let cannot_tell = || Shown::CannotTell(Some(when));
        let there = |commit: &str| Shown::There(commit.to_string());
        let no_piece = conductor::REVIEW_ONLY_NO_ARTIFACT;
        // (the case, the run, what git shows of its whole work)
        let cases = [
            (
                "on no base yet",
                run("none", &start, &[&a, &b]),
                not_there(),
            ),
            (
                "the first piece alone",
                run("a", &start, &[&a, &b]),
                cannot_tell(),
            ),
            ("both pieces", run("ab", &start, &[&a, &b]), there(&both)),
            ("one piece", run("a", &start, &[&a]), there(&only_a)),
            (
                "a piece landed by hand alone",
                run("c", &start, &[&a, &b, &by_hand]),
                not_there(),
            ),
            (
                "all but the piece landed by hand",
                run("ab", &start, &[&a, &b, &by_hand]),
                not_there(),
            ),
            (
                "all, a piece landed by hand among them",
                run("abc", &start, &[&a, &b, &by_hand]),
                there(&all),
            ),
            (
                "a run on an item already there that added to it",
                run("ab", &a, &[&b]),
                there(&both),
            ),
            (
                "a review alone",
                run("none", &start, &[no_piece]),
                Shown::Nothing,
            ),
            ("what it began with", run("none", &a, &[&a]), Shown::Nothing),
            (
                "pieces that undo each other",
                run("none", &start, &[&a, &undone]),
                Shown::Nothing,
            ),
            (
                "an item, which holds the work, as its base",
                run("rigger/item/y", &start, &[&a, &b]),
                not_there(),
            ),
            (
                "a base that does not resolve",
                run("gone", &start, &[&a]),
                cannot_tell(),
            ),
            ("no base recorded", run("", &start, &[&a]), cannot_tell()),
            ("no start recorded", run("a", "", &[&a]), cannot_tell()),
            (
                "a commit git does not hold",
                run("a", &start, &["0123456789"]),
                cannot_tell(),
            ),
        ];
        let repo = dir.path().to_str().unwrap();
        for (case, run, shown) in cases {
            let mut asked = Vec::new();
            let landings = Landings::default();
            let as_of = |base: &str| {
                asked.push(base.to_string());
                Some(when)
            };
            assert_eq!(landings.shown(repo, &run, as_of), shown, "{case}");
            let told = matches!(shown, Shown::There(_) | Shown::Nothing);
            let base = runscope::current_run_base(&run).unwrap_or_default();
            assert_eq!(asked, if told { vec![] } else { vec![base] }, "{case}");
        }
        let nowhere = tempfile::tempdir().unwrap();
        let nowhere = nowhere.path().to_str().unwrap();
        let shown = Landings::default().shown(nowhere, &run("a", &start, &[&a]), |_| None);
        assert_eq!(shown, Shown::CannotTell(None), "no repository");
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
