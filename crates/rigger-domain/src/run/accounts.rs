//! What a run says of itself (spec 218), in words a person who does not read code can follow: the
//! account each piece's writer records of its change, and the closing account of the whole run, which
//! its check-in records. An account is a `DecisionMade` whose `summary` is those words and whose
//! `account` says of what it is, a piece with what was asked and not done or a run with what it
//! planned, delivered and changed; no event type is added. Beside that an account of either kind may say
//! of each file its change left changed what the file is for, or whether the account that exists of it
//! still holds ([`Answer`], spec 221), and what a group of the code, a concept or the system is for
//! ([`PartAnswer`]), which [`super::part_accounts`] reads over every run. The owner alone says what one of
//! these is for with no change beside it, by a correction ([`Correction`], spec 249), which is no account of a
//! piece or a run and answers for none; a writer that says something of the same names it in its entry, as the
//! record then does, and as it does with what is written over that ([`Existed::correction`]). This module declares the record's shape, the emit guard's step
//! that refuses a malformed one or another's
//! ([`refuse_emit`]), what the decisions of a correction and of its acceptance hold ([`correcting`],
//! [`accepting`]), and the one read of each fact for a run: the account a hand-back carries
//! ([`account_of`], [`closing_of`]), a piece's newest ([`of_piece`]), every piece's ([`pieces`]), the
//! run's plan with them ([`plan`]), its closing account with who checked it ([`closing`]), and whether
//! the run is from before this work ([`is_from_before`]), which reads "not recorded" for good. Beside
//! whether a run has ended, which its closing account waits for, stands whether every piece of it is
//! settled ([`is_settled`]), which its end-of-run gates wait for (spec 312), and whether one is done
//! with its work unmerged ([`is_done_unmerged`]). It is pure and compiles in the `core` lane, so the
//! terminal and the console tell the same facts.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{
    first_stage_named, is_built, is_check_in, is_fan_out, is_fan_out_template, is_producer,
    step_adjudicator, ReviewStep, Stage, TIER_FULL,
};
use crate::contextgraph::object_of;
use crate::eventstore::{Event, META_REPLAY_KEY};
use crate::ledger::{
    RunState, Status, Unit, CAUSE_REJECT, STATUS_REVIEW_TIER, TYPE_UNIT_FAILED, TYPE_UNIT_STATUS,
};
use crate::prompt_surface::{
    debug_escaped, fill, ACCOUNT_REFUSED_ACCEPTING, ACCOUNT_REFUSED_CLOSER,
    ACCOUNT_REFUSED_CLOSING_SHAPE, ACCOUNT_REFUSED_CORRECTION, ACCOUNT_REFUSED_EMPTY,
    ACCOUNT_REFUSED_FILE, ACCOUNT_REFUSED_FILES, ACCOUNT_REFUSED_OWNERS, ACCOUNT_REFUSED_PART,
    ACCOUNT_REFUSED_PARTS, ACCOUNT_REFUSED_SHAPE, ACCOUNT_REFUSED_TWICE, ACCOUNT_REFUSED_WRITER,
    CORRECTION_ACCEPTED, CORRECTION_SUMMARY, PART_SYSTEM, PART_WITH,
};
use crate::questions::{carried, is_the_operators, last_left, payload, said, said_of, stamp};
use crate::reply::unbroken;
use crate::run::workflow::workflows_of;
use crate::run::{current_run, current_run_id, graph_node_id, TYPE_RUN_STARTED};
use crate::spawn::{
    attempt_of, is_builder, latest_results_lenient, recorded_lenient, retry_of, spawn_id,
    spawn_role, turn_of, unit_of, META_SPEC_WINNER, ROLE_ADJUDICATOR, ROLE_IMPLEMENTER,
    ROLE_REPLAN,
};

/// The metadata key every run's start carries since a run records its accounts
/// ([`crate::run::RunStarted::to_event`]); its absence is what [`is_from_before`] reads.
pub const META_ACCOUNTS: &str = "accounts";

/// The key of a `reviewed` record's evidence that names the reviewers whose meeting on the piece
/// settled with no adjudicator called (spec 234), their agent ids in seat order, joined by `, `. No
/// other review records it.
pub const EVIDENCE_SETTLED: &str = "settled";

/// The reviewers whose meeting settled the unit, as `reviewed`, the data of its `reviewed` record, names
/// them under [`EVIDENCE_SETTLED`]; `None` where an adjudicator approved it.
pub fn settlers(reviewed: &Value) -> Option<&str> {
    reviewed["evidence"][EVIDENCE_SETTLED].as_str()
}

/// The key a `DecisionMade` that is an account carries it under.
const ACCOUNT_KEY: &str = "account";

/// The key a `DecisionMade` names the one it ends under, and what an `account` that is a correction is `of`.
const SUPERSEDES_KEY: &str = "supersedes";
const A_CORRECTION: &str = "correction";

/// The keys of an account that hold its answers about files and its accounts of parts of the project, and
/// that of one entry of either which says which account existed for its writer.
const FILES_KEY: &str = "files";
const PARTS_KEY: &str = "parts";
const OVER_KEY: &str = "over";

/// The key of an account of a part that holds the members that had for its writer, and what it holds where
/// the graph could not give them.
const MEMBERS_KEY: &str = "members";
const MEMBERS_UNREAD: &str = "could not be read";

/// A piece's account: the piece, what its change does and why, what was asked and not done, empty
/// where all of it was, its answers about the files it left changed, and what it says parts of the
/// project are for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PieceAccount {
    pub unit: String,
    pub summary: String,
    pub not_done: String,
    #[serde(skip)]
    pub files: Vec<Answer>,
    #[serde(skip)]
    pub parts: Vec<PartAnswer>,
}

impl PieceAccount {
    /// Whether it says that something asked was not done: blank words say nothing.
    pub fn leaves_undone(&self) -> bool {
        !self.not_done.trim().is_empty()
    }
}

/// A run's closing account: the run, what it did as a whole and why, and what it set out to do, what
/// of it is done and what was changed or dropped, each in words, its check-in's answers about the
/// files that left changed itself, and what it says parts of the project are for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RunAccount {
    pub run: String,
    pub summary: String,
    pub planned: String,
    pub delivered: String,
    pub changed: String,
    #[serde(skip)]
    pub files: Vec<Answer>,
    #[serde(skip)]
    pub parts: Vec<PartAnswer>,
}

/// What the writer of a change says of one file it left changed (spec 221).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    /// From the top of the repository, as git names it.
    pub path: String,
    pub says: Says,
    /// Which account of the file existed for the writer, as rigger recorded it with the answer
    /// ([`say_what_existed`]).
    pub over: Existed,
    /// The id of the owner's correction its writer says it was shown, by which the emit guard judges it
    /// ([`super::part_accounts::refuse_unseen`]).
    pub correction: Option<String>,
}

/// What the writer of a change says a part of the project is for (spec 221).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartAnswer {
    pub of: PartKind,
    /// The id in the graph of one member of it, by which its writer named it; empty for the system.
    pub member: String,
    /// An account, which is all there is to say of a part.
    pub says: Says,
    /// Which account of the part existed for the writer, as rigger recorded it ([`say_of_parts`]).
    pub over: Existed,
    /// As an [`Answer`]'s.
    pub correction: Option<String>,
    /// Its members in its writer's tree, as rigger recorded them; none for the system, and where the
    /// graph could not give them.
    pub members: Option<Vec<String>>,
}

impl PartAnswer {
    /// How its part is called by what its writer said of that alone.
    pub fn named(&self) -> String {
        match self.of {
            PartKind::System => PART_SYSTEM.to_string(),
            of => fill(PART_WITH, &[("of", of.word()), ("member", &self.member)]),
        }
    }
}

/// What the owner says one file or one part of the project is for, in place of the account it has (spec 249).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Correction {
    /// The id of its record.
    pub id: String,
    pub of: Corrected,
    pub at: SystemTime,
    /// The main line a run started then would have recorded, and the commit that was at; none where either is
    /// not recorded, as of one made by hand.
    pub made_at: Option<(String, String)>,
}

/// What a correction is of, and says of it in an account; or what an account written over one is. Which account
/// existed for a correction is the one that stood on the main line, the one he corrected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Corrected {
    File(Answer),
    Part(PartAnswer),
}

impl Corrected {
    /// What is said of it.
    pub(super) fn says(&self) -> &Says {
        let (Corrected::File(Answer { says, .. }) | Corrected::Part(PartAnswer { says, .. })) =
            self;
        says
    }

    /// What it is for, in the words of who says so.
    pub fn words(&self) -> &str {
        self.says().told().1
    }

    /// Which account of it stood as he corrected it, or existed for the writer.
    pub fn over(&self) -> &Existed {
        let (Corrected::File(Answer { over, .. }) | Corrected::Part(PartAnswer { over, .. })) =
            self;
        over
    }

    /// How it is called, whatever number a group or a concept has by now.
    fn named(&self) -> String {
        match self {
            Corrected::File(file) => file.path.clone(),
            Corrected::Part(part) => part.named(),
        }
    }
}

/// Which kind of part of the project an account is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartKind {
    /// A group of the code, which the graph makes of what calls and uses what.
    Group,
    /// A concept, which it makes of documents and comments and the code they cite.
    Concept,
    System,
}

impl PartKind {
    /// Its name, as an entry of `parts` and a reader of the graph have it.
    pub fn word(self) -> &'static str {
        match self {
            PartKind::Group => "group",
            PartKind::Concept => "concept",
            PartKind::System => "system",
        }
    }
}

/// What an [`Answer`] says of its file, in words where it has any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Says {
    /// What the file is for.
    Account(String),
    /// The account that exists is still true.
    Holds,
    /// Which part of the account that exists no longer holds, and why.
    NoLonger(String),
    /// What the writer knows of a file that has no account.
    Only(String),
    /// It leaves the file without one.
    NotRecorded,
    /// Nobody writes the file, in its own words.
    Generated(String),
}

impl Says {
    /// Whether it says what the file or the part is for, which may take the place of any account.
    pub(super) fn is_whole(&self) -> bool {
        matches!(self, Says::Account(_) | Says::Generated(_))
    }

    /// The key its entry of `files` gives it under, and its words, empty where it has none.
    pub fn told(&self) -> (&'static str, &str) {
        match self {
            Says::Account(words) => ("account", words),
            Says::Holds => ("holds", ""),
            Says::NoLonger(part) => ("no_longer", part),
            Says::Only(words) => ("only", words),
            Says::NotRecorded => ("not_recorded", ""),
            Says::Generated(words) => ("generated", words),
        }
    }
}

/// Whose an account is: the run, and the piece of it, or its check-in, whose writer recorded it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Whose {
    pub run: String,
    pub unit: String,
}

/// What existed of a file or a part for the writer of an entry about it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Existed {
    None,
    Account {
        #[serde(flatten)]
        whose: Whose,
        /// The owner's correction that account was written over, directly or through others, of whatever names the
        /// file had since; whether or not it still stands.
        #[serde(skip_serializing_if = "Option::is_none")]
        correction: Option<String>,
    },
    /// The owner's correction of this id, which stood in place of any account.
    Correction(String),
    /// Git failed, or two accounts had no order, when the answer was given; or nothing was recorded.
    #[default]
    #[serde(rename = "could not be told")]
    Untold,
}

impl Existed {
    /// Whose account it was, where it was one.
    pub fn whose(&self) -> Option<&Whose> {
        match self {
            Existed::Account { whose, .. } => Some(whose),
            _ => None,
        }
    }

    /// The id of the owner's correction that what a writer says over this is written over.
    pub fn correction(&self) -> Option<&str> {
        match self {
            Existed::Account { correction, .. } => correction.as_deref(),
            Existed::Correction(id) => Some(id),
            _ => None,
        }
    }
}

/// An entry of `files`: its path, and of the other keys exactly one. Unknown keys are admitted and
/// ignored.
#[derive(Deserialize)]
struct OfFile {
    path: String,
    account: Option<String>,
    holds: Option<bool>,
    no_longer: Option<String>,
    only: Option<String>,
    not_recorded: Option<bool>,
    generated: Option<String>,
    correction: Option<String>,
}

/// An entry of `parts`. Unknown keys are admitted and ignored.
#[derive(Deserialize)]
struct OfPart {
    of: PartKind,
    member: Option<String>,
    account: String,
    correction: Option<String>,
}

/// What an `account` is read as.
enum Account {
    Piece(PieceAccount),
    Run(RunAccount),
    Correction(Correction),
}

