//! WHAT A FILE, OR A WHOLE PART OF THE PROJECT, IS FOR (spec 221). Of a file this is the one read of it: of
//! the accounts the writers of any run told of a file ([`Answer`]), the one that stands, which is the latest on
//! the main line whenever rigger found it there, but that what a writer knew of the file alone never stands
//! over a whole account; with who
//! reviewed it, who confirmed it since and the disputes standing on it; those that are pending, not being
//! on the main line; and those it replaced or that landed beside it ([`Accounts::of`]). By the same rules it
//! answers which account of a file exists for a writer ([`existing`]), which the emit guard records
//! with each answer, so that no reader works it out from times, which the writer is given and by which a
//! file it left changed is told to have no answer that fits ([`Changed::is_silent`]), and which account, or
//! which correction of the owner's, an answer is of ([`answered`]), which its reviewers are given. Where a
//! piece's work came to be is read off its run's records and the landing on record, and, where that does not
//! name it, off git, which is the caller's to ask ([`MainLine`]); a piece that changed nothing is where what it
//! landed on is. A file
//! the main line renamed is read under each name it had there, in the time it had it. What a person or an agent asks for also says how many changes reached the file
//! since the account that stands landed, and whether the main line deleted it ([`Accounts::show`],
//! [`count`]). What `rigger reset --runs` moves off the log changes no answer. It is pure and compiles in
//! the `core` lane, so the terminal and an agent are told the same words ([`FileAccount::lines`]).
//! What a group of the code, a concept or the system is for stands by the same rules, over those accounts
//! that are of it ([`parts`]). WHAT THE OWNER SAYS either is for, his correction (spec 249), stands over all
//! of these until an account written over it, directly or through another, as is recorded with each
//! ([`Said::is_over`]), is on the main line, he accepts the account beside it or he corrects that again ([`which_stands`]), and a file keeps
//! it under the names the main line gives that ([`names_since`]), and by a path that line renamed it away from
//! while no other file is there ([`is_anothers`]); for a writer, by what that line called it where the writer's run
//! left that ([`Writer::then`]). While it stands it is what exists for a writer, unless an
//! account written over it landed in the writer's own run ([`Accounts::exists`]), and what a writer says is
//! refused where it does not name that ([`refuse_unseen`]), which says too whether the id it names was ever a
//! correction of that ([`was_corrected_by`]). What ended each of his corrections is told for a list
//! of them all ([`endings`]), and what a run wrote over his words for its closing account ([`revised`]).

use std::borrow::Cow;
use std::cell::OnceCell;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::iter;
use std::slice;
use std::time::SystemTime;

use super::accounts::{
    answers_of, correction_of, ended_by_the_owner, handed_back, parts_of, refused_for, Answer,
    Corrected, Correction, Existed, HandedBack, PartAnswer, Review, Says, Whose,
};
use super::landing::{self, landed_units, Brought, Landed, PieceWork};
use super::live::{records_of, said_run, standing_starts, started_run};
use super::{
    current_run_base, current_run_base_tip, current_run_id, graph_node_id, read_decisions,
};
use super::{TYPE_RUN_HELD, TYPE_RUN_RELEASED, TYPE_RUN_STARTED};
use crate::eventstore::{utc, Error, Event, EventStore, TypeSelection};
use crate::ledger::{
    names_an_item, TYPE_DAG_RECORDED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::prompt_surface::{
    debug_escaped, fill, ACCOUNT_NOT_IT, ACCOUNT_REFUSED_UNSEEN, ACCOUNT_UNSEEN, PART_ACCEPTED,
    PART_BENEATH, PART_BENEATH_UNTOLD, PART_BESIDE, PART_BY_THE_OWNER, PART_CANNOT_TELL,
    PART_CONFIRMED, PART_CORRECTED, PART_CORRECTED_AGAIN, PART_DISPUTED, PART_GENERATED,
    PART_NOT_RECORDED, PART_ONLY, PART_PENDING, PART_REFUSED, PART_REPLACED, PART_REPLACED_BY,
    PART_REVIEWED, PART_REVIEW_ENDED, PART_REVIEW_OWNER, PART_REVIEW_TO_COME,
    PART_REVIEW_UNDECLARED, PART_SIGHT_UNTOLD, PART_STANDS, PART_UNORDERED, PART_UNSEEN,
    PART_UNSEEN_CORRECTION, PART_UNTOLD, PART_WHOLE, PART_WRITTEN,
};
use crate::questions::stamp;
use crate::reply::unbroken;
use crate::spawn::{unit_of, TYPE_SPAWN_RESULT};

pub mod count;
pub mod parts;

use count::{FileLine, Since};

/// What git shows of the work of runs, of the names of a file and of the files each commit changed, on the
/// main line, which is the base each run recorded, and on a run's own branch; and what files the checkout asked
/// from holds ([`Self::is_here`]). `None` is that it cannot tell, as where it fails or this clone lacks the base.
pub trait MainLine {
    /// Each piece of the run whose records are `run` whose work stands on that run's branch
    /// ([`landed_pieces`](super::landing::landed_pieces)) and that the run's base holds, with the commit of the base that brought it. One
    /// whose commit this clone lacks is left out, as one is that git does not show there.
    fn brought(&self, run: &[Event]) -> Option<Vec<Brought>>;
    /// Whether `commit` is, or has in its history, `earlier`.
    fn holds(&self, commit: &str, earlier: &str) -> Option<bool>;
    /// What each step to the tree of a writer of the run whose records are `run` renamed, the latest first:
    /// the writer's own work, each piece of the run that landed in that tree, and last what the run began
    /// with that its base did not hold. One that shows no writer's tree cannot tell.
    fn renamed(&self, run: &[Event]) -> Option<Vec<Renames>>;
    /// The names the file at `path` of the main line `base`, or the last that was there, has had on that
    /// line's own commits, its latest first: `path` itself where that line never renamed it.
    fn names(&self, base: &str, path: &str) -> Option<Vec<Named>>;
    /// What each commit of `base`, the main line or the commit a run's branch ends at, after its commit `since`
    /// changed, the oldest first; it cannot tell where this clone lacks `since` or `base` does not hold it.
    fn touched(&self, base: &str, since: &str) -> Option<Vec<Touched>>;
    /// The last commit of the main line `base` that held a file at `path`, where that line holds none there now;
    /// none where it does, or never did.
    fn last_held(&self, base: &str, path: &str) -> Option<String>;
    /// The commit at which `commit` left the main line `base`, the last that the histories of both hold: itself,
    /// where that line holds it. It cannot tell where this clone lacks either, or they share none.
    fn met(&self, base: &str, commit: &str) -> Option<String>;
    /// Whether the checkout the reader is in holds a file at `path`.
    fn is_here(&self, path: &str) -> bool;
    /// What was renamed between what `from` and `to` hold, each a commit or a branch: each file's path in the
    /// one and in the other. It cannot tell where this clone lacks either.
    fn moved(&self, from: &str, to: &str) -> Option<Vec<(String, String)>>;
}

/// A path a file had on the main line, and the commit of that line that gave it that name, none where it
/// had no other before.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub path: String,
    pub since: Option<String>,
}

/// What one commit changed ([`MainLine::touched`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Touched {
    pub by: String,
    /// Each file's path before it, where it renamed the file, and its path after, or the one it had where
    /// the commit deleted it.
    pub files: Vec<(Option<String>, String)>,
}

/// What each commit of `base` after its commit `commit` changed, the oldest first ([`MainLine::touched`]).
struct After {
    base: String,
    commit: String,
    touched: Vec<Touched>,
}

impl After {
    /// What came onto `base` after its commit `commit`, where git can tell.
    fn of(line: &dyn MainLine, base: &str, commit: &str) -> Option<Self> {
        line.touched(base, commit).map(|touched| After {
            base: base.to_string(),
            commit: commit.to_string(),
            touched,
        })
    }

    /// What came after its commit `commit`, `None` where that is none of these.
    fn since(&self, commit: &str) -> Option<&[Touched]> {
        if self.commit == commit {
            return Some(&self.touched);
        }
        let at = self.touched.iter().position(|step| step.by == commit)?;
        Some(&self.touched[at + 1..])
    }
}

/// What came onto the main line `base` after its commit `commit`, as far as `since` tells.
fn after<'s>(since: &'s [After], base: &str, commit: &str) -> Option<&'s [Touched]> {
    let mut of_it = since.iter().filter(|after| after.base == base);
    of_it.find_map(|after| after.since(commit))
}

/// Ask `line` what came onto the main line `base` after its commit `commit`, where `since` does not tell.
fn ask_after(since: &mut Vec<After>, line: &dyn MainLine, base: &str, commit: &str) {
    if is_a_main_line(base) && after(since, base, commit).is_none() {
        since.extend(After::of(line, base, commit));
    }
}

/// What one commit renamed: each file's path before it, and after.
fn renamed_by(step: &Touched) -> impl Iterator<Item = (&str, &str)> + Clone {
    let files = step.files.iter();
    files.filter_map(|(was, now)| Some((was.as_deref()?, &**now)))
}

fn pairs(files: &[(String, String)]) -> impl Iterator<Item = (&str, &str)> + Clone {
    files.iter().map(|(was, now)| (&**was, &**now))
}

/// The path the file at `path` had before a step that renamed `files`, each from a path to another; none where
/// that renamed another file away from there, before which this one was not there.
fn before<'n>(
    mut files: impl Iterator<Item = (&'n str, &'n str)> + Clone,
    path: &'n str,
) -> Option<&'n str> {
    let renamed = files.clone().find(|(_, now)| *now == path);
    let was = renamed.map(|(was, _)| was);
    was.or_else(|| (!files.any(|(was, _)| was == path)).then_some(path))
}

/// What one step to a writer's tree renamed ([`MainLine::renamed`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Renames {
    /// The piece that landed by it, none where none did.
    pub by: Option<String>,
    /// Each file's path before it, and after.
    pub files: Vec<(String, String)>,
}

/// What one step renamed: each file's path before it, and after.
type Step<'s> = Vec<(&'s str, &'s str)>;

/// The names the node `id` has had as `steps`, one after another, renamed its file, the first being `id`.
fn names_by<'n>(id: &'n str, steps: &[Step]) -> Vec<Cow<'n, str>> {
    let mut names = vec![Cow::Borrowed(id)];
    for step in steps {
        let last = names.last().map_or(id, |name| &**name);
        let renamed = step.iter().find_map(|(was, now)| {
            let rest = last.strip_prefix(was)?;
            let is_of_it = rest.is_empty() || rest.starts_with([':', '#']);
            is_of_it.then(|| format!("{now}{rest}"))
        });
        names.extend(renamed.map(Cow::Owned));
    }
    names
}

/// What `steps` to a writer's tree renamed, one after another.
fn in_tree(steps: &[Renames]) -> Vec<Step<'_>> {
    let steps = steps.iter().rev();
    steps.map(|step| pairs(&step.files).collect()).collect()
}

/// The types of a run's records this reads beside its decisions.
const LIFE_TYPES: [&str; 11] = [
    TYPE_RUN_STARTED,
    TYPE_RUN_HELD,
    TYPE_RUN_RELEASED,
    TYPE_DAG_RECORDED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_STATUS,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_ESCALATED,
    TYPE_UNIT_RESUMED,
    TYPE_UNIT_INTEGRATED,
    TYPE_SPAWN_RESULT,
];

/// What a file is for, as a person is told of it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileAccount {
    /// The owner's correction that stands, which is then what it is for.
    pub correction: Option<StandingCorrection>,
    /// What is where no correction stands, and lies beside one that does.
    pub standing: Standing,
    /// What became of the file since the account that stands landed, where that was asked
    /// ([`Accounts::show`]).
    pub since: Option<Since>,
    /// Those whose piece is not on the main line, the newest told first, as the next are.
    pub pending: Vec<Account>,
    pub replaced: Vec<Account>,
    /// The owner's corrections that ended, each with what ended it.
    pub ended: Vec<(Correction, Ending)>,
    /// Those of what a writer knew of the file alone that landed beside a whole account, which one of
    /// these never replaces.
    pub beside: Vec<Account>,
}

/// The owner's correction that stands, or that a writer was shown as it stood.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StandingCorrection {
    pub correction: Correction,
    /// Who said since that it still holds, and who that a part of it does not, as of an account
    /// ([`Stands::confirmed`]).
    pub confirmed: Vec<Told>,
    pub disputed: Vec<(Told, String)>,
    /// Whose accounts were written over it, of which none is known to be on the main line while it stands.
    pub written_over: Vec<Whose>,
}

/// What ended a correction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The owner corrected the file or the part again, by the decision of this id, made then.
    Again { id: String, at: SystemTime },
    /// He accepted the account beside it, by that.
    Accepted { id: String, at: SystemTime },
    /// An account written over it, which who is told here told, came onto the main line.
    Replaced(Told),
}

/// A correction of the owner's on record.
struct OnRecord {
    correction: Correction,
    /// Its place among the decisions of the log.
    place: usize,
    /// The first of them by which he ended it by name, by its place.
    named: Option<(usize, Ending)>,
    /// The main line git follows the file it is of along; none of a part, and where git cannot tell.
    along: Option<String>,
    /// The name that file has now, the last of these; none of a part.
    now: Option<String>,
    /// The names the reader may mean it by: those it has had ([`names_since`]), with each path asked by that is
    /// the file's still ([`is_anothers`]), each for a writer as its run left that line ([`Writer::then`]); none of
    /// a part, and to a writer none of a file that came onto that line since.
    names: Vec<String>,
}

impl OnRecord {
    /// The path its file is, or is to be, at now on the main line `base`; none where git does not follow it along
    /// that, or it is gone from there.
    fn now_on(&self, base: &str) -> Option<&str> {
        let is_along = self.along.as_deref() == Some(base);
        self.now.as_deref().filter(|_| is_along)
    }

    /// Whether `other` was recorded with the main line at the same commit, as two that raced each other were. He names
    /// the one that stands as he corrects a part again, so of two made apart, neither naming the other, the record
    /// does not show that the later is of the same.
    fn is_made_with(&self, other: &OnRecord) -> bool {
        self.correction.made_at == other.correction.made_at
    }

    /// Whether `other` is of the same file by the record alone: by one path, made with it.
    fn is_recorded_with(&self, other: &OnRecord) -> bool {
        self.is_made_with(other) && self.correction.of.files() == other.correction.of.files()
    }

    /// Whether `writer` means by its file that has had `names` the one this is of: by one of those it may be known
    /// by ([`Writer::known_by`]); or, where neither was there as the writer's run left the main line, by the path
    /// both have now.
    fn is_of(&self, writer: &Writer, names: &[&str]) -> bool {
        if self.names.is_empty() {
            let is_new = writer.on_main(names).is_none();
            return is_new && self.now.as_deref() == names.first().copied();
        }
        let known = writer.known_by(names);
        self.names.iter().any(|name| known.contains(&&**name))
    }
}

/// The owner's corrections among `decisions`, in their order.
fn corrections(decisions: &[Event]) -> Vec<OnRecord> {
    let mut found: Vec<OnRecord> = Vec::new();
    for (place, event) in decisions.iter().enumerate() {
        let correction = correction_of(event);
        // What ends none is not asked what it ends.
        let ended = (!found.is_empty()).then(|| ended_by_the_owner(event));
        if let Some(ended) = ended.flatten() {
            let (id, at) = (graph_node_id(event).unwrap_or_default(), event.recorded_at);
            let ending = match correction {
                Some(_) => Ending::Again { id, at },
                None => Ending::Accepted { id, at },
            };
            for one in found.iter_mut().filter(|one| one.correction.id == ended) {
                one.named.get_or_insert((place, ending.clone()));
            }
        }
        found.extend(correction.map(|correction| OnRecord {
            correction,
            place,
            named: None,
            along: None,
            now: None,
            names: Vec::new(),
        }));
    }
    found
}

/// WHICH CORRECTION OF ONE FILE OR PART STANDS, of `own`, those of it on record in the order of the log: the
/// last, unless the owner ended it by name or an account written over it is on the main line, the first of which
/// `replaced` answers. Each other ended by the first decision after it by which he did that or corrected the file
/// or the part again, or by such an account where he had not named it, so none that another replaced comes back.
fn which_stands<'r>(
    own: &[&'r OnRecord],
    replaced: impl Fn(&OnRecord) -> Option<Told>,
) -> (Option<&'r OnRecord>, Vec<(Correction, Ending)>) {
    let (mut stands, mut ended) = (None, Vec::new());
    for (at, one) in own.iter().enumerate() {
        let next = own.get(at + 1);
        let named = one.named.as_ref();
        let named = named.filter(|(place, _)| next.is_none_or(|next| *place <= next.place));
        let again = || {
            let Correction { id, at, .. } = &next?.correction;
            let (id, at) = (id.clone(), *at);
            Some(Ending::Again { id, at })
        };
        let ending = named.map(|(_, ending)| ending.clone());
        let ending = ending.or_else(|| replaced(one).map(Ending::Replaced));
        match ending.or_else(again) {
            Some(ending) => ended.push((one.correction.clone(), ending)),
            None => stands = Some(*one),
        }
    }
    (stands, ended)
}

/// The id of `one`, and what ended it, where it is among `ended`.
fn ended_by(one: &OnRecord, ended: Vec<(Correction, Ending)>) -> (String, Option<Ending>) {
    let id = &one.correction.id;
    let its = ended.into_iter().find(|(ended, _)| ended.id == *id);
    (id.clone(), its.map(|(_, ending)| ending))
}

/// The names the file at `path` of a main line has had there by what `steps` of that line changed since, one
/// after another, but those another file had after it. Once another has the one it has now, it is gone. A
/// rename to a path none of them touched before brings that file itself, which was not there yet: git finds
/// one only to a path that held none.
fn names_since(path: &str, steps: &[Touched]) -> Vec<String> {
    let mut names = vec![path.to_string()];
    let mut now = Some(path.to_string());
    let mut is_known = false;
    for Touched { files, .. } in steps {
        let mut moved = files.iter().filter(|(was, _)| was.is_some() && *was == now);
        let moved = moved.next().map(|(_, to)| to.clone());
        // Until one of them touched the path, no name but that is known.
        let arrives = !is_known && moved.is_none();
        // What is at a name it had is its own only where it moved there, or is there still.
        let is_anothers = |name: &String| {
            let its = |was: &Option<String>| match was {
                Some(_) => arrives || *was == now,
                None => moved.is_none() && now.as_ref() == Some(name),
            };
            files.iter().any(|(was, to)| to == name && !its(was))
        };
        names.retain(|name| !is_anothers(name) && Some(name) != moved.as_ref());
        names.extend(moved.clone());
        now = moved.or(now).filter(|now| names.contains(now));
        is_known |= (files.iter()).any(|(was, to)| to == path || was.as_deref() == Some(path));
    }
    names
}

/// What the main line `base` calls now the file it last held at `path`, where it renamed that away; none where
/// it holds one there, has the file no more or never had it, and where git cannot tell.
fn called_now(line: &dyn MainLine, base: &str, path: &str) -> Option<String> {
    let held = is_a_main_line(base).then(|| line.last_held(base, path))??;
    let now = names_since(path, &line.touched(base, &held)?).pop();
    now.filter(|now| now != path)
}

/// WHETHER `path`, WHICH THE MAIN LINE `base` RENAMED A FILE AWAY FROM, that file being `now` there
/// ([`called_now`]), is another file's that line has not got: the reader's checkout holds a file at each, or it
/// holds none at `path` and one of `corrections` is of that other. Else the path is the renamed file's still.
fn is_anothers(
    line: &dyn MainLine,
    corrections: &[OnRecord],
    base: &str,
    path: &str,
    now: &str,
) -> bool {
    match line.is_here(path) {
        true => line.is_here(now),
        false => (corrections.iter()).any(|one| one.now_on(base) == Some(path)),
    }
}

/// The name the main line `base` has now for the file `path` means to the reader, by which the owner's
/// correction of that is recorded, where it is another than `path`: that file was renamed away from there and
/// the path is not another's since ([`is_anothers`]), by the corrections on `stream` of `store`.
fn renamed_to(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    base: &str,
    path: &str,
) -> Result<Option<String>, Error> {
    let Some(now) = called_now(line, base, path) else {
        return Ok(None);
    };
    let corrections = followed(line, &read_decisions(store, stream)?);
    Ok((!is_anothers(line, &corrections, base, path, &now)).then_some(now))
}

/// The owner's corrections of files among `decisions`, each followed along the main line from the commit it
/// was recorded at; where git cannot tell, it is of its path as recorded.
fn followed(line: &dyn MainLine, decisions: &[Event]) -> Vec<OnRecord> {
    let (mut corrections, mut since) = (corrections(decisions), Vec::new());
    corrections.retain_mut(|one| {
        let Corrected::File(Answer { path, .. }) = &one.correction.of else {
            return false;
        };
        let steps = one.correction.made_at.as_ref().and_then(|(base, commit)| {
            ask_after(&mut since, line, base, commit);
            Some((base, after(&since, base, commit)?))
        });
        one.along = steps.map(|(base, _)| base.clone());
        one.names = names_since(path, steps.map_or(&[], |(_, steps)| steps));
        one.now = one.names.last().cloned();
        true
    });
    corrections
}

/// WHAT ENDED EACH OF THE OWNER'S CORRECTIONS ON RECORD, by the id of its record, none of one that stands, by what
/// `stream` of `store` holds and by the rule every reader of a part asks ([`which_stands`]). `line` is asked only
/// where an account was recorded over one of them, so that it may be on the main line. Where it is not, two of files
/// are of one where they have one path and were made together ([`OnRecord::is_made_with`]).
pub fn endings(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
) -> Result<HashMap<String, Option<Ending>>, Error> {
    let decisions = read_decisions(store, stream)?;
    let is_over_a_file = |event| !over_his(answers_of(event), Vec::new()).is_empty();
    let mut endings = match decisions.iter().any(is_over_a_file) {
        true => {
            let files = followed(line, &decisions);
            let files = Accounts::read_with(store, stream, line, &decisions, files, &[])?;
            files.map_or_else(HashMap::new, |files| files.endings())
        }
        false => {
            let mut files = corrections(&decisions);
            files.retain(|one| matches!(one.correction.of, Corrected::File(_)));
            let ending = |one: &OnRecord| {
                let own = files.iter().filter(|other| other.is_recorded_with(one));
                ended_by(one, which_stands(&own.collect::<Vec<_>>(), |_| None).1)
            };
            files.iter().map(ending).collect()
        }
    };

    let is_over_a_part = |event: &&Event| !over_his(Vec::new(), parts_of(event)).is_empty();
    let over_parts = decisions.iter().filter(is_over_a_part);
    let over_parts: HashSet<&str> =
        (over_parts.filter_map(|event| said_run(event).flatten())).collect();
    endings.extend(parts::endings(
        store,
        stream,
        line,
        &decisions,
        &over_parts,
    )?);
    Ok(endings)
}

/// Which account of a file stands, or what exists of it for a writer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Standing {
    /// None is on the main line.
    #[default]
    NotRecorded,
    /// None of these: neither git nor a landing on record tells which is the latest on the main line, or,
    /// of one, that it is there. Of none, git does not tell a writer what the file was called before, by
    /// which it may have one.
    CannotTell(Vec<Account>),
    Stands(Stands),
    /// The owner's correction exists for the writer, in place of whatever account lies beneath it.
    Corrected(StandingCorrection),
}

impl Standing {
    /// The id of the correction it is, and the account that stands, or each of those one of which does; neither
    /// where there is none.
    fn which(&self) -> (Option<&str>, &[Account]) {
        match self {
            Standing::Stands(stands) => (None, slice::from_ref(&stands.account)),
            Standing::CannotTell(each) => (None, each),
            Standing::NotRecorded => (None, &[]),
            Standing::Corrected(of) => (Some(&of.correction.id), &[]),
        }
    }
}

/// The account that stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stands {
    pub account: Account,
    /// What its writer saw of the account it replaced.
    pub sight: Sight,
    /// Who said since that it still holds, and who that a part of it does not, which, and why: each of a
    /// piece that is on the main line, the newest told first.
    pub confirmed: Vec<Told>,
    pub disputed: Vec<(Told, String)>,
}

