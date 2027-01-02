//! HOW MANY CHANGES REACHED A FILE SINCE THE ACCOUNT THAT STANDS LANDED (spec 221): those somebody answered
//! for of that account, those nobody did, and those of which neither can be told ([`since`]). One change is
//! one other run, however many of its commits reached the file, or one commit of no run on record. A commit
//! is a run's where one of its pieces made it, or where it is the commit of the main line that brought one
//! that changed the file. Which commits those are is git's to show, and the caller's to ask ([`FileLine`]).

use super::{MainLine, Named, Place, Run, Said, Whose};
use crate::eventstore::{Error, Event, EventStore, TypeSelection};
use crate::ledger::{TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED, TYPE_UNIT_STATUS};
use crate::prompt_surface::{fill, PART_CHANGES, PART_CHANGES_UNTOLD, PART_GONE};
use crate::run::accounts::{is_from_before, Existed};
use crate::run::landing::{every_piece, PieceWork};
use crate::run::live::records_of_each;
use crate::run::{current_run_base_tip, TYPE_RUN_STARTED};
use std::collections::BTreeSet;

/// What git shows of one file on a main line, beside what it shows of runs there. `None` is that it cannot
/// tell.
pub trait FileLine: MainLine {
    /// What became of the file that had `names` on `base` after that line's commit `since`; it cannot tell
    /// where the repository lacks that commit, or `base` does not hold it.
    fn reached(&self, base: &str, since: &str, names: &[Named]) -> Option<Reached>;
    /// For each of `commits`, which [`FileLine::reached`] answered of `base` after `since`, those of `works`,
    /// by their places, whose piece made it or whose compensation it is.
    fn made(
        &self,
        base: &str,
        since: &str,
        commits: &[String],
        works: &[PieceWork],
    ) -> Option<Vec<Vec<usize>>>;
    /// Whether `work` changed the file that had `names`.
    fn changed(&self, work: &PieceWork, names: &[Named]) -> Option<bool>;
    /// Whether `base` may hold `work`, which it is not shown to.
    fn may_hold(&self, base: &str, work: &PieceWork) -> bool;
}

/// What became of a file on a main line after one of its commits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reached {
    /// Each commit that changed it and came onto that line since: none that only merges others.
    pub commits: Vec<String>,
    /// Whether that line deleted it and holds it no more.
    pub is_gone: bool,
}

/// What became of a file since the account that stands landed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Since {
    /// Git cannot tell which commit brought that account, or what followed it.
    CannotTell,
    Told {
        changes: Changes,
        is_gone: bool,
    },
}

/// How many changes reached a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Those of a run that answered for the account that stands.
    pub answered: usize,
    pub unanswered: usize,
    /// Those of a run none of whose answers is known to count, though one may: that of a piece whose place
    /// cannot be told, with the commits of no run that may be its, or one given while it could not be told
    /// for which account.
    pub untold: usize,
}

impl Since {
    /// What a person at a terminal and an agent are told of it, line by line.
    pub(super) fn lines(&self) -> Vec<String> {
        let Since::Told { changes, is_gone } = self else {
            return vec![PART_CHANGES_UNTOLD.to_string()];
        };
        let Changes {
            answered,
            unanswered,
            untold,
        } = changes;
        let slots = [
            ("answered", &*answered.to_string()),
            ("unanswered", &unanswered.to_string()),
            ("untold", &untold.to_string()),
        ];
        let gone = is_gone.then(|| PART_GONE.to_string());
        [fill(PART_CHANGES, &slots)]
            .into_iter()
            .chain(gone)
            .collect()
    }
}