/// What an `account` says it is of. Its other keys are admitted and ignored, as those of each kind's
/// own shape are.
#[derive(Deserialize)]
struct Kind {
    of: Of,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Of {
    Piece,
    Run,
    Correction,
}

/// The keys of a piece's `account`.
#[derive(Deserialize)]
struct OfPiece {
    unit: String,
    not_done: String,
}

/// The keys of a run's `account`.
#[derive(Deserialize)]
struct OfRun {
    run: String,
    planned: String,
    delivered: String,
    changed: String,
}

/// The keys of a correction's `account` that say where the main line was.
#[derive(Deserialize)]
struct OfCorrection {
    base: Option<String>,
    commit: Option<String>,
}

/// The one read of `event` as an account: `None` for one that carries no `account`, or a `null`
/// one, and the emit guard's refusal for one that is malformed, that leaves words it owes blank or
/// that no session writing a change recorded, a piece's its own piece's; or, of a correction, that an
/// agent recorded. Whose check-in recorded a closing account is the run's to say ([`Closers::take`]).
fn read(event: &Event) -> Result<Option<Account>, String> {
    let Some(payload) = payload(event) else {
        return Ok(None);
    };
    let Some(account) = carried(&payload, ACCOUNT_KEY) else {
        return Ok(None);
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let refused = |shape: &str, why: &str| refusal(event, shape, why);
    let Kind { of } =
        object_of(account.clone()).map_err(|why| refused(ACCOUNT_REFUSED_SHAPE, &why))?;
    let summary = payload["summary"].as_str().unwrap_or_default().to_string();
    let worded = || match summary.trim().is_empty() {
        true => Err(fill(ACCOUNT_REFUSED_EMPTY, &[("id", &id)])),
        false => Ok(()),
    };
    let writes = stamp(event).filter(|by| is_writer(by)).and_then(unit_of);
    let files = || answers(account).unwrap_or_default();
    let parts = || part_answers(account).unwrap_or_default();
    match of {
        Of::Piece => {
            let OfPiece { unit, not_done } =
                keys(account).map_err(|why| refused(ACCOUNT_REFUSED_SHAPE, &why))?;
            worded()?;
            if writes != Some(&unit) {
                let slots = [("id", &*id), ("unit", &debug_escaped(&unit))];
                return Err(fill(ACCOUNT_REFUSED_WRITER, &slots));
            }
            Ok(Some(Account::Piece(PieceAccount {
                unit,
                summary,
                not_done,
                files: files(),
                parts: parts(),
            })))
        }
        Of::Run => {
            let of: OfRun =
                keys(account).map_err(|why| refused(ACCOUNT_REFUSED_CLOSING_SHAPE, &why))?;
            let told = [
                ("planned", &of.planned),
                ("delivered", &of.delivered),
                ("changed", &of.changed),
            ];
            if let Some((key, _)) = told.iter().find(|(_, said)| said.trim().is_empty()) {
                let why = format!("`{key}` is empty");
                return Err(refused(ACCOUNT_REFUSED_CLOSING_SHAPE, &why));
            }
            worded()?;
            if writes.is_none() {
                return Err(refuse_closer(event, &of.run));
            }
            Ok(Some(Account::Run(RunAccount {
                run: of.run,
                summary,
                planned: of.planned,
                delivered: of.delivered,
                changed: of.changed,
                files: files(),
                parts: parts(),
            })))
        }
        Of::Correction if !is_the_operators(event) => {
            Err(fill(ACCOUNT_REFUSED_OWNERS, &[("id", &id)]))
        }
        Of::Correction => {
            let refused = |why: String| refused(ACCOUNT_REFUSED_CORRECTION, &why);
            if summary.trim().is_empty() {
                return Err(refused("its summary is empty".to_string()));
            }
            let OfCorrection { base, commit } = keys(account).map_err(refused)?;
            Ok(Some(Account::Correction(Correction {
                id: graph_node_id(event).ok_or_else(|| refused("it has no id".to_string()))?,
                of: corrected(account).map_err(refused)?,
                at: event.recorded_at,
                made_at: base.zip(commit),
            })))
        }
    }
}

/// The one file or part `account`, a correction's, is of, with what it says of that; or what it lacks.
fn corrected(account: &Value) -> Result<Corrected, String> {
    let of = match (&answers(account)?[..], &part_answers(account)?[..]) {
        ([file], []) => Corrected::File(file.clone()),
        ([], [part]) => Corrected::Part(part.clone()),
        _ => return Err("it has not exactly one entry".to_string()),
    };
    match &of {
        Corrected::File(Answer { says, .. }) if !matches!(says, Says::Account(_)) => {
            Err("its entry of `files` says no `account`".to_string())
        }
        // By these alone is a part known that has another number.
        Corrected::Part(part) if part.of != PartKind::System && part.members.is_none() => {
            Err("its entry of `parts` does not say what `members` that has".to_string())
        }
        _ => Ok(of),
    }
}

/// The answers about files `account` carries, none where it carries no `files`, or why they cannot be
/// read.
fn answers(account: &Value) -> Result<Vec<Answer>, String> {
    let repeats = |one: &Answer, other: &Answer| {
        (other.path == one.path).then(|| format!("it is the second of {:?}", one.path))
    };
    entries(account, FILES_KEY, ACCOUNT_REFUSED_FILE, answer, repeats)
}

/// What `account` says parts of the project are for, nothing where it carries no `parts`, or why it cannot
/// be read.
fn part_answers(account: &Value) -> Result<Vec<PartAnswer>, String> {
    let repeats = |one: &PartAnswer, other: &PartAnswer| {
        let is_one = (one.of, &one.member) == (other.of, &other.member);
        is_one.then(|| ACCOUNT_REFUSED_TWICE.to_string())
    };
    let text = ACCOUNT_REFUSED_PART;
    entries(account, PARTS_KEY, text, part_answer, repeats)
}

/// What `read` makes of each entry of the list `account` carries under `key`, none where it carries none;
/// or why one cannot be read, or what `repeats` says of one against one before it, in `text`, which names
/// its place.
fn entries<T>(
    account: &Value,
    key: &str,
    text: &str,
    read: impl Fn(&Value) -> Result<T, String>,
    repeats: impl Fn(&T, &T) -> Option<String>,
) -> Result<Vec<T>, String> {
    let mut entries: Vec<T> = Vec::new();
    let Some(list) = carried(account, key) else {
        return Ok(entries);
    };
    for (at, entry) in list.as_array().ok_or("it is no list")?.iter().enumerate() {
        let refused = |why: String| refused_at(text, at, &why);
        let one = read(entry).map_err(refused)?;
        if let Some(why) = entries.iter().find_map(|other| repeats(&one, other)) {
            return Err(refused(why));
        }
        entries.push(one);
    }
    Ok(entries)
}

/// `text`, of an entry that cannot be taken, filled with its place in its list and why.
pub(super) fn refused_at(text: &str, at: usize, why: &str) -> String {
    fill(text, &[("at", &at.to_string()), ("why", why)])
}

/// The answer `entry` of `files` is, or what it lacks or has too much of.
fn answer(entry: &Value) -> Result<Answer, String> {
    let of: OfFile = object_of(entry.clone())?;
    if !is_a_path(&of.path) {
        let why = "is no path from the top of the repository";
        return Err(format!("its path {:?} {why}", of.path));
    }
    let worded = |key: &str, words: Option<String>, says: fn(String) -> Says| {
        words.map(|words| match words.trim().is_empty() {
            true => Err(format!("its `{key}` is empty")),
            false => Ok(says(words)),
        })
    };
    let so = |key: &str, is_so: Option<bool>, says: Says| {
        is_so.map(|is_so| match is_so {
            true => Ok(says),
            false => Err(format!("its `{key}` is not true")),
        })
    };
    let said = [
        worded("account", of.account, Says::Account),
        so("holds", of.holds, Says::Holds),
        worded("no_longer", of.no_longer, Says::NoLonger),
        worded("only", of.only, Says::Only),
        so("not_recorded", of.not_recorded, Says::NotRecorded),
        worded("generated", of.generated, Says::Generated),
    ];
    let mut said = said.into_iter().flatten();
    let (Some(says), None) = (said.next(), said.next()) else {
        return Err("it has not exactly one answer".to_string());
    };
    Ok(Answer {
        path: of.path,
        says: says?,
        over: recorded_under(entry, OVER_KEY).unwrap_or_default(),
        correction: of.correction,
    })
}

/// What `entry` of `parts` says, or what it lacks.
fn part_answer(entry: &Value) -> Result<PartAnswer, String> {
    let of: OfPart = object_of(entry.clone())?;
    let member = match of.of {
        PartKind::System => String::new(),
        _ => of.member.unwrap_or_default(),
    };
    if member.trim().is_empty() && of.of != PartKind::System {
        return Err("it names no `member`".to_string());
    }
    if of.account.trim().is_empty() {
        return Err("its `account` is empty".to_string());
    }
    Ok(PartAnswer {
        of: of.of,
        member,
        says: Says::Account(of.account),
        over: recorded_under(entry, OVER_KEY).unwrap_or_default(),
        correction: of.correction,
        members: recorded_under(entry, MEMBERS_KEY),
    })
}

/// What rigger recorded with `entry` under `key`; none where it recorded nothing there, or that it could
/// not tell.
fn recorded_under<T: DeserializeOwned>(entry: &Value, key: &str) -> Option<T> {
    serde_json::from_value(entry.get(key)?.clone()).ok()
}

/// Whether `path` names a file as git does: from the top of the repository, each part of it one of a
/// name.
pub fn is_a_path(path: &str) -> bool {
    !path.split('/').any(|part| matches!(part, "" | "." | ".."))
}

/// What `event`, an account, answers about files: nothing where it is none, answers nothing or what it
/// answers cannot be read.
pub fn answers_of(event: &Event) -> Vec<Answer> {
    read_of(event, answers).unwrap_or_default()
}

/// What `event`, an account, says parts of the project are for, as [`answers_of`] has its answers.
pub fn parts_of(event: &Event) -> Vec<PartAnswer> {
    read_of(event, part_answers).unwrap_or_default()
}

/// What `read` makes of the `account` `event` carries, nothing where it carries none or a correction, which
/// answers for no piece or run, or why it cannot be read.
fn read_of<T>(
    event: &Event,
    read: impl Fn(&Value) -> Result<Vec<T>, String>,
) -> Result<Vec<T>, String> {
    let payload = payload(event).unwrap_or_default();
    let account = carried(&payload, ACCOUNT_KEY).filter(|account| account["of"] != A_CORRECTION);
    account.map_or(Ok(Vec::new()), read)
}

/// The correction `event` is, if any.
pub(crate) fn correction_of(event: &Event) -> Option<Correction> {
    match read(event) {
        Ok(Some(Account::Correction(correction))) => Some(correction),
        _ => None,
    }
}

/// The id of the decision that `event`, one of the owner's, ends, if any.
pub(super) fn ended_by_the_owner(event: &Event) -> Option<String> {
    let payload = payload(event).filter(|_| is_the_operators(event))?;
    said(&payload, SUPERSEDES_KEY)
}

/// WHAT THE DECISION `id` HOLDS by which the owner corrects what `of` is for, recorded with the main line `base`
/// at `commit`, none where that could not be told, over `before`, the id of his correction that stood, if any.
pub fn correcting(
    id: &str,
    of: &Corrected,
    (base, commit): (&str, Option<&str>),
    before: Option<&str>,
) -> Value {
    let (key, mut entry) = match of {
        Corrected::File(file) => (FILES_KEY, json!({"path": file.path})),
        Corrected::Part(part) => {
            let mut entry = json!({"of": part.of.word()});
            if let Some(members) = &part.members {
                entry["member"] = json!(part.member);
                entry[MEMBERS_KEY] = json!(members);
            }
            (PARTS_KEY, entry)
        }
    };
    entry[ACCOUNT_KEY] = json!(of.words());
    entry[OVER_KEY] = json!(of.over());
    let mut account = json!({"of": A_CORRECTION, key: [entry], "base": base});
    if let Some(commit) = commit {
        account["commit"] = json!(commit);
    }
    let slots = [("part", &*of.named()), ("words", &unbroken(of.words()))];
    let mut data =
        json!({"id": id, "summary": fill(CORRECTION_SUMMARY, &slots), ACCOUNT_KEY: account});
    if let Some(before) = before {
        data[SUPERSEDES_KEY] = json!(before);
    }
    data
}

/// WHAT THE DECISION `id` HOLDS by which the owner accepts the account beside `correction`, which that ends.
pub fn accepting(id: &str, correction: &Correction) -> Value {
    let slots = [("part", &*correction.of.named()), ("id", &correction.id)];
    let summary = fill(CORRECTION_ACCEPTED, &slots);
    json!({"id": id, "summary": summary, SUPERSEDES_KEY: correction.id})
}

/// Record with each answer about a file that `event` carries which account of that file existed for its
/// writer, or which correction of the owner's, which `existed` answers by its path, whatever the writer said of
/// it itself.
pub fn say_what_existed(event: &mut Event, existed: impl Fn(&str) -> Existed) {
    change_each(event, FILES_KEY, |_, entry| {
        let over = existed(entry["path"].as_str().unwrap_or_default());
        entry[OVER_KEY] = json!(over);
    });
}

/// Record with each account of a part that `event` carries, `told` having one for each in their order, the
/// members that part had for its writer, none where they could not be read, and which account of it existed, or
/// which correction of the owner's, whatever the writer said of either itself. The system has no members to record.
pub fn say_of_parts(event: &mut Event, told: &[(Option<Vec<String>>, Existed)]) {
    change_each(event, PARTS_KEY, |at, entry| {
        let (members, over) = &told[at];
        entry[OVER_KEY] = json!(over);
        match members {
            Some(members) => entry[MEMBERS_KEY] = json!(members),
            None if entry["of"] != PartKind::System.word() => {
                entry[MEMBERS_KEY] = json!(MEMBERS_UNREAD);
            }
            None => drop(entry.as_object_mut().map(|of| of.remove(MEMBERS_KEY))),
        }
    });
}

/// Change each entry of the list the `account` of `event` carries under `key` by `change`, which is given
/// its place; an event that carries none stays as it is.
fn change_each(event: &mut Event, key: &str, mut change: impl FnMut(usize, &mut Value)) {
    let mut payload = payload(event).unwrap_or_default();
    let account = payload.get_mut(ACCOUNT_KEY);
    let Some(list) = account.and_then(|account| account.get_mut(key)?.as_array_mut()) else {
        return;
    };
    for (at, entry) in list.iter_mut().enumerate() {
        change(at, entry);
    }
    event.data = payload.to_string().into_bytes();
}

/// The keys of `account`, which [`Kind`] has just read as an object, as those of one kind.
fn keys<T: DeserializeOwned>(account: &Value) -> Result<T, String> {
    object_of(account.clone())
}

/// The emit guard's refusal of `event`, a closing account of the run `run` that is not the reader's
/// own run's, or that its check-in did not record.
fn refuse_closer(event: &Event, run: &str) -> String {
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let slots = [("id", &*id), ("run", &debug_escaped(run))];
    fill(ACCOUNT_REFUSED_CLOSER, &slots)
}

/// Whether the spawn `id` writes its piece's change: the implementer, but not the test author,
/// a reviewer or the session that resolves a conflict its landing met.
pub fn is_writer(id: &str) -> bool {
    spawn_role(id) == ROLE_IMPLEMENTER && is_builder(id)
}

/// Whether the spawn `id` plans its run, at any attempt or in a re-plan, and so is no critic of the plan:
/// it writes ([`is_writer`]) or re-plans ([`ROLE_REPLAN`]) in a stage of the run's workflow `stages` that
/// makes the plan ([`is_producer`]), or, where that is not on record, in one of the units `planning` the
/// run plans in ([`RunState::planning`]).
pub fn is_the_planners(
    id: &str,
    stages: Option<&BTreeMap<String, Stage>>,
    planning: &BTreeSet<String>,
) -> bool {
    let plans = |unit: &str| match stages {
        Some(stages) => stages.get(unit).is_some_and(is_producer),
        None => planning.contains(unit),
    };
    (is_writer(id) || spawn_role(id) == ROLE_REPLAN) && unit_of(id).is_some_and(plans)
}

/// Whether the writer of `st`, a stage of the workflow `stages`, owes its run's closing account: it is
/// a check-in ([`is_check_in`]) an agent works on, never a review of what was built.
pub fn closes_its_run(st: &Stage, stages: &BTreeMap<String, Stage>) -> bool {
    is_check_in(st, stages) && is_built(st)
}

/// Whose closing account a run takes: that of the run `run`, by the writer of one of its check-ins,
/// `None` where its workflow is not on record, so any writer's.
struct Closers {
    run: Option<String>,
    check_ins: Option<BTreeSet<String>>,
}

impl Closers {
    /// The closers of the run `events` hold, whose stages, where recorded, are `stages`.
    fn of(events: &[Event], stages: Option<&BTreeMap<String, Stage>>) -> Self {
        let check_ins = stages.map(|stages| {
            let closing = stages.iter().filter(|(_, st)| closes_its_run(st, stages));
            closing.map(|(name, _)| name.clone()).collect()
        });
        Closers {
            run: current_run_id(events),
            check_ins,
        }
    }

    /// Whether the run takes `account`, which `event` is, as its own.
    fn take(&self, event: &Event, account: &RunAccount) -> bool {
        let unit = stamp(event).and_then(unit_of).unwrap_or_default();
        self.run.as_ref() == Some(&account.run)
            && (self.check_ins.as_ref()).is_none_or(|check_ins| check_ins.contains(unit))
    }

    /// The closing account of the run `event` is, if any.
    fn told(&self, event: &Event) -> Option<RunAccount> {
        match read(event) {
            Ok(Some(Account::Run(account))) if self.take(event, &account) => Some(account),
            _ => None,
        }
    }
}

/// The stages of the workflow in force of the run `events` hold, by name; `None` where it is not on
/// record.
pub fn stages_of(events: &[Event]) -> Option<BTreeMap<String, Stage>> {
    let stages = workflows_of(events).pop().flatten()?;
    let named = stages.into_iter().map(|of| (of.name, of.stage));
    Some(named.collect())
}

/// The emit guard's account step: it refuses a `DecisionMade` whose `account` is malformed, that
/// leaves words it owes blank or that the writer of its piece did not record ([`read`]), a closing
/// account of another run than the one the read `run` holds or by another than its check-in's writer,
/// and an account of either kind whose answers about files ([`answers`]) or whose accounts of parts
/// ([`part_answers`]) cannot be read; a correction that is malformed or that an agent made; and a decision an
/// agent made that would end one `run` holds.
pub fn refuse_emit(event: &Event, run: Option<&[Event]>) -> Result<(), String> {
    refuse_ending(event, run.unwrap_or_default())?;
    let Some(account) = read(event)? else {
        return Ok(());
    };
    if let Account::Run(account) = account {
        let run = current_run(run.unwrap_or_default());
        if !Closers::of(&run, stages_of(&run).as_ref()).take(event, &account) {
            return Err(refuse_closer(event, &account.run));
        }
    }
    read_of(event, answers).map_err(|why| refusal(event, ACCOUNT_REFUSED_FILES, &why))?;
    let parts = read_of(event, part_answers).map(drop);
    parts.map_err(|why| refuse_parts(event, &why))
}

/// The emit guard's refusal of `event`, a decision an agent made that names a correction among `decisions` in
/// `supersedes`.
fn refuse_ending(event: &Event, decisions: &[Event]) -> Result<(), String> {
    let Some(ended) = payload(event).and_then(|payload| said(&payload, SUPERSEDES_KEY)) else {
        return Ok(());
    };
    let is_it = |other: &Event| correction_of(other).is_some_and(|other| other.id == ended);
    if is_the_operators(event) || !decisions.iter().any(is_it) {
        return Ok(());
    }
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let slots = [("id", &*id), ("correction", &debug_escaped(&ended))];
    Err(fill(ACCOUNT_REFUSED_ACCEPTING, &slots))
}

/// The emit guard's refusal of `event`, an account one of whose accounts of parts cannot be taken, for
/// `why`, which names it.
pub fn refuse_parts(event: &Event, why: &str) -> String {
    refusal(event, ACCOUNT_REFUSED_PARTS, why)
}

/// `text`, the emit guard's refusal of `event`, for `why`.
fn refusal(event: &Event, text: &str, why: &str) -> String {
    refused_for(event, text, ("why", why))
}

/// `text`, the emit guard's refusal of `event`, whose id it names, filled with `slot` beside that.
pub(super) fn refused_for(event: &Event, text: &str, slot: (&str, &str)) -> String {
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    fill(text, &[("id", &id), slot])
}

/// The account of a piece `event` is, if any.
fn told(event: &Event) -> Option<PieceAccount> {
    match read(event) {
        Ok(Some(Account::Piece(account))) => Some(account),
        _ => None,
    }
}

/// Whether `event` is an account of a piece or a run, which rules nothing, as a correction does.
pub fn is_an_account(event: &Event) -> bool {
    matches!(read(event), Ok(Some(Account::Piece(_) | Account::Run(_))))
}

/// An account as `events` hold it: the session that told it, and the place of its record.
struct Told<'e, T> {
    by: &'e str,
    at: usize,
    account: T,
}

/// The newest account the session `spawn` recorded, of those `told` reads, or that its seat recorded in a
/// turn of the meeting on what it built ([`turn_of`]), a rerun's too, where a change can make the one before
/// untrue or reach a file it does not answer for.
fn newest_of<'e, T>(
    events: &'e [Event],
    spawn: &str,
    told: impl Fn(&Event) -> Option<T>,
) -> Option<Told<'e, T>> {
    let seat = (unit_of(spawn), spawn_role(spawn), attempt_of(spawn));
    let is_its_seats = |by: &str| (unit_of(by), spawn_role(by), attempt_of(by)) == seat;
    let has_turns = turn_of(spawn).is_none();
    let is_own =
        |by: &&str| *by == spawn || (has_turns && turn_of(by).is_some() && is_its_seats(by));
    let own = |(at, event): (usize, &'e Event)| {
        let by = stamp(event).filter(is_own)?;
        told(event).map(|account| Told { by, at, account })
    };
    events.iter().enumerate().rev().find_map(own)
}