/// What the writer of an account saw of the one it replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sight {
    /// It was given that one, or replaced none.
    Clear,
    /// It was given another or none, and not this one, or these where they have no order.
    Without(Vec<Whose>),
    /// Which one it was given could not be told when it wrote.
    Untold,
}

/// An account of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub form: Form,
    pub words: String,
    pub told: Told,
    pub review: Review,
    /// The id of the owner's correction it was written over, directly or through others ([`Existed::correction`]).
    pub correction: Option<String>,
}

/// What the words of an [`Account`] are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    /// What the file is for.
    Whole,
    /// What its writer knew of a file that had no account.
    Only,
    /// What the file says of itself, which nobody writes.
    Generated,
}

/// Who told something of a file: whose piece it is of, by which session, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Told {
    pub whose: Whose,
    pub by: String,
    pub at: SystemTime,
}

/// A writer, as what exists for it depends on it: its run, and what each step to its tree renamed
/// ([`MainLine::renamed`]).
#[derive(Default)]
pub struct Writer {
    run: String,
    /// The base its run recorded and the commit that began at.
    began: Option<(String, String)>,
    /// What came onto that base since the run left it, once asked.
    since: OnceCell<Option<After>>,
    renamed: Option<Vec<Renames>>,
}

impl Writer {
    /// A writer of the run whose records are `run`, whose tree `line` shows.
    pub fn of(line: &dyn MainLine, run: &[Event]) -> Self {
        Writer {
            run: current_run_id(run).unwrap_or_default(),
            began: current_run_base(run).zip(current_run_base_tip(run)),
            since: OnceCell::new(),
            renamed: line.renamed(run),
        }
    }

    /// WHAT THE FILE THE MAIN LINE `base` HAS AT `now` WAS CALLED WHERE THIS WRITER'S RUN LEFT THAT LINE, every
    /// rename that line made since undone; none where it was not there yet and another file had that name. It is
    /// `now` where git cannot tell, and where the writer's tree holds both files by the names that line has for
    /// them now and no step to it gave it either, as it does once it took those commits of the line on.
    fn then(&self, line: &dyn MainLine, base: &str, now: &str) -> Option<String> {
        let since = self.since.get_or_init(|| {
            let (base, began) = self.began.as_ref()?;
            let left = is_a_main_line(base).then(|| line.met(base, began))??;
            After::of(line, base, &left)
        });
        let since = since.as_ref().filter(|since| since.base == base);
        let steps = since.map_or(&[][..], |since| &since.touched);
        let mut undone = steps.iter().rev();
        let was = undone.try_fold(now, |name, step| before(renamed_by(step), name));
        let was = was.map(str::to_string);
        // The name of the other file: the one this had its name from, or the one that had this name.
        let other = was.clone().or_else(|| names_since(now, steps).pop());
        let has = |name: &str| line.is_here(name) && self.on_main(&self.names(name)) == Some(name);
        let took_both = other.is_some_and(|other| other != now && has(now) && has(&other));
        match took_both {
            true => Some(now.to_string()),
            false => was,
        }
    }

    /// The writer of the piece `unit` of that run as its tree was once the piece had landed in it, where it
    /// has: what landed in the tree since is no step of its.
    pub fn once_landed(mut self, unit: &str) -> Self {
        let since = self.landing_of(unit).unwrap_or_default();
        if let Some(steps) = &mut self.renamed {
            steps.drain(..since);
        }
        self
    }

    /// The path in its tree, which `line` shows, of the file that the piece `unit` of its run left at `path` as it
    /// landed there; none where that file is gone, though another has its path now; and `path` where what the piece
    /// landed is not shown to be in that tree.
    fn now(&self, line: &dyn MainLine, unit: &str, path: &str) -> Option<String> {
        let Some(landed) = self.landing_of(unit) else {
            return Some(path.to_string());
        };
        let now = names_by(path, &in_tree(&self.steps()[..landed]))
            .pop()?
            .into_owned();
        let is_it = self.called(&self.names(&now), unit) == Some(path);
        (is_it && line.is_here(&now)).then_some(now)
    }

    fn steps(&self) -> &[Renames] {
        self.renamed.as_deref().unwrap_or_default()
    }

    /// Which of its steps the piece `unit` landed by, if any.
    fn landing_of(&self, unit: &str) -> Option<usize> {
        let mut steps = self.steps().iter();
        steps.position(|step| step.by.as_deref() == Some(unit))
    }

    /// The path the file at `path` of its tree had after each step to that tree, and last before the first of
    /// them, the latest first. Before a step that renamed another file away from its path it was not there; but
    /// by a path its own work renamed a file away from, that file is asked about.
    fn names<'p>(&'p self, path: &'p str) -> Vec<&'p str> {
        let mut steps = self.steps().iter().enumerate();
        let was = |name: &&'p str| {
            let (at, Renames { files, .. }) = steps.next()?;
            before(pairs(files), name).or_else(|| (at == 0).then_some(*name))
        };
        iter::successors(Some(path), was).collect()
    }

    /// The one of its `names` the file had once the piece `unit` of its run had landed; for one that did not
    /// land in its tree, the one it had as its own work began.
    fn called<'p>(&self, names: &[&'p str], unit: &str) -> Option<&'p str> {
        let began = self.steps().len().min(1);
        names.get(self.landing_of(unit).unwrap_or(began)).copied()
    }

    /// The one of its `names` the file had where the run left the main line.
    fn on_main<'p>(&self, names: &[&'p str]) -> Option<&'p str> {
        names.get(self.steps().len()).copied()
    }

    /// Those of its `names` by which a correction of the owner's is of the file: the one it had where the run left
    /// the main line, and each its tree gave it since that no step until then had renamed another file away from,
    /// as he may have read that tree.
    fn known_by<'p>(&self, names: &[&'p str]) -> Vec<&'p str> {
        let is_its = |(at, name): &(usize, &&str)| {
            let mut until = self.steps().iter().skip(*at).flat_map(|step| &step.files);
            !until.any(|(was, _)| was == **name)
        };
        let names = names.iter().enumerate().filter(is_its);
        names.map(|(_, name)| *name).collect()
    }

    /// What exists for it of a file of which no account is found.
    fn none_found(&self) -> Standing {
        match self.renamed {
            Some(_) => Standing::NotRecorded,
            None => Standing::CannotTell(Vec::new()),
        }
    }
}

/// WHICH ACCOUNT OF EACH FILE OF `paths` EXISTS FOR `writer`, by what the runs on `stream` of `store` say,
/// `line` answering what git shows: that of the last piece of its own run to have landed one on the run's
/// branch, a whole one where any did, else the one that stands on the main line, each by the path the file
/// had there; with the disputes on it that are on the main line or that its own run landed. While a correction
/// of the owner's stands, that is what exists, unless its own run landed an account written over it. Where git
/// cannot tell what was renamed, one found by the path it has now is its own, and whether there is another
/// cannot be told.
pub fn existing(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    writer: &Writer,
    paths: &[&str],
) -> Result<Vec<Standing>, Error> {
    let names: Vec<Vec<&str>> = paths.iter().map(|path| writer.names(path)).collect();
    let told = Accounts::read_for(Some(writer), store, stream, line, &names.concat())?;
    let exists = |names: &Vec<&str>| {
        let told = told.as_ref().map(|told| told.for_writer(writer, names));
        told.unwrap_or_else(|| writer.none_found())
    };
    Ok(names.iter().map(exists).collect())
}

/// WHAT EACH OF `answers`, given by `writer`, IS OF, read as [`existing`] is: the owner's correction it was
/// recorded over, whatever became of that since; and of those that say that an account holds or holds no longer,
/// the one recorded with the answer, or what exists now where which could not be told, if one does.
pub fn answered(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    writer: &Writer,
    answers: &[Answer],
) -> Result<Vec<Option<Standing>>, Error> {
    let is_of_an_account = |answer: &Answer| matches!(answer.says, Says::Holds | Says::NoLonger(_));
    let is_of_one = |answer: &&Answer| {
        is_of_an_account(answer) || matches!(answer.over, Existed::Correction(_))
    };
    let names = (answers.iter().filter(is_of_one)).flat_map(|answer| writer.names(&answer.path));
    let names: Vec<&str> = names.collect();
    let told = match names.is_empty() {
        true => None,
        false => Accounts::read_for(Some(writer), store, stream, line, &names)?,
    };
    let of = |answer: &Answer| {
        let told = told.as_ref().filter(|_| is_of_one(&answer))?;
        let names = writer.names(&answer.path);
        let said = told.said_to(writer, &names);
        let given = match &answer.over {
            Existed::Account { whose, .. } => {
                let mut recorded = said.iter().filter(|one| one.whose() == *whose);
                let account = recorded.find_map(Said::account);
                let given = |account| told.given(writer, account, Sight::Clear, &said);
                account.map(given).map(Standing::Stands)
            }
            Existed::Correction(id) => {
                let mut corrections = told.corrections.iter().map(|one| &one.correction);
                let recorded = corrections.find(|one| one.id == *id);
                let given = |one| StandingCorrection::of(one, &said, Some(writer));
                recorded.map(given).map(Standing::Corrected)
            }
            Existed::None | Existed::Untold => None,
        };
        given.or_else(|| {
            let exists = told.for_writer(writer, &names);
            let is_one = matches!(exists, Standing::Stands(_) | Standing::Corrected(_));
            (is_one && is_of_an_account(answer)).then_some(exists)
        })
    };
    Ok(answers.iter().map(of).collect())
}

/// WHETHER `id` IS OR WAS THE OWNER'S CORRECTION of the file `writer` means by `path`, standing or ended, `line`
/// answering what git shows.
pub fn was_corrected_by(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    writer: &Writer,
    path: &str,
    id: &str,
) -> Result<bool, Error> {
    let decisions = read_decisions(store, stream)?;
    let names = writer.names(path);
    let corrections = Accounts::corrections_of(line, &decisions, Some(writer), &names);
    let is_it = |one: &OnRecord| one.correction.id == id && one.is_of(writer, &names);
    Ok(corrections.iter().any(is_it))
}

/// An account of a file or a part that a run wrote over the owner's correction of that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Revised {
    /// The piece of the run that wrote it.
    pub unit: String,
    /// How the file or the part is called.
    pub part: String,
    /// His words, and those of the account.
    pub owners: String,
    pub words: String,
}

/// WHAT THE RUN WHOSE RECORDS ARE `run` WROTE OVER THE OWNER'S WORDS (spec 249), for its closing account to say: of
/// each file and part he corrected, the account that now exists for the run where a piece of it landed that over
/// his correction, directly or through another account of the run ([`landed_over`]), in the order those landed.
/// Nothing of one he has corrected again since, or accepted the account beside, nor of a file that is gone. A part
/// whose members moved on is told of too, since his correction ends by that account all the same. `line` shows the
/// tree of who is told, and is asked only where there is such an account.
pub fn revised(
    store: &dyn EventStore,
    stream: &str,
    line: &dyn MainLine,
    run: &[Event],
) -> Result<Vec<Revised>, Error> {
    let landed = landed_over(run);
    if landed.is_empty() {
        return Ok(Vec::new());
    }
    let decisions = read_decisions(store, stream)?;
    let (all, writer) = (corrections(&decisions), Writer::of(line, run));
    let told = |(unit, id, wrote): (String, String, Corrected)| {
        let his = all.iter().find(|one| one.correction.id == id)?;
        let is_since = |one: &OnRecord| one.place > his.place;
        let (part, is_corrected_again) = match (&wrote, &his.correction.of) {
            (Corrected::File(Answer { path, .. }), _) => {
                let path = writer.now(line, &unit, path)?;
                let names = writer.names(&path);
                let of_it = Accounts::corrections_of(line, &decisions, Some(&writer), &names);
                let is_again = |one: &OnRecord| is_since(one) && one.is_of(&writer, &names);
                let is_corrected_again = of_it.iter().any(is_again);
                (path, is_corrected_again)
            }
            (Corrected::Part(part), Corrected::Part(his)) => {
                let is_of_it = |one: &OnRecord| match &one.correction.of {
                    Corrected::Part(of) => parts::are_of_one(of, his),
                    Corrected::File(_) => false,
                };
                let is_again = |one: &OnRecord| is_since(one) && is_of_it(one);
                (part.named(), all.iter().any(is_again))
            }
            (Corrected::Part(_), Corrected::File(_)) => return None,
        };
        (his.named.is_none() && !is_corrected_again).then(|| Revised {
            unit,
            part,
            owners: his.correction.of.words().to_string(),
            words: wrote.words().to_string(),
        })
    };
    Ok(landed.into_iter().filter_map(told).collect())
}

/// The last account of each file and part that the run whose records are `run` landed over a correction of the
/// owner's, in the order they landed: the piece, the id of the correction and what it says of which; but where it
/// was written over what another run had put in place of his words, which this one then did not revise.
fn landed_over(run: &[Event]) -> Vec<(String, String, Corrected)> {
    let id = current_run_id(run).unwrap_or_default();
    // Each piece whose latest account over a correction is over that itself or another such of the run.
    let mut revising: BTreeSet<(String, String)> = BTreeSet::new();
    for event in run {
        let Some(unit) = stamp(event).and_then(unit_of) else {
            continue;
        };
        for (correction, wrote) in over_his(answers_of(event), parts_of(event)) {
            let is_through = |whose: &Whose| {
                let of = (whose.unit.clone(), correction.clone());
                whose.run == id && revising.contains(&of)
            };
            let is_revising = match wrote.over() {
                Existed::Correction(_) => true,
                over => over.whose().is_some_and(is_through),
            };
            let of = (unit.to_string(), correction);
            match is_revising {
                true => revising.insert(of),
                false => revising.remove(&of),
            };
        }
    }
    if revising.is_empty() {
        return Vec::new();
    }
    let mut landed: Vec<(String, String, Corrected)> = Vec::new();
    let handed_back = handed_back(run, false);
    for (unit, _) in landed_units(run) {
        let its = handed_back.iter().filter(|of| of.unit == unit);
        for (correction, wrote) in its.flat_map(|of| over_his(of.answers.clone(), of.parts.clone()))
        {
            landed.retain(|(_, before, _)| *before != correction);
            landed.push((unit.clone(), correction, wrote));
        }
    }
    landed.retain(|(unit, correction, _)| revising.contains(&(unit.clone(), correction.clone())));
    landed
}

/// Each account among `answers` and `parts` that was written over a correction of the owner's, directly or through
/// others, with the id of that.
fn over_his(answers: Vec<Answer>, parts: Vec<PartAnswer>) -> Vec<(String, Corrected)> {
    let answers = answers.into_iter().map(Corrected::File);
    let each = answers.chain(parts.into_iter().map(Corrected::Part));
    let over_his = each.filter(|of| of.says().is_whole());
    let over_his = over_his.filter_map(|of| Some((of.over().correction()?.to_string(), of)));
    over_his.collect()
}

/// A refusal of the emit guard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// What the one that emitted the record is told.
    pub why: String,
    /// Each entry of an account it refuses for want of what exists ([`refuse_unseen`]); none where it refuses
    /// anything else.
    pub unseen: Vec<Unseen>,
}

impl From<String> for Refusal {
    fn from(why: String) -> Self {
        Refusal {
            why,
            unseen: Vec::new(),
        }
    }
}

/// What an account says of a file or a part without what exists of it in front of its writer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unseen {
    /// How the file or the part is called.
    pub part: String,
    /// What the refusal says of it.
    pub told: String,
    /// What exists of it for the writer.
    pub exists: Standing,
    /// Whether it names an id that was never a correction of that file or part.
    pub is_made_up: bool,
}

/// THE EMIT GUARD'S REFUSAL OF WHAT A WRITER SAYS OF A FILE OR A PART WITHOUT WHAT EXISTS OF IT IN FRONT OF IT
/// (spec 249): of `event`, its account, where one of `entries` is not right, each how the file or the part is
/// called, the correction its entry names, if any, and what exists of it for the writer. Where that is the
/// owner's correction, an entry names that one; where it is anything else, or nothing, none; and where nothing
/// could be told of what exists, whichever it names is taken, as no one can say that it is another. The one
/// refusal tells each entry that is not right, with what exists; of one that names an id, `was_his` answers, by
/// its place among `entries`, whether that is or was a correction of it, or why that could not be read.
pub fn refuse_unseen<'e>(
    event: &Event,
    entries: impl IntoIterator<Item = (String, Option<&'e str>, &'e Standing)>,
    was_his: impl Fn(usize, &str) -> Result<bool, String>,
) -> Result<(), Refusal> {
    let mut unseen = Vec::new();
    for (at, (part, named, exists)) in entries.into_iter().enumerate() {
        let (text, correction) = match (exists, named) {
            (Standing::Corrected(of), named) if named == Some(&of.correction.id) => continue,
            (Standing::Corrected(of), _) => (ACCOUNT_UNSEEN, of.correction.id.clone()),
            (Standing::CannotTell(each), _) if each.is_empty() => continue,
            (_, Some(named)) => (ACCOUNT_NOT_IT, debug_escaped(named)),
            (_, None) => continue,
        };
        let slots = [
            ("part", &*part),
            ("correction", &correction),
            ("told", &exists.lines().join("\n")),
        ];
        unseen.push(Unseen {
            told: fill(text, &slots),
            part,
            exists: exists.clone(),
            is_made_up: match named {
                Some(id) => !was_his(at, id)?,
                None => false,
            },
        });
    }
    if unseen.is_empty() {
        return Ok(());
    }
    let entries: Vec<&str> = unseen.iter().map(|one| &*one.told).collect();
    let entries = ("entries", &*entries.join("\n"));
    let why = refused_for(event, ACCOUNT_REFUSED_UNSEEN, entries);
    Err(Refusal { why, unseen })
}

/// A file a piece of work left changed, one it deleted apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changed {
    /// From the top of the repository, a renamed one's path now.
    pub path: String,
    /// Whether it was there before the work, under this path or another.
    pub was_there: bool,
}

impl Changed {
    /// WHETHER ITS WRITER IS SILENT ON IT: none of `answers` is about it and fits, where `exists` is what now
    /// exists of it for that writer, and it does not read `generated`, which wants none. That the account
    /// that exists holds, or holds no longer, fits where one existed; what is known of the file, or that it
    /// is left without an account, where none did and the file was there before; any other answer fits. Which
    /// existed is what was recorded with the answer, and what exists now only where that could not be told:
    /// of two with no order none is there to confirm and none is wanting, and that one only may be there is
    /// held against no answer. The owner's correction counts as an account does.
    pub fn is_silent(&self, answers: &[Answer], exists: &Standing) -> bool {
        if matches!(exists, Standing::Stands(stands) if stands.account.form == Form::Generated) {
            return false;
        }
        let Some(answer) = answers.iter().find(|answer| answer.path == self.path) else {
            return true;
        };
        let (had_one, had_none) = match (&answer.over, exists) {
            (Existed::Account { .. } | Existed::Correction(_), _)
            | (Existed::Untold, Standing::Stands(_) | Standing::Corrected(_)) => (true, false),
            (Existed::None, _) | (Existed::Untold, Standing::NotRecorded) => (false, true),
            (Existed::Untold, Standing::CannotTell(each)) => (each.len() < 2, each.len() < 2),
        };
        !match answer.says {
            Says::Account(_) | Says::Generated(_) => true,
            Says::Holds | Says::NoLonger(_) => had_one,
            Says::Only(_) | Says::NotRecorded => had_none && self.was_there,
        }
    }
}

/// What every run on the log that told something of some files says of them.
pub struct Accounts<'l> {
    line: &'l dyn MainLine,
    runs: Vec<Run>,
    /// The names of each file asked about, by the base they are of and the path it was asked by.
    names: Vec<(String, String, Vec<Named>)>,
    /// Each landing on record.
    landings: Vec<Event>,
    /// The owner's corrections of files, or of parts, in the order of the log.
    corrections: Vec<OnRecord>,
}

/// A run that did.
struct Run {
    id: String,
    /// The base it recorded, empty where it recorded none.
    base: String,
    records: Vec<Event>,
    handed_back: Vec<HandedBack>,
    landed: Vec<(String, Option<PieceWork>)>,
    /// Its landing on record.
    landing: Option<Landed>,
    /// What git shows of it, once asked.
    brought: OnceCell<Option<Vec<Brought>>>,
    /// What came onto its own branch since the first piece that changed anything there, once asked.
    branch: OnceCell<Option<After>>,
}

/// Where a piece is on the main line.
enum Place {
    /// This commit brought it.
    At(String),
    /// It was there by this commit, its run's landing says, and nothing says which brought it.
    ByThen(String),
    /// It may be there: git cannot tell.
    Untold,
}

/// A piece that is on the main line, or may be: its place there, its place in the order its run landed
/// its pieces in, and the commit it landed as, or landed on where it changed nothing, none where that is what
/// its run began with.
struct OnLine<'a> {
    place: Place,
    landed: usize,
    tip: Option<&'a str>,
}

impl OnLine<'_> {
    /// The commit that brought it, where that is known.
    fn at(&self) -> Option<&str> {
        match &self.place {
            Place::At(commit) => Some(commit),
            _ => None,
        }
    }

    /// The commit by which it was there, where one is known.
    fn by(&self) -> Option<&str> {
        match &self.place {
            Place::At(commit) | Place::ByThen(commit) => Some(commit),
            Place::Untold => None,
        }
    }
}

/// What one piece says of a file or a part.
struct Said<'a> {
    run: &'a Run,
    handed_back: &'a HandedBack,
    says: &'a Says,
    /// Which account of it existed for the piece's writer.
    over: &'a Existed,
    /// Where the piece is on the main line, `None` where it is not.
    on_line: Option<OnLine<'a>>,
}

impl Run {
    /// The run `id` whose records are `records`, `handed_back` its pieces' hand-backs and its landing among
    /// `landings`.
    fn of(
        id: String,
        records: Vec<Event>,
        handed_back: Vec<HandedBack>,
        landings: &[Event],
    ) -> Run {
        Run {
            base: current_run_base(&records).unwrap_or_default(),
            handed_back,
            landed: landed_units(&records),
            landing: landing::recorded(landings, &id).map(|found| found.landed),
            brought: OnceCell::new(),
            branch: OnceCell::new(),
            id,
            records,
        }
    }

    /// The place of the piece `unit` in the order this run landed its pieces in, `None` for one that
    /// landed in it no more.
    fn landed(&self, unit: &str) -> Option<usize> {
        self.landed.iter().position(|(piece, _)| piece == unit)
    }

    /// The commit this run's branch was at once as many pieces had landed in it as `many`, `None` where none of
    /// those changed anything.
    fn tip(&self, many: usize) -> Option<&str> {
        let mut works = (self.landed[..many].iter().rev()).filter_map(|(_, work)| work.as_ref());
        works.next().map(|work| &*work.tip)
    }

    /// The commit the piece `unit` left this run's branch at as it landed, `None` for one that landed in it no
    /// more, or changed nothing ahead of any that did.
    fn left(&self, unit: &str) -> Option<&str> {
        self.tip(self.landed(unit)? + 1)
    }

    /// What each commit of this run's branch since the piece `unit` left it changed, the oldest first; `None`
    /// for a piece that left it nowhere ([`Self::left`]), and where git cannot tell.
    fn since(&self, line: &dyn MainLine, unit: &str) -> Option<&[Touched]> {
        let left = self.left(unit)?;
        let branch = self.branch.get_or_init(|| {
            let first = self.landed.iter().find_map(|(_, work)| work.as_ref())?;
            After::of(line, self.tip(self.landed.len())?, &first.tip)
        });
        branch.as_ref()?.since(left)
    }