/// WHAT BECAME OF THE FILE `path` SINCE the account of it that is `whose` landed, of those `accounts` holds.
/// The records of the runs that answered nothing about it are read off `stream` of `store` only where
/// something reached it.
pub(super) fn since(
    accounts: &super::Accounts,
    store: &dyn EventStore,
    stream: &str,
    line: &dyn FileLine,
    path: &str,
    whose: &Whose,
) -> Result<Since, Error> {
    let own = accounts.runs.iter().find(|run| run.id == whose.run);
    let place = own.and_then(|run| Some((run, run.on_line(line, &whose.unit)?.place)));
    let Some((own, Place::At(landed))) = place else {
        return Ok(Since::CannotTell);
    };
    let names = accounts.names_on(&own.base, path);
    let Some(Reached { commits, is_gone }) = line.reached(&own.base, &landed, names) else {
        return Ok(Since::CannotTell);
    };
    let others = match commits.is_empty() {
        true => Vec::new(),
        false => the_rest(accounts, store, stream)?,
    };
    let runs: Vec<&Run> = accounts.runs.iter().chain(&others).collect();
    let Some(owners) = owners(line, &runs, &own.base, &landed, names, &commits) else {
        return Ok(Since::CannotTell);
    };

    let mut changes = Changes::default();
    // The commits of no run, and those of them that are together one change with a run.
    let of_none: Vec<&String> = (commits.iter().zip(&owners))
        .filter_map(|(commit, runs)| runs.is_empty().then_some(commit))
        .collect();
    let mut with_a_run = BTreeSet::new();
    for (at, run) in runs.iter().enumerate().filter(|(_, run)| run.id != own.id) {
        let said = run.said(line, accounts.names_on(&run.base, path));
        let is_placed = owners.iter().any(|runs| runs.contains(&at));
        let mut cannot_be_told =
            is_placed && (said.iter()).any(|one| one.is_there() && *one.over == Existed::Untold);
        for one in &said {
            let Some(its) = unplaced(line, one, &landed, names, &of_none, is_placed) else {
                continue;
            };
            with_a_run.extend(its);
            cannot_be_told |= !is_placed || !one.is_there();
        }
        if is_placed && said.iter().any(|one| one.answers_for(whose)) {
            changes.answered += 1;
        } else if cannot_be_told {
            changes.untold += 1;
        } else if is_placed {
            changes.unanswered += 1;
        }
    }
    changes.unanswered += of_none.len() - with_a_run.len();
    Ok(Since::Told { changes, is_gone })
}

/// Those of `of_none`, commits of no run that changed the file that had `names`, that may be the work of the
/// piece of `one`, where that came or may have come onto the main line after its commit `landed` and no
/// commit is known to have brought it; `None` for any other. Of one that git does not show there, and of one
/// that left the file as it was, that matters only where there is such a commit, or its run `is_placed` by
/// another piece.
fn unplaced<'c>(
    line: &dyn FileLine,
    one: &Said,
    landed: &str,
    names: &[Named],
    of_none: &[&'c String],
    is_placed: bool,
) -> Option<Vec<&'c String>> {
    let run = one.run;
    let then = match one.on_line.as_ref().map(|on| &on.place) {
        Some(Place::At(_)) => return None,
        Some(Place::ByThen(then)) if line.holds(landed, then) == Some(true) => return None,
        Some(Place::ByThen(then)) => Some(then),
        Some(Place::Untold) | None => None,
    };
    let (_, work) = &run.landed[run.landed(&one.handed_back.unit)?];
    let work = made_on(run, work.as_ref()?);
    let has_changed = line.changed(&work, names) != Some(false);
    if !has_changed && !is_placed {
        return None;
    }
    // What a piece was made on, or merged in, is not how it landed.
    let was_before = |commit: &str| {
        let held = line.holds(&work.tip, commit) == Some(true);
        held || run.began_after(line, commit)
    };
    let may_be_its = |commit: &&&String| {
        has_changed
            && then.is_none_or(|then| line.holds(then, commit) != Some(false))
            && !was_before(commit)
    };
    let its: Vec<&String> = of_none.iter().filter(may_be_its).copied().collect();
    let may_be_there = one.on_line.is_some()
        || ((is_placed || !its.is_empty()) && line.may_hold(&run.base, &work));
    may_be_there.then_some(its)
}