/// The account of its piece the session `spawn` recorded for its own hand-back, or told again in the
/// meeting on that piece, its newest: another session's, an earlier attempt's or an earlier try's of the
/// same attempt among them, is not it.
pub fn account_of(events: &[Event], spawn: &str) -> Option<PieceAccount> {
    newest_of(events, spawn, told).map(|of| of.account)
}

/// The session whose hand-back of `unit` at `attempt` was taken, once one was: the last that was asked to
/// write it there, which a rerun is where the one before was refused or died.
pub fn handed_back_by(events: &[Event], unit: &str, attempt: u32) -> String {
    let wrote_it = |id: &String| {
        is_writer(id)
            && turn_of(id).is_none()
            && (unit_of(id), attempt_of(id)) == (Some(unit), attempt)
    };
    let asked = recorded_lenient(events).into_keys().filter(wrote_it);
    let last = asked.max_by_key(|id| retry_of(id));
    last.unwrap_or_else(|| spawn_id(unit, ROLE_IMPLEMENTER, attempt))
}

/// The closing account of the run `events` hold that the session `spawn` recorded for its own
/// hand-back, as [`account_of`] reads a piece's.
pub fn closing_of(events: &[Event], spawn: &str) -> Option<RunAccount> {
    let closers = Closers::of(events, stages_of(events).as_ref());
    newest_of(events, spawn, |event| closers.told(event)).map(|of| of.account)
}

/// The files the writers of an earlier attempt of the piece the session `spawn` writes answered about,
/// by path: none of those answers counts for this one.
pub fn answered_before(events: &[Event], spawn: &str) -> BTreeSet<String> {
    let is_earlier = |by: &&str| {
        is_writer(by) && unit_of(by) == unit_of(spawn) && attempt_of(by) < attempt_of(spawn)
    };
    let earlier = events
        .iter()
        .filter(|e| stamp(e).filter(is_earlier).is_some());
    let answers = earlier.flat_map(answers_of);
    answers.map(|answer| answer.path).collect()
}

/// The newest account each unit's writers told, of those `told` reads, in the order those were told.
/// Where a unit was tried in lanes side by side, the account of the lane that won is the unit's from
/// the first record that names it ([`META_SPEC_WINNER`]), until a later attempt tells its own.
fn newest<T>(events: &[Event], told: impl Fn(&Event) -> Option<T>) -> Vec<Told<'_, T>> {
    let mut newest: Vec<Told<T>> = Vec::new();
    for (at, event) in events.iter().enumerate() {
        let account = if let Some(winner) = event.meta.get(META_SPEC_WINNER) {
            newest.retain(|kept| unit_of(kept.by) != unit_of(winner));
            newest_of(events, winner, &told)
        } else {
            let by = stamp(event).unwrap_or_default();
            told(event).map(|account| Told { by, at, account })
        };
        if let Some(account) = account {
            newest.retain(|kept| unit_of(kept.by) != unit_of(account.by));
            newest.push(account);
        }
    }
    newest
}

/// The account of the piece `unit` among a run's `events`: its newest, or the winning lane's.
pub fn of_piece(events: &[Event], unit: &str) -> Option<PieceAccount> {
    let accounts = newest(events, told).into_iter().map(|of| of.account);
    accounts.into_iter().find(|of| of.unit == unit)
}

/// The closing account of the run `events` hold, checked or not: its newest, or the winning lane's.
pub fn of_run(events: &[Event]) -> Option<RunAccount> {
    let closers = Closers::of(events, stages_of(events).as_ref());
    newest_closing(events, &closers).map(|of| of.account)
}

/// [`of_run`]'s account where it stands, `closers` saying whose it takes.
fn newest_closing<'e>(events: &'e [Event], closers: &Closers) -> Option<Told<'e, RunAccount>> {
    newest(events, |event| closers.told(event)).pop()
}

/// THE ONE TEST OF A RUN FROM BEFORE THIS WORK, over the records of that run: its start says
/// nothing of accounts ([`META_ACCOUNTS`]). It is so for good, whatever a resume records.
pub fn is_from_before(run: &[Event]) -> bool {
    let start = run.iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    start.is_some_and(|start| !start.meta.contains_key(META_ACCOUNTS))
}

/// What each piece of `run`, the records of one run, changed, in the order last told; `None` where
/// the run is from before this work, so it is not recorded.
pub fn pieces(run: &[Event]) -> Option<Vec<PieceAccount>> {
    let accounts = || newest(run, told).into_iter().map(|of| of.account);
    (!is_from_before(run)).then(|| accounts().collect())
}

/// A piece of a run's plan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Planned {
    pub unit: String,
    /// The criterion it serves, or what its stage says it covers; empty before it starts.
    pub serves: String,
    pub landed: bool,
    /// Its newest account, `None` where it has none.
    pub account: Option<PieceAccount>,
}

/// The pieces of the plan of `run`, the records of one run, by id: every unit it owes or started but
/// those that write no change, a step of its planning or a stage that only reviews, and but its
/// check-in, where its workflow is on record to tell these last two.
pub fn plan(run: &[Event]) -> Vec<Planned> {
    planned(run, &state_of(run), stages_of(run).as_ref())
}

/// [`plan`] of a run that folds to `state` and whose stages, where recorded, are `stages`.
fn planned(
    run: &[Event],
    state: &RunState,
    stages: Option<&BTreeMap<String, Stage>>,
) -> Vec<Planned> {
    let writes_a_piece = |unit: &&str| {
        let stage = stages.and_then(|stages| Some((stages.get(*unit)?, stages)));
        !state.planning.contains(*unit)
            && !stage.is_some_and(|(st, stages)| is_fan_out(st) || closes_its_run(st, stages))
    };
    let pieces = state.unit_ids().into_iter().filter(writes_a_piece);
    let piece = |unit: &str| Planned {
        unit: unit.to_string(),
        serves: (state.units.get(unit)).map_or(String::new(), |unit| unit.spec_criterion.clone()),
        landed: state.landed(unit),
        account: of_piece(run, unit),
    };
    pieces.map(piece).collect()
}

/// What the records of a run fold to, one that does not decode passed over.
fn state_of(run: &[Event]) -> RunState {
    let mut state = RunState::new();
    for event in run {
        let _ = state.apply(event);
    }
    state
}

/// A run's closing account, as a person is told of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Closing {
    /// The run is from before this work ([`is_from_before`]).
    NotRecorded,
    /// The run goes on, and has told none yet.
    NotYet,
    /// The run ended without one.
    NotWritten,
    /// Its check-in's, and who checked it.
    Written(RunAccount, Checked),
    /// The reviewed account of its one piece, which serves where the workflow declares no check-in,
    /// and who approved it ([`Checked::By`]).
    OnePiece(PieceAccount, String),
}

/// Who checked an account, by agent id: whose verdict ended the review of the hand-back it was made
/// for, or, of a meeting that settled with no verdict (spec 234), its reviewers.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Checked {
    By(String),
    RefusedBy(String),
    /// No verdict was given on it, or none yet.
    Nobody,
}

/// The closing account of `run`, the records of one run, and who checked it.
pub fn closing(run: &[Event]) -> Closing {
    if is_from_before(run) {
        return Closing::NotRecorded;
    }
    let (state, stages) = (state_of(run), stages_of(run));
    let closers = Closers::of(run, stages.as_ref());
    let checked = |by: &str, at: usize| checked(&run[at..], by, &state, stages.as_ref());
    if let Some(Told { by, at, account }) = newest_closing(run, &closers) {
        return Closing::Written(account, checked(by, at));
    }
    if !has_ended(run, &state) {
        return Closing::NotYet;
    }
    let declares_none = closers
        .check_ins
        .is_some_and(|check_ins| check_ins.is_empty());
    if let (true, [piece]) = (declares_none, &planned(run, &state, stages.as_ref())[..]) {
        let told = newest(run, told)
            .into_iter()
            .find(|of| of.account.unit == piece.unit);
        if let Some(Told { by, at, account }) = told {
            if let Checked::By(agent) = checked(by, at) {
                return Closing::OnePiece(account, agent);
            }
        }
    }
    Closing::NotWritten
}

/// Who checked the account the session `by` told at the first of `since`, the records of its run from
/// there: the adjudicator, whose verdict on that hand-back is the first record after it that ends the
/// attempt's review, an approve's `reviewed` or the failure a reject is charged as; or, where that
/// `reviewed` is a meeting's that settled, which called no adjudicator, the reviewers it names
/// ([`settlers`]). An attempt that failed for anything else was judged by nobody, and one the
/// emit guard refused, which is charged as a reject is, had asked no adjudicator.
fn checked(
    since: &[Event],
    by: &str,
    state: &RunState,
    stages: Option<&BTreeMap<String, Stage>>,
) -> Checked {
    let unit = unit_of(by).unwrap_or_default();
    let agent = || adjudicator(unit, state, stages);
    for event in since {
        let Some(said) = said_of(event, unit) else {
            continue;
        };
        match event.type_.as_str() {
            TYPE_UNIT_STATUS if said["status"] == Status::Reviewed.as_str() => {
                return Checked::By(settlers(&said).map_or_else(agent, str::to_string));
            }
            TYPE_UNIT_FAILED if said["cause"] == CAUSE_REJECT && was_judged(since, by) => {
                return Checked::RefusedBy(agent())
            }
            TYPE_UNIT_FAILED => return Checked::Nobody,
            _ => {}
        }
    }
    Checked::Nobody
}

/// Whether `since` holds the request of an adjudicator of the hand-back of the session `by`, or its
/// answer, which `rigger reset --runs` leaves on the log, as it does not the request.
fn was_judged(since: &[Event], by: &str) -> bool {
    let of_it = |id: &String| {
        spawn_role(id) == ROLE_ADJUDICATOR
            && unit_of(id) == unit_of(by)
            && attempt_of(id) == attempt_of(by)
    };
    recorded_lenient(since).keys().any(of_it) || latest_results_lenient(since).keys().any(of_it)
}

/// The agent that judges `unit`, on the panel its last review was routed to ([`reviewers`]); its role
/// where the run's workflow is not on record.
fn adjudicator(unit: &str, state: &RunState, stages: Option<&BTreeMap<String, Stage>>) -> String {
    let steps = reviewers(unit, state, stages).unwrap_or_default();
    step_adjudicator(&steps)
        .unwrap_or(ROLE_ADJUDICATOR)
        .to_string()
}

/// The steps of the panel the last review of `unit`, a stage of `stages` or a unit of their fan-out
/// template, was routed to, or its whole panel where none was; `None` where the run's workflow is not on
/// record.
fn reviewers(
    unit: &str,
    state: &RunState,
    stages: Option<&BTreeMap<String, Stage>>,
) -> Option<Vec<ReviewStep>> {
    let stages = stages?;
    let template = || stages.get(&first_stage_named(stages, is_fan_out_template)?);
    let stage = stages.get(unit).or_else(template)?;
    let evidence = (state.units.get(unit)).and_then(|unit| unit.evidence.get(STATUS_REVIEW_TIER));
    let tier = evidence.map_or(TIER_FULL, String::as_str);
    Some(stage.review.at_tier(tier).steps())
}

/// The account of the last hand-back taken of a piece, or of a run's check-in, as what it answers about
/// files and says of parts stands by it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct HandedBack {
    pub unit: String,
    /// The session that wrote it, or told it last.
    pub by: String,
    pub at: SystemTime,
    pub answers: Vec<Answer>,
    pub parts: Vec<PartAnswer>,
    pub review: Review,
}