    /// Where the piece `unit` is on the main line: by the landing on record where that names it, else by
    /// git; and where git does not show it there, by that landing, which says that the whole run is. One that
    /// changed nothing is where what it landed on is ([`Self::beneath`]).
    fn on_line(&self, line: &dyn MainLine, unit: &str) -> Option<OnLine<'_>> {
        let landed = self.landed(unit)?;
        let Some(work) = &self.landed[landed].1 else {
            return self.beneath(line, landed);
        };
        let named = |pieces: &[Brought]| {
            let piece = pieces.iter().find(|piece| piece.unit == unit);
            piece.map(|piece| Place::At(piece.commit.clone()))
        };
        let on_record_at = self
            .landing
            .as_ref()
            .and_then(|landing| named(&landing.pieces));
        let place = on_record_at.or_else(|| {
            match self.brought.get_or_init(|| line.brought(&self.records)) {
                Some(brought) => named(brought).or_else(|| self.by_then()),
                None => self.by_then().or(Some(Place::Untold)),
            }
        })?;
        Some(OnLine {
            place,
            landed,
            tip: Some(&work.tip),
        })
    }

    /// Where what the piece at `landed` of this run landed on is: the piece that landed before it, or, where none
    /// stands, what the run began with.
    fn beneath(&self, line: &dyn MainLine, landed: usize) -> Option<OnLine<'_>> {
        if let Some((unit, _)) = self.landed[..landed].last() {
            let on_line = self.on_line(line, unit)?;
            return Some(OnLine { landed, ..on_line });
        }
        let began = current_run_base_tip(&self.records).filter(|_| is_a_main_line(&self.base))?;
        let place = match line.holds(&self.base, &began) {
            Some(true) => Place::At(began),
            Some(false) => self.by_then()?,
            None => self.by_then().unwrap_or(Place::Untold),
        };
        Some(OnLine {
            place,
            landed,
            tip: None,
        })
    }

    /// That all of this run was there by its landing, where one is on record.
    fn by_then(&self) -> Option<Place> {
        let landing = self.landing.as_ref()?;
        Some(Place::ByThen(landing.commit.clone()))
    }

    /// What the last hand-back of each piece of this run answers about the file that had `names`, and that the
    /// owner's corrections of the ids `corrected` are of: by the latest of them it answers about that the file had
    /// while the piece was made and landed; or, by any other, as one the file had in this run alone, what was
    /// recorded over one of these, directly or through others.
    fn said<'a>(
        &'a self,
        line: &dyn MainLine,
        names: &[Named],
        corrected: &[&str],
    ) -> Vec<Said<'a>> {
        let of_piece = |handed_back: &'a HandedBack| {
            let answer = |name: &Named| {
                let mut answers = handed_back.answers.iter();
                answers.find(|answer| answer.path == name.path)
            };
            let over_his = handed_back.answers.iter().find(|answer| {
                let over = answer.over.correction();
                over.is_some_and(|id| corrected.contains(&id))
            });
            if over_his.is_none() && !names.iter().any(|name| answer(name).is_some()) {
                return None;
            }
            let on_line = self.on_line(line, &handed_back.unit);
            let place = on_line.as_ref().and_then(OnLine::by);
            // Each name with the commit by which the file had lost it.
            let lost = [None]
                .into_iter()
                .chain(names.iter().map(|name| name.since.as_ref()));
            let had = names.iter().zip(lost).filter(|(name, lost)| {
                let before_it = (place.zip(name.since.as_ref()))
                    .is_some_and(|(place, given)| line.holds(place, given) == Some(false));
                let after_it = lost.is_some_and(|lost| self.began_after(line, lost));
                !before_it && !after_it
            });
            let answer = { had }.find_map(|(name, _)| answer(name)).or(over_his)?;
            Some(Said {
                run: self,
                handed_back,
                says: &answer.says,
                over: &answer.over,
                on_line,
            })
        };
        self.handed_back.iter().filter_map(of_piece).collect()
    }

    /// Whether this run is known to have begun on work that held `commit`.
    fn began_after(&self, line: &dyn MainLine, commit: &str) -> bool {
        let began = current_run_base_tip(&self.records);
        began.is_some_and(|began| line.holds(&began, commit) == Some(true))
    }
}

impl Said<'_> {
    /// The account of its file or part this gives, if any. What a writer knew of a file that had an account, or
    /// that the owner corrected, is no answer at all.
    fn account(&self) -> Option<Account> {
        let had_one = matches!(self.over, Existed::Account { .. } | Existed::Correction(_));
        let (form, words) = match self.says {
            Says::Account(words) => (Form::Whole, words),
            Says::Only(words) if !had_one => (Form::Only, words),
            Says::Generated(words) => (Form::Generated, words),
            _ => return None,
        };
        Some(Account {
            form,
            words: words.clone(),
            told: self.told(),
            review: self.handed_back.review.clone(),
            correction: self.over.correction().map(str::to_string),
        })
    }

    fn whose(&self) -> Whose {
        Whose {
            run: self.run.id.clone(),
            unit: self.handed_back.unit.clone(),
        }
    }

    fn told(&self) -> Told {
        Told {
            whose: self.whose(),
            by: self.handed_back.by.clone(),
            at: self.handed_back.at,
        }
    }

    /// Whether it says what its writer knew of the file alone.
    fn is_of_a_part(&self) -> bool {
        matches!(self.says, Says::Only(_))
    }

    /// The place of its piece in the order its run landed its pieces in, where that is the run `run` and it
    /// landed there.
    fn landed_in(&self, run: &str) -> Option<usize> {
        let is_its = self.run.id == run;
        is_its.then(|| self.run.landed(&self.handed_back.unit))?
    }

    /// Whether its piece is known to be on the main line.
    fn is_there(&self) -> bool {
        (self.on_line.as_ref()).is_some_and(|on| !matches!(on.place, Place::Untold))
    }

    /// Whether its piece is known to be on the main line, or landed in the run of `writer`, where one reads.
    fn reached(&self, writer: Option<&Writer>) -> bool {
        self.is_there() || writer.is_some_and(|writer| self.landed_in(&writer.run).is_some())
    }

    /// Whether it gives an account that was written over the owner's `correction`, directly or through others.
    fn is_over(&self, correction: &Correction) -> bool {
        self.account().is_some() && self.over.correction() == Some(&correction.id)
    }

    /// Whether it says of what existed for its writer that it holds, or what of it does not.
    fn judges(&self) -> bool {
        matches!(self.says, Says::Holds | Says::NoLonger(_))
    }

    /// Whether it says that of the very account that is `whose`.
    fn is_of(&self, whose: &Whose) -> bool {
        self.judges() && self.over.whose() == Some(whose)
    }

    /// Whether it counts as an answer about the account that is `whose` on the main line: it is one
    /// ([`Self::is_of`]), and its piece is there.
    fn answers_for(&self, whose: &Whose) -> bool {
        self.is_there() && self.is_of(whose)
    }
}

impl<'l> Accounts<'l> {
    /// What the runs on `stream` of `store` say of the files `paths`, `line` answering what git shows;
    /// `None` where no record answers about any of them, by any name it has had on the base of a run that
    /// answered about some file, and the owner corrected none. The decisions of the whole log are read, where
    /// one of them answers about a file every run's start, and only where one does about these the rest of the
    /// records from the first run that did. Of a file he corrected what is said by the name it has now is read too,
    /// and by any what was recorded over the correction, as an account among these may have ended that.
    pub fn read(
        store: &dyn EventStore,
        stream: &str,
        line: &'l dyn MainLine,
        paths: &[&str],
    ) -> Result<Option<Self>, Error> {
        Self::read_for(None, store, stream, line, paths)
    }

    /// The same for `writer`, where one reads, `paths` being the names the files have had in its tree
    /// ([`Writer::names`]).
    fn read_for(
        writer: Option<&Writer>,
        store: &dyn EventStore,
        stream: &str,
        line: &'l dyn MainLine,
        paths: &[&str],
    ) -> Result<Option<Self>, Error> {
        let decisions = read_decisions(store, stream)?;
        let corrections = Self::corrections_of(line, &decisions, writer, paths);
        Self::read_with(store, stream, line, &decisions, corrections, paths)
    }

    /// What the runs say of the files `paths` and of those `corrections` are of, with these, by `decisions`, those
    /// of the whole log, as [`Self::read`] has it.
    fn read_with(
        store: &dyn EventStore,
        stream: &str,
        line: &'l dyn MainLine,
        decisions: &[Event],
        corrections: Vec<OnRecord>,
        paths: &[&str],
    ) -> Result<Option<Self>, Error> {
        // Each path some run answers about, and the correction that is over, if any.
        let answered: BTreeSet<(&str, String, Option<String>)> = (decisions.iter())
            .filter_map(|event| Some((said_run(event).flatten()?, answers_of(event))))
            .flat_map(|(run, answers)| {
                answers.into_iter().map(move |Answer { path, over, .. }| {
                    (run, path, over.correction().map(str::to_string))
                })
            })
            .collect();
        if answered.is_empty() {
            return Ok(Self::with_corrections(None, line, corrections));
        }
        let corrected = corrections.iter().filter_map(|one| one.now.as_deref());
        let paths: BTreeSet<&str> = paths.iter().copied().chain(corrected).collect();
        let mut names: Vec<(String, String, Vec<Named>)> = Vec::new();
        let answers = |start: &Event, id: &str| {
            let its: Vec<_> = answered.iter().filter(|(run, ..)| *run == id).collect();
            if its.is_empty() {
                return false;
            }
            let base = current_run_base(std::slice::from_ref(start)).unwrap_or_default();
            if !names.iter().any(|(of, ..)| *of == base) {
                names.extend(paths.iter().map(|path| {
                    let named = names_of(line, &base, path);
                    (base.clone(), path.to_string(), named)
                }));
            }
            let asked = names.iter().filter(|(of, ..)| *of == base);
            let asked: Vec<&Named> = asked.flat_map(|(.., named)| named).collect();
            its.into_iter().any(|(_, path, over)| {
                let is_over = |one: &OnRecord| over.as_deref() == Some(&one.correction.id);
                asked.iter().any(|name| name.path == *path) || corrections.iter().any(is_over)
            })
        };
        let accounts = Self::of_runs(store, stream, line, decisions, answers)?;
        let accounts = accounts.map(|accounts| Accounts { names, ..accounts });
        Ok(Self::with_corrections(accounts, line, corrections))
    }

    /// The owner's corrections among `decisions` of the files `paths` mean to the reader ([`followed`]): a path
    /// the main line renamed a file away from is of that file's alone, by the name it has now, or, where it is
    /// another's since ([`is_anothers`]), of that other's. To `writer`, where one reads, a path means what its run
    /// left that line with ([`Writer::then`]). One git cannot follow is of its path whatever is there.
    fn corrections_of(
        line: &dyn MainLine,
        decisions: &[Event],
        writer: Option<&Writer>,
        paths: &[&str],
    ) -> Vec<OnRecord> {
        let mut corrections = followed(line, decisions);
        let made_at = corrections
            .iter()
            .filter_map(|one| one.correction.made_at.as_ref());
        let bases: BTreeSet<String> = made_at.map(|(base, _)| base.clone()).collect();
        for (base, path) in (bases.iter()).flat_map(|base| paths.iter().map(move |of| (base, of))) {
            let Some(now) = called_now(line, base, path) else {
                continue;
            };
            let is_anothers = is_anothers(line, &corrections, base, path, &now);
            for one in &mut corrections {
                let is_at_path = one.now_on(base).map(|now| now == *path);
                if is_at_path == Some(!is_anothers) {
                    one.names.retain(|name| name != path);
                }
                if !is_anothers && one.names.contains(&now) {
                    one.names.insert(0, path.to_string());
                }
            }
        }
        corrections.retain(|one| !one.names.is_empty());
        for one in &mut corrections {
            if let Some((writer, base)) = writer.zip(one.along.as_deref()) {
                let names = one.names.iter();
                let names = names.filter_map(|name| writer.then(line, base, name));
                one.names = names.collect();
            }
        }
        let is_asked = |name: &String| paths.contains(&&**name);
        corrections.retain(|one| match one.names.is_empty() {
            true => one.now.iter().any(is_asked),
            false => one.names.iter().any(is_asked),
        });
        corrections
    }

    /// `accounts`, or those of no run where there are none, with the owner's `corrections`; none where there are
    /// neither.
    fn with_corrections(
        accounts: Option<Self>,
        line: &'l dyn MainLine,
        corrections: Vec<OnRecord>,
    ) -> Option<Self> {
        let of_no_run = || Accounts {
            line,
            runs: Vec::new(),
            names: Vec::new(),
            landings: Vec::new(),
            corrections: Vec::new(),
        };
        let accounts = accounts.or_else(|| (!corrections.is_empty()).then(of_no_run))?;
        Some(Accounts {
            corrections,
            ..accounts
        })
    }

    /// What the runs on `stream` of `store` say that `are_asked` picks, by the start and the id of each;
    /// `None` where it picks none. Every run's start is read, and only where one is picked the rest of the
    /// records from the first of those, beside `decisions`, those of the whole log.
    fn of_runs(
        store: &dyn EventStore,
        stream: &str,
        line: &'l dyn MainLine,
        decisions: &[Event],
        mut are_asked: impl FnMut(&Event, &str) -> bool,
    ) -> Result<Option<Self>, Error> {
        let starts = TypeSelection::Only(&[TYPE_RUN_STARTED]);
        let starts = store.read_stream_typed(stream, 0, starts)?;
        let newest = standing_starts(&starts, |_, _| false);
        let runs = starts
            .iter()
            .filter_map(|start| Some((start, started_run(start)?)));
        let asked: Vec<(&Event, String)> =
            runs.filter(|(start, id)| are_asked(start, id)).collect();
        let Some((first, _)) = asked.first() else {
            return Ok(None);
        };
        let life = TypeSelection::Only(&LIFE_TYPES);
        let mut events = store.read_stream_typed(stream, first.revision, life)?;
        let since = decisions.iter().filter(|e| e.revision > first.revision);
        events.extend(since.cloned());
        events.sort_by_key(|event| event.position);
        let landings = decisions
            .iter()
            .filter(|event| landing::is_a_landing(event));
        let landings: Vec<Event> = landings.cloned().collect();
        let run = |(start, id): (&Event, String)| {
            let records = records_of(&events, &id);
            let handed_back = handed_back(&records, !newest.contains(&start));
            Run::of(id, records, handed_back, &landings)
        };
        let runs = asked.into_iter().map(run).collect();
        Ok(Some(Accounts {
            line,
            runs,
            names: Vec::new(),
            landings,
            corrections: Vec::new(),
        }))
    }

    /// WHAT A PERSON OR AN AGENT IS TOLD THE FILE `path` IS FOR: [`Accounts::read`] of it and
    /// [`Accounts::of`], with what became of the file since the account that stands landed
    /// ([`count::since`]), for which the rest of the runs on record are read only where something reached it.
    pub fn show(
        store: &dyn EventStore,
        stream: &str,
        line: &dyn FileLine,
        path: &str,
    ) -> Result<Option<FileAccount>, Error> {
        let Some(accounts) = Accounts::read(store, stream, line, &[path])? else {
            return Ok(None);
        };
        let mut told = accounts.of(path);
        if let Standing::Stands(stands) = &told.standing {
            let whose = &stands.account.told.whose;
            told.since = Some(count::since(&accounts, store, stream, line, path, whose)?);
        }
        Ok(Some(told))
    }

    /// WHAT THE FILE `path`, one of those read, IS FOR: what the owner's correction that stands says, and beside
    /// it the account that would stand without it, which is what it is for where none does.
    pub fn of(&self, path: &str) -> FileAccount {
        let (stands, ended) = self.which_of_a_file(|one| one.names.iter().any(|name| name == path));
        let correction = stands.map(|one| {
            let said = self.said_of(one);
            StandingCorrection::of(&one.correction, &said, None)
        });
        self.told_of(&self.said(path))
            .corrected_by(correction, ended)
    }

    /// Which of the corrections of one file, those that are `its`, stands ([`which_stands`]), and those that ended,
    /// each replaced by an account of the file by the name it has now.
    fn which_of_a_file(
        &self,
        its: impl Fn(&OnRecord) -> bool,
    ) -> (Option<&OnRecord>, Vec<(Correction, Ending)>) {
        let own: Vec<&OnRecord> = self.corrections.iter().filter(|one| its(one)).collect();
        which_stands(&own, |one| {
            let said = self.said_of(one);
            self.first(said.iter().filter(|over| over.is_over(&one.correction)))
        })
    }

    /// What ended each of the corrections of files, by the id of its record, as a read of its file by the name that
    /// has now tells it ([`Self::which_of_a_file`]), or, where it is gone, by the record
    /// ([`OnRecord::is_recorded_with`]).
    fn endings(&self) -> HashMap<String, Option<Ending>> {
        let ending = |one: &OnRecord| {
            let is_its = |other: &OnRecord| match &one.now {
                Some(now) => other.names.contains(now),
                None => other.is_recorded_with(one),
            };
            ended_by(one, self.which_of_a_file(is_its).1)
        };
        self.corrections.iter().map(ending).collect()
    }

    /// What the last hand-back of each piece of every run answers about the file `one` is a correction of; of one
    /// that is gone, what was recorded over the correction, which has ended by that whatever has its path now.
    fn said_of(&self, one: &OnRecord) -> Vec<Said<'_>> {
        let over_it = |run| Run::said(run, self.line, &[], &[&one.correction.id]);
        match &one.now {
            Some(name) => self.said(name),
            None => self.runs.iter().flat_map(over_it).collect(),
        }
    }

    /// Who told the first of `accounts` that is known to be on the main line, if any is.
    fn first<'s>(&self, accounts: impl Iterator<Item = &'s Said<'s>>) -> Option<Told> {
        let there = accounts.filter(|one| one.is_there());
        let first = there.reduce(|first, one| match self.is_later(first, one) {
            true => one,
            false => first,
        });
        first.map(Said::told)
    }

    /// What is told of the file or the part of which the runs say `said`, whatever the owner says of it. One
    /// that does not stand was replaced, unless it is of what its writer knew alone and none that stands, or
    /// may, is known to be later.
    fn told_of(&self, said: &[Said]) -> FileAccount {
        let (on_line, off): (Vec<_>, Vec<_>) = (said.iter())
            .filter(|one| one.account().is_some())
            .partition(|one| one.on_line.is_some());
        let latest = self.latest(&on_line);
        let is_latest = |one: &&Said| latest.iter().any(|other| std::ptr::eq(*other, *one));
        let is_replaced =
            |one: &&Said| !one.is_of_a_part() || latest.iter().any(|by| self.is_later(by, one));
        let others = on_line.into_iter().filter(|one| !is_latest(one));
        let (replaced, beside): (Vec<_>, Vec<_>) = others.partition(is_replaced);
        let standing = match (&latest[..], newest_first(&latest).pop()) {
            ([one], Some(account)) if one.is_there() => {
                let whose = one.whose();
                let (confirmed, disputed) =
                    answers_to(said.iter().filter(|answer| answer.answers_for(&whose)));
                Standing::Stands(Stands {
                    account,
                    sight: sight_of(one, &self.latest(&replaced)),
                    confirmed,
                    disputed,
                })
            }
            ([], _) => Standing::NotRecorded,
            _ => Standing::CannotTell(newest_first(&latest)),
        };
        FileAccount {
            standing,
            pending: newest_first(&off),
            replaced: newest_first(&replaced),
            beside: newest_first(&beside),
            ..FileAccount::default()
        }
    }

    /// What exists for `writer` ([`existing`]) of the file that has had `names` in its tree
    /// ([`Writer::names`]), each one of those read.
    fn for_writer(&self, writer: &Writer, names: &[&str]) -> Standing {
        let (stands, ended) = self.which_of_a_file(|one| one.is_of(writer, names));
        let correction = stands.map(|one| &one.correction);
        let on_main = || {
            let told = self.told_of(&self.said(self.on_main(writer, names)?));
            Some(told.corrected_by(None, ended).standing)
        };
        self.exists(writer, &self.said_to(writer, names), correction, || {
            on_main().unwrap_or_default()
        })
    }

    /// The name on the main line of the file that has had `names` in the tree of `writer`: the one it has there now,
    /// where the owner corrected it as that line had it, since an account over that may be of it by that name; else
    /// the one it had where the run left that line.
    fn on_main<'s>(&'s self, writer: &Writer, names: &[&'s str]) -> Option<&'s str> {
        let then = writer.on_main(names);
        let is_its = |one: &&OnRecord| match then {
            Some(then) => one.names.iter().any(|name| name == then),
            None => one.is_of(writer, names),
        };
        let its = self.corrections.iter().rfind(is_its);
        its.and_then(|one| one.now.as_deref()).or(then)
    }

    /// What exists for `writer` of the file or the part of which the runs say `said` to it: the account of
    /// the last piece of its own run to have landed one there, a whole one where any did, else the one that
    /// stands on the main line, which `on_main` answers. Where `correction`, the owner's, stands of it, of its
    /// own run's only one written over that counts ([`Said::is_over`]), and where there is none, that
    /// correction is what exists.
    fn exists(
        &self,
        writer: &Writer,
        said: &[Said],
        correction: Option<&Correction>,
        on_main: impl FnOnce() -> Standing,
    ) -> Standing {
        let has_sight = |one: &&Said| correction.is_none_or(|correction| one.is_over(correction));
        let told = said.iter().filter(|one| one.account().is_some());
        let told = told.filter(has_sight);
        let landed = told.filter_map(|one| Some((one.landed_in(&writer.run)?, one)));
        let last = landed.max_by_key(|(at, one)| (!one.is_of_a_part(), *at));
        if let Some(account) = last.and_then(|(_, last)| last.account()) {
            return Standing::Stands(self.given(writer, account, Sight::Clear, said));
        }
        if let Some(correction) = correction {
            return Standing::Corrected(StandingCorrection::of(correction, said, Some(writer)));
        }
        match on_main() {
            Standing::Stands(Stands { account, sight, .. }) => {
                Standing::Stands(self.given(writer, account, sight, said))
            }
            Standing::NotRecorded => writer.none_found(),
            untold => untold,
        }
    }

    /// `account`, whose writer had `sight` of the one before, as `writer` is given it: with who among `said`
    /// confirmed or disputed it on the main line or in the writer's own run.
    fn given(&self, writer: &Writer, account: Account, sight: Sight, said: &[Said]) -> Stands {
        let whose = &account.told.whose;
        let answers = said.iter().filter(|one| one.is_of(whose));
        let (confirmed, disputed) = answers_to(answers.filter(|one| one.reached(Some(writer))));
        Stands {
            account,
            sight,
            confirmed,
            disputed,
        }
    }

    /// What the last hand-back of each piece of every run answers about the file that has had `names` in the
    /// tree of `writer`: of its own run by the one it had once that piece had landed, of another by the one
    /// it has on the main line ([`Self::on_main`]).
    fn said_to(&self, writer: &Writer, names: &[&str]) -> Vec<Said<'_>> {
        let is_own = |run: &Run| run.id == writer.run;
        let on_main = self.on_main(writer, names).map(|name| self.said(name));
        let mut said = on_main.unwrap_or_default();
        said.retain(|one| !is_own(one.run));
        for name in names.iter().copied().collect::<BTreeSet<_>>() {
            let own = self.runs.iter().filter(|run| is_own(run));
            let own = own.flat_map(|run| run.said(self.line, &only(name), &[]));
            let called = |one: &Said| writer.called(names, &one.handed_back.unit) == Some(name);
            said.extend(own.filter(called));
        }
        said
    }

    /// What the last hand-back of each piece of every run answers about the file `path`.
    fn said(&self, path: &str) -> Vec<Said<'_>> {
        let runs = self.runs.iter();
        runs.flat_map(|run| self.said_by(run, path)).collect()
    }

    /// The same of `run` alone.
    fn said_by<'a>(&self, run: &'a Run, path: &str) -> Vec<Said<'a>> {
        let of_it = |one: &&OnRecord| one.now.iter().chain(&one.names).any(|name| name == path);
        let corrected = self.corrections.iter().filter(of_it);
        let corrected: Vec<&str> = corrected.map(|one| &*one.correction.id).collect();
        run.said(self.line, self.names_on(&run.base, path), &corrected)
    }

    /// The names on `base` of the file asked about by `path`.
    fn names_on(&self, base: &str, path: &str) -> &[Named] {
        let mut names = self.names.iter();
        let its = names.find(|(of, by, _)| of == base && by == path);
        its.map_or(&[], |(.., names)| names)
    }

    /// Those of `said` that none of them stands over ([`Accounts::stands_over`]): one, unless the order of
    /// some cannot be told.
    fn latest<'s>(&self, said: &[&'s Said<'s>]) -> Vec<&'s Said<'s>> {
        let mut latest: Vec<&Said> = Vec::new();
        for one in said {
            if !latest.iter().any(|kept| self.stands_over(kept, one)) {
                latest.retain(|kept| !self.stands_over(one, kept));
                latest.push(one);
            }
        }
        latest
    }

    /// Whether the account of `a` is known to stand over that of `b`: it is the later, but that of what its
    /// writer knew alone stands over no whole one, and a whole one that is there over any such.
    fn stands_over(&self, a: &Said, b: &Said) -> bool {
        match (a.is_of_a_part(), b.is_of_a_part()) {
            (true, false) => false,
            (false, true) if a.is_there() => true,
            _ => self.is_later(a, b),
        }
    }

    /// Whether the piece of `a` is known to be later on the main line than that of `b`: the commit that
    /// brought it holds the other's in its history. Of two one commit brought, the one that landed later
    /// in their run is, or, of two runs, the one whose own commit holds the other's; one that changed nothing
    /// in a run that began at that commit is later than what it brought, and than another such where its
    /// writer was given the account of that.
    fn is_later(&self, a: &Said, b: &Said) -> bool {
        let (Some(on), Some(other)) = (&a.on_line, &b.on_line) else {
            return false;
        };
        let holds = |commit: &str, earlier: &str| self.line.holds(commit, earlier) == Some(true);
        match (&on.place, &other.place) {
            (Place::At(at), Place::At(its)) if at != its => holds(at, its),
            _ if a.run.id == b.run.id => on.landed > other.landed,
            (Place::At(_), Place::At(_)) => match (on.tip, other.tip) {
                (Some(tip), Some(its)) => holds(tip, its),
                (None, None) => a.over.whose() == Some(&b.whose()),
                (tip, _) => tip.is_none(),
            },
            (Place::At(at), Place::ByThen(its)) => at != its && holds(at, its),
            _ => false,
        }
    }
}