/// The runs on `stream` of `store` that `accounts` does not hold, which answered nothing about the file.
fn the_rest(
    accounts: &super::Accounts,
    store: &dyn EventStore,
    stream: &str,
) -> Result<Vec<Run>, Error> {
    // What says where its pieces landed on its branch ([`every_piece`]).
    let landings = [
        TYPE_RUN_STARTED,
        TYPE_UNIT_STATUS,
        TYPE_UNIT_FAILED,
        TYPE_UNIT_INTEGRATED,
    ];
    let events: Vec<Event> = store.read_stream_typed(stream, 0, TypeSelection::Only(&landings))?;
    let is_held = |id: &str| accounts.runs.iter().any(|run| run.id == id);
    let rest = records_of_each(&events)
        .into_iter()
        .filter(|(id, _)| !is_held(id));
    Ok(rest
        .map(|(id, records)| Run::of(id, records, Vec::new(), &accounts.landings))
        .collect())
}

/// `work`, a piece of `run`, made on what the run began with where no record says on what.
fn made_on(run: &Run, work: &PieceWork) -> PieceWork {
    let from = work.from.clone();
    PieceWork {
        from: from.or_else(|| current_run_base_tip(&run.records)),
        tip: work.tip.clone(),
    }
}

/// For each of `commits`, which reached the file that had `names` on `base` after its commit `landed`, the
/// runs of `runs` it is of, by their places: that of the piece that made it, or else each that it brought a
/// piece of that changed the file.
fn owners(
    line: &dyn FileLine,
    runs: &[&Run],
    base: &str,
    landed: &str,
    names: &[Named],
    commits: &[String],
) -> Option<Vec<BTreeSet<usize>>> {
    if commits.is_empty() {
        return Some(Vec::new());
    }
    let pieces = (runs.iter().enumerate()).flat_map(|(at, run)| {
        every_piece(&run.records)
            .into_iter()
            .map(move |work| (at, work))
    });
    let pieces: Vec<(usize, PieceWork)> = pieces.collect();
    // A piece a run took up as another had landed it is that other's.
    let known: BTreeSet<&str> = (pieces.iter().filter(|(_, work)| work.from.is_some()))
        .map(|(_, work)| &*work.tip)
        .collect();
    let is_its_own = |work: &PieceWork| work.from.is_some() || !known.contains(&*work.tip);
    let (of, works): (Vec<usize>, Vec<PieceWork>) = (pieces.iter())
        .filter(|(_, work)| is_its_own(work))
        .map(|(at, work)| (*at, made_on(runs[*at], work)))
        .unzip();
    let made = line.made(base, landed, commits, &works)?;
    let by = |works: Vec<usize>| works.into_iter().map(|work| of[work]).collect();
    let mut owners: Vec<BTreeSet<usize>> = made.into_iter().map(by).collect();
    let left: Vec<usize> = (0..commits.len())
        .filter(|at| owners[*at].is_empty())
        .collect();
    if left.is_empty() {
        return Some(owners);
    }
    for (at, run) in runs.iter().enumerate() {
        let pieces = run.landed.iter();
        let pieces = pieces.filter_map(|(unit, work)| Some((unit, work.as_ref()?)));
        for (unit, work) in pieces.filter(|(_, work)| is_its_own(work)) {
            let on_record = run.landing.as_ref();
            let named =
                on_record.and_then(|landing| landing.pieces.iter().find(|of| of.unit == *unit));
            let may_be = match (named, on_record) {
                (Some(named), _) => left.iter().any(|at| commits[*at] == named.commit),
                // The whole run was there by then.
                (None, Some(landing)) => line.holds(landed, &landing.commit) != Some(true),
                // Nobody looks for the landing of one from before accounts, as [`super::landing::of`] does
                // not: a project may hold hundreds, and each costs git a walk of the main line. A squash that
                // brought some of it reads as a commit of no run, which answered as little; only one taken by
                // a squash a piece then counts as one change a squash.
                (None, None) => !is_from_before(&run.records),
            };
            if !may_be || line.changed(&made_on(run, work), names) == Some(false) {
                continue;
            }
            let Some(Place::At(place)) = run.on_line(line, unit).map(|on| on.place) else {
                continue;
            };
            let its = left.iter().filter(|at| commits[**at] == place);
            its.for_each(|commit| owners[*commit].extend([at]));
        }
    }
    Some(owners)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{began, landing, log, of, over, piece, starts, tells, FILE};
    use super::super::{Accounts, Standing};
    use super::*;
    use crate::ledger::{META_COMPENSATED, STATUS_INTEGRATE_LANDED};
    use crate::run::accounts::META_ACCOUNTS;
    use crate::run::STREAM;
    use crate::test_support::{ev_value, CountedRead, LineSeen, ReadCountingStore};
    use serde_json::{json, Value};

    /// What is told of [`FILE`] since its account landed over `events`.
    fn told(events: Vec<Event>, line: &LineSeen) -> Since {
        let told = Accounts::show(&log(events), STREAM, line, FILE).unwrap();
        let told = told.expect("some record answers about it");
        assert!(matches!(told.standing, Standing::Stands(_)), "one stands");
        told.since.expect("it was asked")
    }

    /// The piece `named` lands as `tip` and answers nothing.
    fn lands(named: &str, tip: &str) -> Event {
        let (run, unit) = named.split_once('/').unwrap();
        of(
            run,
            ev_value(TYPE_UNIT_INTEGRATED, json!({"id": unit, "commit": tip})),
        )
    }

    /// The piece `named` says that the account given it with `over` holds, and lands as `tip`, if it does.
    fn holds(named: &str, over: Value, tip: Option<&str>) -> Vec<Event> {
        piece(named, ("holds", json!(true)), over, tip)
    }

    /// A CHANGE is one other run, however many of its commits reached the file, or one commit of no run; it has
    /// an answer where that was of the account that stands and its piece is on the main line; and a run that
    /// answered and whose place cannot be told is one with each commit of no run that may be its.
    #[test]
    fn a_change_is_a_run_or_a_commit_of_none() {
        // The account of `q/x` lands at `m1`; `main` goes on to `m6`.
        let line = || LineSeen {
            brought: vec![("x", "m1")],
            history: vec!["m0", "x", "m1", "m2", "m3", "m4", "m5", "m6"],
            ..LineSeen::default()
        };
        let it = || over("q/x");
        let untold = || json!("could not be told");
        let first = || tells("q/x", "x");
        let taken_back = ev_value(TYPE_UNIT_FAILED, json!({"id": "u", "attempts": 1}));
        let taken_back = of("r", taken_back.with_meta(META_COMPENSATED, "a"));
        let mut from_before = starts(&["old"]).remove(0);
        from_before.meta.remove(META_ACCOUNTS);
        // (the case, what follows the account, git, those with an answer, with none and that cannot be told)
        let cases = [
            ("nothing since", vec![], line(), [0, 0, 0]),
            (
                "commits of no run",
                vec![],
                LineSeen {
                    changed: vec!["m1", "m2", "m3"],
                    ..line()
                },
                [0, 2, 0],
            ),
            (
                "three commits of one piece, and one of another of that run",
                [holds("r/u", it(), Some("a")), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2", "m3", "m4", "m5"],
                    made: vec![("m2", "a"), ("m3", "a"), ("m4", "a"), ("m5", "b")],
                    brought: vec![("x", "m1"), ("a", "m4"), ("b", "m5")],
                    ..line()
                },
                [1, 0, 0],
            ),
            (
                "a run that answered nothing, by two commits",
                vec![lands("r/u", "a")],
                LineSeen {
                    changed: vec!["m2", "m3"],
                    made: vec![("m2", "a"), ("m3", "a")],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "a piece taken back in its run, which then landed again",
                [
                    vec![lands("r/u", "a"), taken_back],
                    holds("r/u", it(), Some("b")),
                ]
                .concat(),
                LineSeen {
                    changed: vec!["m2", "m3", "m4"],
                    made: vec![("m2", "a"), ("m3", "a"), ("m4", "b")],
                    brought: vec![("x", "m1"), ("b", "m4")],
                    ..line()
                },
                [1, 0, 0],
            ),
            (
                "the account's own run",
                vec![lands("q/y", "y")],
                LineSeen {
                    changed: vec!["m2", "m3"],
                    made: vec![("m2", "y")],
                    brought: vec![("x", "m1"), ("y", "m3")],
                    ..line()
                },
                [0, 0, 0],
            ),
            (
                "one squash of two runs, one of which answered",
                [holds("r/u", it(), Some("a")), vec![lands("s/w", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2"],
                    brought: vec![("x", "m1"), ("a", "m2"), ("b", "m2")],
                    ..line()
                },
                [1, 1, 0],
            ),
            (
                "one squash of two runs, one of which left the file as it was",
                [holds("r/u", it(), Some("a")), vec![lands("s/w", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2"],
                    brought: vec![("x", "m1"), ("a", "m2"), ("b", "m2")],
                    spares: vec!["b"],
                    ..line()
                },
                [1, 0, 0],
            ),
            (
                "a commit that brought a piece that left the file as it was",
                vec![lands("s/w", "b")],
                LineSeen {
                    changed: vec!["m2"],
                    brought: vec![("x", "m1"), ("b", "m2")],
                    spares: vec!["b"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "a squash of a run from before accounts",
                vec![from_before, lands("old/u", "b")],
                LineSeen {
                    changed: vec!["m2"],
                    brought: vec![("x", "m1"), ("b", "m2")],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "a squash a piece, which a landing on record names",
                vec![
                    lands("s/w", "b"),
                    lands("s/v", "c"),
                    landing("s", "m3", &[["w", "m2"], ["v", "m3"]]),
                ],
                LineSeen {
                    changed: vec!["m2", "m3"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "answers of another account, and of none",
                [
                    holds("r/u", over("z/z"), Some("a")),
                    holds("s/w", json!("none"), Some("b")),
                ]
                .concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("a", "m2"), ("b", "m3")],
                    ..line()
                },
                [0, 2, 0],
            ),
            (
                "a dispute, and an answer of which it could not be told",
                [
                    piece("r/u", ("no_longer", json!("moved")), it(), Some("a")),
                    holds("s/w", untold(), Some("b")),
                ]
                .concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("a", "m2"), ("b", "m3")],
                    ..line()
                },
                [1, 0, 1],
            ),
            (
                "the answer of a piece handed back, another of its run having landed",
                [holds("r/u", it(), None), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    ..line()
                },
                [0, 2, 0],
            ),
            (
                "a run there by a landing that names no piece, a commit before it and one after",
                [holds("r/u", it(), Some("a")), vec![landing("r", "m3", &[])]].concat(),
                LineSeen {
                    changed: vec!["m3", "m4"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "such a run where no commit changed the file",
                [holds("r/u", it(), Some("a")), vec![landing("r", "m3", &[])]].concat(),
                line(),
                [0, 0, 1],
            ),
            (
                "such a run that was there before the account",
                [holds("r/u", it(), Some("a")), vec![landing("r", "m0", &[])]].concat(),
                LineSeen {
                    changed: vec!["m2"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "a run whose base git fails on",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    fails_on: vec!["r"],
                    ..line()
                },
                [0, 0, 1],
            ),
            (
                "two such runs and one commit",
                [holds("r/u", it(), Some("a")), holds("s/w", it(), Some("b"))].concat(),
                LineSeen {
                    changed: vec!["m2"],
                    fails_on: vec!["r", "s"],
                    ..line()
                },
                [0, 0, 2],
            ),
            (
                "a run the main line may hold",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    changed: vec!["m2"],
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 0, 1],
            ),
            (
                "one it may hold where no commit changed the file",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 0, 0],
            ),
            (
                "a run git fails on, a commit it was made on and one since",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    history: vec!["m0", "x", "m1", "m2", "a", "m3", "m4"],
                    changed: vec!["m2", "m3"],
                    fails_on: vec!["r"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "one the main line may hold, a commit it was made on and one since",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    history: vec!["m0", "x", "m1", "m2", "a", "m3", "m4"],
                    changed: vec!["m2", "m3"],
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "one the main line may hold, no commit but one it was made on",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    history: vec!["m0", "x", "m1", "m2", "a", "m3", "m4"],
                    changed: vec!["m2"],
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "one there by a landing that names no piece, a commit it was made on and one since",
                [holds("r/u", it(), Some("a")), vec![landing("r", "m3", &[])]].concat(),
                LineSeen {
                    history: vec!["m0", "x", "m1", "m2", "a", "m3", "m4"],
                    changed: vec!["m2", "m3"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "one whose piece this clone lacks, a commit it began with and one since",
                [vec![began("t", "m2")], holds("t/u", it(), Some("a"))].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    fails_on: vec!["t"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "a run git fails on that left the file as it was",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    changed: vec!["m2"],
                    fails_on: vec!["r"],
                    spares: vec!["a"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "one the main line may hold that left the file as it was",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    changed: vec!["m2"],
                    may_hold: vec!["a"],
                    spares: vec!["a"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "one there by a landing that names no piece that left the file as it was",
                [holds("r/u", it(), Some("a")), vec![landing("r", "m3", &[])]].concat(),
                LineSeen {
                    spares: vec!["a"],
                    ..line()
                },
                [0, 0, 0],
            ),
            (
                "a piece that answered and may be there, by the squash that brought another of its run",
                [holds("r/u", it(), Some("a")), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 0, 1],
            ),
            (
                "such a piece, by a commit beside that which brought the other",
                [holds("r/u", it(), Some("a")), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    may_hold: vec!["a"],
                    ..line()
                },
                [0, 0, 1],
            ),
            (
                "such a piece that left the file as it was",
                [holds("r/u", it(), Some("a")), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    may_hold: vec!["a"],
                    spares: vec!["a"],
                    ..line()
                },
                [0, 1, 1],
            ),
            (
                "a piece that answered and is not there, another of its run being there",
                [holds("r/u", it(), Some("a")), vec![lands("r/v", "b")]].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    ..line()
                },
                [0, 2, 0],
            ),
            (
                "a piece that may be there, another of its run being there and having answered",
                [holds("r/u", it(), Some("a")), holds("r/v", it(), Some("b"))].concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    brought: vec![("x", "m1"), ("b", "m3")],
                    may_hold: vec!["a"],
                    ..line()
                },
                [1, 0, 0],
            ),
            (
                "a piece of an answer of another account, there by a landing that names another of its run",
                [
                    holds("r/u", over("z/z"), Some("a")),
                    vec![lands("r/v", "b"), landing("r", "m3", &[["v", "m3"]])],
                ]
                .concat(),
                LineSeen {
                    changed: vec!["m2", "m3"],
                    ..line()
                },
                [0, 1, 0],
            ),
            (
                "one that is not there",
                holds("r/u", it(), Some("a")),
                LineSeen {
                    changed: vec!["m2"],
                    ..line()
                },
                [0, 1, 0],
            ),
        ];
        for (case, after, line, [answered, unanswered, untold]) in cases {
            let changes = Changes {
                answered,
                unanswered,
                untold,
            };
            let events = [starts(&["q", "r", "s"]), first(), after].concat();
            let is_gone = false;
            assert_eq!(
                told(events, &line),
                Since::Told { changes, is_gone },
                "{case}"
            );
        }
    }

    /// A piece a later run took up as the one that landed it made it is that one's change alone.
    #[test]
    fn a_piece_taken_up_is_the_change_of_the_run_that_made_it() {
        let merged = json!({"id": "u", "status": STATUS_INTEGRATE_LANDED,
            "evidence": {"sha": "a", "pre_merge": "m0"}});
        let merged = of("r", ev_value(TYPE_UNIT_STATUS, merged));
        let events = [
            starts(&["q", "r", "s"]),
            tells("q/x", "x"),
            vec![merged, lands("r/u", "a"), lands("s/u", "a")],
        ];
        // The commit is the piece's own, or the squash that brought it.
        for (made, brought) in [(vec![("m2", "a")], vec![]), (vec![], vec![("a", "m2")])] {
            let line = LineSeen {
                brought: [vec![("x", "m1")], brought].concat(),
                history: vec!["m0", "x", "m1", "m2"],
                changed: vec!["m2"],
                made,
                ..LineSeen::default()
            };
            let Since::Told { changes, .. } = told(events.concat(), &line) else {
                panic!("it can be told");
            };
            assert_eq!(changes.unanswered, 1);
        }
    }

    /// Where nothing says which commit brought the account, or this clone lacks that commit, what followed it
    /// cannot be told; else a file the main line deleted reads so.
    #[test]
    fn what_followed_an_account_is_told_only_of_one_whose_place_is_known() {
        let events = |after: &[Event]| [&starts(&["q"])[..], &tells("q/x", "x"), after].concat();
        let by_hand = [landing("q", "m1", &[])];
        let line = |brought: &[(&'static str, &'static str)], is_gone| LineSeen {
            brought: brought.to_vec(),
            history: vec!["m1", "m2"],
            is_gone,
            ..LineSeen::default()
        };
        let there = |is_gone| Since::Told {
            changes: Changes::default(),
            is_gone,
        };
        // (the case, the landing on record, git, what is told)
        let cases = [
            (
                "no commit known",
                &by_hand[..],
                line(&[], false),
                Since::CannotTell,
            ),
            (
                "a commit this clone lacks",
                &[],
                line(&[("x", "m9")], false),
                Since::CannotTell,
            ),
            (
                "a file still there",
                &[],
                line(&[("x", "m1")], false),
                there(false),
            ),
            (
                "a file deleted since",
                &[],
                line(&[("x", "m1")], true),
                there(true),
            ),
        ];
        for (case, after, line, since) in cases {
            assert_eq!(told(events(after), &line), since, "{case}");
        }
        let none = fill(
            PART_CHANGES,
            &[("answered", "0"), ("unanswered", "0"), ("untold", "0")],
        );
        assert_eq!(Since::CannotTell.lines(), [PART_CHANGES_UNTOLD]);
        assert_eq!(there(false).lines(), [&*none]);
        assert_eq!(there(true).lines(), [&*none, PART_GONE]);
    }

    /// The records of the runs that answered nothing about a file are read only where something reached it.
    #[test]
    fn the_other_runs_are_read_only_where_something_reached_the_file() {
        let log = log([starts(&["q", "r"]), tells("q/x", "x")].concat());
        for (changed, reads) in [(vec![], 3), (vec!["m2"], 4)] {
            let line = LineSeen {
                brought: vec![("x", "m1")],
                history: vec!["m1", "m2"],
                changed,
                ..LineSeen::default()
            };
            let counted = ReadCountingStore::new(&log);
            Accounts::show(&counted, STREAM, &line, FILE).unwrap();
            let made = counted.reads();
            assert_eq!(made.len(), reads);
            let of_the_rest = CountedRead::Typed {
                stream: STREAM.to_string(),
                from: 0,
                only: true,
                types: [
                    TYPE_RUN_STARTED,
                    TYPE_UNIT_STATUS,
                    TYPE_UNIT_FAILED,
                    TYPE_UNIT_INTEGRATED,
                ]
                .map(str::to_string)
                .to_vec(),
                materialized: 4,
            };
            assert_eq!(made.contains(&of_the_rest), reads == 4);
        }
    }
}