/// Who else reviewed what an account was handed back with, by agent id, or why nobody did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Review {
    By(String),
    RefusedBy(String),
    /// The workflow of its run declares none.
    Undeclared,
    /// Its run ended before it.
    RunEnded,
    ToCome,
}

/// What each unit of `run`, the records of one run that `is_over` where another of its clone followed it,
/// last handed back. A hand-back taken is a unit's `green`, whose replay key names the attempt, the lane's
/// that won where lanes raced for it; its account is the newest the writer of that attempt told, in the
/// meeting on its piece since included, so one of an earlier attempt, a lost lane or a session that died
/// before it is none.
pub(super) fn handed_back(run: &[Event], is_over: bool) -> Vec<HandedBack> {
    let (state, stages) = (state_of(run), stages_of(run));
    let closers = Closers::of(run, stages.as_ref());
    let is_over = is_over || has_ended(run, &state);
    let mut taken: BTreeMap<String, (usize, u32)> = BTreeMap::new();
    for (at, event) in run.iter().enumerate() {
        let attempt = event.meta.get(META_REPLAY_KEY).map(|key| attempt_of(key));
        let said = Some(event).filter(|event| event.type_ == TYPE_UNIT_STATUS);
        let said = said.and_then(|event| event.decode::<Value>());
        let said = said.filter(|said| said["status"] == Status::Green.as_str());
        let unit = said.and_then(|said| Some(said["id"].as_str()?.to_string()));
        if let (Some(unit), Some(attempt)) = (unit, attempt) {
            taken.insert(unit, (at, attempt));
        }
    }
    let of_unit = |(unit, (taken, attempt)): (String, (usize, u32))| {
        let is_its = |by: &&str| unit_of(by) == Some(&*unit) && attempt_of(by) == attempt;
        let told = |event: &Event| told(event).is_some() || closers.told(event).is_some();
        let mut accounts = run
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, event)| told(event));
        let (at, by) = accounts.find_map(|(at, event)| Some((at, stamp(event).filter(is_its)?)))?;
        let since = &run[at.max(taken)..];
        let review = match checked(since, by, &state, stages.as_ref()) {
            Checked::By(agent) => Review::By(agent),
            Checked::RefusedBy(agent) => Review::RefusedBy(agent),
            Checked::Nobody => match reviewers(&unit, &state, stages.as_ref()) {
                Some(steps) if steps.is_empty() => Review::Undeclared,
                // A panel that renders no verdict records none: what landed had passed it.
                Some(steps) if step_adjudicator(&steps).is_none() && state.landed(&unit) => {
                    let agents: Vec<&str> = (steps.iter().flat_map(ReviewStep::agents))
                        .map(String::as_str)
                        .collect();
                    Review::By(agents.join(", "))
                }
                _ if is_over => Review::RunEnded,
                _ => Review::ToCome,
            },
        };
        Some(HandedBack {
            by: by.to_string(),
            at: run[at].recorded_at,
            answers: answers_of(&run[at]),
            parts: parts_of(&run[at]),
            review,
            unit,
        })
    };
    taken.into_iter().filter_map(of_unit).collect()
}

/// Whether `unit`, of the run whose records are `run`, is done with its work unmerged: a drive's mark
/// says so ([`Unit::ended_unmerged`]) and nothing set it going since ([`last_left`]), whatever status
/// it last recorded, which for a stage that only reviews is neither `verified` nor `reviewed`. A mark
/// left on an attempt that failed, which its replay key names, is not that: the unit's next attempt
/// waits for the next start.
pub fn is_done_unmerged(run: &[Event], unit: &Unit) -> bool {
    let marks_its_attempt = |left: &Event| {
        let attempt = (left.meta.get(META_REPLAY_KEY)).map_or(0, |key| attempt_of(key));
        left.type_ == TYPE_UNIT_STATUS && attempt >= unit.at_attempt
    };
    unit.ended_unmerged && last_left(run, &unit.id).is_some_and(marks_its_attempt)
}

/// Whether the run whose records are `run`, which fold to `state`, has ended: it has units, each has
/// landed or can go no further, handed back, done with its work unmerged ([`is_done_unmerged`]) or
/// never started for want of one of these, and no hold, which an answer or a release ends, stands.
/// Not whether its tree is whole, which is [`is_settled`]'s.
fn has_ended(run: &[Event], state: &RunState) -> bool {
    let over = |unit: &Unit| unit.status == Status::Escalated || is_done_unmerged(run, unit);
    state.hold.is_none() && !state.unit_ids().is_empty() && each_landed_or_over(state, over)
}

/// WHETHER EVERY PIECE OF THE RUN `run` IS SETTLED, so that its tree is the one an end-of-run gate
/// judges (spec 312): each unit it owes or started has landed, is done with its work unmerged
/// ([`is_done_unmerged`]), or never started and waits behind one that is. A unit handed back is not
/// settled, though it once ended unmerged, and as every unit is asked for, nor is a run in which one
/// waits behind it. A unit that ended unmerged is settled also where a question claimed since waits for
/// its answer ([`waiting`](crate::questions::waiting)), until it is handed back: its work never lands,
/// so no answer changes the tree the gate judges.
pub fn is_settled(run: &[Event]) -> bool {
    each_landed_or_over(&state_of(run), |unit| never_lands(run, unit))
}

/// Whether the work of `unit`, of the run whose records are `run`, never lands: it is done with it
/// unmerged ([`is_done_unmerged`]), and was not handed back, by which it may still.
pub fn never_lands(run: &[Event], unit: &Unit) -> bool {
    unit.status != Status::Escalated && is_done_unmerged(run, unit)
}