/// The names the file `path` has had on `base` ([`MainLine::names`]): that path alone where git cannot tell,
/// or where `base` is no main line.
fn names_of(line: &dyn MainLine, base: &str, path: &str) -> Vec<Named> {
    let named = is_a_main_line(base)
        .then(|| line.names(base, path))
        .flatten();
    named.unwrap_or_else(|| only(path))
}

/// Whether the base a run recorded is a main line: it names no item ([`names_an_item`]), and something.
fn is_a_main_line(base: &str) -> bool {
    !base.is_empty() && !names_an_item(base)
}

/// The names of a file that had none but `path`.
fn only(path: &str) -> Vec<Named> {
    vec![Named {
        path: path.to_string(),
        since: None,
    }]
}

/// What the writer of `one` saw of `before`, the latest of those it replaced.
fn sight_of(one: &Said, before: &[&Said]) -> Sight {
    let before = before.iter().map(|one| one.whose());
    let was_given = |whose: &Whose| one.over.whose() == Some(whose);
    let unseen: Vec<Whose> = before.filter(|whose| !was_given(whose)).collect();
    match one.over {
        _ if unseen.is_empty() => Sight::Clear,
        Existed::Untold => Sight::Untold,
        _ => Sight::Without(unseen),
    }
}

/// Who among `answers`, each about one account, confirmed it and who disputed it, the newest told first.
fn answers_to<'s>(answers: impl Iterator<Item = &'s Said<'s>>) -> (Vec<Told>, Vec<(Told, String)>) {
    let (mut confirmed, mut disputed) = (Vec::new(), Vec::new());
    for answer in answers {
        match answer.says {
            Says::NoLonger(part) => disputed.push((answer.told(), part.clone())),
            _ => confirmed.push(answer.told()),
        }
    }
    confirmed.sort_by_key(|told| Reverse(told.at));
    disputed.sort_by_key(|(told, _)| Reverse(told.at));
    (confirmed, disputed)
}

/// The account each of `said` gives, the newest told first.
fn newest_first(said: &[&Said]) -> Vec<Account> {
    let mut accounts: Vec<Account> = said.iter().filter_map(|one| one.account()).collect();
    accounts.sort_by_key(|account| Reverse(account.told.at));
    accounts
}

impl StandingCorrection {
    /// `correction`, with who among `said` confirmed or disputed it on the main line or, as it is
    /// given to `writer` where one reads, in that writer's own run.
    fn of(correction: &Correction, said: &[Said], writer: Option<&Writer>) -> Self {
        let over_it = Existed::Correction(correction.id.clone());
        let answers = said
            .iter()
            .filter(|one| one.judges() && *one.over == over_it);
        let (confirmed, disputed) = answers_to(answers.filter(|one| one.reached(writer)));
        let wrote = said.iter().filter(|one| one.is_over(correction));
        StandingCorrection {
            correction: correction.clone(),
            confirmed,
            disputed,
            written_over: wrote.map(Said::whose).collect(),
        }
    }

    /// His words, and who confirmed and disputed them since, line by line.
    fn lines(&self) -> Vec<String> {
        let words = self.correction.lines(PART_STANDS);
        [words, since_told(&self.confirmed, &self.disputed)].concat()
    }
}

impl FileAccount {
    /// The same of a file or a part of which the owner's `correction` stands, if any, and each of `ended` ended:
    /// the writer of an account that replaced one of these saw what it replaced.
    fn corrected_by(
        mut self,
        correction: Option<StandingCorrection>,
        ended: Vec<(Correction, Ending)>,
    ) -> Self {
        if let Standing::Stands(Stands { account, sight, .. }) = &mut self.standing {
            let by =
                |ending: &Ending| matches!(ending, Ending::Replaced(by) if *by == account.told);
            if ended.iter().any(|(_, ending)| by(ending)) {
                *sight = Sight::Clear;
            }
        }
        FileAccount {
            correction,
            ended,
            ..self
        }
    }

    /// What a person at a terminal and an agent are told of it, line by line: the owner's correction that
    /// stands, if any, with who confirmed and disputed it; the account that stands, or would without that, with
    /// what became of the file since, or that none does; then those pending, those beside it and those
    /// replaced, each with who wrote and reviewed it.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = self.by_the_owner();
        lines.extend(self.stood());
        lines.extend(self.since.iter().flat_map(Since::lines));
        lines.extend(self.others());
        lines
    }

    /// The owner's correction that stands, if any.
    fn by_the_owner(&self) -> Vec<String> {
        let stands = self.correction.iter();
        stands.flat_map(StandingCorrection::lines).collect()
    }

    /// The account that stands, or that none does; beside a correction, the one that would, if any, and what it
    /// is to that.
    fn stood(&self) -> Vec<String> {
        match &self.correction {
            Some(correction) => self.standing.beside(correction),
            None => self.standing.lines(),
        }
    }

    /// Those that do not stand: pending, beside the one that does, and replaced, the owner's corrections that
    /// ended among these.
    fn others(&self) -> Vec<String> {
        let replaced = self.replaced.iter();
        let replaced = replaced.map(|of| (of.told.at, of.lines(PART_REPLACED)));
        let ended = self.ended.iter().map(|(of, ending)| {
            let lines = [of.lines(PART_REPLACED), vec![ending.line()]].concat();
            (of.at, lines)
        });
        let mut earlier: Vec<(SystemTime, Vec<String>)> = replaced.chain(ended).collect();
        earlier.sort_by_key(|(at, _)| Reverse(*at));
        let mut lines = lines_of(PART_PENDING, &self.pending);
        lines.extend(lines_of(PART_BESIDE, &self.beside));
        lines.extend(earlier.into_iter().flat_map(|(_, lines)| lines));
        lines
    }
}

impl Correction {
    /// What it says and that the owner wrote it, called `called`.
    fn lines(&self, called: &str) -> Vec<String> {
        let slots = [("account", called), ("words", &unbroken(self.of.words()))];
        let written = decided(PART_BY_THE_OWNER, self.at, &self.id);
        vec![
            fill(PART_WHOLE, &slots),
            written,
            PART_REVIEW_OWNER.to_string(),
        ]
    }
}

impl Ending {
    /// The id of the decision by which the owner ended it, where he did.
    pub fn by_the_owner(&self) -> Option<&str> {
        match self {
            Ending::Again { id, .. } | Ending::Accepted { id, .. } => Some(id),
            Ending::Replaced(_) => None,
        }
    }

    /// How it ended, as a reader is told it beneath the correction and as the label of that in a list of the peers
    /// gives it.
    pub fn line(&self) -> String {
        match self {
            Ending::Again { id, at } => decided(PART_CORRECTED_AGAIN, *at, id),
            Ending::Accepted { id, at } => decided(PART_ACCEPTED, *at, id),
            Ending::Replaced(by) => by.line(PART_REPLACED_BY, ""),
        }
    }
}

/// `text` of the owner's decision `id`, which he made `at` then.
fn decided(text: &str, at: SystemTime, id: &str) -> String {
    fill(text, &[("at", &utc(at)), ("id", id)])
}

/// The lines of each of `accounts`, called `called`.
fn lines_of(called: &str, accounts: &[Account]) -> Vec<String> {
    accounts.iter().flat_map(|of| of.lines(called)).collect()
}

impl Standing {
    /// What existed, as it is recorded with an answer of a writer for whom this is what exists.
    pub fn existed(&self) -> Existed {
        match self {
            Standing::NotRecorded => Existed::None,
            Standing::CannotTell(_) => Existed::Untold,
            Standing::Stands(Stands { account, .. }) => Existed::Account {
                whose: account.told.whose.clone(),
                correction: account.correction.clone(),
            },
            Standing::Corrected(of) => Existed::Correction(of.correction.id.clone()),
        }
    }

    /// What a reader is told of it, line by line: the account or the owner's correction, or that there is none,
    /// or that whether there is one could not be told, or none that is known to be the latest, and each that
    /// may be.
    pub fn lines(&self) -> Vec<String> {
        match self {
            Standing::NotRecorded => vec![PART_NOT_RECORDED.to_string()],
            Standing::CannotTell(each) if each.is_empty() => vec![PART_UNTOLD.to_string()],
            Standing::CannotTell(each) => {
                let none = vec![PART_CANNOT_TELL.to_string()];
                [none, lines_of(PART_UNORDERED, each)].concat()
            }
            Standing::Stands(stands) => stands.called(PART_STANDS),
            Standing::Corrected(of) => of.lines(),
        }
    }

    /// The lines of it by which it is told from any other: what each account or the correction says, and who said
    /// so and when; none where there is none.
    pub fn known_by(&self) -> Vec<String> {
        let said = |lines: Vec<String>| lines.into_iter().take(2);
        match self {
            Standing::NotRecorded => Vec::new(),
            Standing::CannotTell(each) => {
                let each = each.iter().flat_map(|of| said(of.lines(PART_UNORDERED)));
                each.collect()
            }
            Standing::Stands(stands) => said(stands.account.lines(PART_STANDS)).collect(),
            Standing::Corrected(of) => said(of.correction.lines(PART_STANDS)).collect(),
        }
    }

    /// What a reader is told of it where the owner's correction `of` stands, line by line: the account that would
    /// without that, or each that may, and whether it is the one he corrected or was written without sight of his
    /// words; nothing where none is.
    fn beside(&self, of: &StandingCorrection) -> Vec<String> {
        let is = |account: &Account| {
            let whose = &account.told.whose;
            match of.correction.of.over().whose() {
                Some(corrected) if corrected == whose => Some(PART_CORRECTED),
                _ if of.written_over.contains(whose) => None,
                _ => Some(PART_UNSEEN_CORRECTION),
            }
            .map(str::to_string)
        };
        match self {
            Standing::CannotTell(each) => {
                let each = each.iter().flat_map(|account| {
                    let lines = account.lines(PART_UNORDERED).into_iter();
                    lines.chain(is(account))
                });
                [PART_BENEATH_UNTOLD.to_string()]
                    .into_iter()
                    .chain(each)
                    .collect()
            }
            Standing::Stands(stands) => {
                let lines = stands.called(PART_BENEATH).into_iter();
                lines.chain(is(&stands.account)).collect()
            }
            Standing::NotRecorded | Standing::Corrected(_) => Vec::new(),
        }
    }
}

impl Stands {
    /// The account, called `called`, who wrote and reviewed it, and who confirmed and disputed it since, line by
    /// line.
    fn called(&self, called: &str) -> Vec<String> {
        let mut lines = self.account.lines(called);
        match &self.sight {
            Sight::Clear => {}
            Sight::Without(unseen) => {
                let unseen = unseen.iter().map(|Whose { run, unit }| {
                    let slots = [("unit", &**unit), ("run", run)];
                    fill(PART_UNSEEN, &slots)
                });
                lines.extend(unseen);
            }
            Sight::Untold => lines.push(PART_SIGHT_UNTOLD.to_string()),
        }
        lines.extend(since_told(&self.confirmed, &self.disputed));
        lines
    }
}

/// Who `confirmed` and who `disputed` what stands, line by line.
fn since_told(confirmed: &[Told], disputed: &[(Told, String)]) -> Vec<String> {
    let confirmed = confirmed.iter().map(|told| told.line(PART_CONFIRMED, ""));
    let disputed = disputed.iter();
    let disputed = disputed.map(|(told, part)| told.line(PART_DISPUTED, part));
    confirmed.chain(disputed).collect()
}

impl Account {
    /// What it says and who wrote and reviewed it, called `called`.
    fn lines(&self, called: &str) -> Vec<String> {
        let form = match self.form {
            Form::Whole => PART_WHOLE,
            Form::Only => PART_ONLY,
            Form::Generated => PART_GENERATED,
        };
        let by = |text: &str, who: &str| fill(text, &[("who", who)]);
        let review = match &self.review {
            Review::By(who) => by(PART_REVIEWED, who),
            Review::RefusedBy(who) => by(PART_REFUSED, who),
            Review::Undeclared => PART_REVIEW_UNDECLARED.to_string(),
            Review::RunEnded => PART_REVIEW_ENDED.to_string(),
            Review::ToCome => PART_REVIEW_TO_COME.to_string(),
        };
        let words = unbroken(&self.words);
        let head = fill(form, &[("account", called), ("words", &words)]);
        vec![head, self.told.line(PART_WRITTEN, ""), review]
    }
}

impl Told {
    /// `text` of who told it, and when, with `words`.
    fn line(&self, text: &str, words: &str) -> String {
        let slots = [
            ("by", &*self.by),
            ("run", &self.whose.run),
            ("at", &utc(self.at)),
            ("words", &unbroken(words)),
        ];
        fill(text, &slots)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::eventstore::META_REPLAY_KEY;
    use crate::ledger::{META_COMPENSATED, STATUS_INTEGRATE_LANDED};
    use crate::run::{RunStarted, STREAM};
    use crate::spawn::META_SPAWN;
    use crate::test_support::{
        at, ev_value, stamped, AskedLine, CountedRead, HandBuiltLog, LineSeen, ReadCountingStore,
    };
    use serde_json::{json, Value};

    /// The file each test here asks about.
    pub(super) const FILE: &str = "f";

    /// The start of each of `runs`, each of a clone of its own, on `main`.
    pub(super) fn starts(runs: &[&str]) -> Vec<Event> {
        let start = |run: &&str| {
            let start = RunStarted {
                run: run.to_string(),
                base: "main".to_string(),
                ..RunStarted::default()
            };
            of(run, start.to_event().unwrap())
        };
        runs.iter().map(start).collect()
    }

    /// The start of `run`, on `main` as that was at the commit `at`.
    pub(super) fn began(run: &str, at: &str) -> Event {
        let start = RunStarted {
            run: run.to_string(),
            base: "main".to_string(),
            base_tip: at.to_string(),
            ..RunStarted::default()
        };
        of(run, start.to_event().unwrap())
    }

    /// `event` of the run `run`.
    pub(super) fn of(run: &str, event: Event) -> Event {
        stamped(event, [run, run, "host", "ann"])
    }

    /// What the piece `piece`, a run and a unit, records as it says `says` of [`FILE`], over the account
    /// `over`, hands that back, and lands as the commit `tip`, where it does.
    pub(super) fn piece(
        piece: &str,
        says: (&str, Value),
        over: Value,
        tip: Option<&str>,
    ) -> Vec<Event> {
        let (key, words) = says;
        let files = json!([{"path": FILE, key: words, "over": over}]);
        telling(piece, ("files", files), tip)
    }

    /// What the piece `piece` records as its account holds `told` under its key, it hands that back, and
    /// lands as the commit `tip`, where it does.
    pub(super) fn telling(
        piece: &str,
        (key, told): (&str, Value),
        tip: Option<&str>,
    ) -> Vec<Event> {
        let (run, unit) = piece.split_once('/').unwrap();
        let account = json!({"of": "piece", "unit": unit, "not_done": "", key: told});
        let account = json!({"id": "d", "summary": "s", "account": account});
        let green = json!({"id": unit, "status": "green"});
        let mut events = vec![
            ev_value(TYPE_DECISION_MADE, account)
                .with_meta(META_SPAWN, format!("{unit}/implementer#0")),
            ev_value(TYPE_UNIT_STATUS, green).with_meta(META_REPLAY_KEY, format!("{unit}/green#0")),
        ];
        let landed = tip.map(|tip| json!({"id": unit, "commit": tip}));
        events.extend(landed.map(|landed| ev_value(TYPE_UNIT_INTEGRATED, landed)));
        events.into_iter().map(|event| of(run, event)).collect()
    }

    /// The account the piece `named` tells of [`FILE`], in its own name, written over none, which lands as
    /// `tip`.
    pub(super) fn tells(named: &str, tip: &str) -> Vec<Event> {
        piece(named, ("account", json!(named)), json!("none"), Some(tip))
    }

    /// A landing on record of `run`, found with `main` at `commit`, which names `pieces`, each with the
    /// commit that brought it.
    pub(super) fn landing(run: &str, commit: &str, pieces: &[[&str; 2]]) -> Event {
        let brought = |[unit, commit]: &[&str; 2]| json!({"unit": unit, "commit": commit});
        let pieces: Vec<Value> = pieces.iter().map(brought).collect();
        let landed = json!({"run": run, "base": "main", "commit": commit, "pieces": pieces});
        ev_value(TYPE_DECISION_MADE, json!({"id": "l", "landed": landed}))
    }

    /// Which account existed, said of `named`, a run and a unit.
    pub(super) fn over(named: &str) -> Value {
        let (run, unit) = named.split_once('/').unwrap();
        json!({"account": {"run": run, "unit": unit}})
    }

    /// The same of one that was written over the correction `id`, directly or through others.
    pub(super) fn over_through(named: &str, id: &str) -> Value {
        let mut over = over(named);
        over["account"]["correction"] = json!(id);
        over
    }

    /// What is read of [`FILE`] over `events`, recorded a second apart in their order.
    fn read(events: Vec<Event>, line: &LineSeen) -> FileAccount {
        let log = log(events);
        let read = Accounts::read(&log, STREAM, line, &[FILE]).unwrap();
        read.expect("some record answers about it").of(FILE)
    }

    pub(super) fn log(mut events: Vec<Event>) -> HandBuiltLog {
        for (n, event) in events.iter_mut().enumerate() {
            event.recorded_at = at(n as u64);
        }
        HandBuiltLog::new(STREAM, events)
    }

    /// Whose `account` is, as its run and its unit.
    fn named(Whose { run, unit }: &Whose) -> String {
        format!("{run}/{unit}")
    }

    fn named_each(accounts: &[Account]) -> Vec<String> {
        accounts.iter().map(|of| named(&of.told.whose)).collect()
    }

    /// Whose account stands of what was `told`, or whose may, none where none does.
    fn stood(told: &FileAccount) -> Result<String, Vec<String>> {
        match &told.standing {
            Standing::NotRecorded => Err(Vec::new()),
            Standing::CannotTell(each) => Err(named_each(each)),
            Standing::Stands(stands) => Ok(named(&stands.account.told.whose)),
            Standing::Corrected(of) => panic!("what would stand without {}", of.correction.id),
        }
    }

    /// WHAT STANDS is the latest on the main line: by the commit that brought its piece, as the landing on
    /// record names it or else git shows; of two one commit brought, by the order they landed in their run,
    /// or by whose own commit holds the other's. What no landing and no git puts there is pending, and where
    /// neither tells the order, or git fails, none stands.
    #[test]
    fn the_latest_on_the_main_line_stands() {
        // Two pieces of one run, landed in this order, and one of another that started after.
        let (u, v, w) = (tells("r/u", "a"), tells("r/v", "b"), tells("s/w", "c"));
        // `main` at its commits, each piece's own before them.
        let history = vec!["a", "b", "c", "m1", "m2", "m3"];
        let line = |brought: &[(&'static str, &'static str)]| LineSeen {
            brought: brought.to_vec(),
            history: history.clone(),
            ..LineSeen::default()
        };
        let fails = |run: &'static str, brought: &[(&'static str, &'static str)]| LineSeen {
            fails_on: vec![run],
            ..line(brought)
        };
        let over_each = |order: [&'static str; 2]| LineSeen {
            history: [order, ["m1", "m2"]].concat(),
            ..line(&[("a", "m1"), ("c", "m1")])
        };
        let taken_back = || {
            let failed = ev_value(TYPE_UNIT_FAILED, json!({"id": "u", "attempts": 1}));
            vec![of("r", failed.with_meta(META_COMPENSATED, "a"))]
        };
        // `v` merged after `u`, and recorded as landed before it.
        let crossed = || {
            let merged = |unit: &str, sha: &str, before: &str| {
                let evidence = json!({"sha": sha, "pre_merge": before});
                let merged =
                    json!({"id": unit, "status": STATUS_INTEGRATE_LANDED, "evidence": evidence});
                ev_value(TYPE_UNIT_STATUS, merged)
            };
            let landed = |unit: &str, commit: &str| {
                ev_value(TYPE_UNIT_INTEGRATED, json!({"id": unit, "commit": commit}))
            };
            let records = [
                merged("u", "a", "start"),
                merged("v", "b", "a"),
                landed("v", "b"),
                landed("u", "a"),
            ];
            records.map(|event| of("r", event)).to_vec()
        };
        let telling = |named: &str| piece(named, ("account", json!("x")), json!("none"), None);
        // (the case, the pieces that tell, what follows them, git, which stands or may, those pending and
        // those replaced, the newest told first)
        let none: [&str; 0] = [];
        let stands = |one: &str| Ok(one.to_string());
        let unsaid =
            |each: &[&str]| Err(each.iter().map(|one| one.to_string()).collect::<Vec<_>>());
        let cases = [
            (
                "none on the main line",
                [&u[..], &w].concat(),
                vec![],
                line(&[]),
                unsaid(&[]),
                vec!["s/w", "r/u"],
                none.to_vec(),
            ),
            (
                "one of two",
                [&u[..], &w].concat(),
                vec![],
                line(&[("a", "m1")]),
                stands("r/u"),
                vec!["s/w"],
                vec![],
            ),
            (
                "two runs, in the order they started",
                [&u[..], &w].concat(),
                vec![],
                line(&[("a", "m1"), ("c", "m2")]),
                stands("s/w"),
                vec![],
                vec!["r/u"],
            ),
            (
                "two runs, in the other order",
                [&u[..], &w].concat(),
                vec![],
                line(&[("a", "m2"), ("c", "m1")]),
                stands("r/u"),
                vec![],
                vec!["s/w"],
            ),
            (
                "two runs one commit brought, the second's work on the first's",
                [&u[..], &w].concat(),
                vec![],
                over_each(["a", "c"]),
                stands("s/w"),
                vec![],
                vec!["r/u"],
            ),
            (
                "two runs one commit brought, the first's work on the second's",
                [&u[..], &w].concat(),
                vec![],
                over_each(["c", "a"]),
                stands("r/u"),
                vec![],
                vec!["s/w"],
            ),
            (
                "two runs one commit brought, apart",
                [&u[..], &w].concat(),
                vec![],
                over_each(["a", "a"]),
                unsaid(&["s/w", "r/u"]),
                vec![],
                vec![],
            ),
            (
                "two pieces of a run one commit brought",
                [&u[..], &v].concat(),
                vec![],
                line(&[("a", "m1"), ("b", "m1")]),
                stands("r/v"),
                vec![],
                vec!["r/u"],
            ),
            (
                "two such pieces, recorded as landed in the other order than they were merged in",
                [telling("r/u"), telling("r/v")].concat(),
                crossed(),
                line(&[("a", "m1"), ("b", "m1")]),
                stands("r/v"),
                vec![],
                vec!["r/u"],
            ),
            (
                "two pieces of a run, the first to land in it the later on the main line",
                [&u[..], &v].concat(),
                vec![],
                line(&[("a", "m2"), ("b", "m1")]),
                stands("r/u"),
                vec![],
                vec!["r/v"],
            ),
            (
                "the landing on record says more than git",
                [&u[..], &w].concat(),
                vec![landing("r", "m3", &[["u", "m2"]])],
                line(&[("a", "m1"), ("c", "m1")]),
                stands("r/u"),
                vec![],
                vec!["s/w"],
            ),
            (
                "a landing on record where git fails",
                [&u[..], &w].concat(),
                vec![landing("r", "m3", &[["u", "m2"]])],
                fails("r", &[("c", "m1")]),
                stands("r/u"),
                vec![],
                vec!["s/w"],
            ),
            (
                "a landing that names no piece, which git shows",
                [&u[..], &w].concat(),
                vec![landing("r", "m3", &[])],
                line(&[("a", "m1"), ("c", "m2")]),
                stands("s/w"),
                vec![],
                vec!["r/u"],
            ),
            (
                "a landing that names no piece and git does not show, one later than it",
                [&u[..], &w].concat(),
                vec![landing("r", "m1", &[])],
                line(&[("c", "m2")]),
                stands("s/w"),
                vec![],
                vec!["r/u"],
            ),
            (
                "one brought by the very commit that landing was found at",
                [&u[..], &w].concat(),
                vec![landing("r", "m1", &[])],
                line(&[("c", "m1")]),
                unsaid(&["s/w", "r/u"]),
                vec![],
                vec![],
            ),
            (
                "one brought before it",
                [&u[..], &w].concat(),
                vec![landing("r", "m2", &[])],
                line(&[("c", "m1")]),
                unsaid(&["s/w", "r/u"]),
                vec![],
                vec![],
            ),
            (
                "two such landings",
                [&u[..], &w].concat(),
                vec![landing("r", "m1", &[]), landing("s", "m2", &[])],
                line(&[]),
                unsaid(&["s/w", "r/u"]),
                vec![],
                vec![],
            ),
            (
                "such a landing alone, of two pieces, where git fails",
                [&u[..], &v].concat(),
                vec![landing("r", "m1", &[])],
                fails("r", &[]),
                stands("r/v"),
                vec![],
                vec!["r/u"],
            ),
            (
                "git fails on the only one",
                u.clone(),
                vec![],
                fails("r", &[]),
                unsaid(&["r/u"]),
                vec![],
                vec![],
            ),
            (
                "git fails on one of two",
                [&u[..], &w].concat(),
                vec![],
                fails("r", &[("c", "m2")]),
                unsaid(&["s/w", "r/u"]),
                vec![],
                vec![],
            ),
            (
                "one taken back in its run",
                [&u[..], &w].concat(),
                taken_back(),
                line(&[("a", "m2"), ("c", "m1")]),
                stands("s/w"),
                vec!["r/u"],
                vec![],
            ),
        ];
        for (case, pieces, after, line, standing, pending, replaced) in cases {
            let told = read([starts(&["r", "s"]), pieces, after].concat(), &line);
            assert_eq!(stood(&told), standing, "{case}");
            assert_eq!(named_each(&told.pending), pending, "{case}");
            assert_eq!(named_each(&told.replaced), replaced, "{case}");
        }
    }

    /// WHAT A WRITER KNEW OF A PART NEVER REPLACES A WHOLE ACCOUNT, in whatever order they came to the main
    /// line and though that order, or the place of the part's own, cannot be told; it is what such a whole
    /// one replaced where that came later, and stands beside it where it did not. Among those of a part
    /// alone the latest stands, and where the whole one may not be there none does.
    #[test]
    fn what_was_known_of_a_part_replaces_no_whole_account() {
        let knew = |named: &str, over: Value, tip: &str| {
            piece(named, ("only", json!(named)), over, Some(tip))
        };
        let none = || json!("none");
        let untold = || json!("could not be told");
        let whole = || tells("whole/u", "a");
        let (one, two) = (|| knew("one/u", none(), "b"), || knew("two/u", none(), "c"));
        let line = |order: [(&'static str, &'static str); 3]| LineSeen {
            brought: order.to_vec(),
            history: vec!["m1", "m2", "m3"],
            ..LineSeen::default()
        };
        let in_order = || line([("a", "m1"), ("b", "m2"), ("c", "m3")]);
        let fails = |run: &'static str| LineSeen {
            fails_on: vec![run],
            ..in_order()
        };
        let stands = |one: &str| Ok(one.to_string());
        let either = |each: [&str; 2]| Err(each.map(str::to_string).to_vec());
        // (the case, the pieces that tell, git, which stands or may, those it replaced and those beside it)
        let cases = [
            (
                "after it, over none",
                [whole(), one()].concat(),
                in_order(),
                stands("whole/u"),
                vec![],
                vec!["one/u"],
            ),
            (
                "after it, over one that could not be told",
                [whole(), knew("one/u", untold(), "b")].concat(),
                in_order(),
                stands("whole/u"),
                vec![],
                vec!["one/u"],
            ),
            (
                "before it",
                [whole(), one()].concat(),
                line([("a", "m2"), ("b", "m1"), ("c", "m3")]),
                stands("whole/u"),
                vec!["one/u"],
                vec![],
            ),
            (
                "one before it and one after",
                [whole(), one(), two()].concat(),
                line([("a", "m2"), ("b", "m1"), ("c", "m3")]),
                stands("whole/u"),
                vec!["one/u"],
                vec!["two/u"],
            ),
            (
                "one after another",
                [one(), two()].concat(),
                in_order(),
                stands("two/u"),
                vec!["one/u"],
                vec![],
            ),
            (
                "where git fails on it",
                [whole(), one()].concat(),
                fails("one"),
                stands("whole/u"),
                vec![],
                vec!["one/u"],
            ),
            (
                "where git fails on the whole one",
                [whole(), one()].concat(),
                fails("whole"),
                either(["one/u", "whole/u"]),
                vec![],
                vec![],
            ),
            (
                "a file nobody writes, after which somebody knew a part",
                [
                    piece("whole/u", ("generated", json!("x")), none(), Some("a")),
                    one(),
                ]
                .concat(),
                in_order(),
                stands("whole/u"),
                vec![],
                vec!["one/u"],
            ),
        ];
        for (case, pieces, line, standing, replaced, beside) in cases {
            let told = read([starts(&["whole", "one", "two"]), pieces].concat(), &line);
            assert_eq!(stood(&told), standing, "{case}");
            assert_eq!(named_each(&told.replaced), replaced, "{case}");
            assert_eq!(named_each(&told.beside), beside, "{case}");
        }
    }

    /// WHICH ACCOUNT EXISTS FOR A WRITER is that of the last piece of its own run to have landed one on the
    /// run's branch, whether or not that is on the main line, else the one that stands there, else none;
    /// one that is pending elsewhere, or not landed in its own run, is none to it.
    #[test]
    fn a_writer_is_given_its_own_runs_account_and_else_the_one_that_stands() {
        let line = |brought: &[(&'static str, &'static str)]| LineSeen {
            brought: brought.to_vec(),
            history: vec!["m1"],
            ..LineSeen::default()
        };
        let fails = LineSeen {
            fails_on: vec!["before"],
            ..LineSeen::default()
        };
        let before = || tells("before/x", "a");
        let of = |named: &str| serde_json::from_value::<Existed>(over(named)).unwrap();
        let no_account = piece("r/v", ("holds", json!(true)), json!("none"), Some("c"));
        // (the case, the pieces that tell, git, what exists for a writer of `r`)
        let cases = [
            ("pending in another run", before(), line(&[]), Existed::None),
            (
                "one that stands",
                before(),
                line(&[("a", "m1")]),
                of("before/x"),
            ),
            ("git fails", before(), fails, Existed::Untold),
            (
                "its own run's, over the one that stands",
                [before(), tells("r/u", "b")].concat(),
                line(&[("a", "m1")]),
                of("r/u"),
            ),
            (
                "its own run's last, and not a later piece's that wrote none",
                [tells("r/u", "b"), tells("r/w", "d"), no_account].concat(),
                line(&[]),
                of("r/w"),
            ),
            (
                "its own run's last, of a piece that changed nothing",
                [tells("r/u", "b"), tells("r/w", "")].concat(),
                line(&[]),
                of("r/w"),
            ),
            (
                "its own run's whole one, and not a later piece's that knew a part",
                [
                    tells("r/u", "b"),
                    piece("r/w", ("only", json!("x")), json!("none"), Some("d")),
                ]
                .concat(),
                line(&[]),
                of("r/u"),
            ),
            (
                "one of its own run that has not landed",
                piece("r/u", ("account", json!("x")), json!("none"), None),
                line(&[("b", "m1")]),
                Existed::None,
            ),
        ];
        for (case, pieces, line, existed) in cases {
            let events = [starts(&["before", "r"]), pieces].concat();
            let found = exists(events, &line, FILE);
            assert_eq!(found.existed(), existed, "{case}");
        }
    }

    /// What exists of the file `path` for a writer of the last run started over `events`, whose tree `line`
    /// shows.
    fn exists(events: Vec<Event>, line: &LineSeen, path: &str) -> Standing {
        let writer = Writer::of(line, &events);
        let log = log(events);
        let mut found = existing(&log, STREAM, line, &writer, &[path]).unwrap();
        assert_eq!(found.len(), 1, "one for the one path asked of");
        found.remove(0)
    }

    /// A WRITER IS GIVEN THE DISPUTE that stands on its account with it: one from the main line, and one of a
    /// piece of its own run that landed on that run's branch; but neither one of another run that is not
    /// on the main line, nor one of its own run that has not landed.
    #[test]
    fn a_writer_is_given_the_disputes_its_own_tree_holds() {
        let line = |brought: &[(&'static str, &'static str)]| LineSeen {
            brought: brought.to_vec(),
            history: vec!["m1", "m2"],
            ..LineSeen::default()
        };
        let moved = |named: &str, of: &str, tip: Option<&str>| {
            piece(named, ("no_longer", json!("it moved")), over(of), tip)
        };
        let theirs = || tells("before/x", "a");
        // (the case, the pieces that tell, what the main line took, whose account it is, the disputes on it)
        let cases = [
            (
                "on the main line",
                [theirs(), moved("other/y", "before/x", Some("b"))].concat(),
                line(&[("a", "m1"), ("b", "m2")]),
                "before/x",
                vec!["it moved"],
            ),
            (
                "of a run that is not on the main line",
                [theirs(), moved("other/y", "before/x", Some("b"))].concat(),
                line(&[("a", "m1")]),
                "before/x",
                vec![],
            ),
            (
                "of its own run, of the account on the main line",
                [theirs(), moved("r/y", "before/x", Some("b"))].concat(),
                line(&[("a", "m1")]),
                "before/x",
                vec!["it moved"],
            ),
            (
                "of its own run, of that run's account",
                [tells("r/u", "a"), moved("r/y", "r/u", Some("b"))].concat(),
                line(&[]),
                "r/u",
                vec!["it moved"],
            ),
            (
                "of its own run, not landed",
                [tells("r/u", "a"), moved("r/y", "r/u", None)].concat(),
                line(&[]),
                "r/u",
                vec![],
            ),
        ];
        for (case, pieces, line, whose, disputes) in cases {
            let events = [starts(&["before", "other", "r"]), pieces].concat();
            let Standing::Stands(stands) = exists(events, &line, FILE) else {
                panic!("{case}: one exists");
            };
            assert_eq!(named(&stands.account.told.whose), whose, "{case}");
            let words: Vec<&str> = stands.disputed.iter().map(|(_, part)| &**part).collect();
            assert_eq!(words, disputes, "{case}");
        }
    }

    /// A RENAMED FILE HAS THE ACCOUNT OF THE PATH IT HAD: on the main line of the one it had as the run began,
    /// and in its own run of the one it had once that piece had landed, so through each name it had between,
    /// and never that of another file which had one of its names at another time. Where git cannot tell what
    /// was renamed, an account of the path it has now is its own, and whether another exists is not told.
    #[test]
    fn a_renamed_file_has_the_account_of_the_path_it_had() {
        // What the piece `named` tells, whole, of the file `path`.
        let of_path = |named: &str, path: &str, tip: &str| {
            let mut events = tells(named, tip);
            let mut body: Value = events[0].decode().unwrap();
            body["account"]["files"][0]["path"] = json!(path);
            events[0].data = body.to_string().into_bytes();
            events
        };
        let theirs = || of_path("before/x", "old", "a");
        let of = |named: &str| serde_json::from_value::<Existed>(over(named)).unwrap();
        // What the writer's tree renamed, and what the pieces `w` and `u` did that landed before it.
        let steps = |own: &[(&'static str, &'static str)],
                     w: &[(&'static str, &'static str)],
                     u: &[(&'static str, &'static str)]| {
            vec![("", own.to_vec()), ("w", w.to_vec()), ("u", u.to_vec())]
        };
        let once = || steps(&[("new", "old")], &[], &[]);
        let twice = || steps(&[], &[("new", "middle")], &[("middle", "old")]);
        // (the case, the pieces that tell, the renames, the path asked about, what exists)
        let cases = [
            (
                "renamed by nobody",
                theirs(),
                steps(&[], &[], &[]),
                "new",
                Existed::None,
            ),
            ("renamed", theirs(), once(), "new", of("before/x")),
            (
                "another renamed",
                theirs(),
                steps(&[("other", "old")], &[], &[]),
                "new",
                Existed::None,
            ),
            (
                "renamed by its run and then by it",
                theirs(),
                steps(&[("new", "middle")], &[], &[("middle", "old")]),
                "new",
                of("before/x"),
            ),
            (
                "told of by its own run before it was renamed",
                [theirs(), of_path("r/u", "old", "b")].concat(),
                once(),
                "new",
                of("r/u"),
            ),
            (
                "told of by the piece that renamed it",
                [theirs(), of_path("r/u", "new", "b")].concat(),
                steps(&[], &[], &[("new", "old")]),
                "new",
                of("r/u"),
            ),
            (
                "told of by the first of two that renamed it",
                [theirs(), of_path("r/u", "middle", "b")].concat(),
                twice(),
                "new",
                of("r/u"),
            ),
            (
                "told of by a piece that landed beside it",
                [theirs(), of_path("r/v", "middle", "c")].concat(),
                steps(&[("new", "middle")], &[], &[("middle", "old")]),
                "new",
                of("r/v"),
            ),
            (
                "whose old path another file has since",
                [of_path("r/u", "old", "b"), of_path("r/w", "old", "c")].concat(),
                steps(&[], &[("new", "old")], &[]),
                "new",
                of("r/u"),
            ),
            (
                "the file that has the old path since",
                [of_path("r/u", "old", "b"), of_path("r/w", "old", "c")].concat(),
                steps(&[], &[("new", "old")], &[]),
                "old",
                of("r/w"),
            ),
            (
                "asked about by the path it had before its writer renamed it",
                theirs(),
                once(),
                "old",
                of("before/x"),
            ),
            (
                "a file made where another was renamed away",
                [theirs(), of_path("r/u", "old", "b")].concat(),
                steps(&[], &[("new", "old")], &[]),
                "old",
                Existed::None,
            ),
            (
                "whose path another file of the main line had",
                [theirs(), of_path("before/y", "new", "a")].concat(),
                once(),
                "new",
                of("before/x"),
            ),
        ];
        let line = |in_tree| LineSeen {
            brought: vec![("a", "m1")],
            history: vec!["m1"],
            in_tree,
            ..LineSeen::default()
        };
        for (case, pieces, renamed, path, existed) in cases {
            let events = [starts(&["before", "r"]), pieces].concat();
            let found = exists(events, &line(renamed), path);
            assert_eq!(found.existed(), existed, "{case}");
        }

        let fails = LineSeen {
            fails_on: vec!["r"],
            ..line(vec![])
        };
        let untold = [
            ("told of by another path", theirs(), Existed::Untold),
            ("none told of", vec![], Existed::Untold),
            (
                "told of by the path it has",
                of_path("before/x", "new", "a"),
                of("before/x"),
            ),
            (
                "told of by the path it has in its own run",
                [theirs(), of_path("r/u", "new", "b")].concat(),
                of("r/u"),
            ),
        ];
        for (case, pieces, existed) in untold {
            let found = exists([starts(&["before", "r"]), pieces].concat(), &fails, "new");
            assert_eq!(found.existed(), existed, "{case}");
            if existed == Existed::Untold {
                assert_eq!(found.lines(), [PART_UNTOLD], "{case}");
            }
        }
    }

    /// WHICH CHANGED FILE HAS NO ANSWER THAT FITS. An account, and that nobody writes the file, fit any; that
    /// the account holds or holds no longer, one of which an account existed; what was known of it, and that
    /// it is left without one, one that was there before and of which none did. Which existed is what was
    /// recorded with the answer, and what is read now only where that could not be told; of two with no
    /// order there is none to confirm and none wanting, and of one that may be there either is taken. The owner's
    /// correction counts as an account does. A file that reads `generated` wants no answer.
    #[test]
    fn a_changed_file_is_silent_without_an_answer_that_fits() {
        let whose = || Whose {
            run: "before".to_string(),
            unit: "x".to_string(),
        };
        let account = |form: Form| Account {
            form,
            words: "w".to_string(),
            told: Told {
                whose: whose(),
                by: "x/implementer#0".to_string(),
                at: at(0),
            },
            review: Review::ToCome,
            correction: None,
        };
        let stands = |form: Form| {
            Standing::Stands(Stands {
                account: account(form),
                sight: Sight::Clear,
                confirmed: vec![],
                disputed: vec![],
            })
        };
        let several = |n: usize| Standing::CannotTell(vec![account(Form::Whole); n]);
        let corrected = || {
            let correction = correction_of(&corrects("1", FILE, "")).unwrap();
            Standing::Corrected(StandingCorrection {
                correction,
                confirmed: vec![],
                disputed: vec![],
                written_over: vec![],
            })
        };
        let over_it = || Existed::Correction("1".to_string());
        let words = || "w".to_string();
        // An answer of each kind, and the letter a row below names it by.
        let kinds = [
            ('a', Says::Account(words())),
            ('h', Says::Holds),
            ('l', Says::NoLonger(words())),
            ('o', Says::Only(words())),
            ('n', Says::NotRecorded),
            ('g', Says::Generated(words())),
        ];
        let over = || Existed::Account {
            whose: whose(),
            correction: None,
        };
        // (the case, whether the file was there, what existed by the answer, what exists now, which kinds fit)
        let cases = [
            (
                "no account",
                true,
                Existed::None,
                Standing::NotRecorded,
                "aong",
            ),
            (
                "one created",
                false,
                Existed::None,
                Standing::NotRecorded,
                "ag",
            ),
            ("an account", true, over(), stands(Form::Whole), "ahlg"),
            ("what was known", true, over(), stands(Form::Only), "ahlg"),
            (
                "one that came to stand since",
                true,
                Existed::None,
                stands(Form::Whole),
                "aong",
            ),
            (
                "one that two others followed since",
                true,
                over(),
                several(2),
                "ahlg",
            ),
            (
                "untold, and two with no order",
                true,
                Existed::Untold,
                several(2),
                "ag",
            ),
            (
                "untold, and one that may be there",
                true,
                Existed::Untold,
                several(1),
                "ahlong",
            ),
            (
                "untold, as what was renamed is",
                true,
                Existed::Untold,
                several(0),
                "ahlong",
            ),
            (
                "untold, and one that may be there of one created",
                false,
                Existed::Untold,
                several(1),
                "ahlg",
            ),
            (
                "untold, and one stands",
                true,
                Existed::Untold,
                stands(Form::Whole),
                "ahlg",
            ),
            (
                "untold, and none does",
                true,
                Existed::Untold,
                Standing::NotRecorded,
                "aong",
            ),
            ("a correction", true, over_it(), corrected(), "ahlg"),
            (
                "a correction that ended since",
                true,
                over_it(),
                Standing::NotRecorded,
                "ahlg",
            ),
            (
                "one recorded since",
                true,
                Existed::None,
                corrected(),
                "aong",
            ),
            (
                "untold, and a correction stands",
                true,
                Existed::Untold,
                corrected(),
                "ahlg",
            ),
        ];
        for (case, was_there, over, exists, fitting) in cases {
            let changed = Changed {
                path: FILE.to_string(),
                was_there,
            };
            let silent = |path: &str, says: &Says| {
                let answer = Answer {
                    path: path.to_string(),
                    says: says.clone(),
                    over: over.clone(),
                    correction: None,
                };
                changed.is_silent(&[answer], &exists)
            };
            let fit: String = (kinds.iter())
                .filter(|(_, says)| !silent(FILE, says))
                .map(|(letter, _)| *letter)
                .collect();
            assert_eq!(fit, fitting, "{case}");
            let of_another = kinds.iter().all(|(_, says)| silent("g", says));
            assert!(of_another, "{case}: an answer about another file is none");
            assert!(changed.is_silent(&[], &exists), "{case}: no answer");
        }
        let changed = Changed {
            path: FILE.to_string(),
            was_there: true,
        };
        assert!(!changed.is_silent(&[], &stands(Form::Generated)));
    }

    /// WHAT A REVIEWER IS GIVEN BESIDE AN ANSWER is the account it is of, where it says that one holds or
    /// holds no longer, by what was recorded with it and under the path the file had; and the one that
    /// exists now where that could not be told. Beside any other answer there is nothing.
    #[test]
    fn a_confirmation_is_read_with_the_account_it_is_of() {
        let line = LineSeen {
            brought: vec![("a", "m1"), ("b", "m2")],
            history: vec!["m1", "m2"],
            in_tree: vec![("", vec![("new", FILE)])],
            ..LineSeen::default()
        };
        let events = [
            starts(&["q", "s", "r"]),
            tells("q/x", "a"),
            tells("s/y", "b"),
        ]
        .concat();
        let of = |named: &str| serde_json::from_value::<Existed>(over(named)).unwrap();
        // (the case, the path answered about, what it says, over which, whose account stands beside it)
        let cases = [
            ("holds", FILE, Says::Holds, of("s/y"), Some("s/y")),
            (
                "no longer",
                FILE,
                Says::NoLonger("p".to_string()),
                of("s/y"),
                Some("s/y"),
            ),
            (
                "holds, of one that was replaced since",
                FILE,
                Says::Holds,
                of("q/x"),
                Some("q/x"),
            ),
            ("holds, renamed", "new", Says::Holds, of("s/y"), Some("s/y")),
            (
                "holds, of one that could not be told",
                FILE,
                Says::Holds,
                Existed::Untold,
                Some("s/y"),
            ),
            (
                "an account",
                FILE,
                Says::Account("w".to_string()),
                of("s/y"),
                None,
            ),
        ];
        let writer = Writer::of(&line, &events);
        let log = log(events);
        for (case, path, says, over, whose) in cases {
            let answer = Answer {
                path: path.to_string(),
                says,
                over,
                correction: None,
            };
            let given = answered(&log, STREAM, &line, &writer, &[answer]).unwrap();
            let [given] = &given[..] else {
                panic!("{case}: one for the one answer");
            };
            let whose_words = given.as_ref().map(|standing| {
                let Standing::Stands(Stands { account, .. }) = standing else {
                    panic!("{case}: an account");
                };
                assert_eq!(account.words, named(&account.told.whose));
                named(&account.told.whose)
            });
            assert_eq!(whose_words.as_deref(), whose, "{case}");
        }
    }

    /// WHAT A REVIEWER IS GIVEN BESIDE ANY ANSWER GIVEN OVER THE OWNER'S CORRECTION is that correction, whatever
    /// became of it since; and beside one that says an account holds or holds no longer, where which could not be
    /// told, the correction that stands now.
    #[test]
    fn an_answer_over_a_correction_is_read_with_the_owners_words() {
        let line = LineSeen {
            brought: vec![("a", "m1")],
            history: vec!["m0", "a", "m1"],
            ..LineSeen::default()
        };
        let c = |id: &str| corrects(id, FILE, "m0");
        let one = || Existed::Correction("1".to_string());
        let words = || "w".to_string();
        // (what the owner did, what the answer says and over which, the correction beside it)
        let cases = [
            (vec![c("1")], Says::Holds, one(), Some("1")),
            (vec![c("1")], Says::NoLonger(words()), one(), Some("1")),
            (vec![c("1")], Says::Account(words()), one(), Some("1")),
            (vec![c("1")], Says::Generated(words()), one(), Some("1")),
            (vec![c("1")], Says::Holds, Existed::Untold, Some("1")),
            (vec![c("1")], Says::Account(words()), Existed::Untold, None),
            (
                vec![c("1"), accepts("a", "1")],
                Says::Holds,
                one(),
                Some("1"),
            ),
            (
                vec![c("1"), ending(c("2"), "1")],
                Says::Account(words()),
                one(),
                Some("1"),
            ),
        ];
        for (at, (did, says, over, given)) in cases.into_iter().enumerate() {
            let events = [starts(&["q", "r"]), tells("q/x", "a"), did].concat();
            let writer = Writer::of(&line, &events);
            let answer = Answer {
                path: FILE.to_string(),
                says,
                over,
                correction: None,
            };
            let told = answered(&log(events), STREAM, &line, &writer, &[answer]).unwrap();
            let beside = told.iter().flatten().map(|standing| match standing {
                Standing::Corrected(of) => &*of.correction.id,
                other => panic!("{at}: {other:?}"),
            });
            assert_eq!(beside.collect::<Vec<_>>(), Vec::from_iter(given), "{at}");
        }
    }

    /// WHAT A PIECE THAT LANDED ANSWERED IS READ BY THE PATH IT LEFT THE FILE AT, whatever pieces renamed it
    /// since in the tree it is read in; and that of one which has not, by the path the file has there.
    #[test]
    fn an_answer_of_a_landed_piece_is_read_as_its_tree_was() {
        let line = LineSeen {
            brought: vec![("a", "m1")],
            history: vec!["m1"],
            in_tree: vec![
                ("", vec![]),
                ("two", vec![("last", "middle")]),
                ("one", vec![("middle", FILE)]),
            ],
            ..LineSeen::default()
        };
        let events = [starts(&["before", "r"]), tells("before/x", "a")].concat();
        let theirs = || serde_json::from_value::<Existed>(over("before/x")).unwrap();
        let log = log(events.clone());
        // (the piece that answers, the path it answers about, whether the account is read beside it)
        let cases = [
            ("one", "middle", true),
            ("one", "last", false),
            ("two", "last", true),
            ("two", "middle", true),
            ("three", "last", true),
            ("three", "middle", false),
        ];
        for (unit, path, is_read) in cases {
            let answer = Answer {
                path: path.to_string(),
                says: Says::Holds,
                over: theirs(),
                correction: None,
            };
            let writer = Writer::of(&line, &events).once_landed(unit);
            let given = answered(&log, STREAM, &line, &writer, &[answer]).unwrap();
            let words = given.iter().map(|of| match of.as_ref()? {
                Standing::Stands(stands) => Some(&*stands.account.words),
                other => panic!("{unit}: {path}: {other:?}"),
            });
            let read = is_read.then_some("before/x");
            assert_eq!(words.collect::<Vec<_>>(), [read], "{unit}: {path}");
        }
    }

    /// An answer counts for the account it was given over alone, and once its own piece is on the main line;
    /// what a writer knew of a file that had an account is no answer; and an account says what of the one it
    /// replaced its writer did not see.
    #[test]
    fn an_answer_is_of_the_account_recorded_with_it() {
        let line = || LineSeen {
            brought: vec![("a", "m1"), ("b", "m2"), ("c", "m3")],
            history: vec!["m1", "m2", "m3"],
            fails_on: vec!["lost"],
            ..LineSeen::default()
        };
        let said = |(key, words): (&str, Value), over: Value, tip: &str| {
            piece("s/w", (key, words), over, Some(tip))
        };
        let is_so = || ("holds", json!(true));
        let moved = || ("no_longer", json!("it moved"));
        let read = |more: Vec<Event>| {
            let (first, second) = (tells("q/x", "a"), tells("r/u", "b"));
            read(
                [starts(&["q", "r", "s", "lost"]), first, second, more].concat(),
                &line(),
            )
        };
        // (the case, the last piece's records, who confirms the account that stands, who disputes it)
        let at_last = || over("r/u");
        let cases = [
            ("confirmed", said(is_so(), at_last(), "c"), 1, vec![]),
            (
                "disputed",
                said(moved(), at_last(), "c"),
                0,
                vec!["it moved"],
            ),
            (
                "confirmed over the one before",
                said(is_so(), over("q/x"), "c"),
                0,
                vec![],
            ),
            (
                "disputed over the one before",
                said(moved(), over("q/x"), "c"),
                0,
                vec![],
            ),
            (
                "confirmed over none",
                said(is_so(), json!("none"), "c"),
                0,
                vec![],
            ),
            (
                "confirmed over one that could not be told",
                said(is_so(), json!("could not be told"), "c"),
                0,
                vec![],
            ),
            (
                "confirmed off the main line",
                said(is_so(), at_last(), "d"),
                0,
                vec![],
            ),
            (
                "disputed where git fails",
                piece("lost/w", moved(), at_last(), Some("c")),
                0,
                vec![],
            ),
            (
                "what was known of a file that had an account",
                said(("only", json!("x")), at_last(), "c"),
                0,
                vec![],
            ),
        ];
        for (case, records, confirmed, disputed) in cases {
            let Standing::Stands(stands) = read(records).standing else {
                panic!("{case}: one stands");
            };
            assert_eq!(named(&stands.account.told.whose), "r/u", "{case}");
            assert_eq!(stands.confirmed.len(), confirmed, "{case}");
            let words: Vec<&str> = stands.disputed.iter().map(|(_, part)| &**part).collect();
            assert_eq!(words, disputed, "{case}");
        }

        let whose = |named: &str| {
            let (run, unit) = named.split_once('/').unwrap();
            Whose {
                run: run.to_string(),
                unit: unit.to_string(),
            }
        };
        let untold = || json!("could not be told");
        // (the case, the last account's own records, what its writer saw of the one before)
        let cases = [
            (
                "given it",
                said(("account", json!("x")), at_last(), "c"),
                Sight::Clear,
            ),
            (
                "given another",
                said(("account", json!("x")), over("q/x"), "c"),
                Sight::Without(vec![whose("r/u")]),
            ),
            (
                "given none",
                said(("generated", json!("x")), json!("none"), "c"),
                Sight::Without(vec![whose("r/u")]),
            ),
            (
                "it could not be told what it was given",
                said(("account", json!("x")), untold(), "c"),
                Sight::Untold,
            ),
        ];
        for (case, records, sight) in cases {
            let Standing::Stands(stands) = read(records).standing else {
                panic!("{case}: one stands");
            };
            assert_eq!(named(&stands.account.told.whose), "s/w", "{case}");
            assert_eq!(stands.sight, sight, "{case}");
        }
        let alone = piece("s/w", ("account", json!("x")), untold(), Some("c"));
        let alone = super::tests::read([starts(&["s"]), alone].concat(), &line());
        let Standing::Stands(alone) = alone.standing else {
            panic!("it stands");
        };
        assert_eq!(alone.sight, Sight::Clear, "it replaced none");
    }

    /// AN ACCOUNT FOLLOWS ITS FILE along the main line: an answer about an earlier name of it is of it, but
    /// one of a run that landed before the file had that name, or began once it had lost it, is of another
    /// file; and so is what existed for a writer.
    #[test]
    fn an_answer_is_of_the_file_that_had_that_name_then() {
        let line = || LineSeen {
            brought: vec![("a", "m1"), ("b", "m2"), ("c", "m3")],
            history: vec!["m0", "m1", "m2", "m3"],
            // `g` came to be `f` by the second of these.
            renamed: vec![vec![("f", Some("m2")), ("g", None)]],
            ..LineSeen::default()
        };
        let told = |path: &str, tip: Option<&str>| {
            let mut events = piece("r/u", ("account", json!("x")), json!("none"), tip);
            let mut told: Value = events[0].decode().unwrap();
            told["account"]["files"][0]["path"] = json!(path);
            events[0].data = told.to_string().into_bytes();
            events
        };
        let stands = Ok("r/u".to_string());
        // (the case, the path answered about, where its run began, where the piece landed, which stands of
        // `f`, whether it is pending there)
        let cases = [
            (
                "by its name before",
                "g",
                "m0",
                Some("a"),
                stands.clone(),
                false,
            ),
            (
                "by that name, with the rename",
                "g",
                "m0",
                Some("b"),
                stands.clone(),
                false,
            ),
            (
                "by that name, begun before it",
                "g",
                "m1",
                Some("c"),
                stands.clone(),
                false,
            ),
            (
                "by that name, begun after it",
                "g",
                "m2",
                Some("c"),
                Err(vec![]),
                false,
            ),
            (
                "by its name now, with the rename",
                "f",
                "m0",
                Some("b"),
                stands.clone(),
                false,
            ),
            ("by its name now", "f", "m2", Some("c"), stands, false),
            (
                "by its name now, landed before",
                "f",
                "m0",
                Some("a"),
                Err(vec![]),
                false,
            ),
            (
                "by its name before, not landed",
                "g",
                "m1",
                None,
                Err(vec![]),
                true,
            ),
            (
                "by that name, not landed, begun after",
                "g",
                "m2",
                None,
                Err(vec![]),
                false,
            ),
        ];
        for (case, path, at, tip, standing, is_pending) in cases {
            let log = log([vec![began("r", at)], told(path, tip)].concat());
            let line = line();
            let read = Accounts::read(&log, STREAM, &line, &[FILE]).unwrap();
            let read = read.expect("some record answers about a name of it");
            let existed = match &standing {
                Ok(named) => serde_json::from_value(over(named)).unwrap(),
                Err(_) => Existed::None,
            };
            assert_eq!(stood(&read.of(FILE)), standing, "{case}");
            assert_eq!(
                read.of(FILE).pending.len(),
                usize::from(is_pending),
                "{case}"
            );
            let another = Writer {
                run: "another".to_string(),
                renamed: Some(Vec::new()),
                ..Writer::default()
            };
            let exists = existing(&log, STREAM, &line, &another, &[FILE]).unwrap();
            assert_eq!(exists[0].existed(), existed, "{case}");
        }
    }

    /// A file nobody answers about is told by the decisions and every run's start; one somebody does by the
    /// records from the first run that did beside them, and no earlier one's; and where no run answers about
    /// any file, by the decisions alone.
    #[test]
    fn the_rest_of_the_record_is_read_only_where_a_decision_answers_about_the_file() {
        let events = [starts(&["before", "r"]), tells("r/u", "a")].concat();
        let (log, line) = (log(events), LineSeen::default());
        let typed = |from, types: &[&str], materialized| CountedRead::Typed {
            stream: STREAM.to_string(),
            from,
            only: true,
            types: types.iter().map(|type_| type_.to_string()).collect(),
            materialized,
        };
        let decisions = || typed(0, &[TYPE_DECISION_MADE], 1);
        let rest = [
            decisions(),
            typed(0, &[TYPE_RUN_STARTED], 2),
            typed(1, &LIFE_TYPES, 3),
        ];
        // (the file asked about, whether anything was told of it, the reads that took)
        let cases = [
            ("g", false, rest[..2].to_vec()),
            (FILE, true, rest.to_vec()),
        ];
        for (path, is_told, reads) in cases {
            let counted = ReadCountingStore::new(&log);
            let told = Accounts::read(&counted, STREAM, &line, &[path]).unwrap();
            assert_eq!(told.is_some(), is_told, "{path}");
            assert_eq!(counted.reads(), reads, "{path}");
        }
        let silent = self::log(starts(&["before", "r"]));
        let counted = ReadCountingStore::new(&silent);
        let told = Accounts::read(&counted, STREAM, &line, &[FILE]).unwrap();
        assert!(told.is_none());
        assert_eq!(counted.reads(), [typed(0, &[TYPE_DECISION_MADE], 0)]);
    }

    /// The owner's correction `id` of the file `path`, its words its id, recorded with `main` at the commit
    /// `at`, where one is.
    fn corrects(id: &str, path: &str, at: &str) -> Event {
        let files = json!([{"path": path, "account": id, "over": "none"}]);
        let mut account = json!({"of": "correction", "files": files});
        if !at.is_empty() {
            account["base"] = json!("main");
            account["commit"] = json!(at);
        }
        ev_value(
            TYPE_DECISION_MADE,
            json!({"id": id, "summary": "s", "account": account}),
        )
    }

    /// `event`, whose `supersedes` names `ended`.
    fn ending(event: Event, ended: &str) -> Event {
        let mut data: Value = event.decode().unwrap();
        data["supersedes"] = json!(ended);
        Event {
            data: data.to_string().into_bytes(),
            ..event
        }
    }

    /// How `ending` ended a correction, and by which decision or whose account.
    fn how(ending: &Ending) -> String {
        match ending {
            Ending::Again { id, .. } => format!("again {id}"),
            Ending::Accepted { id, .. } => format!("accepted {id}"),
            Ending::Replaced(told) => format!("by {}", named(&told.whose)),
        }
    }

    /// Each correction on `log` by its id, in the order of those, and how it ended, empty where it stands.
    pub(super) fn ended_each(log: &HandBuiltLog, line: &AskedLine) -> Vec<(String, String)> {
        let ended = endings(log, STREAM, line).unwrap().into_iter();
        let ended = ended.map(|(id, ending)| (id, ending.as_ref().map(how).unwrap_or_default()));
        let mut ended: Vec<_> = ended.collect();
        ended.sort();
        ended
    }

    pub(super) fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let pairs = pairs.iter();
        pairs.map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    /// The decision `id`, which carries no account and names `ended`.
    fn accepts(id: &str, ended: &str) -> Event {
        let data = json!({"id": id, "summary": "s"});
        ending(ev_value(TYPE_DECISION_MADE, data), ended)
    }

    /// What is told of the file `path` over `events`, and what is where the correction `stands` of it and each
    /// of `ended`, the last recorded first, ended as its text says by the decision beside it.
    fn told_and(
        events: Vec<Event>,
        line: &LineSeen,
        path: &str,
        (stands, ended): (Option<&str>, &[(&str, &str, &str)]),
    ) -> [Option<Vec<String>>; 2] {
        let data = |event: &Event| event.decode::<Value>().unwrap();
        let place = |id: &str| events.iter().position(|event| data(event)["id"] == id);
        let decided = |text: &str, id: &str| {
            let at = utc(at(place(id).unwrap() as u64));
            fill(text, &[("at", &at), ("id", id)])
        };
        let of = |called: &str, id: &str| {
            let head = fill(PART_WHOLE, &[("account", called), ("words", id)]);
            let written = decided(PART_BY_THE_OWNER, id);
            vec![head, written, PART_REVIEW_OWNER.to_string()]
        };
        let none = || vec![PART_NOT_RECORDED.to_string()];
        let mut lines = stands.map_or_else(none, |id| of(PART_STANDS, id));
        for (id, how, by) in ended {
            lines.extend(of(PART_REPLACED, id));
            lines.push(decided(how, by));
        }
        let is_told = stands.is_some() || !ended.is_empty();
        let told = Accounts::show(&log(events.clone()), STREAM, line, path).unwrap();
        [told.map(|told| told.lines()), is_told.then_some(lines)]
    }

    /// WHICH CORRECTION STANDS: the last in the log, whether or not it names the one before it, until a
    /// decision of the owner's names it; no one he replaced comes back, and each that ended did so by the first
    /// record after it that named it or corrected the file again.
    #[test]
    fn the_last_correction_in_the_log_stands_until_the_owner_ends_it() {
        let c = |id: &str| corrects(id, FILE, "");
        let again = |id: &str, ended: &str| ending(c(id), ended);
        let by_an_agent = |event: Event| event.with_meta(META_SPAWN, "u/lens#0");
        let (corrected, accepted) = (PART_CORRECTED_AGAIN, PART_ACCEPTED);
        type Told<'t> = (Option<&'t str>, &'t [(&'t str, &'t str, &'t str)]);
        let cases: [(&str, Vec<Event>, Told); 11] = [
            ("one", vec![c("1")], (Some("1"), &[])),
            (
                "one over the other",
                vec![c("1"), again("2", "1")],
                (Some("2"), &[("1", corrected, "2")]),
            ),
            (
                "neither over the other",
                vec![c("1"), c("2")],
                (Some("2"), &[("1", corrected, "2")]),
            ),
            (
                "accepted",
                vec![c("1"), accepts("a", "1")],
                (None, &[("1", accepted, "a")]),
            ),
            (
                "the last accepted",
                vec![c("1"), again("2", "1"), accepts("a", "2")],
                (None, &[("2", accepted, "a"), ("1", corrected, "2")]),
            ),
            (
                "the last accepted, neither over the other",
                vec![c("1"), c("2"), accepts("a", "2")],
                (None, &[("2", accepted, "a"), ("1", corrected, "2")]),
            ),
            (
                "the first accepted once there was another",
                vec![c("1"), c("2"), accepts("a", "1")],
                (Some("2"), &[("1", corrected, "2")]),
            ),
            (
                "corrected again once accepted",
                vec![c("1"), accepts("a", "1"), c("2")],
                (Some("2"), &[("1", accepted, "a")]),
            ),
            (
                "accepted twice",
                vec![c("1"), accepts("a", "1"), accepts("b", "1")],
                (None, &[("1", accepted, "a")]),
            ),
            (
                "named by an agent",
                vec![c("1"), by_an_agent(accepts("a", "1"))],
                (Some("1"), &[]),
            ),
            (
                "an agent's",
                vec![c("1"), by_an_agent(again("2", "1"))],
                (Some("1"), &[]),
            ),
        ];
        for (case, events, expected) in cases {
            let [told, expected] = told_and(events, &LineSeen::default(), FILE, expected);
            assert_eq!(told, expected, "{case}");
        }
    }

    /// A CORRECTION FOLLOWS ITS FILE along the main line from the commit it was recorded at: it is of the path it
    /// was recorded by and of each name that line gave the file since, until another file has that; and where
    /// git cannot tell, of the path as recorded.
    #[test]
    fn a_correction_is_of_the_file_it_was_recorded_of() {
        let (to_g, back) = (("f", "g"), ("g", "f"));
        let line = |touched: &[(&'static str, &[(&'static str, &'static str)])]| LineSeen {
            history: vec!["m0", "m1", "m2", "m3"],
            touched: (touched.iter())
                .map(|(by, files)| (*by, files.to_vec()))
                .collect(),
            ..LineSeen::default()
        };
        // (the case, the path corrected, the commit that was at, what the main line changed, those of `f`, `g`
        // and `h` it is of)
        type Changed<'c> = &'c [(&'static str, &'static [(&'static str, &'static str)])];
        let cases: [(&str, &str, &str, Changed, &[&str]); 16] = [
            ("as it was", "f", "m0", &[], &["f"]),
            ("changed", "f", "m0", &[("m1", &[("", "f")])], &["f"]),
            ("renamed", "f", "m0", &[("m1", &[("f", "g")])], &["f", "g"]),
            (
                "renamed twice",
                "f",
                "m0",
                &[("m1", &[("f", "g")]), ("m2", &[("g", "h")])],
                &["f", "g", "h"],
            ),
            (
                "renamed and back",
                "f",
                "m0",
                &[("m1", &[("f", "g")]), ("m2", &[("g", "f")])],
                &["f", "g"],
            ),
            (
                "another file written in its place",
                "f",
                "m0",
                &[("m1", &[("f", "g")]), ("m2", &[("", "f")])],
                &["g"],
            ),
            (
                "another moved to its place as it left",
                "f",
                "m0",
                &[("m1", &[("f", "g"), ("h", "f")])],
                &["g"],
            ),
            (
                "another moved to its place once it was deleted",
                "f",
                "m0",
                &[("m1", &[("", "f")]), ("m2", &[("g", "f")])],
                &[],
            ),
            (
                "renamed by the commit it was recorded at",
                "f",
                "m1",
                &[("m1", &[("f", "g")])],
                &["f"],
            ),
            (
                "of a file not there yet, where another had been renamed away",
                "f",
                "m1",
                &[("m1", &[("f", "g")]), ("m2", &[("", "f")])],
                &["f"],
            ),
            (
                "another moved to its place once it had left",
                "f",
                "m0",
                &[("m1", &[("f", "g")]), ("m2", &[("h", "f")])],
                &["g"],
            ),
            (
                "of a file not there yet, which a rename then brings",
                "f",
                "m0",
                &[("m1", &[("", "g")]), ("m2", &[("g", "f")])],
                &["f"],
            ),
            (
                "of one a rename brings, which is then renamed on",
                "f",
                "m0",
                &[("m1", &[("g", "f")]), ("m2", &[("f", "h")])],
                &["f", "h"],
            ),
            (
                "of one a rename brings, in whose place another is moved once it was deleted",
                "f",
                "m0",
                &[
                    ("m1", &[("g", "f")]),
                    ("m2", &[("", "f")]),
                    ("m3", &[("h", "f")]),
                ],
                &[],
            ),
            (
                "recorded at a commit git does not know",
                "f",
                "gone",
                &[("m1", &[("f", "g")])],
                &["f"],
            ),
            (
                "recorded at none",
                "f",
                "",
                &[("m1", &[("f", "g")])],
                &["f"],
            ),
        ];
        for (case, path, at, touched, of) in cases {
            for asked in ["f", "g", "h"] {
                let stands = of.contains(&asked).then_some("1");
                let events = vec![corrects("1", path, at)];
                let [told, expected] = told_and(events, &line(touched), asked, (stands, &[]));
                assert_eq!(told, expected, "{case}: {asked}");
            }
        }
        let line = line(&[("m2", &[to_g]), ("m3", &[back])]);
        let events = vec![corrects("1", "f", "m1"), corrects("2", "g", "m2")];
        let expected = (Some("2"), &[("1", PART_CORRECTED_AGAIN, "2")][..]);
        let [told, expected] = told_and(events, &line, "f", expected);
        assert_eq!(told, expected, "of one file by two names");
    }

    /// WHAT A PATH NOW IS: the name the main line gave the file it renamed away from there, through each rename
    /// since; none of a path it holds, of a file it deleted or gave another's place, or of a base that is none.
    #[test]
    fn a_path_a_file_left_is_that_file_by_the_name_it_has_now() {
        // (the case, the last commit that held `f`, what the main line changed, the name of its file now)
        type Changed<'c> = &'c [(&'static str, &'c [(&'static str, &'static str)])];
        let cases: [(&str, Option<&str>, Changed, Option<&str>); 7] = [
            ("there", None, &[("m1", &[("", "f")])], None),
            (
                "renamed",
                Some("m1"),
                &[("m1", &[("h", "f")]), ("m2", &[("f", "g")])],
                Some("g"),
            ),
            (
                "renamed twice",
                Some("m0"),
                &[("m1", &[("f", "g")]), ("m2", &[("g", "h")])],
                Some("h"),
            ),
            (
                "renamed, and another written where it was between",
                Some("m0"),
                &[("m1", &[("f", "g")]), ("m2", &[("g", "h"), ("", "g")])],
                Some("h"),
            ),
            ("deleted", Some("m0"), &[("m1", &[("", "f")])], None),
            (
                "renamed, and another moved to its place since",
                Some("m0"),
                &[
                    ("m1", &[("f", "g")]),
                    ("m2", &[("", "g")]),
                    ("m3", &[("h", "g")]),
                ],
                None,
            ),
            (
                "last held by a commit git does not know",
                Some("gone"),
                &[("m1", &[("f", "g")])],
                None,
            ),
        ];
        for (case, held, touched, now) in cases {
            let line = LineSeen {
                history: vec!["m0", "m1", "m2", "m3"],
                touched: (touched.iter())
                    .map(|(by, files)| (*by, files.to_vec()))
                    .collect(),
                held: held.map(|held| ("f", held)).into_iter().collect(),
                ..LineSeen::default()
            };
            assert_eq!(called_now(&line, "main", "f").as_deref(), now, "{case}");
            assert_eq!(called_now(&line, "rigger/item/x", "f"), None, "{case}");
        }
    }

    /// A READ BY A PATH ITS FILE LEFT is of the file's corrections by whatever name each was recorded: the last of
    /// them stands there as it does by the name the file has now.
    #[test]
    fn a_path_a_file_left_reads_the_corrections_of_that_file() {
        let line = LineSeen {
            history: vec!["m0", "m1", "m2"],
            touched: vec![("m1", vec![("f", "g")]), ("m2", vec![("g", "h")])],
            held: vec![("f", "m0"), ("g", "m1")],
            ..LineSeen::default()
        };
        let events = vec![
            corrects("1", "f", "m0"),
            ending(corrects("2", "g", "m1"), "1"),
            accepts("a", "2"),
            corrects("3", "h", "m2"),
            corrects("x", "k", "m2"),
        ];
        let ended = [("2", PART_ACCEPTED, "a"), ("1", PART_CORRECTED_AGAIN, "2")];
        for asked in ["f", "g", "h"] {
            let [told, expected] = told_and(events.clone(), &line, asked, (Some("3"), &ended));
            assert_eq!(told, expected, "{asked}");
        }
    }

    /// WHOSE A PATH IS THAT THE MAIN LINE RENAMED A FILE AWAY FROM, by what the reader's checkout holds and by
    /// what the owner corrected: that file's, unless another has come there which that line has not got. What is
    /// read by it, recorded by it and accepted by it is of the one file alike.
    #[test]
    fn a_path_a_file_left_is_anothers_where_the_checkout_or_a_correction_says_so() {
        // (the case, what the checkout holds of `f`, which the main line renamed to `g`, each correction with its
        // path and its commit, which of them stands by `f` and by `g`, the path one made by `f` is recorded of)
        type Case<'c> = (
            &'c str,
            &'c [&'static str],
            &'c [[&'c str; 3]],
            [Option<&'c str>; 2],
            &'c str,
        );
        let (old, new) = (["old", "f", "m0"], ["new", "g", "m1"]);
        let (other, lost) = (["other", "f", "m1"], ["lost", "f", "gone"]);
        let (by_old, by_new) = (Some("old"), Some("new"));
        let (by_other, by_lost) = (Some("other"), Some("lost"));
        let cases: [Case; 14] = [
            ("the renamed one", &["g"], &[old], [by_old; 2], "g"),
            ("neither", &[], &[new], [by_new; 2], "g"),
            (
                "the one not renamed there",
                &["f"],
                &[old],
                [by_old; 2],
                "g",
            ),
            ("both", &["f", "g"], &[old], [None, by_old], "f"),
            (
                "both, by its new name",
                &["f", "g"],
                &[new],
                [None, by_new],
                "f",
            ),
            ("both, none corrected", &["f", "g"], &[], [None; 2], "f"),
            (
                "the renamed one, none corrected",
                &["g"],
                &[],
                [None; 2],
                "g",
            ),
            (
                "both, each corrected",
                &["f", "g"],
                &[old, other],
                [by_other, by_old],
                "f",
            ),
            (
                "both, the other first",
                &["f", "g"],
                &[other, new],
                [by_other, by_new],
                "f",
            ),
            (
                "the renamed one, each corrected",
                &["g"],
                &[old, other],
                [by_other, by_old],
                "f",
            ),
            (
                "neither, the other first",
                &[],
                &[other, new],
                [by_other, by_new],
                "f",
            ),
            (
                "the one not renamed there, each corrected",
                &["f"],
                &[old, other],
                [by_old; 2],
                "g",
            ),
            (
                "both, one git cannot place",
                &["f", "g"],
                &[old, lost],
                [by_lost, by_old],
                "f",
            ),
            (
                "the renamed one, one git cannot place",
                &["g"],
                &[lost],
                [by_lost, None],
                "g",
            ),
        ];
        for (case, here, corrected, stand, of) in cases {
            let line = LineSeen {
                history: vec!["m0", "m1", "m2"],
                touched: vec![("m1", vec![("f", "g")])],
                held: vec![("f", "m0")],
                here: here.to_vec(),
                ..LineSeen::default()
            };
            let events = corrected
                .iter()
                .map(|[id, path, at]| corrects(id, path, at));
            let log = log(events.collect());
            for (path, stands) in ["f", "g"].into_iter().zip(stand) {
                let told = Accounts::show(&log, STREAM, &line, path).unwrap();
                let told = told.and_then(|told| told.correction);
                let told = told.as_ref().map(|one| &*one.correction.id);
                assert_eq!(told, stands, "{case}: {path}");
            }
            let says = |act| {
                let asked = parts::Asked::File("f");
                let says = parts::owner_says(&log, STREAM, &line, None, &asked, act, "d");
                says.unwrap()
            };
            let ends = |says: &Value| says["supersedes"].as_str().map(str::to_string);
            let corrects = says(parts::Act::Corrects {
                words: "w",
                base: "main",
                commit: Some("m1"),
            });
            let corrects = corrects.unwrap();
            let its = &corrects["account"]["files"][0]["path"];
            assert_eq!(its, &json!(of), "{case}: corrected");
            let before = stand[usize::from(of == "g")].map(str::to_string);
            assert_eq!(ends(&corrects), before, "{case}: corrected");
            let accepts = says(parts::Act::Accepts).map(|says| ends(&says).unwrap());
            assert_eq!(accepts.as_deref(), stand[0], "{case}: accepted");
        }
    }

    /// The account beside a correction says that it is the one the owner corrected, or that it was written
    /// without sight of his words, whichever of these may be the latest, and neither where it was written over
    /// them and git cannot tell that it is on the main line; and a writer is given the correction and not it.
    #[test]
    fn the_account_beside_a_correction_says_what_it_is_to_it() {
        let events = [starts(&["r", "s"]), tells("r/u", "a"), tells("s/w", "c")].concat();
        let over = |named: &str| {
            let mut one = corrects("1", FILE, "m0");
            let mut data: Value = one.decode().unwrap();
            data["account"]["files"][0]["over"] = over(named);
            one.data = data.to_string().into_bytes();
            one
        };
        let line = |history: &[&'static str]| LineSeen {
            brought: vec![("a", "m1"), ("c", "m2")],
            history: history.to_vec(),
            ..LineSeen::default()
        };
        let in_order = ["m0", "a", "c", "m1", "m2"];
        // (the account corrected, git, those beside it with what each is to the correction)
        let (corrected, unseen) = (PART_CORRECTED, PART_UNSEEN_CORRECTION);
        let cases = [
            ("s/w", &in_order[..], vec![("s/w", corrected)]),
            ("r/u", &in_order, vec![("s/w", unseen)]),
            ("r/u", &["m0"], vec![("s/w", unseen), ("r/u", corrected)]),
        ];
        for (named, history, beside) in cases {
            let log = log([events.clone(), vec![over(named)]].concat());
            let told = Accounts::show(&log, STREAM, &line(history), FILE).unwrap();
            let lines = told.unwrap().lines();
            let called = match beside.len() {
                1 => PART_BENEATH,
                _ => PART_UNORDERED,
            };
            let head = |named: &str| fill(PART_WHOLE, &[("account", called), ("words", named)]);
            let expected: Vec<String> = (beside.iter())
                .flat_map(|(named, is)| [head(named), is.to_string()])
                .collect();
            let opens = head("");
            let of_it = |line: &&String| {
                line.starts_with(&opens) || [corrected, unseen].contains(&&***line)
            };
            let of_it: Vec<&String> = lines.iter().filter(of_it).collect();
            assert_eq!(of_it, expected.iter().collect::<Vec<_>>(), "{named}");
            let is_untold = lines.iter().any(|line| line == PART_BENEATH_UNTOLD);
            assert_eq!(is_untold, beside.len() > 1, "{named}: {lines:?}");

            let another = Writer {
                run: "another".to_string(),
                renamed: Some(Vec::new()),
                ..Writer::default()
            };
            let exists = existing(&log, STREAM, &line(history), &another, &[FILE]).unwrap();
            let existed = Existed::Correction("1".to_string());
            assert_eq!(exists[0].existed(), existed, "{named}");
        }

        let over_it = json!({"correction": "1"});
        let lost = piece("lost/w", ("account", json!("x")), over_it, Some("c"));
        let events = [starts(&["lost"]), vec![corrects("1", FILE, "m0")], lost].concat();
        let line = LineSeen {
            fails_on: vec!["lost"],
            ..line(&in_order)
        };
        let told = Accounts::show(&log(events), STREAM, &line, FILE).unwrap();
        let lines = told.unwrap().lines();
        assert!(
            lines.contains(&PART_BENEATH_UNTOLD.to_string()),
            "{lines:?}"
        );
        let is_said = |line: &String| [PART_CORRECTED, PART_UNSEEN_CORRECTION].contains(&&**line);
        assert!(!lines.iter().any(is_said), "{lines:?}");
    }

    /// AN ACCOUNT WRITTEN OVER A CORRECTION, or over one that was, is what its run's later writers are given once
    /// it landed there, and is what ends that correction once it is on the main line, the first of them; but for a
    /// decision of the owner's that did before. One written over an earlier correction, or over none of them, is
    /// neither. Who confirmed or disputed the correction is told of it. What no such account reached is told as it
    /// was.
    #[test]
    fn an_account_written_over_a_correction_takes_its_place() {
        let wrote = |named: &str, over: Value, tip: Option<&str>| {
            piece(named, ("account", json!(named)), over, tip)
        };
        let over_one = |id: &str| json!({"correction": id});
        let c = |id: &str| vec![corrects(id, FILE, "m0")];
        let again = |id: &str, ended: &str| vec![ending(corrects(id, FILE, "m0"), ended)];
        let accepted = || vec![accepts("a", "1")];
        let holds = |named: &str| piece(named, ("holds", json!(true)), over_one("1"), Some("b"));
        let with = |brought: &[(&'static str, &'static str)]| LineSeen {
            brought: [&[("a", "m1")], brought].concat(),
            history: vec!["m0", "a", "m1", "b", "c", "d", "m2", "m3"],
            ..LineSeen::default()
        };
        let existed = |over: Value| serde_json::from_value::<Existed>(over).unwrap();
        let whose = |named: &str| existed(over(named));
        let by = |named: &str| existed(over_through(named, "1"));
        let his = |id: &str| Existed::Correction(id.to_string());
        let (off, clear) = (|| with(&[]), || Sight::Clear);
        let unseen = |named: &str| Sight::Without(vec![whose(named).whose().unwrap().clone()]);
        // The account of `named`, over the correction or what else `over` has it, by a name the main line never gave
        // the file.
        let apart = |named: &str, over: Value| {
            let files = json!([{"path": "between", "account": named, "over": over}]);
            telling(named, ("files", files), Some("b"))
        };
        /// What is told of the file: the correction that stands, whose account is there or beside it and what its
        /// writer saw, each correction that ended and how.
        type Told<'t> = (Option<&'t str>, &'t str, Sight, &'t [(&'t str, &'t str)]);
        // (the case, what was recorded since the account of `q/x` landed, git, what exists for a writer of the run
        // `r` and for one of another, what is told)
        type Case<'t> = (&'t str, Vec<Event>, LineSeen, [Existed; 2], Told<'t>);
        let cases: Vec<Case> = vec![
            (
                "none over it",
                c("1"),
                off(),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "landed in its run alone",
                [c("1"), wrote("r/u", over_one("1"), Some("b"))].concat(),
                off(),
                [by("r/u"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "not landed",
                [c("1"), wrote("r/u", over_one("1"), None)].concat(),
                off(),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "landed in its run before the correction",
                [wrote("r/u", json!("none"), Some("b")), c("1")].concat(),
                off(),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "landed in its run without sight of the correction",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    wrote("r/v", over("q/x"), Some("c")),
                ]
                .concat(),
                off(),
                [by("r/u"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "over the one before",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    again("2", "1"),
                ]
                .concat(),
                off(),
                [his("2"), his("2")],
                (Some("2"), "q/x", clear(), &[("1", "again 2")]),
            ),
            (
                "through another",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    wrote("r/v", over_through("r/u", "1"), Some("c")),
                ]
                .concat(),
                off(),
                [by("r/v"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "on the main line",
                [c("1"), wrote("r/u", over_one("1"), Some("b"))].concat(),
                with(&[("b", "m2")]),
                [by("r/u"), by("r/u")],
                (None, "r/u", clear(), &[("1", "by r/u")]),
            ),
            (
                "through another, on the main line",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    wrote("r/v", over_through("r/u", "1"), Some("c")),
                ]
                .concat(),
                with(&[("b", "m2"), ("c", "m2")]),
                [by("r/v"), by("r/v")],
                (None, "r/v", clear(), &[("1", "by r/u")]),
            ),
            (
                "through one that is not there",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), None),
                    wrote("r/v", over_through("r/u", "1"), Some("c")),
                ]
                .concat(),
                with(&[("c", "m2")]),
                [by("r/v"), by("r/v")],
                (None, "r/v", clear(), &[("1", "by r/v")]),
            ),
            (
                "through one of a name the main line never gave the file",
                [
                    c("1"),
                    apart("r/u", over_one("1")),
                    wrote("r/v", over_through("r/u", "1"), Some("c")),
                ]
                .concat(),
                with(&[("b", "m2"), ("c", "m2")]),
                [by("r/v"), by("r/v")],
                (None, "r/v", clear(), &[("1", "by r/u")]),
            ),
            (
                "of such a name, which the next piece of its run confirmed by its last",
                [
                    c("1"),
                    apart("r/u", over_one("1")),
                    piece(
                        "r/v",
                        ("holds", json!(true)),
                        over_through("r/u", "1"),
                        Some("c"),
                    ),
                ]
                .concat(),
                with(&[("b", "m2"), ("c", "m2")]),
                [by("r/u"), by("r/u")],
                (None, "r/u", clear(), &[("1", "by r/u")]),
            ),
            (
                "over one without sight of it, of such a name",
                [
                    c("1"),
                    apart("r/u", over("q/x")),
                    wrote("r/v", over("r/u"), Some("c")),
                ]
                .concat(),
                with(&[("b", "m2"), ("c", "m2")]),
                [his("1"), his("1")],
                (Some("1"), "r/v", unseen("q/x"), &[]),
            ),
            (
                "on the main line once he had corrected it again",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    again("2", "1"),
                ]
                .concat(),
                with(&[("b", "m2")]),
                [his("2"), his("2")],
                (Some("2"), "r/u", unseen("q/x"), &[("1", "again 2")]),
            ),
            (
                "on the main line before he corrected it again",
                [c("1"), wrote("r/u", over_one("1"), Some("b")), c("2")].concat(),
                with(&[("b", "m2")]),
                [his("2"), his("2")],
                (Some("2"), "r/u", clear(), &[("1", "by r/u")]),
            ),
            (
                "on the main line once he had accepted",
                [c("1"), wrote("r/u", over_one("1"), Some("b")), accepted()].concat(),
                with(&[("b", "m2")]),
                [by("r/u"), by("r/u")],
                (None, "r/u", unseen("q/x"), &[("1", "accepted a")]),
            ),
            (
                "of two runs",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    wrote("s/w", over_one("1"), Some("d")),
                ]
                .concat(),
                with(&[("b", "m2"), ("d", "m3")]),
                [by("r/u"), by("s/w")],
                (None, "s/w", unseen("r/u"), &[("1", "by r/u")]),
            ),
            (
                "after one without sight",
                [
                    c("1"),
                    wrote("r/u", over_one("1"), Some("b")),
                    wrote("s/w", over("q/x"), Some("d")),
                ]
                .concat(),
                with(&[("b", "m3"), ("d", "m2")]),
                [by("r/u"), by("r/u")],
                (None, "r/u", clear(), &[("1", "by r/u")]),
            ),
            (
                "what its writer knew of the file, which is no answer over it",
                [
                    c("1"),
                    piece("r/u", ("only", json!("x")), over_one("1"), Some("b")),
                ]
                .concat(),
                with(&[("b", "m2")]),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "a confirmation",
                [c("1"), holds("r/u")].concat(),
                with(&[("b", "m2")]),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
            (
                "two that are each over the other",
                [
                    c("1"),
                    wrote("r/u", over("r/v"), Some("b")),
                    wrote("r/v", over("r/u"), Some("c")),
                ]
                .concat(),
                off(),
                [his("1"), his("1")],
                (Some("1"), "q/x", clear(), &[]),
            ),
        ];
        for (case, records, line, [in_run, elsewhere], told) in cases {
            let events = [starts(&["q", "r", "s"]), tells("q/x", "a"), records].concat();
            let log = log(events);
            for (run, existed) in [("r", in_run), ("another", elsewhere)] {
                let writer = Writer {
                    run: run.to_string(),
                    renamed: Some(Vec::new()),
                    ..Writer::default()
                };
                let found = existing(&log, STREAM, &line, &writer, &[FILE]).unwrap();
                assert_eq!(found[0].existed(), existed, "{case}: for a writer of {run}");
            }
            let read = Accounts::read(&log, STREAM, &line, &[FILE]).unwrap();
            let read = read.unwrap().of(FILE);
            let (stands, whose, sight, ended) = told;
            let correction = read.correction.as_ref().map(|one| &*one.correction.id);
            assert_eq!(correction, stands, "{case}");
            let Standing::Stands(account) = &read.standing else {
                panic!("{case}: {:?}", read.standing);
            };
            assert_eq!(named(&account.account.told.whose), whose, "{case}");
            assert_eq!(account.sight, sight, "{case}");
            let how = |(one, ending): &(Correction, Ending)| (one.id.clone(), how(ending));
            assert_eq!(
                read.ended.iter().map(how).collect::<Vec<_>>(),
                owned(ended),
                "{case}"
            );
        }
    }

    /// WHAT A RUN WROTE OVER THE OWNER'S WORDS is the account of each file he corrected that now exists for the
    /// run, where a piece of it landed that over his correction, directly or through another account of the run;
    /// by the name the file has now. Nothing is of one written over what another run had put in place of his words,
    /// of a confirmation, or of a file he corrected again or whose account he accepted since, or that the run deleted.
    #[test]
    fn what_a_run_wrote_over_the_owners_words_is_told_while_he_has_not_spoken_again() {
        let over_one = |id: &str| json!({"correction": id});
        let c = |id: &str, path: &str| vec![corrects(id, path, "m0")];
        let again = |path: &str| vec![ending(corrects("2", path, "m0"), "1")];
        let wrote = |named: &str, over: Value, tip: Option<&str>| {
            piece(named, ("account", json!(named)), over, tip)
        };
        let u = || wrote("r/u", over_one("1"), Some("b"));
        let v = || wrote("r/v", over_through("r/u", "1"), Some("c"));
        let taken_back = |unit: &str, tip: &str| {
            let failed = ev_value(TYPE_UNIT_FAILED, json!({"id": unit, "attempts": 1}));
            vec![of("r", failed.with_meta(META_COMPENSATED, tip))]
        };
        let line = || LineSeen {
            history: vec!["m0", "a", "b", "c", "d"],
            ..LineSeen::default()
        };
        // `v` named the file anew once `u` had landed.
        let moved = || LineSeen {
            in_tree: vec![
                ("", vec![]),
                ("v", vec![("new", FILE)]),
                ("u", vec![]),
                ("", vec![]),
            ],
            here: vec!["new"],
            ..line()
        };
        // `v` did with the file what `renamed` tells once `u` had landed, and the tree holds `here` now.
        let gone = |renamed, here| LineSeen {
            in_tree: vec![("", vec![]), ("v", renamed), ("u", vec![]), ("", vec![])],
            here,
            ..line()
        };
        let confirms = |path: &str| {
            let over = over_through("r/u", "1");
            let files = json!([{"path": path, "holds": true, "over": over}]);
            telling("r/v", ("files", files), Some("c"))
        };
        let two_files = json!([
            {"path": "z", "account": "of z", "over": over_one("1")},
            {"path": FILE, "generated": "of f", "over": over_one("2")},
        ]);
        /// The piece, how the file is called, his words and those of the piece.
        type Row<'t> = [&'t str; 4];
        // (the case, what was recorded, git, what is told)
        type Case<'t> = (&'t str, Vec<Event>, LineSeen, &'t [Row<'t>]);
        let cases: Vec<Case> = vec![
            ("none over it", c("1", FILE), line(), &[]),
            (
                "over it",
                [c("1", FILE), u()].concat(),
                line(),
                &[["u", FILE, "1", "r/u"]],
            ),
            (
                "over another that was",
                [c("1", FILE), u(), v()].concat(),
                line(),
                &[["v", FILE, "1", "r/v"]],
            ),
            (
                "of two files, in the order its piece tells of them",
                [
                    c("1", "z"),
                    c("2", FILE),
                    telling("r/u", ("files", two_files), Some("b")),
                ]
                .concat(),
                line(),
                &[["u", "z", "1", "of z"], ["u", FILE, "2", "of f"]],
            ),
            (
                "not landed",
                [c("1", FILE), wrote("r/u", over_one("1"), None)].concat(),
                line(),
                &[],
            ),
            (
                "over it and taken back",
                [c("1", FILE), u(), taken_back("u", "b")].concat(),
                line(),
                &[],
            ),
            (
                "over another that was taken back since",
                [c("1", FILE), u(), v(), taken_back("u", "b")].concat(),
                line(),
                &[["v", FILE, "1", "r/v"]],
            ),
            (
                "over another and taken back",
                [c("1", FILE), u(), v(), taken_back("v", "c")].concat(),
                line(),
                &[["u", FILE, "1", "r/u"]],
            ),
            (
                "a confirmation",
                [
                    c("1", FILE),
                    piece("r/u", ("holds", json!(true)), over_one("1"), Some("b")),
                ]
                .concat(),
                line(),
                &[],
            ),
            (
                "what its writer knew of the file, which is no answer over it",
                [
                    c("1", FILE),
                    piece("r/u", ("only", json!("x")), over_one("1"), Some("b")),
                ]
                .concat(),
                line(),
                &[],
            ),
            (
                "without sight of it",
                [c("1", FILE), wrote("r/u", over("q/x"), Some("b"))].concat(),
                line(),
                &[],
            ),
            (
                "over it in another run alone",
                [c("1", FILE), wrote("s/w", over_one("1"), Some("d"))].concat(),
                line(),
                &[],
            ),
            (
                "over another run's that was",
                [
                    c("1", FILE),
                    wrote("s/w", over_one("1"), Some("d")),
                    wrote("r/u", over_through("s/w", "1"), Some("b")),
                    v(),
                ]
                .concat(),
                line(),
                &[],
            ),
            (
                "accepted since",
                [c("1", FILE), u(), vec![accepts("a", "1")]].concat(),
                line(),
                &[],
            ),
            (
                "corrected again since",
                [c("1", FILE), u(), again(FILE)].concat(),
                line(),
                &[],
            ),
            (
                "corrected again since, neither over the other",
                [c("1", FILE), u(), c("2", FILE)].concat(),
                line(),
                &[],
            ),
            (
                "corrected again since, and written over that",
                [
                    c("1", FILE),
                    u(),
                    again(FILE),
                    wrote("r/v", over_one("2"), Some("c")),
                ]
                .concat(),
                line(),
                &[["v", FILE, "2", "r/v"]],
            ),
            (
                "another file corrected since",
                [c("1", FILE), u(), c("2", "g")].concat(),
                line(),
                &[["u", FILE, "1", "r/u"]],
            ),
            (
                "named anew since by another piece, which confirmed it",
                [c("1", FILE), u(), confirms("new")].concat(),
                moved(),
                &[["u", "new", "1", "r/u"]],
            ),
            (
                "corrected again since by that name",
                [c("1", FILE), u(), confirms("new"), c("2", "new")].concat(),
                moved(),
                &[],
            ),
            (
                "deleted since by another piece",
                [c("1", FILE), u()].concat(),
                gone(vec![], vec![]),
                &[],
            ),
            (
                "deleted since by another piece, which gave another file its path",
                [c("1", FILE), u()].concat(),
                gone(vec![(FILE, "g")], vec![FILE]),
                &[],
            ),
            (
                "where git does not tell what was renamed",
                [c("1", FILE), u(), confirms("new")].concat(),
                LineSeen {
                    fails_on: vec!["r"],
                    ..moved()
                },
                &[["u", FILE, "1", "r/u"]],
            ),
        ];
        for (case, records, line, expected) in cases {
            let events = [starts(&["q", "r", "s"]), tells("q/x", "a"), records].concat();
            let run = records_of(&events, "r");
            let log = log(events);
            let told = revised(&log, STREAM, &line, &run).unwrap();
            let told = told.iter();
            let told: Vec<Row> = told
                .map(|one| [&*one.unit, &one.part, &one.owners, &one.words])
                .collect();
            assert_eq!(told, expected, "{case}");
        }
    }

    /// Where no piece of a run wrote over a correction, nothing more is read to say so.
    #[test]
    fn a_run_that_wrote_over_none_of_the_owners_words_reads_nothing_for_it() {
        let confirms = piece(
            "r/u",
            ("holds", json!(true)),
            json!({"correction": "1"}),
            Some("b"),
        );
        let events = [starts(&["r"]), vec![corrects("1", FILE, "m0")], confirms].concat();
        let run = records_of(&events, "r");
        let log = log(events);
        let counted = ReadCountingStore::new(&log);
        let told = revised(&counted, STREAM, &LineSeen::default(), &run).unwrap();
        assert!(told.is_empty(), "{told:?}");
        assert_eq!(counted.reads(), []);
    }

    /// WHAT ENDED EACH CORRECTION ON RECORD is what ended it in the read of its file, by the name that has now: none
    /// of one that stands, though another file has its path and the owner corrected that; and one that an account
    /// over it replaced has ended though another file took its path since. Git is asked only where an account was
    /// written over one of them, wherever that came to.
    #[test]
    fn what_ended_each_correction_is_told_and_git_asked_only_of_an_account_over_one() {
        let c = |id: &str| vec![corrects(id, FILE, "m0")];
        let again = |id: &str, ended: &str| vec![ending(corrects(id, FILE, "m0"), ended)];
        let wrote = |path: &str, key: &str, tip: Option<&str>| {
            let says = if key == "holds" {
                json!(true)
            } else {
                json!("w")
            };
            let over = json!({"correction": "1"});
            let files = json!([{"path": path, key: says, "over": over}]);
            telling("r/u", ("files", files), tip)
        };
        let with = |brought: &[(&'static str, &'static str)]| LineSeen {
            brought: brought.to_vec(),
            history: vec!["m0", "b", "m1", "m2", "m3"],
            ..LineSeen::default()
        };
        let (off, on) = (|| with(&[]), || with(&[("b", "m1")]));
        let changed = |steps: &[(&'static str, (&'static str, &'static str))]| LineSeen {
            touched: steps.iter().map(|(by, file)| (*by, vec![*file])).collect(),
            ..with(&[("b", "m3")])
        };
        let another_there = || changed(&[("m1", ("", FILE)), ("m2", ("another", FILE))]);
        let later = |id: &str| vec![corrects(id, FILE, "m2")];
        // (the case, what was recorded, git, each correction with what ended it, whether git was asked)
        type Case<'t> = (
            &'t str,
            Vec<Event>,
            LineSeen,
            &'t [(&'t str, &'t str)],
            bool,
        );
        let cases: Vec<Case> = vec![
            ("none", tells("r/u", "b"), on(), &[], false),
            ("one", c("1"), on(), &[("1", "")], false),
            (
                "corrected again",
                [c("1"), again("2", "1")].concat(),
                on(),
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "neither over the other",
                [c("1"), c("2")].concat(),
                on(),
                &[("1", "again 2"), ("2", "")],
                false,
            ),
            (
                "another file at its path, which neither is over the other for",
                [c("1"), later("2")].concat(),
                on(),
                &[("1", ""), ("2", "")],
                false,
            ),
            (
                "another file at its path, that corrected again",
                [
                    c("1"),
                    later("2"),
                    vec![ending(corrects("3", FILE, "m3"), "2")],
                ]
                .concat(),
                on(),
                &[("1", ""), ("2", "again 3"), ("3", "")],
                false,
            ),
            (
                "accepted",
                [c("1"), vec![accepts("a", "1")]].concat(),
                on(),
                &[("1", "accepted a")],
                false,
            ),
            (
                "confirmed on the main line",
                [c("1"), wrote(FILE, "holds", Some("b"))].concat(),
                on(),
                &[("1", "")],
                false,
            ),
            (
                "an account over it that did not land",
                [c("1"), wrote(FILE, "account", None)].concat(),
                off(),
                &[("1", "")],
                true,
            ),
            (
                "one that landed in its run alone",
                [c("1"), wrote(FILE, "account", Some("b"))].concat(),
                off(),
                &[("1", "")],
                true,
            ),
            (
                "one on the main line",
                [c("1"), wrote(FILE, "account", Some("b"))].concat(),
                on(),
                &[("1", "by r/u")],
                true,
            ),
            (
                "one on the main line that says the file is generated",
                [c("1"), wrote(FILE, "generated", Some("b"))].concat(),
                on(),
                &[("1", "by r/u")],
                true,
            ),
            (
                "one on the main line, corrected since",
                [c("1"), wrote(FILE, "account", Some("b")), c("2")].concat(),
                on(),
                &[("1", "by r/u"), ("2", "")],
                true,
            ),
            (
                "one by the name the main line gave the file since",
                [c("1"), wrote("new", "account", Some("b"))].concat(),
                changed(&[("m1", (FILE, "new"))]),
                &[("1", "by r/u")],
                true,
            ),
            (
                "one on the main line, before another file took its path",
                [c("1"), wrote(FILE, "account", Some("b"))].concat(),
                LineSeen {
                    touched: another_there().touched,
                    ..on()
                },
                &[("1", "by r/u")],
                true,
            ),
            (
                "one on the main line, after another file took its path",
                [c("1"), wrote(FILE, "account", Some("b"))].concat(),
                another_there(),
                &[("1", "by r/u")],
                true,
            ),
            (
                "one that landed in its run alone, of a file whose path another took",
                [c("1"), wrote(FILE, "account", Some("b"))].concat(),
                LineSeen {
                    touched: another_there().touched,
                    ..off()
                },
                &[("1", "")],
                true,
            ),
            (
                "one of another, of a file corrected twice whose path another took",
                [c("2"), c("3"), wrote("new", "account", None)].concat(),
                another_there(),
                &[("2", "again 3"), ("3", "")],
                true,
            ),
            (
                "one of another, of two files that had its path in turn and are gone",
                [c("2"), later("3"), wrote("new", "account", None)].concat(),
                changed(&[
                    ("m1", ("", FILE)),
                    ("m2", ("another", FILE)),
                    ("m3", ("", FILE)),
                ]),
                &[("2", ""), ("3", "")],
                true,
            ),
        ];
        for (case, records, line, expected, is_asked) in cases {
            let line = AskedLine::of(&line);
            let log = log([starts(&["r"]), records].concat());
            let (told, expected) = (ended_each(&log, &line), owned(expected));
            assert_eq!(told, expected, "{case}");
            assert_eq!(line.is_asked(), is_asked, "{case}");
        }
    }

    /// WHO SAYS THAT A CORRECTION HOLDS, and who that a part of it does not, is told of it where that is on the
    /// main line, and to a writer where it landed in its own run too.
    #[test]
    fn who_confirmed_and_who_disputed_a_correction_is_told_of_it() {
        let says = |named: &str, says: (&str, Value), tip: &str| {
            piece(named, says, json!({"correction": "1"}), Some(tip))
        };
        let events = [
            starts(&["r", "s"]),
            vec![corrects("1", FILE, "m0")],
            says("r/u", ("holds", json!(true)), "b"),
            says("r/v", ("no_longer", json!("it went")), "c"),
            says("s/w", ("no_longer", json!("it moved")), "d"),
        ]
        .concat();
        let line = LineSeen {
            brought: vec![("d", "m1")],
            history: vec!["m0", "b", "c", "d", "m1"],
            ..LineSeen::default()
        };
        let log = log(events);
        let told = |of: &StandingCorrection| {
            let confirmed = of.confirmed.iter().map(|told| named(&told.whose));
            let disputed =
                (of.disputed.iter()).map(|(told, why)| (named(&told.whose), why.clone()));
            (confirmed.collect::<Vec<_>>(), disputed.collect::<Vec<_>>())
        };
        let (went, moved) = (
            || ("r/v".to_string(), "it went".to_string()),
            || ("s/w".to_string(), "it moved".to_string()),
        );
        let read = Accounts::show(&log, STREAM, &line, FILE).unwrap().unwrap();
        let on_main = (vec![], vec![moved()]);
        assert_eq!(told(read.correction.as_ref().unwrap()), on_main);
        let in_run = (vec!["r/u".to_string()], vec![moved(), went()]);
        for (run, expected) in [("r", in_run), ("another", on_main)] {
            let writer = Writer {
                run: run.to_string(),
                renamed: Some(Vec::new()),
                ..Writer::default()
            };
            let found = existing(&log, STREAM, &line, &writer, &[FILE]).unwrap();
            let Standing::Corrected(of) = &found[0] else {
                panic!("{run}: {:?}", found[0]);
            };
            assert_eq!(told(of), expected, "{run}");
            let lines = found[0].lines();
            assert_eq!(
                lines.len(),
                3 + expected.0.len() + expected.1.len(),
                "{lines:?}"
            );
        }
    }

    /// WHICH CORRECTION A WRITER'S FILE HAS: one of a name it had on the main line, or has in the writer's tree and
    /// another file did not have there before; and the account written over it ends it by whatever name the main
    /// line has given the file since, and is then what exists for a writer whose tree has the file by the old one.
    #[test]
    fn a_writer_is_given_the_correction_of_a_file_by_any_name_that_is_its_own() {
        let c = |path: &str| corrects("1", path, "m0");
        let to_new = || vec![("new", FILE)];
        // (the case, the path corrected, what each step to the writer's tree renamed, the latest first, whether the
        // writer of `new` is given it)
        let cases = [
            (
                "before its own work",
                FILE,
                vec![("", to_new()), ("", vec![])],
                true,
            ),
            (
                "since its own work",
                "new",
                vec![("", to_new()), ("", vec![])],
                true,
            ),
            (
                "as its run began",
                "new",
                vec![("", vec![]), ("", to_new())],
                true,
            ),
            (
                "between two renames",
                "middle",
                vec![("", vec![("new", "middle")]), ("", vec![("middle", FILE)])],
                true,
            ),
            (
                "of another file",
                "other",
                vec![("", to_new()), ("", vec![])],
                false,
            ),
            (
                "of one renamed away from there before",
                "new",
                vec![("", to_new()), ("", vec![("gone", "new")])],
                false,
            ),
            (
                "of one renamed away as it came",
                "new",
                vec![("", vec![("new", FILE), ("gone", "new")]), ("", vec![])],
                false,
            ),
        ];
        for (case, path, in_tree, is_given) in cases {
            let line = LineSeen {
                history: vec!["m0"],
                in_tree,
                ..LineSeen::default()
            };
            let found = exists([starts(&["r"]), vec![c(path)]].concat(), &line, "new");
            let existed = match is_given {
                true => Existed::Correction("1".to_string()),
                false => Existed::None,
            };
            assert_eq!(found.existed(), existed, "{case}");
        }

        // The main line renamed the file once the run `r` had begun, and an account of its new name ended the
        // correction there.
        let mut wrote = piece(
            "s/w",
            ("account", json!("x")),
            json!({"correction": "1"}),
            Some("a"),
        );
        let mut told: Value = wrote[0].decode().unwrap();
        told["account"]["files"][0]["path"] = json!("new");
        wrote[0].data = told.to_string().into_bytes();
        let events = [starts(&["s", "r"]), vec![c(FILE)], wrote].concat();
        let line = LineSeen {
            brought: vec![("a", "m2")],
            history: vec!["m0", "a", "m1", "m2"],
            touched: vec![("m1", vec![(FILE, "new")])],
            renamed: vec![vec![("new", Some("m1")), (FILE, None)]],
            held: vec![(FILE, "m0")],
            ..LineSeen::default()
        };
        let log = log(events.clone());
        for path in [FILE, "new"] {
            let told = Accounts::show(&log, STREAM, &line, path).unwrap().unwrap();
            assert_eq!(told.correction, None, "{path}");
            assert_eq!(told.ended.len(), 1, "{path}");
        }
        let existed = Existed::Account {
            whose: Whose {
                run: "s".to_string(),
                unit: "w".to_string(),
            },
            correction: Some("1".to_string()),
        };
        assert_eq!(exists(events, &line, FILE).existed(), existed);
    }

    /// WHICH FILE OF THE MAIN LINE A WRITER'S IS, is told from where its run left that line: once that line has
    /// renamed the file and taken another by the old name, the writer is given the correction of its own and not
    /// that of the other; one whose run began later, or whose tree took those commits on, has the other by that
    /// name; and where git cannot tell, each is of the name it has now.
    #[test]
    fn a_writer_is_given_the_correction_of_the_file_its_run_began_with() {
        let since = |more: Vec<&'static str>| LineSeen {
            history: [vec!["m0", "m1", "m2", "m3"], more].concat(),
            touched: vec![("m2", vec![(FILE, "new")]), ("m3", vec![("", FILE)])],
            renamed: vec![
                vec![("new", Some("m2")), (FILE, None)],
                vec![(FILE, Some("m3"))],
            ],
            in_tree: vec![("", vec![]), ("", vec![])],
            ..LineSeen::default()
        };
        let line = || since(vec![]);
        let its_own = || LineSeen {
            in_tree: vec![("", vec![("mine", FILE)]), ("", vec![])],
            ..line()
        };
        let took_both = || LineSeen {
            here: vec![FILE, "new"],
            ..line()
        };
        let made_both = || LineSeen {
            in_tree: vec![("", vec![]), ("u", vec![("new", FILE)]), ("", vec![])],
            ..took_both()
        };
        let ahead = || LineSeen {
            met: vec![("ahead", "m1")],
            ..line()
        };
        let both = || vec![corrects("1", "new", "m3"), corrects("2", FILE, "m3")];
        let before = || vec![corrects("1", FILE, "m0"), corrects("2", FILE, "m3")];
        // (the case, where the run began, what was corrected, git, the path its writer asks by, which it is given)
        let cases = [
            ("its own", "m1", both(), line(), FILE, Some("1")),
            (
                "the other alone corrected",
                "m1",
                vec![corrects("2", FILE, "m3")],
                line(),
                FILE,
                None,
            ),
            ("before it began", "m1", before(), line(), FILE, Some("1")),
            (
                "renamed by its own work",
                "m1",
                both(),
                its_own(),
                "mine",
                Some("1"),
            ),
            (
                "begun at the rename",
                "m2",
                both(),
                line(),
                "new",
                Some("1"),
            ),
            ("begun since", "m3", before(), line(), "new", Some("1")),
            (
                "the other, begun since",
                "m3",
                before(),
                line(),
                FILE,
                Some("2"),
            ),
            (
                "its tree has both",
                "m1",
                both(),
                took_both(),
                "new",
                Some("1"),
            ),
            (
                "the other, its tree has both",
                "m1",
                both(),
                took_both(),
                FILE,
                Some("2"),
            ),
            (
                "its run gave it that name, wrote the other and landed both",
                "m1",
                both(),
                made_both(),
                "new",
                Some("1"),
            ),
            (
                "the other its run wrote",
                "m1",
                both(),
                made_both(),
                FILE,
                Some("2"),
            ),
            (
                "begun with other work",
                "ahead",
                both(),
                ahead(),
                FILE,
                Some("1"),
            ),
            ("git cannot tell", "gone", both(), line(), FILE, Some("2")),
        ];
        for (case, at, corrected, line, path, given) in cases {
            let events = [vec![began("r", at)], corrected].concat();
            let existed = given.map_or(Existed::None, |id| Existed::Correction(id.to_string()));
            let its: Vec<&str> = given.into_iter().collect();
            let were = were_corrections(events.clone(), &line, path, &["1", "2"]);
            assert_eq!(
                were, its,
                "{case}: that of the other file never was of this"
            );
            assert_eq!(exists(events, &line, path).existed(), existed, "{case}");
        }

        // A run that began before the rename lands what it wrote over the correction of its own by the old name.
        let over_it = json!({"correction": "1"});
        let wrote = piece("s/w", ("account", json!("x")), over_it, Some("a"));
        let line = LineSeen {
            brought: vec![("a", "m4")],
            beside: vec!["a"],
            ..since(vec!["a", "m4"])
        };
        let landed = [vec![began("s", "m1")], both(), wrote].concat();
        let by_it = Existed::Account {
            whose: Whose {
                run: "s".to_string(),
                unit: "w".to_string(),
            },
            correction: Some("1".to_string()),
        };
        let others = Existed::Correction("2".to_string());
        for (case, at, path, existed) in [
            ("begun before the rename too", "m1", FILE, &by_it),
            ("begun since", "m4", "new", &by_it),
            ("the other", "m4", FILE, &others),
        ] {
            let events = [landed.clone(), vec![began("r", at)]].concat();
            assert_eq!(exists(events, &line, path).existed(), *existed, "{case}");
        }
        let log = log(landed);
        let stands = |path: &str| {
            let told = Accounts::show(&log, STREAM, &line, path).unwrap().unwrap();
            told.correction.map(|stands| stands.correction.id)
        };
        assert_eq!(stands("new"), None, "replaced");
        assert_eq!(stands(FILE).as_deref(), Some("2"), "of the other");
    }

    /// WHAT A WRITER SAYS IS REFUSED WHERE IT DOES NOT NAME WHAT EXISTS FOR IT: where that is the owner's
    /// correction, its id and no other; where it is anything else, or nothing, none; and where nothing of what
    /// exists could be told, whatever it names is taken. Each entry that is not right is told in the one refusal,
    /// with what exists, and whether the id it names was ever a correction of its file is asked of that one alone.
    #[test]
    fn an_entry_is_taken_only_where_it_names_the_correction_that_exists_or_none_does() {
        let (events, line) = (
            [
                starts(&["r"]),
                tells("r/u", "a"),
                vec![corrects("1", FILE, "m0")],
            ]
            .concat(),
            LineSeen {
                brought: vec![("a", "m1")],
                history: vec!["m0", "a", "m1"],
                ..LineSeen::default()
            },
        );
        let corrected = exists([events.clone(), starts(&["s"])].concat(), &line, FILE);
        let stands = read(events, &line).standing;
        let Standing::Stands(Stands { account, .. }) = &stands else {
            panic!("premise: {stands:?}");
        };
        let several = Standing::CannotTell(vec![account.clone(); 2]);
        let told = |standing: &Standing| standing.lines().join("\n");
        let unseen = |part: &str| {
            let told = told(&corrected);
            fill(
                ACCOUNT_UNSEEN,
                &[("part", part), ("correction", "1"), ("told", &told)],
            )
        };
        let not_it = |part: &str, named: &str, standing: &Standing| {
            let slots = [
                ("part", part),
                ("correction", named),
                ("told", &told(standing)),
            ];
            fill(ACCOUNT_NOT_IT, &slots)
        };
        let event = &tells("r/u", "a")[0];
        let wrong = |part: &str, told: String, exists: &Standing, is_made_up| Unseen {
            part: part.to_string(),
            told,
            exists: exists.clone(),
            is_made_up,
        };
        let refused = |unseen: Vec<Unseen>| {
            let entries: Vec<&str> = unseen.iter().map(|one| &*one.told).collect();
            let slots = [("id", "d"), ("entries", &*entries.join("\n"))];
            let why = fill(ACCOUNT_REFUSED_UNSEEN, &slots);
            Err(Refusal { why, unseen })
        };
        // Which entry was asked about, and by which id: every id but this one was never a correction of its file.
        let asked = std::cell::RefCell::new(Vec::new());
        let was_his = |at: usize, id: &str| {
            asked.borrow_mut().push((at, id.to_string()));
            Ok(id == "1")
        };
        let (none, untold) = (Standing::NotRecorded, Standing::CannotTell(vec![]));
        // (what exists, what the entry names, what is wrong with it)
        let cases = [
            (&corrected, None, Some(unseen("f"))),
            (&corrected, Some("1"), None),
            (&corrected, Some("2"), Some(unseen("f"))),
            (&corrected, Some(""), Some(unseen("f"))),
            (&stands, None, None),
            (&stands, Some("1"), Some(not_it("f", "1", &stands))),
            (&none, None, None),
            (&none, Some("1"), Some(not_it("f", "1", &none))),
            (&none, Some(""), Some(not_it("f", "", &none))),
            (&several, None, None),
            (&several, Some("\"1"), Some(not_it("f", "\\\"1", &several))),
            (&untold, None, None),
            (&untold, Some("1"), None),
        ];
        for (at, (exists, named, told)) in cases.into_iter().enumerate() {
            let entry = ("f".to_string(), named, exists);
            let is_made_up = named.is_some_and(|id| id != "1");
            let expected = told.map_or(Ok(()), |told| {
                refused(vec![wrong("f", told, exists, is_made_up)])
            });
            assert_eq!(refuse_unseen(event, [entry], was_his), expected, "{at}");
        }
        asked.take();
        let entries = [
            ("f".to_string(), None, &corrected),
            ("g".to_string(), None, &none),
            ("h".to_string(), Some("1"), &none),
        ];
        let each = vec![
            wrong("f", unseen("f"), &corrected, false),
            wrong("h", not_it("h", "1", &none), &none, false),
        ];
        assert_eq!(refuse_unseen(event, entries, was_his), refused(each));
        assert_eq!(asked.take(), [(2, "1".to_string())]);
        assert_eq!(refuse_unseen(event, [], was_his), Ok(()));

        let unread = |_: usize, _: &str| Err("the log cannot be read".to_string());
        let entry = ("f".to_string(), Some("2"), &corrected);
        let why = Refusal::from("the log cannot be read".to_string());
        assert_eq!(refuse_unseen(event, [entry], unread), Err(why));
    }

    /// AN ID WAS A CORRECTION OF A FILE whether that stands or ended; that of another file, the decision by which
    /// he accepted the account beside it and an id on no record never were.
    #[test]
    fn an_id_was_a_correction_of_a_file_whatever_became_of_that_since() {
        let corrected = vec![
            corrects("1", FILE, ""),
            corrects("2", FILE, ""),
            accepts("a", "2"),
            corrects("3", "g", ""),
        ];
        // (what the owner decided, the file, the ids that were corrections of it)
        let cases: [(&[Event], &str, &[&str]); 4] = [
            (&[], FILE, &[]),
            (&corrected, FILE, &["1", "2"]),
            (&corrected, "g", &["3"]),
            (&corrected, "h", &[]),
        ];
        for (events, path, his) in cases {
            let ids = ["1", "2", "3", "a", "4", ""];
            let was = were_corrections(events.to_vec(), &LineSeen::default(), path, &ids);
            assert_eq!(was, his, "{path}");
        }
    }

    /// Those of `ids` that were corrections of the file `path` to a writer of the last run of `events`.
    fn were_corrections<'i>(
        events: Vec<Event>,
        line: &LineSeen,
        path: &str,
        ids: &[&'i str],
    ) -> Vec<&'i str> {
        let writer = Writer::of(line, &events);
        let log = log(events);
        let was = |id: &&&str| was_corrected_by(&log, STREAM, line, &writer, path, id).unwrap();
        ids.iter().filter(was).copied().collect()
    }
}