/// Whether each unit of the run that folds to `state` has landed, is `over`, or never started and
/// needs one that is over or waits so itself.
fn each_landed_or_over(state: &RunState, over: impl Fn(&Unit) -> bool) -> bool {
    let units = state.unit_ids();
    let is_over = |unit: &&&str| state.units.get(**unit).is_some_and(&over);
    let mut stuck: BTreeSet<&str> = units.iter().filter(is_over).copied().collect();
    loop {
        let waits = |unit: &&&str| {
            let mut needs = state.needs.get(**unit).into_iter().flatten();
            !stuck.contains(**unit)
                && !state.units.contains_key(**unit)
                && needs.any(|need| stuck.contains(need.as_str()))
        };
        let more: Vec<&str> = units.iter().filter(waits).copied().collect();
        if more.is_empty() {
            break;
        }
        stuck.extend(more);
    }
    let passes = |unit: &&str| state.landed(unit) || stuck.contains(*unit);
    units.iter().all(passes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_UNIT_INTEGRATED};
    use crate::ledger::{
        TYPE_DAG_RECORDED, TYPE_UNIT_ESCALATED, TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED,
    };
    use crate::run::workflow::RecordedStage;
    use crate::run::{RunStarted, META_DEFINITION, TYPE_RUN_HELD};
    use crate::spawn::{SpawnEvent, SpawnResult, META_SPAWN};
    use crate::test_support::{
        at, ended_unmerged as ended, ev_value, requested_spawn as requested, unit_status as status,
    };

    /// The `DecisionMade` `d` of `summary` carrying `account`, recorded by the session `spawn`.
    fn carrying(spawn: &str, summary: &str, account: Value) -> Event {
        let data = json!({"id": "d", "summary": summary, "account": account});
        ev_value(TYPE_DECISION_MADE, data).with_meta(META_SPAWN, spawn)
    }

    /// The account of `unit` saying `summary` and that `not_done` was not done, recorded by `spawn`.
    fn an_account(spawn: &str, unit: &str, summary: &str, not_done: &str) -> Event {
        let account = json!({"of": "piece", "unit": unit, "not_done": not_done});
        carrying(spawn, summary, account)
    }

    /// What [`an_account`] reads as.
    fn said(unit: &str, summary: &str, not_done: &str) -> PieceAccount {
        PieceAccount {
            unit: unit.to_string(),
            summary: summary.to_string(),
            not_done: not_done.to_string(),
            files: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// The first record of `unit` that names the session `winner`'s lane as the one that won.
    fn won_by(unit: &str, winner: &str) -> Event {
        ev_value(TYPE_UNIT_STATUS, json!({"id": unit, "status": "green"}))
            .with_meta(META_SPEC_WINNER, winner)
    }

    /// The landing of `unit`, which names no lane.
    fn landed(unit: &str) -> Event {
        ev_value(TYPE_UNIT_INTEGRATED, json!({"id": unit}))
    }

    /// An account is an object naming a piece, recorded by that piece's writer with words for a
    /// summary; anything else that carries `account` is refused saying why, and is no account to
    /// any reader. A record that carries none passes, and is none either.
    #[test]
    fn an_account_is_a_well_shaped_record_of_its_pieces_own_writer() {
        let shape = |why: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is not a piece's account, an \
                 object whose of is \"piece\", whose unit is the piece's id and whose not_done \
                 says what was asked and not done, or is empty where all of it was: {why}"
            ))
        };
        let empty = || {
            Err(
                "refusing to emit DecisionMade \"d\": it carries an `account` and its summary is \
                 empty, and the summary is the account: what the change does and why, in plain \
                 words"
                    .to_string(),
            )
        };
        let writer = |unit: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is of the piece \"{unit}\", \
                 and a piece's account is recorded by the session that writes that piece alone"
            ))
        };
        let none = |event: Event| (event, Ok(()), false);
        let whole = json!({"of": "piece", "unit": "u", "not_done": ""});
        let missing = |key: &str| {
            let mut account = whole.clone();
            account.as_object_mut().unwrap().remove(key);
            carrying("u/implementer#0", "s", account)
        };
        let of = |of: Value| {
            let mut account = whole.clone();
            account["of"] = of;
            carrying("u/implementer#0", "s", account)
        };
        let by = |spawn: &str| an_account(spawn, "u", "s", "");
        let unstamped = ev_value(
            TYPE_DECISION_MADE,
            json!({"id": "d", "summary": "s", "account": whole}),
        );
        let lesson = ev_value(TYPE_LESSON_LEARNED, json!({"id": "d", "account": 7}));
        // (the case, (the record, what the emit guard says, whether it is an account))
        let cases = [
            ("all of it done", (by("u/implementer#0"), Ok(()), true)),
            (
                "some of it not done, by an uncharged rerun",
                (
                    an_account("u/implementer#2~retry4", "u", "s", "the docs"),
                    Ok(()),
                    true,
                ),
            ),
            (
                "a decision with no account",
                none(ev_value(TYPE_DECISION_MADE, json!({"id": "d"}))),
            ),
            (
                "a null account",
                none(carrying("u/implementer#0", "s", Value::Null)),
            ),
            ("another type of record", none(lesson)),
            (
                "words for an account",
                (
                    carrying("u/implementer#0", "s", json!("done")),
                    shape("invalid type: string \"done\", expected a map"),
                    false,
                ),
            ),
            (
                "an array",
                (
                    carrying("u/implementer#0", "s", json!(["piece", "u", ""])),
                    shape("invalid type: sequence, expected a map"),
                    false,
                ),
            ),
            ("no of", (missing("of"), shape("missing field `of`"), false)),
            (
                "no unit",
                (missing("unit"), shape("missing field `unit`"), false),
            ),
            (
                "no not_done",
                (
                    missing("not_done"),
                    shape("missing field `not_done`"),
                    false,
                ),
            ),
            (
                "of something else",
                (
                    of(json!("stage")),
                    shape(
                        "`of`: unknown variant `stage`, expected one of `piece`, `run`, \
                         `correction`",
                    ),
                    false,
                ),
            ),
            (
                "a not_done that is no words",
                (
                    carrying(
                        "u/implementer#0",
                        "s",
                        json!({"of": "piece", "unit": "u", "not_done": null}),
                    ),
                    shape("`not_done`: invalid type: null, expected a string"),
                    false,
                ),
            ),
            (
                "a blank summary",
                (
                    an_account("u/implementer#0", "u", " \n", ""),
                    empty(),
                    false,
                ),
            ),
            ("made at a terminal", (unstamped, writer("u"), false)),
            (
                "of another piece",
                (
                    an_account("u/implementer#0", "u-2", "s", ""),
                    writer("u-2"),
                    false,
                ),
            ),
            (
                "by the test author",
                (by("u/sdet-author#0"), writer("u"), false),
            ),
            (
                "by a reviewer",
                (by("u/lens:quality#0"), writer("u"), false),
            ),
            (
                "by the adjudicator",
                (by("u/adjudicator#0"), writer("u"), false),
            ),
            (
                "by a conflict's resolver",
                (by("u/implementer#0~retry1"), writer("u"), false),
            ),
        ];
        for (case, (event, guarded, account)) in cases {
            assert_eq!(refuse_emit(&event, None), guarded, "{case}");
            assert_eq!(is_an_account(&event), account, "{case}");
        }
    }

    /// The decision `d` of `summary` carrying `account`, made at a terminal.
    fn at_a_terminal(summary: &str, account: Value) -> Event {
        let data = json!({"id": "d", "summary": summary, "account": account});
        ev_value(TYPE_DECISION_MADE, data)
    }

    /// A CORRECTION is of one file or one part, says what that is for, and is the owner's alone; anything else
    /// that is `of` one is refused, saying that it is none or that he alone records one. It is no account of a
    /// piece or a run, and answers nothing for either.
    #[test]
    fn a_correction_is_the_owners_and_of_one_part() {
        let correction = |key: &str, entries: Value| json!({"of": "correction", key: entries});
        let of_file = |entry: Value| correction("files", json!([entry]));
        let of_part = |entry: Value| correction("parts", json!([entry]));
        let file = || json!({"path": "a", "account": "x"});
        let system = || json!({"of": "system", "account": "x"});
        let group = || json!({"of": "group", "member": "a", "account": "x", "members": ["a"]});
        let by = |key: &str, who: &str| at_a_terminal("s", of_file(file())).with_meta(key, who);
        let shape = || {
            Err(fill(
                ACCOUNT_REFUSED_CORRECTION,
                &[("id", "d"), ("why", "")],
            ))
        };
        let owners = || Err(fill(ACCOUNT_REFUSED_OWNERS, &[("id", "d")]));
        let mut whole = of_file(file());
        whole["base"] = json!("main");
        whole["commit"] = json!("m1");
        let without = |key: &str| {
            let mut entry = group();
            entry.as_object_mut().unwrap().remove(key);
            at_a_terminal("s", of_part(entry))
        };
        let made = |account: Value| at_a_terminal("s", account);
        // (the case, the record, what the emit guard says, a shape's refusal as far as what it lacks)
        let cases = [
            ("of a file", made(whole), Ok(())),
            ("of one by hand", made(of_file(file())), Ok(())),
            ("of a group", made(of_part(group())), Ok(())),
            ("of the system", made(of_part(system())), Ok(())),
            (
                "of a file and no part",
                made(json!({"of": "correction", "files": [file()], "parts": []})),
                Ok(()),
            ),
            ("by a writer", by(META_SPAWN, "u/implementer#0"), owners()),
            (
                "by a planner",
                by(META_SPAWN, "plan/implementer#0"),
                owners(),
            ),
            (
                "by who names itself alone",
                by(crate::contextgraph::META_ACTOR, "lens"),
                owners(),
            ),
            ("of nothing", made(json!({"of": "correction"})), shape()),
            ("of no file", made(correction("files", json!([]))), shape()),
            ("of no list", made(correction("files", file())), shape()),
            (
                "of two files",
                made(correction(
                    "files",
                    json!([file(), {"path": "b", "account": "x"}]),
                )),
                shape(),
            ),
            (
                "of a file and a part",
                made(json!({"of": "correction", "files": [file()], "parts": [system()]})),
                shape(),
            ),
            (
                "of no path",
                made(of_file(json!({"path": "/a", "account": "x"}))),
                shape(),
            ),
            (
                "that confirms",
                made(of_file(json!({"path": "a", "holds": true}))),
                shape(),
            ),
            (
                "that says a part of it",
                made(of_file(json!({"path": "a", "only": "x"}))),
                shape(),
            ),
            (
                "of blank words",
                made(of_file(json!({"path": "a", "account": " \n"}))),
                shape(),
            ),
            (
                "of blank words on the system",
                made(of_part(json!({"of": "system", "account": ""}))),
                shape(),
            ),
            ("of a group by no member", without("member"), shape()),
            ("of a group of no members", without("members"), shape()),
            (
                "listed as nothing",
                at_a_terminal(" ", of_file(file())),
                shape(),
            ),
        ];
        for (case, event, guarded) in cases {
            let said = refuse_emit(&event, None);
            match &guarded {
                Err(refusal) if guarded == shape() => {
                    let why = said.unwrap_err();
                    let why = why.strip_prefix(&**refusal).expect(case);
                    assert!(!why.is_empty(), "{case}: it says why");
                }
                guarded => assert_eq!(said, *guarded, "{case}"),
            }
            assert!(!is_an_account(&event), "{case}");
            assert_eq!(answers_of(&event), [], "{case}");
            assert_eq!(parts_of(&event), [], "{case}");
        }
    }

    /// An agent's decision that names a correction of the owner's in `supersedes` is refused, and no other is:
    /// not his own, nor an agent's that names another decision, one the read does not hold or none.
    #[test]
    fn a_correction_is_ended_by_the_owner_alone() {
        let entry = json!({"path": "a", "account": "x"});
        let made = |id: &str, account: Value| {
            let data = json!({"id": id, "summary": "s", "account": account});
            ev_value(TYPE_DECISION_MADE, data)
        };
        let correction = json!({"of": "correction", "files": [entry]});
        let run = [
            made("his", correction.clone()),
            made("an-agents", correction).with_meta(META_SPAWN, "u/lens#0"),
            made("a-decision", Value::Null),
        ];
        let naming = |supersedes: &str| {
            let data = json!({"id": "d", "summary": "s", "supersedes": supersedes});
            ev_value(TYPE_DECISION_MADE, data)
        };
        let by_an_agent = |event: Event| event.with_meta(META_SPAWN, "u/implementer#0");
        let slots = [("id", "d"), ("correction", "his")];
        let refusal = || Err(fill(ACCOUNT_REFUSED_ACCEPTING, &slots));
        let cases = [
            ("an agent", by_an_agent(naming("his")), refusal()),
            ("the owner", naming("his"), Ok(())),
            (
                "another decision",
                by_an_agent(naming("a-decision")),
                Ok(()),
            ),
            ("one of no owner", by_an_agent(naming("an-agents")), Ok(())),
            ("one not on record", by_an_agent(naming("gone")), Ok(())),
            ("none", by_an_agent(naming("")), Ok(())),
        ];
        for (case, event, guarded) in cases {
            assert_eq!(refuse_emit(&event, Some(&run)), guarded, "{case}");
        }
    }

    /// The account of `u` whose answers about files are `files`, told by its first session.
    fn answering(files: Value) -> Event {
        let account = json!({"of": "piece", "unit": "u", "not_done": "", "files": files});
        carrying("u/implementer#0", "s", account)
    }

    /// An account of either kind carries what it answers about files to whoever reads it, by the session
    /// that told it and by the unit alike.
    #[test]
    fn an_account_carries_its_answers() {
        let files = json!([{"path": "a", "holds": true, "over": "none"}]);
        let parts = json!([{"of": "system", "account": "It bills.", "over": "none"}]);
        let told = vec![a_part(
            PartKind::System,
            "",
            "It bills.",
            None,
            Existed::None,
        )];
        let answers = vec![Answer {
            path: "a".to_string(),
            says: Says::Holds,
            over: Existed::None,
            correction: None,
        }];
        let start = RunStarted {
            run: "r".to_string(),
            ..RunStarted::default()
        };
        let mut closing = of_the_run("r", "w");
        closing["files"] = files.clone();
        closing["parts"] = parts.clone();
        let mut of_the_piece: Value = answering(files).decode().unwrap();
        of_the_piece["account"]["parts"] = parts;
        let events = [
            start.to_event().unwrap(),
            carrying("u/implementer#0", "s", of_the_piece["account"].take()),
            carrying("checkin/implementer#0", "w", closing),
        ];
        let piece = PieceAccount {
            files: answers.clone(),
            parts: told.clone(),
            ..said("u", "s", "")
        };
        let of_piece = [
            account_of(&events, "u/implementer#0"),
            of_piece(&events, "u"),
        ];
        assert_eq!(of_piece, [Some(piece.clone()), Some(piece)]);
        let run = RunAccount {
            files: answers,
            parts: told,
            ..closed("w")
        };
        let of_run = [
            closing_of(&events, "checkin/implementer#0"),
            of_run(&events),
        ];
        assert_eq!(of_run, [Some(run.clone()), Some(run)]);
    }

    /// The files an earlier attempt of a piece answered for are those its writers answered about, in any
    /// account told at an attempt before the session's own; neither another try's of its own attempt nor
    /// another piece's.
    #[test]
    fn what_an_earlier_attempt_answered_for_is_told_from_the_sessions_own() {
        let tells = |spawn: &str, paths: &[&str]| {
            let files: Vec<Value> = (paths.iter())
                .map(|path| json!({"path": path, "account": "w"}))
                .collect();
            let unit = unit_of(spawn).unwrap();
            let account = json!({"of": "piece", "unit": unit, "not_done": "", "files": files});
            carrying(spawn, "s", account)
        };
        let events = [
            tells("u/implementer#0", &["a"]),
            tells("v/implementer#0", &["of another"]),
            tells("u/implementer#1", &["b", "a"]),
            tells("u/implementer#2", &["c"]),
            tells("u/implementer#2~retry1", &["d"]),
        ];
        // (the session, the files earlier attempts answered for)
        let cases: [(&str, &[&str]); 4] = [
            ("u/implementer#0", &[]),
            ("u/implementer#1", &["a"]),
            ("u/implementer#2~retry1", &["a", "b"]),
            ("v/implementer#1", &["of another"]),
        ];
        for (spawn, paths) in cases {
            let answered: Vec<String> = answered_before(&events, spawn).into_iter().collect();
            assert_eq!(answered, paths, "{spawn}");
        }
    }

    /// An account answers about each file once, by its path from the top of the repository and exactly one
    /// of six answers that has the words it owes or is true; anything else is refused, saying which entry
    /// it is and why, and answers nothing to a reader, to which the record is an account all the same.
    #[test]
    fn an_answer_about_a_file_is_one_of_six_and_any_other_is_refused() {
        let over = |over: Value| json!([{"path": "a", "holds": true, "over": over}]);
        let holds = |over: Existed| vec![(Says::Holds, over)];
        let of = |run: &str, unit: &str| Whose {
            run: run.to_string(),
            unit: unit.to_string(),
        };
        // (the case, the account's `files`, what each says and over which)
        let words = || "in words".to_string();
        let taken = [
            ("none", Value::Null, vec![]),
            ("an empty list", json!([]), vec![]),
            (
                "each of the six",
                json!([
                    {"path": "a", "account": "in words"},
                    {"path": "b/c", "holds": true},
                    {"path": "b/.d", "no_longer": "in words"},
                    {"path": "b/..e", "only": "in words"},
                    {"path": "f g", "not_recorded": true},
                    {"path": "h", "generated": "in words"},
                ]),
                [
                    Says::Account(words()),
                    Says::Holds,
                    Says::NoLonger(words()),
                    Says::Only(words()),
                    Says::NotRecorded,
                    Says::Generated(words()),
                ]
                .map(|says| (says, Existed::Untold))
                .to_vec(),
            ),
            (
                "another null, and a key no answer has",
                json!([{"path": "a", "holds": true, "only": null, "later": 1}]),
                holds(Existed::Untold),
            ),
            ("over none", over(json!("none")), holds(Existed::None)),
            (
                "over one",
                over(json!({"account": {"run": "r-1", "unit": "v"}})),
                holds(Existed::Account {
                    whose: of("r-1", "v"),
                    correction: None,
                }),
            ),
            (
                "over one that was written over the owner's correction",
                over(json!({"account": {"run": "r-1", "unit": "v", "correction": "c"}})),
                holds(Existed::Account {
                    whose: of("r-1", "v"),
                    correction: Some("c".to_string()),
                }),
            ),
            (
                "over one that could not be told",
                over(json!("could not be told")),
                holds(Existed::Untold),
            ),
            (
                "over the owner's correction",
                over(json!({"correction": "c"})),
                holds(Existed::Correction("c".to_string())),
            ),
            ("over nonsense", over(json!(7)), holds(Existed::Untold)),
        ];
        for (case, files, said) in taken {
            let event = answering(files);
            assert_eq!(refuse_emit(&event, None), Ok(()), "{case}");
            let answers = answers_of(&event).into_iter();
            let answers: Vec<_> = answers.map(|of| (of.says, of.over)).collect();
            assert_eq!(answers, said, "{case}");
        }

        let entry = |at: usize, why: &str| {
            let slots = [("at", &*at.to_string()), ("why", why)];
            fill(ACCOUNT_REFUSED_FILE, &slots)
        };
        let path = |path: &str| {
            let why = format!("its path {path:?} is no path from the top of the repository");
            (json!([{"path": path, "holds": true}]), entry(0, &why))
        };
        let one = |key: &str, says: Value, why: &str| {
            let second = json!({"path": "b", key: says});
            (json!([{"path": "a", "holds": true}, second]), entry(1, why))
        };
        let refused = [
            (json!({"a": "b"}), "it is no list".to_string()),
            (
                json!(["a"]),
                entry(0, "invalid type: string \"a\", expected a map"),
            ),
            (json!([{"holds": true}]), entry(0, "missing field `path`")),
            path(""),
            path("/a"),
            path("a/"),
            path("a//b"),
            path("./a"),
            path("a/../b"),
            one("account", json!(" "), "its `account` is empty"),
            one("no_longer", json!(""), "its `no_longer` is empty"),
            one("only", json!("\n"), "its `only` is empty"),
            one("generated", json!(""), "its `generated` is empty"),
            one("holds", json!(false), "its `holds` is not true"),
            one(
                "not_recorded",
                json!(false),
                "its `not_recorded` is not true",
            ),
            one(
                "holds",
                json!("yes"),
                "`holds`: invalid type: string \"yes\", expected a boolean",
            ),
            one("says", json!("in words"), "it has not exactly one answer"),
            (
                json!([{"path": "a", "holds": true, "only": "in words"}]),
                entry(0, "it has not exactly one answer"),
            ),
            (
                json!([{"path": "a", "holds": true}, {"path": "a", "account": "in words"}]),
                entry(1, "it is the second of \"a\""),
            ),
        ];
        for (files, why) in refused {
            let event = answering(files.clone());
            let refusal = fill(ACCOUNT_REFUSED_FILES, &[("id", "d"), ("why", &why)]);
            assert_eq!(refuse_emit(&event, None), Err(refusal), "{files}");
            assert_eq!(answers_of(&event), [], "{files}");
            assert!(is_an_account(&event), "{files}");
        }
    }

    /// Which account existed is recorded with each answer, in place of what the writer said of it, and
    /// nothing else of the record is changed; a record that answers nothing is left as it was.
    #[test]
    fn which_account_existed_is_recorded_with_each_answer() {
        let existed = |path: &str| match path {
            "a" => Existed::None,
            "b" => Existed::Untold,
            "d" => Existed::Correction("his".to_string()),
            _ => Existed::Account {
                whose: Whose {
                    run: "r-1".to_string(),
                    unit: path.to_string(),
                },
                correction: (path == "e").then(|| "his".to_string()),
            },
        };
        let mut event = answering(json!([
            {"path": "a", "holds": true, "over": "could not be told"},
            {"path": "b", "only": "x"},
            {"path": "c", "account": "y", "more": [1]},
            {"path": "d", "holds": true, "correction": "his"},
            {"path": "e", "holds": true},
        ]));
        let over = json!({"account": {"run": "r-1", "unit": "c"}});
        let through = json!({"account": {"run": "r-1", "unit": "e", "correction": "his"}});
        let expected = answering(json!([
            {"path": "a", "holds": true, "over": "none"},
            {"path": "b", "only": "x", "over": "could not be told"},
            {"path": "c", "account": "y", "more": [1], "over": over},
            {"path": "d", "holds": true, "correction": "his", "over": {"correction": "his"}},
            {"path": "e", "holds": true, "over": through},
        ]));
        say_what_existed(&mut event, existed);
        let body = |event: &Event| event.decode::<Value>().unwrap();
        assert_eq!(body(&event), body(&expected));
        assert_eq!(event.meta, expected.meta);

        for same in [
            an_account("u/implementer#0", "u", "s", ""),
            ev_value(TYPE_LESSON_LEARNED, json!({"id": "d"})),
            ev_value(TYPE_DECISION_MADE, json!(["d", "account"])),
        ] {
            let mut event = same.clone();
            say_what_existed(&mut event, existed);
            assert_eq!(event, same);
            assert_eq!(answers_of(&event), []);
        }
    }

    /// What an account says a part of the project is for, its members as its writer's graph had them.
    fn a_part(
        of: PartKind,
        member: &str,
        words: &str,
        members: Option<&[&str]>,
        over: Existed,
    ) -> PartAnswer {
        PartAnswer {
            of,
            member: member.to_string(),
            says: Says::Account(words.to_string()),
            over,
            correction: None,
            members: members.map(|each| each.iter().map(|id| id.to_string()).collect()),
        }
    }

    /// The account of the piece `u` that says what `parts` of the project are for.
    fn telling(parts: Value) -> Event {
        let account = json!({"of": "piece", "unit": "u", "not_done": "", "parts": parts});
        carrying("u/implementer#0", "s", account)
    }

    /// An answer about a file and an account of a part each name the correction their writer was shown, or none;
    /// what is no id refuses the account that carries it.
    #[test]
    fn an_entry_names_the_correction_its_writer_was_shown() {
        let file = |named: Value| json!([{"path": "a", "holds": true, "correction": named}]);
        let part = |named: Value| json!([{"of": "system", "account": "w", "correction": named}]);
        let cases = [
            (Value::Null, None),
            (json!("c"), Some("c".to_string())),
            (json!(""), Some(String::new())),
        ];
        for (named, read) in cases {
            let (of_file, of_part) = (answering(file(named.clone())), telling(part(named)));
            for event in [&of_file, &of_part] {
                assert_eq!(refuse_emit(event, None), Ok(()), "{read:?}");
            }
            assert_eq!(answers_of(&of_file)[0].correction, read);
            assert_eq!(parts_of(&of_part)[0].correction, read);
        }
        let why = "`correction`: invalid type: integer `7`, expected a string";
        let refused = [
            (
                answering(file(json!(7))),
                ACCOUNT_REFUSED_FILES,
                ACCOUNT_REFUSED_FILE,
            ),
            (
                telling(part(json!(7))),
                ACCOUNT_REFUSED_PARTS,
                ACCOUNT_REFUSED_PART,
            ),
        ];
        for (event, refusal, entry) in refused {
            let why = fill(entry, &[("at", "0"), ("why", why)]);
            let refusal = fill(refusal, &[("id", "d"), ("why", &why)]);
            assert_eq!(refuse_emit(&event, None), Err(refusal));
        }
    }

    /// WHAT AN ACCOUNT SAYS OF A PART names a group or a concept by one member, or the system, which has
    /// none, and says in words what it is for; with the members and which account existed as rigger recorded
    /// them. Anything else refuses the account that carries it, naming which entry and why, and two of one
    /// part do.
    #[test]
    fn an_account_of_a_part_is_of_a_group_a_concept_or_the_system_and_any_other_is_refused() {
        let group = |more: Value| {
            let mut entry = json!({"of": "group", "member": "a", "account": "in words"});
            let more = more.as_object().unwrap().clone();
            entry.as_object_mut().unwrap().extend(more);
            json!([entry])
        };
        let read = |members: Option<&[&str]>, over: Existed| {
            vec![a_part(PartKind::Group, "a", "in words", members, over)]
        };
        let plain =
            |of: PartKind, member: &str| a_part(of, member, "in words", None, Existed::Untold);
        // (the case, the account's `parts`, what each says)
        let taken = [
            ("none", Value::Null, vec![]),
            ("an empty list", json!([]), vec![]),
            (
                "one of each, and a second concept",
                json!([
                    {"of": "system", "account": "in words"},
                    {"of": "group", "member": "a", "account": "in words"},
                    {"of": "concept", "member": "a", "account": "in words"},
                    {"of": "concept", "member": "b.md#c", "account": "in words", "later": 1},
                ]),
                vec![
                    plain(PartKind::System, ""),
                    plain(PartKind::Group, "a"),
                    plain(PartKind::Concept, "a"),
                    plain(PartKind::Concept, "b.md#c"),
                ],
            ),
            (
                "the system, with a member it does not take",
                json!([{"of": "system", "member": "a", "account": "in words"}]),
                vec![plain(PartKind::System, "")],
            ),
            (
                "with its members, over none",
                group(json!({"members": ["a", "a::b"], "over": "none"})),
                read(Some(&["a", "a::b"]), Existed::None),
            ),
            (
                "whose members could not be read",
                group(json!({"members": "could not be read", "over": "could not be told"})),
                read(None, Existed::Untold),
            ),
            (
                "over one",
                group(json!({"over": {"account": {"run": "r-1", "unit": "v"}}})),
                read(
                    None,
                    Existed::Account {
                        whose: Whose {
                            run: "r-1".to_string(),
                            unit: "v".to_string(),
                        },
                        correction: None,
                    },
                ),
            ),
        ];
        for (case, parts, said) in taken {
            let event = telling(parts);
            assert_eq!(refuse_emit(&event, None), Ok(()), "{case}");
            assert_eq!(parts_of(&event), said, "{case}");
        }

        let entry = |at: usize, why: &str| {
            let slots = [("at", &*at.to_string()), ("why", why)];
            fill(ACCOUNT_REFUSED_PART, &slots)
        };
        let twice =
            |first: Value, second: Value| (json!([first, second]), entry(1, ACCOUNT_REFUSED_TWICE));
        let system = || json!({"of": "system", "account": "in words"});
        let no_member = "it names no `member`";
        let refused = [
            (system(), "it is no list".to_string()),
            (
                json!(["a"]),
                entry(0, "invalid type: string \"a\", expected a map"),
            ),
            (
                json!([{"member": "a", "account": "in words"}]),
                entry(0, "missing field `of`"),
            ),
            (
                json!([system(), {"of": "file", "member": "a", "account": "in words"}]),
                entry(
                    1,
                    "`of`: unknown variant `file`, expected one of `group`, `concept`, `system`",
                ),
            ),
            (
                json!([{"of": "group", "account": "in words"}]),
                entry(0, no_member),
            ),
            (
                json!([{"of": "concept", "member": " ", "account": "in words"}]),
                entry(0, no_member),
            ),
            (
                json!([{"of": "system"}]),
                entry(0, "missing field `account`"),
            ),
            (
                json!([{"of": "system", "account": "\n"}]),
                entry(0, "its `account` is empty"),
            ),
            twice(system(), system()),
            twice(group(json!({}))[0].clone(), group(json!({}))[0].clone()),
        ];
        for (parts, why) in refused {
            let event = telling(parts.clone());
            let refusal = fill(ACCOUNT_REFUSED_PARTS, &[("id", "d"), ("why", &why)]);
            assert_eq!(refuse_emit(&event, None), Err(refusal), "{parts}");
            assert_eq!(parts_of(&event), [], "{parts}");
            assert!(is_an_account(&event), "{parts}");
        }
    }

    /// With each account of a part the members it had and which account existed are recorded, in place of what
    /// its writer said of either, and nothing else of the record is changed; the system has no members to
    /// record; a record that tells of no part is left as it was.
    #[test]
    fn the_members_of_a_part_and_which_account_existed_are_recorded_with_it() {
        let mut event = telling(json!([
            {"of": "group", "member": "a", "account": "x", "members": ["made up"], "over": "none"},
            {"of": "concept", "member": "b", "account": "y", "more": [1]},
            {"of": "system", "account": "z", "members": ["made up"]},
        ]));
        let over = json!({"account": {"run": "r-1", "unit": "c"}});
        let expected = telling(json!([
            {"of": "group", "member": "a", "account": "x", "members": ["a", "a::b"], "over": over},
            {
                "of": "concept", "member": "b", "account": "y", "more": [1],
                "members": "could not be read", "over": "could not be told",
            },
            {"of": "system", "account": "z", "over": "none"},
        ]));
        let existed = Existed::Account {
            whose: Whose {
                run: "r-1".to_string(),
                unit: "c".to_string(),
            },
            correction: None,
        };
        let members = ["a", "a::b"].map(str::to_string).to_vec();
        let told = vec![
            (Some(members), existed),
            (None, Existed::Untold),
            (None, Existed::None),
        ];
        say_of_parts(&mut event, &told);
        let body = |event: &Event| event.decode::<Value>().unwrap();
        assert_eq!(body(&event), body(&expected));
        assert_eq!(event.meta, expected.meta);

        for same in [
            an_account("u/implementer#0", "u", "s", ""),
            ev_value(TYPE_LESSON_LEARNED, json!({"id": "d"})),
        ] {
            let mut event = same.clone();
            say_of_parts(&mut event, &told);
            assert_eq!(event, same);
            assert_eq!(parts_of(&event), []);
        }
    }

    /// A hand-back carries the newest account its own session recorded, a turn that session's seat took
    /// in the piece's meeting (spec 234) among them, and no other session's: not an earlier attempt's, not
    /// an earlier try's of the same attempt, not another piece's.
    #[test]
    fn a_hand_back_carries_the_newest_account_of_its_own_session_alone() {
        let events = [
            an_account("u/implementer#0", "u", "first", ""),
            an_account("u/implementer#0", "u", "again", "the docs"),
            an_account("u/implementer#1~retry4", "u", "a rerun", ""),
            an_account("u-2/implementer#1", "u-2", "another piece", ""),
            an_account("u/implementer#2", "u", "as built", ""),
            an_account("u/implementer#2~turn3", "u", "as mended", ""),
            an_account("u/implementer#3~turn1", "u", "of a later attempt", ""),
            an_account("u/implementer#4", "u", "refused", ""),
            an_account("u/implementer#4~retry4", "u", "as built again", ""),
            an_account("u/implementer#4~turn1", "u", "as mended then", ""),
            carrying("u/implementer#0", "a decision", Value::Null),
        ];
        // (the session, the account it handed back with)
        let cases = [
            ("u/implementer#0", Some(said("u", "again", "the docs"))),
            ("u/implementer#1", None),
            ("u/implementer#1~retry4", Some(said("u", "a rerun", ""))),
            ("u/implementer#1~retry8", None),
            ("u/implementer#2", Some(said("u", "as mended", ""))),
            ("u/implementer#2~turn2", None),
            (
                "u/implementer#4~retry4",
                Some(said("u", "as mended then", "")),
            ),
        ];
        for (spawn, account) in cases {
            assert_eq!(account_of(&events, spawn), account, "{spawn}");
        }
    }

    /// The session that handed back an attempt's work is the last asked to write it there, a rerun after every
    /// one before it, and no turn of a meeting, no resolver of a conflict, no test author and no other piece's
    /// or attempt's writer; the attempt's first where none is on record.
    #[test]
    fn an_attempt_was_handed_back_by_the_last_session_asked_to_write_it() {
        let asked = [
            "u/implementer#0",
            "u/implementer#1",
            "u/implementer#1~retry4",
            "u/implementer#1~retry12",
            "u/implementer#1~retry13",
            "u/implementer#1~turn20",
            "u/sdet-author#1~retry16",
            "u-2/implementer#1~retry16",
        ];
        let events: Vec<Event> = asked.iter().map(|id| requested(id)).collect();
        // (the attempt, the session that handed it back)
        for (attempt, by) in [
            (0, "u/implementer#0"),
            (1, "u/implementer#1~retry12"),
            (2, "u/implementer#2"),
        ] {
            assert_eq!(handed_back_by(&events, "u", attempt), by);
        }
    }

    /// A piece's account is its newest, whichever session recorded it, and where lanes raced for it
    /// the winner's from the record that names it on, though another's is newer, until a later attempt
    /// tells its own; a winner that recorded none leaves the piece none. A run tells every piece's, in
    /// the order last told.
    #[test]
    fn a_piece_reads_its_newest_account_or_the_lane_that_won() {
        let mine = |spawn: &str, words: &str| an_account(spawn, "u", words, "");
        let other = || an_account("u-2/implementer#0", "u-2", "other", "a part");
        let others = || said("u-2", "other", "a part");
        let of_u = |words: &str| said("u", words, "");
        // (the case, the run's records after its start, every piece's account)
        let cases = [
            ("none yet", vec![], vec![]),
            (
                "one each",
                vec![mine("u/implementer#0", "one"), other()],
                vec![of_u("one"), others()],
            ),
            (
                "a later attempt's",
                vec![
                    mine("u/implementer#0", "one"),
                    other(),
                    mine("u/implementer#1", "two"),
                ],
                vec![others(), of_u("two")],
            ),
            (
                "the lane that won",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    other(),
                    won_by("u", "u/implementer#0"),
                ],
                vec![others(), of_u("lane 0")],
            ),
            (
                "the lane that won, landed by a record that names none",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    won_by("u", "u/implementer#0"),
                    landed("u"),
                ],
                vec![of_u("lane 0")],
            ),
            (
                "a later attempt's, after a lane won",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    won_by("u", "u/implementer#0"),
                    mine("u/implementer#2", "two"),
                    landed("u"),
                ],
                vec![of_u("two")],
            ),
            (
                "a winner that recorded none",
                vec![
                    mine("u/implementer#1", "lane 1"),
                    other(),
                    won_by("u", "u/implementer#0"),
                ],
                vec![others()],
            ),
        ];
        for (case, records, told) in cases {
            for unit in ["u", "u-2", "u-3"] {
                let its = told.iter().find(|of| of.unit == unit).cloned();
                assert_eq!(of_piece(&records, unit), its, "{case}: {unit}");
            }
            let start = RunStarted::default().to_event().unwrap();
            let run: Vec<Event> = [start].into_iter().chain(records).collect();
            assert_eq!(pieces(&run), Some(told), "{case}");
        }
    }

    /// A run whose start says nothing of accounts is from before this work, and stays so whatever a
    /// resume records; one this build starts is not, and neither are records no start opens.
    #[test]
    fn a_run_whose_start_says_nothing_of_accounts_is_from_before() {
        let account = || an_account("u/implementer#0", "u", "s", "");
        let new = RunStarted::default().to_event().unwrap();
        let old = ev_value(TYPE_RUN_STARTED, json!({"run": "r"}));
        // (the case, the run's records, whether it is from before, what its pieces read)
        let cases = [
            ("no records", vec![], false, Some(vec![])),
            (
                "no start",
                vec![account()],
                false,
                Some(vec![said("u", "s", "")]),
            ),
            (
                "a start of this build",
                vec![new, account()],
                false,
                Some(vec![said("u", "s", "")]),
            ),
            (
                "a start from before, resumed since",
                vec![old, account()],
                true,
                None,
            ),
        ];
        for (case, run, before, told) in cases {
            assert_eq!(is_from_before(&run), before, "{case}");
            assert_eq!(pieces(&run), told, "{case}");
        }
    }

    /// The panel of `judge`, or, routed light, of `clerk`.
    fn judged() -> Value {
        let light = json!({"adjudicator": "clerk"});
        json!({"adjudicator": "judge", "tiers": {"threshold": 1, "light": light}})
    }

    /// The record of a workflow of the template `implement`, whose pieces [`judged`] reviews, and the
    /// stages `more`, each its name and what it declares.
    fn building(more: &[(&str, Value)]) -> String {
        let template = json!({"agent": "worker", "strategy": "fan-out", "review": judged()});
        let recorded = |(name, stage): &(&str, Value)| RecordedStage {
            name: name.to_string(),
            stage: serde_json::from_value(stage.clone()).expect(name),
            test_author: String::new(),
        };
        let stages = [&[("implement", template)], more].concat();
        let stages: Vec<RecordedStage> = stages.iter().map(recorded).collect();
        json!(stages).to_string()
    }

    /// The stage `audit`, which reviews what was built and writes nothing, so is no check-in though it
    /// needs what one does.
    fn an_audit() -> (&'static str, Value) {
        ("audit", json!({"agents": ["lens"], "needs": ["implement"]}))
    }

    /// The check-in `checkin`, which `review` reviews.
    fn a_check_in(review: Value) -> (&'static str, Value) {
        let stage = json!({"agent": "worker", "needs": ["implement"], "review": review});
        ("checkin", stage)
    }

    /// [`building`] with an audit and a check-in that `inspector` judges.
    fn checking_in() -> String {
        building(&[a_check_in(json!({"adjudicator": "inspector"})), an_audit()])
    }

    /// The start of the run `r`, driven by `workflow`, none where it is empty.
    fn started(workflow: &str) -> Event {
        let start = RunStarted {
            run: "r".to_string(),
            workflow: workflow.to_string(),
            ..Default::default()
        };
        start.to_event().unwrap()
    }

    /// The `account` of the closing account of `run` whose words are `words`, each key's its own.
    fn of_the_run(run: &str, words: &str) -> Value {
        let said = |key: &str| format!("{words} {key}");
        json!({"of": "run", "run": run, "planned": said("planned"),
               "delivered": said("delivered"), "changed": said("changed")})
    }

    /// The closing account of `r` whose words are `words`, recorded by the session `spawn`.
    fn closes(spawn: &str, words: &str) -> Event {
        carrying(spawn, words, of_the_run("r", words))
    }

    /// What [`closes`] reads as.
    fn closed(words: &str) -> RunAccount {
        RunAccount {
            run: "r".to_string(),
            summary: words.to_string(),
            planned: format!("{words} planned"),
            delivered: format!("{words} delivered"),
            changed: format!("{words} changed"),
            files: Vec::new(),
            parts: Vec::new(),
        }
    }

    /// A closing account names the run it closes and says what was planned, delivered and changed, each
    /// in words, and is recorded by the writer of that run's check-in; anything else is refused saying
    /// why, and closes the run to no reader. Where the run's workflow is not on record, any writer's
    /// stands.
    #[test]
    fn a_closing_account_is_a_well_shaped_record_of_its_runs_own_check_in() {
        let shape = |why: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is not a run's closing \
                 account, an object whose of is \"run\", whose run is the run's id and whose \
                 planned, delivered and changed each say in words what the run set out to do, what of \
                 it is done and what was changed or dropped, or that nothing was: {why}"
            ))
        };
        let closer = |run: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is of the run \"{run}\", and a \
                 run's closing account is recorded within that run by the session that writes its \
                 check-in alone"
            ))
        };
        let empty =
            "refusing to emit DecisionMade \"d\": it carries an `account` and its summary is \
                     empty, and the summary is the account: what the change does and why, in plain \
                     words";
        let with = |key: &str, value: Option<Value>| {
            let mut account = of_the_run("r", "All");
            let keys = account.as_object_mut().unwrap();
            match value {
                Some(value) => keys.insert(key.to_string(), value),
                None => keys.remove(key),
            };
            carrying("checkin/implementer#0", "All", account)
        };
        let recorded = checking_in();
        let mine = || closes("checkin/implementer#0", "All");
        let unstamped = json!({"id": "d", "summary": "All", "account": of_the_run("r", "All")});
        // (the case, the run's workflow, the record, what the emit guard says)
        let cases = [
            ("the check-in's", &recorded, mine(), Ok(())),
            (
                "a later try's",
                &recorded,
                closes("checkin/implementer#1~retry4", "All"),
                Ok(()),
            ),
            (
                "any writer's, the workflow not on record",
                &String::new(),
                closes("u/implementer#0", "All"),
                Ok(()),
            ),
            (
                "no run",
                &recorded,
                with("run", None),
                shape("missing field `run`"),
            ),
            (
                "nothing planned",
                &recorded,
                with("planned", None),
                shape("missing field `planned`"),
            ),
            (
                "nothing delivered",
                &recorded,
                with("delivered", None),
                shape("missing field `delivered`"),
            ),
            (
                "nothing of what changed",
                &recorded,
                with("changed", None),
                shape("missing field `changed`"),
            ),
            (
                "a blank plan",
                &recorded,
                with("planned", Some(json!(""))),
                shape("`planned` is empty"),
            ),
            (
                "a blank delivery",
                &recorded,
                with("delivered", Some(json!(" "))),
                shape("`delivered` is empty"),
            ),
            (
                "a blank change",
                &recorded,
                with("changed", Some(json!("\n"))),
                shape("`changed` is empty"),
            ),
            (
                "a change that is no words",
                &recorded,
                with("changed", Some(json!([]))),
                shape("`changed`: invalid type: sequence, expected a string"),
            ),
            (
                "a blank summary",
                &recorded,
                carrying("checkin/implementer#0", " ", of_the_run("r", "All")),
                Err(empty.to_string()),
            ),
            (
                "of another run",
                &recorded,
                with("run", Some(json!("r-2"))),
                closer("r-2"),
            ),
            (
                "by a piece's writer",
                &recorded,
                closes("u/implementer#0", "All"),
                closer("r"),
            ),
            (
                "by a review of what was built",
                &recorded,
                closes("audit/implementer#0", "All"),
                closer("r"),
            ),
            (
                "by the check-in's adjudicator",
                &recorded,
                closes("checkin/adjudicator#0", "All"),
                closer("r"),
            ),
            (
                "by the check-in's test author",
                &recorded,
                closes("checkin/sdet-author#0", "All"),
                closer("r"),
            ),
            (
                "made at a terminal",
                &recorded,
                ev_value(TYPE_DECISION_MADE, unstamped),
                closer("r"),
            ),
        ];
        for (case, workflow, event, guarded) in cases {
            let run = [started(workflow), event.clone()];
            let taken = guarded.is_ok().then(|| closed("All"));
            assert_eq!(refuse_emit(&event, Some(&run[..1])), guarded, "{case}");
            assert_eq!(of_run(&run), taken, "{case}");
            assert_eq!(account_of(&run, "checkin/implementer#0"), None, "{case}");
        }
        assert!(is_an_account(&mine()), "it rules nothing");
        assert_eq!(refuse_emit(&mine(), None), closer("r"), "of no run");
    }

    /// A check-in's hand-back carries the newest closing account its own session recorded and no other
    /// session's, and the run's is the newest any did, or that of the lane that won a race for it. A
    /// piece's account beside it is neither.
    #[test]
    fn a_check_in_hands_back_its_own_sessions_closing_account_alone() {
        let run = [
            started(&checking_in()),
            an_account("u/implementer#0", "u", "a piece", ""),
            closes("checkin/implementer#0", "first"),
            closes("checkin/implementer#0", "again"),
            closes("checkin/implementer#1", "lane 1"),
        ];
        let cases = [
            ("checkin/implementer#0", Some(closed("again"))),
            ("checkin/implementer#1", Some(closed("lane 1"))),
            ("checkin/implementer#1~retry4", None),
            ("u/implementer#0", None),
        ];
        for (spawn, account) in cases {
            assert_eq!(closing_of(&run, spawn), account, "{spawn}");
        }
        assert_eq!(of_run(&run[..2]), None);
        assert_eq!(of_run(&run), Some(closed("lane 1")));
        let won = [&run[..], &[won_by("checkin", "checkin/implementer#0")]].concat();
        assert_eq!(of_run(&won), Some(closed("again")));
    }

    /// The plan `DagRecorded` holds of `units`, those `planning` its own steps, each unit of `needs`
    /// needing each one beside it.
    fn dag(units: &[&str], planning: &[&str], needs: &[(&str, &str)]) -> Event {
        let mut each: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (of, on) in needs {
            each.entry(of).or_default().push(on);
        }
        let needs = each;
        let body = json!({"units": units, "planning": planning, "needs": needs});
        ev_value(TYPE_DAG_RECORDED, body)
    }

    /// The failure of an attempt at `unit` charged to `cause`.
    fn failed(unit: &str, cause: &str) -> Event {
        let body = json!({"id": unit, "attempts": 1, "max_retries": 2, "cause": cause});
        ev_value(TYPE_UNIT_FAILED, body)
    }

    /// `unit` handed back.
    fn escalated(unit: &str) -> Event {
        ev_value(TYPE_UNIT_ESCALATED, json!({"id": unit}))
    }

    /// The answer of the spawn `id`.
    fn answered(id: &str) -> Event {
        SpawnResult::ok(id, "done").to_event().unwrap()
    }

    /// WHO CHECKED IT is the adjudicator whose verdict ended the review of the hand-back the account was
    /// made for, by its agent on the panel that review was routed to: checked by the one that approved
    /// it, refused by the one that sent it back, and by nobody where no verdict was given on it.
    #[test]
    fn a_closing_account_names_who_checked_or_refused_it_or_that_nobody_did() {
        let mine = |n: u32| closes(&format!("checkin/implementer#{n}"), "All");
        let judge = |n: u32| answered(&format!("checkin/adjudicator#{n}"));
        let ruling = |n: u32| {
            let ruled = SpawnResult::ok(format!("checkin/adjudicator#{n}"), "no");
            ruled.to_event().unwrap()
        };
        let rejected = || failed("checkin", CAUSE_REJECT);
        let approved = || status("checkin", "reviewed");
        let by = |agent: &str| Checked::By(agent.to_string());
        let refused = |agent: &str| Checked::RefusedBy(agent.to_string());
        // (the case, the run's records after its start, who checked the newest closing account)
        let cases = [
            ("not reviewed yet", vec![mine(0)], Checked::Nobody),
            (
                "under review",
                vec![mine(0), requested("checkin/adjudicator#0")],
                Checked::Nobody,
            ),
            (
                "approved",
                vec![mine(0), judge(0), approved()],
                by("inspector"),
            ),
            (
                "approved, its last checks failed since",
                vec![mine(0), judge(0), approved(), failed("checkin", "gate:ok")],
                by("inspector"),
            ),
            (
                "a panel that gives no verdict",
                vec![mine(0), landed("checkin")],
                Checked::Nobody,
            ),
            (
                "sent back",
                vec![mine(0), judge(0), rejected()],
                refused("inspector"),
            ),
            (
                "sent back, its adjudicator's request gone to the archive and its ruling kept",
                vec![mine(0), ruling(0), rejected()],
                refused("inspector"),
            ),
            (
                "sent back in another lane, by the ruling kept",
                vec![mine(1), ruling(0), rejected()],
                Checked::Nobody,
            ),
            (
                "sent back and handed back to the operator",
                vec![mine(0), judge(0), rejected(), escalated("checkin")],
                refused("inspector"),
            ),
            (
                "sent back, and told again",
                vec![mine(0), judge(0), rejected(), mine(1)],
                Checked::Nobody,
            ),
            (
                "sent back, told again and approved",
                vec![mine(0), judge(0), rejected(), mine(1), judge(1), approved()],
                by("inspector"),
            ),
            (
                "failed its checks before any review",
                vec![mine(0), failed("checkin", "gate:ok"), approved()],
                Checked::Nobody,
            ),
            (
                "a record of its writer's refused, no adjudicator asked",
                vec![mine(0), rejected()],
                Checked::Nobody,
            ),
            (
                "sent back in another lane",
                vec![mine(1), judge(0), rejected()],
                Checked::Nobody,
            ),
            (
                "another unit's verdict",
                vec![mine(0), status("u", "reviewed"), failed("u", CAUSE_REJECT)],
                Checked::Nobody,
            ),
            (
                "approved before it was told",
                vec![approved(), mine(0)],
                Checked::Nobody,
            ),
        ];
        for (case, records, checked) in cases {
            let run = [vec![started(&checking_in())], records].concat();
            let written = Closing::Written(closed("All"), checked);
            assert_eq!(closing(&run), written, "{case}");
        }
        // A MEETING THAT SETTLED (spec 234) had no adjudicator: its reviewers checked what it approved.
        let settled = |evidence: Value| {
            let body = json!({"id": "checkin", "status": "reviewed", "evidence": evidence});
            let run = [
                started(&checking_in()),
                mine(0),
                ev_value(TYPE_UNIT_STATUS, body),
            ];
            closing(&run)
        };
        for (evidence, who) in [
            (
                json!({"review": "r", "settled": "lens, breaker"}),
                "lens, breaker",
            ),
            (json!({"review": "r"}), "inspector"),
        ] {
            let written = Closing::Written(closed("All"), by(who));
            assert_eq!(settled(evidence.clone()), written, "{evidence}");
        }
        // (the case, the workflow, the tier its review was routed to, the agent that checked it)
        let tiered = || building(&[a_check_in(judged())]);
        let named = [
            ("the whole panel", tiered(), "full", "judge"),
            ("the light panel", tiered(), "light", "clerk"),
            (
                "a workflow not on record",
                String::new(),
                "full",
                "adjudicator",
            ),
        ];
        for (case, workflow, tier, agent) in named {
            let routed = json!({"id": "checkin", "status": STATUS_REVIEW_TIER,
                                "evidence": {"review-tier": tier}});
            let routed = ev_value(TYPE_UNIT_STATUS, routed);
            let run = [started(&workflow), mine(0), routed, approved()];
            let written = Closing::Written(closed("All"), by(agent));
            assert_eq!(closing(&run), written, "{case}");
        }
    }

    /// NO CLOSING ACCOUNT WAS WRITTEN is said of a run that ended without one, all of it landed or
    /// nothing left that can go on, and of none still at work or held. Where no check-in is declared, the
    /// reviewed account of the run's one piece serves, its own steps and a review of what was built being
    /// no pieces; any other run without one reads as unwritten. A run from before accounts reads as not
    /// recorded, whatever it holds.
    #[test]
    fn a_run_that_ended_without_a_closing_account_says_so_unless_its_one_piece_serves() {
        let piece = |unit: &str| an_account(&format!("{unit}/implementer#0"), unit, "One", "");
        let one_piece = || Closing::OnePiece(said("u", "One", ""), "judge".to_string());
        let reviewed = |unit: &str| vec![piece(unit), status(unit, "reviewed"), landed(unit)];
        let (alone, closes_in) = (building(&[]), checking_in());
        let audited = building(&[an_audit()]);
        let planned = |units: &[&str]| dag(units, &["plan"], &[]);
        let held = || ev_value(TYPE_RUN_HELD, json!({"by": "conductor", "reason": "asks"}));
        let resumed = |unit: &str| {
            let grant = json!({"unit": unit, "attempts_granted": 1});
            ev_value(TYPE_UNIT_RESUMED, grant)
        };
        // A stage that only reviews records neither `verified` nor `reviewed` where it does not merge.
        let audit_started = || ev_value(TYPE_UNIT_STARTED, json!({"id": "audit"}));
        let audit_left = |attempt: u32| ended("audit", attempt);
        let audit_ends = || {
            let asked = requested("audit/lens:lens#0");
            vec![audit_started(), asked, audit_left(0)]
        };
        let audit_fails = |attempt: u32| {
            let body = json!({"id": "audit", "attempts": attempt + 1, "attempt": attempt, "cause": "reject"});
            vec![audit_started(), ev_value(TYPE_UNIT_FAILED, body)]
        };
        let chain = || {
            let needs = [("checkin", "u"), ("last", "checkin")];
            dag(&["u", "checkin", "last"], &[], &needs)
        };
        // (the case, the run's workflow, its records after its start, its closing account)
        let cases = [
            ("nothing started", &closes_in, vec![], Closing::NotYet),
            (
                "a piece at work",
                &closes_in,
                vec![landed("u"), ev_value(TYPE_UNIT_STARTED, json!({"id": "v"}))],
                Closing::NotYet,
            ),
            (
                "its check-in still to come",
                &closes_in,
                vec![chain(), landed("u")],
                Closing::NotYet,
            ),
            (
                "all landed, its check-in with none",
                &closes_in,
                vec![landed("u"), landed("checkin")],
                Closing::NotWritten,
            ),
            (
                "a piece handed back, which the rest needs",
                &closes_in,
                vec![chain(), escalated("u")],
                Closing::NotWritten,
            ),
            (
                "a piece handed back beside one at work",
                &closes_in,
                vec![escalated("u"), status("v", "green")],
                Closing::NotYet,
            ),
            (
                "a piece handed back for a question, the run held",
                &closes_in,
                vec![chain(), escalated("u"), held()],
                Closing::NotYet,
            ),
            (
                "a piece handed back and resumed",
                &closes_in,
                vec![chain(), escalated("u"), resumed("u")],
                Closing::NotYet,
            ),
            ("one reviewed piece", &alone, reviewed("u"), one_piece()),
            (
                "one reviewed piece beside a planning step and a review of it",
                &audited,
                [
                    vec![planned(&["plan", "u", "audit"]), landed("plan")],
                    reviewed("u"),
                    vec![landed("audit")],
                ]
                .concat(),
                one_piece(),
            ),
            (
                "one reviewed piece that never merges",
                &alone,
                vec![
                    piece("u"),
                    status("u", "reviewed"),
                    status("u", "ended-unmerged"),
                ],
                one_piece(),
            ),
            (
                "one piece that never merges, set going again",
                &alone,
                vec![
                    piece("u"),
                    status("u", "ended-unmerged"),
                    requested("u/implementer#1"),
                    status("u", "green"),
                ],
                Closing::NotYet,
            ),
            (
                "two landed pieces beside a review of them that never merges",
                &audited,
                [reviewed("u"), reviewed("v"), audit_ends()].concat(),
                Closing::NotWritten,
            ),
            (
                "one reviewed piece beside a review of it that never merges",
                &audited,
                [reviewed("u"), audit_ends()].concat(),
                one_piece(),
            ),
            (
                "one reviewed piece beside a review of it that approved at its second try",
                &audited,
                [reviewed("u"), audit_fails(0), vec![audit_left(1)]].concat(),
                one_piece(),
            ),
            (
                "one reviewed piece beside a review of it whose next try waits for the next start",
                &audited,
                [reviewed("u"), audit_fails(1), vec![audit_left(1)]].concat(),
                Closing::NotYet,
            ),
            (
                "one reviewed piece beside a review of it set going again",
                &audited,
                [
                    reviewed("u"),
                    audit_ends(),
                    vec![requested("audit/lens:lens#1")],
                ]
                .concat(),
                Closing::NotYet,
            ),
            (
                "one reviewed piece beside a review of it given another try for its answers",
                &audited,
                [
                    reviewed("u"),
                    audit_ends(),
                    vec![status("audit", "answered")],
                ]
                .concat(),
                Closing::NotYet,
            ),
            (
                "one reviewed piece beside a review of it handed back since and resumed",
                &audited,
                [
                    reviewed("u"),
                    audit_ends(),
                    vec![escalated("audit"), resumed("audit")],
                ]
                .concat(),
                Closing::NotYet,
            ),
            (
                "one reviewed piece beside a review of it that never merges, the run held",
                &audited,
                [reviewed("u"), audit_ends(), vec![held()]].concat(),
                Closing::NotYet,
            ),
            (
                "one reviewed piece still to land",
                &alone,
                vec![piece("u"), status("u", "reviewed")],
                Closing::NotYet,
            ),
            (
                "one piece nobody reviewed",
                &alone,
                vec![piece("u"), landed("u")],
                Closing::NotWritten,
            ),
            (
                "one piece with no account",
                &alone,
                vec![status("u", "reviewed"), landed("u")],
                Closing::NotWritten,
            ),
            (
                "two reviewed pieces",
                &alone,
                [reviewed("u"), reviewed("v")].concat(),
                Closing::NotWritten,
            ),
            (
                "one reviewed piece, a check-in declared",
                &closes_in,
                reviewed("u"),
                Closing::NotWritten,
            ),
            (
                "one reviewed piece, the workflow not on record",
                &String::new(),
                reviewed("u"),
                Closing::NotWritten,
            ),
        ];
        for (case, workflow, records, told) in cases {
            let run = [vec![started(workflow)], records].concat();
            assert_eq!(closing(&run), told, "{case}");
        }
        let old = ev_value(TYPE_RUN_STARTED, json!({"run": "r"}));
        let run = [old, closes("checkin/implementer#0", "All"), landed("u")];
        assert_eq!(closing(&run), Closing::NotRecorded);
    }

    /// The workflow that says whose the closing account is, is the one in force: a landing of the run's
    /// own that gave it a check-in is read.
    #[test]
    fn a_check_in_the_run_was_given_on_the_way_closes_it() {
        let pin = crate::run::carrying_workflow(
            ev_value(TYPE_DECISION_MADE, json!({"id": "pin"})).with_meta(META_DEFINITION, "h2"),
            &checking_in(),
        );
        let mine = closes("checkin/implementer#0", "All");
        let before = [started(&building(&[])), mine.clone()];
        assert_eq!(of_run(&before), None);
        let since = [started(&building(&[])), pin, mine];
        assert_eq!(of_run(&since), Some(closed("All")));
    }

    /// The plan is each piece, with what it serves, whether it landed and its account; the run's own
    /// steps, a review of what was built and the check-in are none.
    #[test]
    fn the_plan_lists_the_pieces_with_their_accounts() {
        let started_for = |unit: &str, serves: &str| {
            ev_value(
                TYPE_UNIT_STARTED,
                json!({"id": unit, "spec_criterion": serves}),
            )
        };
        let run = [
            started(&checking_in()),
            dag(&["plan", "b", "a", "c", "audit", "checkin"], &["plan"], &[]),
            started_for("a", "the first"),
            an_account("a/implementer#0", "a", "It reads.", "The docs."),
            landed("a"),
            started_for("b", "the second"),
        ];
        let piece = |unit: &str, serves: &str, account: Option<PieceAccount>| Planned {
            unit: unit.to_string(),
            serves: serves.to_string(),
            landed: account.is_some(),
            account,
        };
        let expected = [
            piece("a", "the first", Some(said("a", "It reads.", "The docs."))),
            piece("b", "the second", None),
            piece("c", "", None),
        ];
        assert_eq!(plan(&run), expected);
    }

    /// EVERY PIECE IS SETTLED once each the run owes or started has landed, has ended unmerged and is
    /// not handed back, or never started and waits behind one that ended unmerged. One at work, sent
    /// back, handed back or resumed is not, nor one still to start with all it needs landed, and none
    /// beside it makes the run settled.
    #[test]
    fn a_run_is_settled_once_each_piece_landed_ended_unmerged_or_waits_behind_one_that_did() {
        let begun = |unit: &str| ev_value(TYPE_UNIT_STARTED, json!({"id": unit}));
        let resumed = json!({"unit": "a", "attempts_granted": 1});
        let resumed = ev_value(TYPE_UNIT_RESUMED, resumed);
        let sent_back = json!({"id": "a", "attempts": 1, "attempt": 0, "cause": "gate:ok"});
        let sent_back = ev_value(TYPE_UNIT_FAILED, sent_back);
        let answered = json!({"id": "a", "status": "answered", "attempt": 1});
        let answered = ev_value(TYPE_UNIT_STATUS, answered);
        let two = |needs: &[(&str, &str)]| dag(&["a", "b"], &[], needs);
        let behind = || two(&[("b", "a")]);
        let chain = || dag(&["a", "b", "c"], &[], &[("b", "a"), ("c", "b")]);
        let both = || dag(&["a", "b", "c"], &[], &[("c", "a"), ("c", "b")]);
        // (the case, the run's records, whether every piece is settled)
        let cases = [
            ("all landed", vec![two(&[]), landed("a"), landed("b")], true),
            (
                "one landed, one still to start",
                vec![two(&[]), landed("a")],
                false,
            ),
            (
                "one still to start, what it needs landed",
                vec![behind(), landed("a")],
                false,
            ),
            (
                "one at work",
                vec![two(&[]), landed("a"), begun("b")],
                false,
            ),
            (
                "one at work the plan no longer names",
                vec![dag(&["a"], &[], &[]), landed("a"), begun("b")],
                false,
            ),
            (
                "one ended unmerged",
                vec![two(&[]), begun("a"), ended("a", 0), landed("b")],
                true,
            ),
            (
                "one ended unmerged, an agent at work on it since",
                vec![
                    two(&[]),
                    ended("a", 0),
                    requested("a/implementer#1"),
                    landed("b"),
                ],
                false,
            ),
            (
                "one ended unmerged, set going by an answer",
                vec![two(&[]), ended("a", 0), answered, landed("b")],
                false,
            ),
            (
                "one sent back, its next attempt waiting for the next start",
                vec![two(&[]), sent_back, ended("a", 0), landed("b")],
                false,
            ),
            (
                "one handed back",
                vec![two(&[]), escalated("a"), landed("b")],
                false,
            ),
            (
                "one handed back once it had ended unmerged",
                vec![two(&[]), ended("a", 0), escalated("a"), landed("b")],
                false,
            ),
            (
                "one handed back and resumed",
                vec![two(&[]), escalated("a"), resumed, landed("b")],
                false,
            ),
            (
                "one behind one that ended unmerged",
                vec![behind(), ended("a", 0)],
                true,
            ),
            (
                "one behind one that waits behind one that ended unmerged",
                vec![chain(), ended("a", 0)],
                true,
            ),
            (
                "one behind one that landed and one that ended unmerged",
                vec![both(), landed("a"), ended("b", 0)],
                true,
            ),
            (
                "one behind one handed back",
                vec![behind(), escalated("a")],
                false,
            ),
            (
                "one behind one handed back and one that ended unmerged",
                vec![both(), escalated("a"), ended("b", 0)],
                false,
            ),
            (
                "one behind one at work and one that ended unmerged",
                vec![both(), begun("a"), ended("b", 0)],
                false,
            ),
        ];
        for (case, run, settled) in cases {
            assert_eq!(is_settled(&run), settled, "{case}");
        }
    }

    /// WHAT A UNIT LAST HANDED BACK is the newest account the writer of the attempt of its last `green`
    /// told, that of the lane that won, and what its builder told again in its meeting; with who reviewed
    /// it, or why nobody did: the workflow declares no review, or the run ended before it.
    #[test]
    fn a_unit_reads_by_its_last_hand_back_and_who_reviewed_that() {
        let tells = |spawn: &str| {
            let files = json!([{"path": spawn, "holds": true}]);
            let unit = unit_of(spawn).unwrap();
            let mut account = json!({"of": "piece", "unit": unit, "not_done": "", "files": files});
            account["parts"] = json!([{"of": "group", "member": "a::b", "account": "It bills."}]);
            carrying(spawn, "s", account)
        };
        let closes = || {
            let mut account = of_the_run("r", "All");
            account["files"] = json!([{"path": "checkin/implementer#0", "holds": true}]);
            carrying("checkin/implementer#0", "s", account)
        };
        let taken = |unit: &str, attempt: u32| {
            let key = format!("{unit}/green#{attempt}");
            status(unit, "green").with_meta(META_REPLAY_KEY, key)
        };
        let first = || {
            vec![
                dag(&["a", "b"], &[], &[]),
                tells("a/implementer#0"),
                taken("a", 0),
            ]
        };
        let then = |more: Vec<Event>| [first(), more].concat();
        let judge = || answered("a/adjudicator#0");
        let by = |who: &str| Review::By(who.to_string());
        let refused = |who: &str| Review::RefusedBy(who.to_string());
        let told = |by: &'static str, review: Review| vec![(by, review)];
        let routed =
            json!({"id": "a", "status": STATUS_REVIEW_TIER, "evidence": {"review-tier": "light"}});
        let routed = ev_value(TYPE_UNIT_STATUS, routed);
        let again = vec![
            failed("a", CAUSE_REJECT),
            tells("a/implementer#1"),
            taken("a", 1),
        ];
        let whole = checking_in();
        let unreviewed = building(&[("a", json!({"agent": "worker"}))]);
        let no_verdict = building(&[(
            "a",
            json!({"agent": "worker", "review": {"lenses": ["lens", "other"], "adversary": "foe"}}),
        )]);
        // (the case, the workflow, the run's records after its start, whether another of its clone followed
        // it, the session each account is of and its review)
        let cases = [
            (
                "told and not handed back",
                &whole,
                vec![tells("a/implementer#0")],
                true,
                vec![],
            ),
            (
                "handed back with none",
                &whole,
                vec![taken("a", 0)],
                true,
                vec![],
            ),
            (
                "handed back",
                &whole,
                first(),
                false,
                told("a/implementer#0", Review::ToCome),
            ),
            (
                "another run followed",
                &whole,
                first(),
                true,
                told("a/implementer#0", Review::RunEnded),
            ),
            (
                "its checks failed, and the run goes on",
                &whole,
                then(vec![failed("a", "gate:ok"), escalated("a")]),
                false,
                told("a/implementer#0", Review::ToCome),
            ),
            (
                "its checks failed, and nothing else of the run is to come",
                &whole,
                then(vec![failed("a", "gate:ok"), escalated("a"), landed("b")]),
                false,
                told("a/implementer#0", Review::RunEnded),
            ),
            (
                "approved",
                &whole,
                then(vec![judge(), status("a", "reviewed")]),
                true,
                told("a/implementer#0", by("judge")),
            ),
            (
                "approved by a light panel",
                &whole,
                then(vec![routed, judge(), status("a", "reviewed")]),
                true,
                told("a/implementer#0", by("clerk")),
            ),
            (
                "sent back",
                &whole,
                then(vec![judge(), failed("a", CAUSE_REJECT)]),
                true,
                told("a/implementer#0", refused("judge")),
            ),
            (
                "sent back, and told again by a writer at work",
                &whole,
                then(vec![
                    judge(),
                    failed("a", CAUSE_REJECT),
                    tells("a/implementer#1"),
                ]),
                false,
                told("a/implementer#0", refused("judge")),
            ),
            (
                "attempted again",
                &whole,
                then(again),
                false,
                told("a/implementer#1", Review::ToCome),
            ),
            (
                "attempted again, and handed back with none",
                &whole,
                then(vec![failed("a", CAUSE_REJECT), taken("a", 1)]),
                false,
                vec![],
            ),
            (
                "told again in the meeting",
                &whole,
                then(vec![
                    tells("a/implementer#0~turn2"),
                    status("a", "reviewed"),
                ]),
                false,
                told("a/implementer#0~turn2", by("judge")),
            ),
            (
                "handed back by a session after one that died",
                &whole,
                vec![
                    tells("a/implementer#0"),
                    tells("a/implementer#0~retry4"),
                    taken("a", 0),
                ],
                false,
                told("a/implementer#0~retry4", Review::ToCome),
            ),
            (
                "raced for, the lane told last having lost",
                &whole,
                vec![
                    tells("a/implementer#0"),
                    tells("a/implementer#1"),
                    taken("a", 0).with_meta(META_SPEC_WINNER, "a/implementer#0"),
                    status("a", "reviewed"),
                ],
                false,
                told("a/implementer#0", by("judge")),
            ),
            (
                "a check-in",
                &whole,
                vec![closes(), taken("checkin", 0), status("checkin", "reviewed")],
                false,
                told("checkin/implementer#0", by("inspector")),
            ),
            (
                "a workflow that declares no review",
                &unreviewed,
                then(vec![landed("a")]),
                true,
                told("a/implementer#0", Review::Undeclared),
            ),
            (
                "a panel that renders no verdict, its review still to come",
                &no_verdict,
                first(),
                false,
                told("a/implementer#0", Review::ToCome),
            ),
            (
                "a panel that renders no verdict, past its review",
                &no_verdict,
                then(vec![landed("a")]),
                false,
                told("a/implementer#0", by("lens, other, foe")),
            ),
        ];
        for (case, workflow, records, is_over, expected) in cases {
            let run = [vec![started(workflow)], records].concat();
            let read = handed_back(&run, is_over);
            let read: Vec<_> = read.iter().map(|of| (&*of.by, of.review.clone())).collect();
            assert_eq!(read, expected, "{case}");
        }

        let dated = |mut event: Event, secs: u64| {
            event.recorded_at = at(secs);
            event
        };
        let run = [
            started(&whole),
            dated(tells("a/implementer#0"), 7),
            dated(taken("a", 0), 9),
        ];
        let expected = HandedBack {
            unit: "a".to_string(),
            by: "a/implementer#0".to_string(),
            at: at(7),
            answers: vec![Answer {
                path: "a/implementer#0".to_string(),
                says: Says::Holds,
                over: Existed::Untold,
                correction: None,
            }],
            parts: vec![a_part(
                PartKind::Group,
                "a::b",
                "It bills.",
                None,
                Existed::Untold,
            )],
            review: Review::ToCome,
        };
        assert_eq!(handed_back(&run, false), [expected]);
    }
}
