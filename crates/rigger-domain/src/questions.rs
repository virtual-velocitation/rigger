//! A question about a spec (spec 201): a `DecisionMade` carrying `question {spec, quote, choices,
//! recommends}`, raised by an agent of a run or at the terminal, and an answer to one: a
//! `DecisionMade` carrying `answer {question, says}`, `answer {question, unknown: true}` for an
//! "I don't know", or `answer {question, for_the_owner}` to hand it to the owner with the reason (spec
//! 241), recorded at the terminal alone. A question decides nothing, and an answer that says something
//! settles the one question it names. An answer is the owner's own where it is a line he typed, passed on as
//! his word, or is given under his name ([`Answer::his`]), and any other is the orchestrator's. An open
//! question is the owner's to answer or the orchestrator's
//! ([`Asked::the_owners_since`]), and one raised at a terminal is marked as the owner's as it is
//! recorded ([`raised_to_the_owner`]). His answer stands over any other's, whichever came first, and
//! another's is refused while it does. A question can claim to hold a piece (spec 202): `claim
//! {ground, ...}` beside `question`, or `claim {question, ground, ...}` on a later record of its own
//! id for one already asked. This module declares each record's shape once ([`Question`],
//! [`Answer`] and a claim's [`Ground`], each read by one parse), the tests that mark an event a
//! question ([`is_question`]) or any of the three ([`concerns_a_question`]), the emit guard's
//! question step ([`refuse_emit`]), whose refusals are the domain registry's
//! `questions::refuse_emit` texts, the one fold of what was asked, answered and claimed ([`asked`],
//! answering each [`Asked`] with who asked, when, on which piece, its answers and its claims, each
//! with what it holds, a [`ClaimState`], and [`asked_once_requested`], the same fold as it reads
//! once a spawn about to be requested is), what whoever makes a claim is told of it
//! ([`told_of_claim`]) and whoever answers of the pieces that waited for it ([`told_of_answer`]), what
//! that answer met and the run it frees, to be brought back ([`met_by_answer`]), whether the answers a piece waits
//! for have come ([`answered`]),
//! what a piece waits on for its questions or went on with ([`waiting`]), what a run with
//! nothing left but waiting is left to have answered ([`left_to_answer`]), which answer stands ([`Asked::standing`]), which
//! questions are open ([`open`]), whose a question or an answer is as a person is shown it
//! ([`recorder_of`]), the one test of whether one is about a spec ([`is_about`]) and
//! what is open about a run's ([`open_about_run`]) and for a person to answer ([`open_for_a_person`]), the one read of the log the fold needs
//! ([`read_log`]), the one renderer of a question with its answers ([`line`]), whose texts
//! are the registry's `questions::line` group, with its forms for a list ([`one_line`]) and for the
//! list of what is owed ([`owed_line`]) and the one of what needs a person ([`owners_entry`]), and what an agent started on a spec is told of the
//! questions asked about it ([`told`]), and one started on a piece that waited of those it went on
//! with ([`went_on_with`]), and an adjudicator of the claims its verdict decides ([`to_decide`]). It reads no clock, and is pure and compiles in the `core`
//! lane but for those that read a store.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contextgraph::{superseded, META_ACTOR, TYPE_DECISION_MADE};
use crate::eventstore::{age_at, utc, Event, Position};
#[cfg(any(feature = "store", not(feature = "core")))]
use crate::eventstore::{Error as StoreError, EventStore};
use crate::ledger::{
    RunState, Status, Unit, UnitFailed, STATUS_ANSWERED, STATUS_ENDED_UNMERGED,
    STATUS_SPECULATION_UNJUDGED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_RESUMED, TYPE_UNIT_STATUS,
};
use crate::metrics::STATUS_SPECULATION_REJECTED;
use crate::prompt_surface::{
    debug_escaped, fill, ANSWER_BRINGS_BACK, ANSWER_CLAIM, ANSWER_HANDED_LINE, ANSWER_LINE,
    ANSWER_OTHER_CLONE, ANSWER_OTHER_RUN, ANSWER_PART_FORM, ANSWER_PART_ID, ANSWER_PART_QUESTION,
    ANSWER_PIECE_GOES_ON, ANSWER_PIECE_GOING, ANSWER_PIECE_WAITS, ANSWER_REFUSED_HELD,
    ANSWER_REFUSED_HIS, ANSWER_REFUSED_LACKS, ANSWER_REFUSED_NO_QUESTION, ANSWER_REFUSED_RULES,
    ANSWER_REFUSED_SPAWN, ANSWER_REFUSED_STANDS, ANSWER_REPLACED, ANSWER_STARTS_NOTHING,
    ANSWER_TOLD, ANSWER_TYPED_IN, ANSWER_UNKNOWN_LINE, ANSWER_UNKNOWN_TOLD, ANSWER_UNREAD,
    ANSWER_WAITS_CLAIM, ANSWER_WAITS_FINISH, ANSWER_WAITS_LAND, ANSWER_WAITS_QUESTION,
    ANY_ANSWER_DOES, CLAIMS_TO_DECIDE, CLAIMS_TO_DECIDE_ROW, CLAIM_AWAITS_LANDING,
    CLAIM_AWAITS_VERDICT, CLAIM_CONTRADICTION, CLAIM_FORCES, CLAIM_HARM, CLAIM_HOLDS,
    CLAIM_HOLDS_NONE, CLAIM_LACKS_CONTRADICTION, CLAIM_LACKS_GROUND, CLAIM_LACKS_HARM,
    CLAIM_LACKS_UNCLEAR, CLAIM_LINE, CLAIM_NONE_ANSWERED, CLAIM_NONE_LANDED,
    CLAIM_NONE_NOT_BUILDER, CLAIM_NONE_NO_GROUND, CLAIM_NONE_NO_PIECE, CLAIM_NONE_ON_NO_PIECE,
    CLAIM_NONE_OTHER_RUN, CLAIM_NONE_TURNED_DOWN, CLAIM_NONE_WENT_ON, CLAIM_NOT_MENTIONED,
    CLAIM_PIECE, CLAIM_READING, CLAIM_REFUSED_HELD, CLAIM_REFUSED_LACKS, CLAIM_REFUSED_NO_QUESTION,
    CLAIM_REFUSED_RULES, CLAIM_TEXT, CLAIM_TOLD, CLAIM_UNCLEAR, CLAIM_UNREAD, CLAIM_UPHELD,
    QUESTIONS_ASKED, QUESTIONS_ASKED_OPEN, QUESTIONS_ASKED_ROW, QUESTIONS_ASKED_STANDS,
    QUESTION_CHOICE, QUESTION_LINE, QUESTION_NO_NAME, QUESTION_OWED_LINE, QUESTION_OWNER,
    QUESTION_PIECE, QUESTION_REFUSED_ANSWERED, QUESTION_REFUSED_HELD, QUESTION_REFUSED_LACKS,
    QUESTION_REFUSED_REPLACES, QUESTION_REFUSED_RULES, QUESTION_THE_ORCHESTRATORS,
    QUESTION_THE_OWNERS, QUESTION_WAITED_ON, QUESTION_WAITED_ON_BY_NONE, TOLD_ROW,
    UNDER_WAY_CHECKS, UNDER_WAY_LAST_CHECKS, UNDER_WAY_REVIEW, UNDER_WAY_STEP, WAITING_HOLD,
    WAITING_OTHERS, WAITING_QUESTION,
};
use crate::reply::unbroken;
use crate::run::live::{run_of_each, said_run};
use crate::run::stamp::{clone_of, owned, CloneId};
#[cfg(any(feature = "store", not(feature = "core")))]
use crate::run::stamp::{orchestrator_of, riggers_own};
use crate::run::{current_run_places, current_run_start, graph_node_id, records_at, META_RUN_ID};
use crate::spawn::{
    attempt_of, decides_review, has_ended_lenient, is_builder, latest_results_lenient,
    recorded_lenient, recorded_request_lenient, rejects_for_infra, resolves_conflict, respawns,
    spawn_role, unit_of, SpawnEvent, SpawnResult, META_SPAWN, TYPE_SPAWN_RESULT,
};
use crate::spec_path::is_one_spec;

/// The key a `DecisionMade` carries its question under, the one it carries its answer under and the
/// one it carries its claim under.
const QUESTION_KEY: &str = "question";
pub const ANSWER_KEY: &str = "answer";
const CLAIM_KEY: &str = "claim";

/// The keys one of which every record that concerns a question ([`concerns_a_question`]) carries at
/// the top of its data: what a store that indexes those records finds them by.
pub const RECORD_KEYS: [&str; 3] = [QUESTION_KEY, ANSWER_KEY, CLAIM_KEY];

/// The metadata key rigger marks a question with as it is raised at a terminal ([`raised_to_the_owner`],
/// spec 241), which no emit may name. A question from before the mark has none.
pub const META_TO_THE_OWNER: &str = "to_the_owner";

/// What a question asks: the path of the spec it is about, the words of it the question quotes,
/// both as given and compared with no file, the choices, and the one of them it recommends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Question {
    pub spec: String,
    pub quote: String,
    pub choices: Vec<Choice>,
    pub recommends: String,
}

/// One choice of a [`Question`] and what it leads to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Choice {
    pub choice: String,
    pub leads_to: String,
}

/// A question as [`asked`] folds it: its id, the summary and `question` its id was last stated with
/// while no answer stood, each time it was `stated` until then, the asking first, and who asked, on
/// which piece and when, each read from the id's first record. A record a
/// run's spawn stamped was asked by that spawn's role on its unit, whatever name it gives, in the `run` it
/// names, if any; any
/// other was asked by the `by` it gives, or by [`QUESTION_NO_NAME`], on no piece and in no run, and is
/// `to_the_owner` where rigger marked that first record ([`META_TO_THE_OWNER`]). Its `answers` are
/// every [`Answer`] recorded to it and its `claims` every [`Claim`], each in log order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub summary: String,
    pub question: Question,
    pub by: String,
    pub piece: Option<String>,
    pub run: Option<String>,
    pub to_the_owner: bool,
    pub at: SystemTime,
    pub stated: Vec<Stated>,
    pub answers: Vec<Answer>,
    pub claims: Vec<Claim>,
}

/// One statement of a question, its asking or its words stated again: the log position of its record
/// and the path of the spec those words were about, as given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stated {
    pub position: Position,
    pub spec: String,
}

/// One answer to a question: its id, its `form`, who answered, [`QUESTION_OWNER`] for one of his, else the `by`
/// it gives or [`QUESTION_NO_NAME`], when it was recorded, and the log position of its record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub id: String,
    pub position: Position,
    pub form: Form,
    pub by: String,
    pub at: SystemTime,
    /// When the owner typed it, where it is his own answer (spec 241); `None` for any other's.
    pub his: Option<Typed>,
}

/// When the owner typed an answer of his: as he typed the line, in a session of the clone `clone`, for one an
/// orchestrator passed on as his word, and as it was recorded, in no clone said, for one given under his name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub at: SystemTime,
    pub clone: Option<CloneId>,
}

/// THE THREE FORMS of an answer, of which it takes one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Form {
    /// It says one of the question's choices or the answerer's own words, as given, and settles it.
    Says(String),
    /// An "I don't know".
    Unknown,
    /// It hands the question to the owner (spec 241), and why the orchestrator cannot settle it.
    ForTheOwner(String),
}

/// A claim that a question holds a piece (spec 202): the id of the record that makes it, the
/// question's own when it is made beside it; who made it, read as who asked is; the piece it is
/// for, whichever pieces its words are about: an agent's the one its spawn works on, whatever it
/// names, and none for one that plans, the orchestrator's the one it names; the ground it shows, `None` for one that shows none;
/// when it was made; what it holds; and what the final verdict of its review said of it, `None`
/// where none decided it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub id: String,
    pub by: String,
    pub piece: Option<String>,
    pub ground: Option<Ground>,
    pub at: SystemTime,
    pub state: ClaimState,
    pub judged: Option<Judged>,
}

/// WHAT A FINAL VERDICT SAID OF A CLAIM made in its review: one it turned down holds nothing, and
/// one it upheld or did not mention holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judged {
    Upheld,
    TurnedDown,
    NotMentioned,
}

/// THE GROUNDS a claim holds a piece by, each with what it must show, taken as given and compared
/// with no file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ground {
    /// Texts that contradict, at least two.
    Contradiction(Vec<Cited>),
    /// The words that force the change to leave something broken or false.
    Forces(String),
    /// Harm that cannot be undone, named.
    Harm(String),
    /// Words that read more than one way, and at least two such readings.
    Unclear {
        quote: String,
        readings: Vec<String>,
    },
}

/// Words a claim quotes and where they stand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cited {
    pub quote: String,
    pub at: String,
}

/// WHAT A CLAIM HOLDS, now: its piece, no piece and why, or not yet decided.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimState {
    Holds,
    HoldsNone(Unheld),
    /// The final verdict of the review its spawn is in decides it, or the end of its attempt with
    /// none.
    AwaitsVerdict,
    /// It was made while its piece was landing with no agent at work: it holds the piece only if
    /// that landing ends without landing it.
    AwaitsLanding,
}

/// The `UnitStatus.status` token of the mark a landing of a piece records as it starts: the merge
/// of its approved work into the run's branch, with the checks of the merged tree. Not a
/// [`Status`], so no fold of the piece's status reads it.
pub const STATUS_LANDING_START: &str = "landing-start";

/// [`STATUS_LANDING_START`]'s twin for a landing that ended without landing the piece. One that
/// lands it is ended by its `UnitIntegrated`.
pub const STATUS_LANDING_OVER: &str = "landing-over";

/// Why a claim holds no piece. Such a claim leaves its question standing as any other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unheld {
    /// It does not show its ground: what it lacks, a `CLAIM_LACKS_` text.
    NoGround(&'static str),
    /// It was made in another run: one before the current run, or one live beside it.
    OtherRun,
    /// An answer stood for its question when it was made.
    Answered,
    /// It claims unclear words, and no builder of its piece made it ([`is_builder`]).
    NotBuilder,
    /// The orchestrator made it and names no piece the run has.
    NoPiece,
    /// The agent that made it is at work on no piece: it plans, or judges the plan.
    OnNoPiece,
    /// Its piece has landed.
    Landed,
    /// The final verdict of the review it was made in turned it down ([`Judged::TurnedDown`]).
    TurnedDown,
    /// It held its piece until its question had an answer, and the piece went on with that answer
    /// ([`STATUS_ANSWERED`]).
    WentOn,
}

impl Claim {
    /// Whether this claim holds the piece `piece` now.
    fn holds(&self, piece: &str) -> bool {
        self.stands(ClaimState::Holds, piece)
    }

    /// Whether this claim holds the piece `piece` now, or is not yet decided and still may.
    fn may_hold(&self, piece: &str) -> bool {
        !matches!(self.state, ClaimState::HoldsNone(_)) && self.piece.as_deref() == Some(piece)
    }

    /// Whether this claim held the piece `piece` until it went on with an answer
    /// ([`Unheld::WentOn`]).
    fn went_on(&self, piece: &str) -> bool {
        self.stands(ClaimState::HoldsNone(Unheld::WentOn), piece)
    }

    /// Whether this claim is for the piece `piece` and in the state `state`.
    fn stands(&self, state: ClaimState, piece: &str) -> bool {
        self.state == state && self.piece.as_deref() == Some(piece)
    }
}

impl Answer {
    /// Whether the answer settles its question: it says something, as an "I don't know" and a handing
    /// over to the owner do not.
    pub fn settles(&self) -> bool {
        self.form.settles()
    }
}

impl Form {
    fn settles(&self) -> bool {
        self.says().is_some()
    }

    /// What an answer that settles its question says, `None` for the other two.
    pub fn says(&self) -> Option<&str> {
        match self {
            Form::Says(says) => Some(says),
            Form::Unknown | Form::ForTheOwner(_) => None,
        }
    }

    /// Why a question is handed to the owner, `None` for the other two.
    pub fn for_the_owner(&self) -> Option<&str> {
        match self {
            Form::ForTheOwner(why) => Some(why),
            Form::Says(_) | Form::Unknown => None,
        }
    }
}

impl Asked {
    /// THE ANSWER THAT STANDS, which settles the question: of those that say something the owner's, whichever
    /// was recorded first, and of his the one he typed last ([`Answer::his`]), the later recorded where two were
    /// typed at once; with none of his, the latest recorded (spec 241). An "I don't know" and a handing over to
    /// the owner settle nothing and replace nothing, so with those alone, or none, it is `None` and the question
    /// is open.
    pub fn standing(&self) -> Option<&Answer> {
        let settling = || self.answers.iter().filter(|answer| answer.settles());
        let his = settling().filter(|answer| answer.his.is_some());
        his.max_by_key(|answer| answer.his.as_ref().map(|typed| typed.at))
            .or_else(|| settling().next_back())
    }

    /// Whether the question is open: no answer to it stands.
    pub fn is_open(&self) -> bool {
        self.standing().is_none()
    }

    /// WHOSE THE QUESTION IS (spec 241): since when it is the owner's to answer, from when it was raised
    /// where that was at a terminal ([`META_TO_THE_OWNER`]), else from when it was handed to him, the first
    /// time where it was handed over again while it was his. `None` for an open one that is the
    /// orchestrator's, and for a settled one, which is nobody's. The owner's own "I don't know" gives it back
    /// to the orchestrator, until it is handed over again, where he typed that no earlier than the question
    /// was last raised to him or handed over: an older one passed on late changes nothing. Neither another's
    /// nor stating the question again moves it.
    pub fn the_owners_since(&self) -> Option<SystemTime> {
        // Since when it is his, beside when it was last raised to him or handed over.
        let mut his = self.to_the_owner.then_some((self.at, self.at));
        for answer in &self.answers {
            match (&answer.form, &answer.his) {
                (Form::ForTheOwner(_), _) => {
                    his = Some((his.map_or(answer.at, |(since, _)| since), answer.at));
                }
                (Form::Unknown, Some(typed)) => his = his.filter(|(_, last)| typed.at < *last),
                (Form::Unknown, None) | (Form::Says(_), _) => {}
            }
        }
        his.map(|(since, _)| since).filter(|_| self.is_open())
    }

    /// The pieces the claims on the question hold now ([`ClaimState::Holds`]), once each, by name.
    fn held(&self) -> BTreeSet<&str> {
        (self.claims.iter())
            .filter(|claim| claim.state == ClaimState::Holds)
            .filter_map(|claim| claim.piece.as_deref())
            .collect()
    }

    /// Those pieces ([`held`](Self::held)) as a person is told them, empty where the claims hold none.
    fn held_by_name(&self) -> String {
        self.held().into_iter().collect::<Vec<_>>().join(", ")
    }
}

/// THE FOLD of what was asked, answered and claimed: every question `events` holds, settled ones
/// included, once per id, in the order each id was first asked. `events` is any read holding, in log
/// order, every record that concerns a question ([`concerns_a_question`]). A question restated under
/// its id takes the newest summary and `question` and keeps its first record's asker, piece and time, its answers and
/// each earlier statement. Once an answer
/// stands ([`Asked::standing`]) a restatement changes nothing, so the question reads with the words
/// that answer was given to: the emit guard refuses one, and this passes over one that reached the
/// log another way. A later record of that id without `question` drops nothing, and neither does
/// one whose `supersedes` names it. An answer joins the question it names, when that was asked
/// before it, and so does a claim, with what it holds now ([`ClaimState`]), which the current run's
/// own events tell: `events` that hold a claim hold those too, as [`read_log`]'s and
/// [`crate::run::read::read_run_with_questions`]'s do. A claim that held its piece until its question
/// had an answer holds it no longer once the piece went on with it ([`Unheld::WentOn`]), whatever is answered
/// later.
pub fn asked(events: &[Event]) -> Vec<Asked> {
    fold(events, None)
}

/// [`asked`] as `events` read once the spawn `spawn` is requested: a verdict after which that
/// request asks its adjudicator again ([`respawns`]) is then none. The conductor builds a spawn's
/// task before its request is recorded, so this is how an adjudicator about to be asked again
/// reads the claims its verdict decides ([`to_decide`]).
pub fn asked_once_requested(events: &[Event], spawn: &str) -> Vec<Asked> {
    fold(events, Some(spawn))
}

/// The fold [`asked`] and [`asked_once_requested`] share, `next` the spawn about to be requested.
fn fold(events: &[Event], next: Option<&str>) -> Vec<Asked> {
    let mut asked: Vec<Asked> = Vec::new();
    let run = CurrentRun::of(events, next);
    for (index, event) in events.iter().enumerate() {
        if let Some(piece) = run.went_on(event, index) {
            spend_the_answered(&mut asked, &piece);
        }
        let Some(payload) = payload(event) else {
            continue;
        };
        if let Some(next) = read_question(event, &payload) {
            match asked.iter_mut().find(|first| first.id == next.id) {
                Some(first) if first.is_open() => {
                    first.summary = next.summary;
                    first.question = next.question;
                    first.stated.extend(next.stated);
                }
                Some(_) => {}
                None => asked.push(next),
            }
        } else if let Some((question, answer)) = read_answer(event, &payload) {
            if let Some(answered) = asked.iter_mut().find(|first| first.id == question) {
                answered.answers.push(answer);
            }
        }
        if let Some((question, claim)) = claimed_on(event, &payload) {
            if let Some(on) = asked.iter_mut().find(|first| first.id == question) {
                let answered = !on.is_open();
                let claim = run.read_claim(event, &payload, claim, index, answered);
                on.claims.push(claim);
            }
        }
    }
    asked
}

/// Each claim of `asked` that holds the piece `piece` for a question an answer stands for holds it no
/// longer: the piece went on with that answer.
fn spend_the_answered(asked: &mut [Asked], piece: &str) {
    let answered = asked.iter_mut().filter(|q| !q.is_open());
    for claim in answered.flat_map(|question| &mut question.claims) {
        if claim.holds(piece) {
            claim.state = ClaimState::HoldsNone(Unheld::WentOn);
        }
    }
}

/// The current run of a read of the log ([`crate::run::current_run`]), which says what a claim holds now: its
/// `events`, the place the read holds each of them at, in order, the spawn about to be requested, if
/// any, and what they fold to ([`Self::state`]), kept once folded.
struct CurrentRun<'a> {
    events: Cow<'a, [Event]>,
    places: Vec<usize>,
    next: Option<&'a str>,
    state: OnceCell<RunState>,
}

impl<'a> CurrentRun<'a> {
    /// The current run of the read `events`, as it reads once `next`, if any, is requested.
    fn of(events: &'a [Event], next: Option<&'a str>) -> Self {
        let places = current_run_places(events);
        CurrentRun {
            events: records_at(events, &places),
            places,
            next,
            state: OnceCell::new(),
        }
    }

    /// The pieces the run has and where each stands, folded only when a claim asks. A record that
    /// cannot be read is passed over, so none keeps a question from showing.
    fn state(&self) -> &RunState {
        self.state.get_or_init(|| {
            let mut state = RunState::new();
            for event in &*self.events {
                let _ = state.apply(event);
            }
            state
        })
    }

    /// The index in [`Self::events`] of `event`, the read's record at `index`, or that it would stand
    /// at when it names no run and follows the start of the last run of its clone, as a claim made at
    /// a terminal once that run is done does; `None` for one of another run.
    fn own_index(&self, event: &Event, index: usize) -> Option<usize> {
        let at = match self.places.binary_search(&index) {
            Ok(at) => return Some(at),
            Err(at) => at,
        };
        let start = self.events.first().filter(|_| at > 0)?;
        let of_the_clone = clone_of(start).is_none_or(|clone| clone_of(event) == Some(clone));
        let mut names = run_of_each(std::slice::from_ref(event)).flatten();
        (of_the_clone && names.next().is_none()).then_some(at)
    }

    /// The [`Claim`] that `event`, a `DecisionMade` of `payload` at `index` of the read, makes by
    /// `claim`, `answered` telling whether an answer stood for its question then.
    fn read_claim(
        &self,
        event: &Event,
        payload: &Value,
        claim: &Value,
        index: usize,
        answered: bool,
    ) -> Claim {
        let spawn = stamp(event);
        let named = said(claim, "piece");
        let piece = match spawn {
            Some(spawn) => unit_of(spawn).filter(|unit| !self.plans(unit)),
            None => named.as_deref(),
        };
        let id = said(payload, "id").unwrap_or_default();
        let ground = parse_ground(claim);
        let none = |why| (ClaimState::HoldsNone(why), None);
        let (state, judged) = match (&ground, self.own_index(event, index)) {
            _ if spawn.is_some() && piece.is_none() => none(Unheld::OnNoPiece),
            (Err(lacks), _) => none(Unheld::NoGround(lacks)),
            (Ok(_), None) => none(Unheld::OtherRun),
            (Ok(_), Some(_)) if answered => none(Unheld::Answered),
            (Ok(ground), Some(at)) => self.state_of(ground, spawn, piece, (&id, at)),
        };
        Claim {
            id,
            by: by(event, payload),
            piece: piece.map(str::to_string),
            ground: ground.ok(),
            at: event.recorded_at,
            state,
            judged,
        }
    }

    /// What a claim this run made on an open question holds, and what the final verdict of its
    /// review said of it, given the ground it shows, the spawn that made it, `None` for the
    /// orchestrator, the piece it is for, and its id with the index of its record in
    /// [`Self::events`].
    fn state_of(
        &self,
        ground: &Ground,
        spawn: Option<&str>,
        piece: Option<&str>,
        made: (&str, usize),
    ) -> (ClaimState, Option<Judged>) {
        if matches!(ground, Ground::Unclear { .. }) && !spawn.is_some_and(is_builder) {
            return (ClaimState::HoldsNone(Unheld::NotBuilder), None);
        }
        let has = |piece: &&str| {
            spawn.is_some() || (self.state().unit_ids().contains(piece) && !self.plans(piece))
        };
        let Some(piece) = piece.filter(has) else {
            return (ClaimState::HoldsNone(Unheld::NoPiece), None);
        };
        let landed = self.state().landed(piece);
        let review = spawn.map_or(Review::Over(None), |spawn| self.review(spawn, piece, made));
        let state = match review {
            Review::Over(Some(Judged::TurnedDown)) => ClaimState::HoldsNone(Unheld::TurnedDown),
            _ if landed => ClaimState::HoldsNone(Unheld::Landed),
            Review::Awaited => ClaimState::AwaitsVerdict,
            Review::Over(_) if self.awaits_landing(spawn, piece, made.1) => {
                ClaimState::AwaitsLanding
            }
            Review::Over(_) => ClaimState::Holds,
        };
        let judged = match review {
            Review::Over(judged) => judged,
            Review::Awaited => None,
        };
        (state, judged)
    }

    /// The piece `event`, at `index` of the read, says went on with the answers it waited for in
    /// this run ([`STATUS_ANSWERED`]), `None` for any other event.
    fn went_on(&self, event: &Event, index: usize) -> Option<String> {
        if event.type_ != TYPE_UNIT_STATUS || self.own_index(event, index).is_none() {
            return None;
        }
        let mark = event.decode::<Value>()?;
        (mark["status"] == STATUS_ANSWERED).then(|| said(&mark, "id"))?
    }

    /// What the piece `piece`, which a claim holds, still waits for before it goes on (spec 202):
    /// each open question of `asked` that holds it or still may ([`left_open`]), then, unless it is
    /// over ([`Self::is_over`]), what is under way on it, each agent at work on it
    /// ([`has_ended_lenient`]) or, between two, the step its status says it is at
    /// ([`ANSWER_WAITS_FINISH`]), or, when it has not started, each unit it needs that has not landed
    /// ([`ANSWER_WAITS_LAND`]).
    fn still_waits_for(&self, piece: &str, asked: &[Asked]) -> Vec<String> {
        let mut waits = left_open(asked, piece);
        let finish = |what: &str| fill(ANSWER_WAITS_FINISH, &[("what", what)]);
        let step = match self.unit(piece).map(|unit| unit.status) {
            Some(_) if self.is_over(piece) => return waits,
            Some(Status::Green) => UNDER_WAY_CHECKS,
            Some(Status::Verified) => UNDER_WAY_REVIEW,
            Some(Status::Reviewed) => UNDER_WAY_LAST_CHECKS,
            Some(_) => UNDER_WAY_STEP,
            None => {
                let needs = self.state().needs.get(piece).into_iter().flatten();
                let unlanded = needs.filter(|unit| !self.state().landed(unit));
                waits.extend(unlanded.map(|unit| fill(ANSWER_WAITS_LAND, &[("piece", unit)])));
                return waits;
            }
        };
        let at_work: Vec<String> = (recorded_lenient(&self.events).keys())
            .filter(|id| unit_of(id) == Some(piece) && !has_ended_lenient(&self.events, id))
            .map(|id| finish(id))
            .collect();
        match at_work.is_empty() {
            true => waits.push(finish(step)),
            false => waits.extend(at_work),
        }
        waits
    }

    /// WHETHER THE PIECE `piece` IS OVER, though it has not landed: nothing is under way on it, and a
    /// run that is going does nothing more on it by itself. It was handed back
    /// ([`Status::Escalated`]), or a drive was done with it unmerged ([`Unit::ended_unmerged`]) or it
    /// was resumed by hand ([`Unit::resumed`]), and since then no agent started on it and no answer
    /// gave it an attempt. While a claim holds one, it waits for its answers.
    fn is_over(&self, piece: &str) -> bool {
        let Some(unit) = self.unit(piece) else {
            return false;
        };
        if unit.status == Status::Escalated {
            return true;
        }
        let resumed = unit.resumed.is_some() && unit.status == Status::Failed;
        (unit.ended_unmerged || resumed) && last_left(&self.events, piece).is_some()
    }

    /// Whether the run plans in the unit `unit`, which is then no piece.
    fn plans(&self, unit: &str) -> bool {
        self.state().planning.contains(unit)
    }

    /// The run's record of the piece `piece`, `None` for one the run has not started.
    fn unit(&self, piece: &str) -> Option<&Unit> {
        self.state().units.get(piece)
    }

    /// Where the review the spawn `spawn` is in, at work on `piece`, stands for the claim `made`,
    /// its id and the index of its record: over at once where the spawn's request says no final
    /// verdict ends it, over with what the FIRST final verdict that decides it ([`decides_review`])
    /// said of the claim, and over with none when the review ends before any ([`ends_review`]). A
    /// verdict after which the review asks its adjudicator again ([`respawns`]), or the spawn about
    /// to be requested ([`Self::next`]) will, is none, and one that blames infrastructure, whose
    /// review a single lane runs again, is the final one only when the review then ends with no
    /// other. A result recorded again under its id replaces the one before it.
    fn review(&self, spawn: &str, piece: &str, (id, made): (&str, usize)) -> Review {
        let follows = recorded_request_lenient(&self.events, spawn)
            .is_some_and(|request| request.verdict_follows);
        if !follows {
            return Review::Over(None);
        }
        let events: &[Event] = &self.events;
        let latest = latest_results_lenient(events);
        let mut set_aside = None;
        for (at, event) in events.iter().enumerate() {
            if ends_review(event, piece, attempt_of(spawn)) {
                return Review::Over(set_aside);
            }
            if event.type_ != TYPE_SPAWN_RESULT {
                continue;
            }
            let Some(result) = SpawnResult::from_event(event).ok().filter(|result| {
                (latest.get(&result.id)).is_some_and(|last| std::ptr::eq(*last, event))
                    && result.gives_a_verdict()
                    && decides_review(&result.id, spawn)
            }) else {
                continue;
            };
            let asked_again = |request: &str| respawns(request, &result.id);
            let Some(verdict) = (result.adjudication()).filter(|_| {
                !(self.next.is_some_and(asked_again)
                    || (recorded_lenient(&events[at..]).keys()).any(|r| asked_again(r)))
            }) else {
                continue;
            };
            let lists = |claims: &[String]| at > made && claims.iter().any(|claim| claim == id);
            let judged = if lists(&verdict.claims_upheld) {
                Judged::Upheld
            } else if lists(&verdict.claims_turned_down) {
                Judged::TurnedDown
            } else {
                Judged::NotMentioned
            };
            if rejects_for_infra(&result.output) {
                set_aside = Some(judged);
            } else {
                return Review::Over(Some(judged));
            }
        }
        Review::Awaited
    }

    /// Whether the claim recorded at the index `made` of [`Self::events`] on the piece `piece`, by
    /// the spawn `by` or the orchestrator, waits for a landing of that piece to end: the landing
    /// had started with no agent resolving a conflict in it ([`resolves_conflict`],
    /// [`has_ended_lenient`]), and since then it neither ended nor started one.
    fn awaits_landing(&self, by: Option<&str>, piece: &str, made: usize) -> bool {
        let (before, since) = self.events.split_at(made);
        let mark = |event: &Event| landing_mark(event, piece);
        let under_way = before.iter().rev().find_map(mark) == Some(LandingMark::Start);
        if !under_way
            || by.is_some_and(resolves_conflict)
            || since.iter().any(|e| mark(e).is_some())
        {
            return false;
        }
        let of_the_piece = |id: &&String| unit_of(id) == Some(piece) && resolves_conflict(id);
        let at_work = (recorded_lenient(before).keys())
            .filter(of_the_piece)
            .any(|id| !has_ended_lenient(before, id));
        !at_work && !recorded_lenient(since).keys().any(|id| of_the_piece(&id))
    }
}

/// What an event says of a piece's landing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LandingMark {
    Start,
    End,
}

/// What `event` says of a landing of the piece `piece`: it started ([`STATUS_LANDING_START`]), or
/// ended, by [`STATUS_LANDING_OVER`] or by a record that ends whatever is under way on the piece,
/// its landing, its attempt's failure or its hand-back. `None` for any other event.
fn landing_mark(event: &Event, piece: &str) -> Option<LandingMark> {
    match event.type_.as_str() {
        TYPE_UNIT_STATUS => match said_of(event, piece)?["status"].as_str()? {
            STATUS_LANDING_START => Some(LandingMark::Start),
            STATUS_LANDING_OVER => Some(LandingMark::End),
            _ => None,
        },
        TYPE_UNIT_INTEGRATED | TYPE_UNIT_FAILED | TYPE_UNIT_ESCALATED => {
            said_of(event, piece).map(|_| LandingMark::End)
        }
        _ => None,
    }
}

/// What the lifecycle record `event` says, when it is of the piece `piece`.
pub(crate) fn said_of(event: &Event, piece: &str) -> Option<Value> {
    event.decode::<Value>().filter(|said| said["id"] == piece)
}

/// The record among `events`, those of one run, that last left the piece `piece` with nothing under
/// way on it, where no agent started on it since: the mark of a drive done with it unmerged
/// ([`STATUS_ENDED_UNMERGED`]) or its resume by hand. `None` where none did, or one started since.
pub(crate) fn last_left<'e>(events: &'e [Event], piece: &str) -> Option<&'e Event> {
    let left = |event: &Event| match event.type_.as_str() {
        TYPE_UNIT_RESUMED => (event.decode::<Value>()).is_some_and(|said| said["unit"] == piece),
        TYPE_UNIT_STATUS => {
            said_of(event, piece).is_some_and(|mark| mark["status"] == STATUS_ENDED_UNMERGED)
        }
        _ => false,
    };
    let at = events.iter().rposition(left)?;
    let since = recorded_lenient(&events[at..]);
    let started = since.keys().any(|id| unit_of(id) == Some(piece));
    (!started).then(|| &events[at])
}

/// Where a review stands for a claim made in it: its final verdict still to come, or over, with
/// what that verdict said of the claim, `None` when it ended in none.
#[derive(Clone, Copy)]
enum Review {
    Awaited,
    Over(Option<Judged>),
}

/// Whether `event` ends the review of the piece `piece` at its attempt `attempt`: it records the
/// piece as failed and at a later one ([`UnitFailed::next_attempt`]), or that attempt as a lane its
/// group counts lost ([`STATUS_SPECULATION_REJECTED`], [`STATUS_SPECULATION_UNJUDGED`]), whose review is
/// never run again.
fn ends_review(event: &Event, piece: &str, attempt: u32) -> bool {
    match event.type_.as_str() {
        TYPE_UNIT_FAILED => (event.decode::<UnitFailed>())
            .is_some_and(|failed| failed.id == piece && failed.next_attempt() > attempt),
        TYPE_UNIT_STATUS => said_of(event, piece).is_some_and(|mark| {
            let lost = [STATUS_SPECULATION_REJECTED, STATUS_SPECULATION_UNJUDGED];
            lost.iter().any(|lost| mark["status"] == *lost) && mark["attempt"] == attempt
        }),
        _ => false,
    }
}

/// The questions `events` leave open, as [`asked`] folds them: each with no answer that stands
/// ([`Asked::standing`]).
pub fn open(events: &[Event]) -> Vec<Asked> {
    let mut open = asked(events);
    open.retain(Asked::is_open);
    open
}

/// What a piece that waits for its questions waits on (spec 202), or went on with: every question a
/// claim holds it for ([`holding`]), or held it for until it went on, and those of them no answer
/// stands for ([`Asked::standing`]), each in the order its question was first asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub questions: Vec<String>,
    pub left: Vec<String>,
    /// Each of `questions` an answer stands for, beside who gave it.
    pub answered: Vec<(String, String)>,
    /// Whether the piece went on with those answers and is at the attempt they gave it.
    pub going: bool,
}

impl Waiting {
    /// Whether `waiting` ([`waiting`]) says that the piece `piece` waits, as a piece handed back for its
    /// questions does, whatever its status: what a surface that lists what is handed back asks.
    pub fn waits(waiting: &BTreeMap<String, Waiting>, piece: &str) -> bool {
        waiting.get(piece).is_some_and(|waits| !waits.going)
    }

    /// How the piece reads wherever it is shown, on one line ([`unbroken`]): handed back for its
    /// questions, which of them are left, `none` once each has an answer, who answered the others,
    /// and, while one is left, what any answer does ([`ANY_ANSWER_DOES`]); or, once it went on,
    /// answered, by whom and which.
    pub fn line(&self) -> String {
        let answered: Vec<String> = (self.answered.iter())
            .map(|(question, by)| format!("{by} ({question})"))
            .collect();
        let answered = match answered.is_empty() {
            true => String::new(),
            false => unbroken(&format!("answered by {}", answered.join(", "))),
        };
        if self.going {
            return answered;
        }
        let noun = match self.questions.len() {
            1 => "question",
            _ => "questions",
        };
        let left = match self.left.is_empty() {
            true => "none".to_string(),
            false => self.left.join(", "),
        };
        let handed_back = format!(
            "handed back for {noun} {} (left: {left})",
            self.questions.join(", ")
        );
        let does = match self.left.is_empty() {
            true => String::new(),
            false => fill(ANY_ANSWER_DOES, &[("piece", "it")]),
        };
        let parts = [handed_back, answered].into_iter();
        let parts: Vec<String> = parts.filter(|part| !part.is_empty()).collect();
        parts.join(", ") + &does
    }
}

/// The ids of the questions of `asked` that a claim holds the piece `piece` for: each with a claim
/// on `piece` that holds ([`ClaimState::Holds`]), in order.
pub fn holding(asked: &[Asked], piece: &str) -> Vec<String> {
    (claimed_so(asked, |claim| claim.holds(piece)))
        .map(|question| question.id.clone())
        .collect()
}

/// The questions of `asked` with a claim `so` is true of, in order.
fn claimed_so(asked: &[Asked], so: impl Fn(&Claim) -> bool) -> impl Iterator<Item = &Asked> {
    (asked.iter()).filter(move |question| question.claims.iter().any(&so))
}

/// Each open question of `asked` that holds the piece `piece` ([`ANSWER_WAITS_QUESTION`]) or, its
/// claim not yet decided, still may ([`ANSWER_WAITS_CLAIM`]), in order.
fn left_open(asked: &[Asked], piece: &str) -> Vec<String> {
    (claimed_so(asked, |claim| claim.may_hold(piece)))
        .filter(|question| question.is_open())
        .map(|question| {
            let text = match question.claims.iter().any(|claim| claim.holds(piece)) {
                true => ANSWER_WAITS_QUESTION,
                false => ANSWER_WAITS_CLAIM,
            };
            fill(text, &[("question", &question.id)])
        })
        .collect()
}

/// Whether the answers the piece `piece` waits for have come (spec 202): a claim of `asked` holds it,
/// or still may, and no question with such a claim is open. False once it went on with them.
pub fn answered(asked: &[Asked], piece: &str) -> bool {
    let claimed = claimed_so(asked, |claim| claim.may_hold(piece)).next();
    claimed.is_some() && left_open(asked, piece).is_empty()
}

/// Whether a claim of `asked` holds the piece `piece`, or will unless the landing it was made during
/// lands the piece ([`ClaimState::AwaitsLanding`]): that landing starts no agent.
pub fn claimed(asked: &[Asked], piece: &str) -> bool {
    let claims = |claim: &Claim| {
        matches!(claim.state, ClaimState::Holds | ClaimState::AwaitsLanding)
            && claim.piece.as_deref() == Some(piece)
    };
    (asked.iter()).any(|question| question.claims.iter().any(claims))
}

/// Each piece of `read`'s current run that is over ([`CurrentRun::is_over`]) while a claim holds it
/// ([`holding`]), with what it waits on, and each other that is at the attempt its answers gave it
/// ([`Unit::free_attempt`]) and has not landed or been handed back, with what it went on with. `read`
/// is any read holding every record that concerns a question ([`concerns_a_question`]) and the
/// current run's events, as [`crate::run::read::read_run`]'s and
/// [`crate::run::read::read_run_with_questions`]'s do; the questions are folded only when the run has
/// such a piece.
pub fn waiting(read: &[Event]) -> BTreeMap<String, Waiting> {
    let run = CurrentRun::of(read, None);
    // Each piece that may be one: whether it is over, and whether it may have gone on.
    let pieces: Vec<(&str, bool, bool)> = (run.state().units.values())
        .filter(|unit| unit.status != Status::Integrated)
        .map(|unit| {
            let went_on =
                unit.status != Status::Escalated && unit.free_attempt == Some(unit.at_attempt);
            (unit.id.as_str(), run.is_over(&unit.id), went_on)
        })
        .filter(|(_, over, went_on)| *over || *went_on)
        .collect();
    if pieces.is_empty() {
        return BTreeMap::new();
    }
    let asked = asked(read);
    let waits = |(piece, over, went_on): (&str, bool, bool)| {
        let going = went_on && (!over || holding(&asked, piece).is_empty());
        let of_it = |claim: &Claim| match going {
            true => claim.went_on(piece),
            false => claim.holds(piece),
        };
        let mut waits = Waiting {
            questions: Vec::new(),
            left: Vec::new(),
            answered: Vec::new(),
            going,
        };
        for question in claimed_so(&asked, of_it) {
            waits.questions.push(question.id.clone());
            match question.standing() {
                Some(answer) => (waits.answered).push((question.id.clone(), answer.by.clone())),
                None => waits.left.push(question.id.clone()),
            }
        }
        (!waits.questions.is_empty()).then(|| (piece.to_string(), waits))
    };
    pieces.into_iter().filter_map(waits).collect()
}

/// What `read`'s current run, once nothing is left of it but waiting, is left to have answered, as
/// the hold it takes asks for it on one line ([`WAITING_HOLD`], [`unbroken`]): each question no
/// answer stands for that holds a piece, in the order they were asked, with the pieces it holds, and
/// then each piece handed back that no question holds. `None` when no open question holds a piece.
/// `read` is any [`waiting`] reads.
pub fn left_to_answer(read: &[Event]) -> Option<String> {
    let asked = asked(read);
    let questions: Vec<String> = (asked.iter())
        .filter(|question| question.is_open())
        .filter_map(|question| {
            let pieces = question.held_by_name();
            let shown = [("question", &*question.id), ("pieces", &pieces)];
            (!pieces.is_empty()).then(|| fill(WAITING_QUESTION, &shown))
        })
        .collect();
    if questions.is_empty() {
        return None;
    }
    let run = CurrentRun::of(read, None);
    let others: Vec<&str> = (run.state().units.values())
        .filter(|unit| unit.status == Status::Escalated && holding(&asked, &unit.id).is_empty())
        .map(|unit| unit.id.as_str())
        .collect();
    let others = match others.is_empty() {
        true => String::new(),
        false => fill(WAITING_OTHERS, &[("pieces", &others.join(", "))]),
    };
    let asks = [("questions", &*questions.join(", ")), ("others", &others)];
    Some(unbroken(&fill(WAITING_HOLD, &asks)))
}

/// The records of `read` that concern a question ([`concerns_a_question`]) and are none of its
/// current run's ([`crate::run::current_run`]), another live run's that stand among them included:
/// what a fold of the current run's events alone reads with them, each in its place on the log, to tell
/// what [`waiting`] tells of `read`. None when no run has started on `read`, but those that name one.
pub fn before_the_run(read: &[Event]) -> Vec<Event> {
    let run = current_run_places(read);
    (read.iter().enumerate())
        .filter(|(at, event)| run.binary_search(at).is_err() && concerns_a_question(event))
        .map(|(_, event)| event.clone())
        .collect()
}

/// THE QUESTIONS A RUN READ ALONE LEAVES OUT: a stand-in for each question a claim of `run` is made on
/// that `run` does not ask, so asked before it, which put before `run` lets [`waiting`] tell of the
/// claims on it: what it tells of the whole log, but for a question answered before the run. It holds
/// the question's id alone, its other parts a dash.
// shortcut: a question answered before the run reads as open, so a claim made on it reads as holding
// its piece; read the log's question records before the run if that is ever met.
pub fn asked_before(run: &[Event]) -> Vec<Event> {
    let mut asked = BTreeSet::new();
    let mut before = BTreeSet::new();
    for event in run {
        let Some(payload) = payload(event) else {
            continue;
        };
        if let Some(question) = read_question(event, &payload) {
            asked.insert(question.id);
        } else if let Some((question, _)) = claimed_on(event, &payload) {
            if !asked.contains(&question) {
                before.insert(question);
            }
        }
    }
    let stand_in = |id: String| {
        let choices = [serde_json::json!({"choice": "-", "leads_to": "-"})];
        let question = serde_json::json!({
            "spec": "-", "quote": "-", "choices": choices, "recommends": "-"
        });
        let body = serde_json::json!({"id": id, "summary": "-", QUESTION_KEY: question});
        Event::new(TYPE_DECISION_MADE, body.to_string().into_bytes())
    };
    before.into_iter().map(stand_in).collect()
}

/// Whether `asked` is about the spec at `spec`: both paths name one file of the project at `root`,
/// however each is written ([`is_one_spec`]).
pub fn is_about(asked: &Asked, spec: &str, root: &Path) -> bool {
    is_one_spec(&asked.question.spec, spec, root)
}

/// The [`open`] questions about the spec of `read`'s current run ([`is_about`]), whichever run
/// asked them: `read` holds every run's questions, as [`crate::run::read::read_run_with_questions`]'s
/// does. `None` for a run started with no spec, and with no run started, of which nothing is said.
pub fn open_about_run(read: &[Event], root: &Path) -> Option<Vec<Asked>> {
    let is_about_it = is_about_the_run(read, root)?;
    let mut open = open(read);
    open.retain(is_about_it);
    Some(open)
}

/// THE TEST OF WHETHER A QUESTION IS ABOUT THE SPEC of `read`'s current run ([`is_about`]), `None` for a
/// run started with no spec, and with no run started, which no question is about.
fn is_about_the_run<'a>(read: &[Event], root: &'a Path) -> Option<impl Fn(&Asked) -> bool + 'a> {
    let spec = crate::run::current_run_spec_path(read);
    (!spec.is_empty()).then_some(move |asked: &Asked| is_about(asked, &spec, root))
}

/// The [`open`] questions a person is to be shown in the list of what needs one (spec 241), in the order
/// they were asked: each that is the owner's ([`Asked::the_owners_since`]), whatever spec it is about, and
/// each other that [`open_about_run`] gives, by the one test both read ([`is_about_the_run`]). `read` is
/// any it reads.
pub fn open_for_a_person(read: &[Event], root: &Path) -> Vec<Asked> {
    let is_about_it = is_about_the_run(read, root);
    let mut open = open(read);
    open.retain(|asked| {
        asked.the_owners_since().is_some() || is_about_it.as_ref().is_some_and(|is| is(asked))
    });
    open
}

/// What [`asked`] needs of the log on `stream`: every decision of it, whichever run recorded it,
/// and, when one of them makes a claim, the current run's own events beside them
/// ([`crate::run::read::read_run`]), which say what that claim holds.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn read_log(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, StoreError> {
    let decisions = crate::run::read_decisions(store, stream)?;
    let claims = |event: &Event| payload(event).is_some_and(|p| claimed_on(event, &p).is_some());
    if decisions.iter().any(claims) {
        return crate::run::read::read_run(store, stream);
    }
    Ok(decisions)
}

/// Those of `questions` about the spec at `spec` ([`is_about`]), in order.
pub fn about(mut questions: Vec<Asked>, spec: &str, root: &Path) -> Vec<Asked> {
    questions.retain(|asked| is_about(asked, spec, root));
    questions
}

/// Whether `event` is a question: a `DecisionMade` with an id whose `question` holds every part.
pub fn is_question(event: &Event) -> bool {
    payload(event).is_some_and(|payload| read_question(event, &payload).is_some())
}

/// The id of the question the record `event` states or answers, as [`asked`] reads it, beside the path of
/// the spec it is about where `event` states it; `None` for a record that does neither.
#[cfg(any(feature = "store", not(feature = "core")))]
pub(crate) fn question_on(event: &Event) -> Option<(String, Option<String>)> {
    let payload = payload(event)?;
    match read_question(event, &payload) {
        Some(stated) => Some((stated.id, Some(stated.question.spec))),
        None => read_answer(event, &payload).map(|(question, _)| (question, None)),
    }
}

/// Whether `event` is a question ([`is_question`]), an answer to one, a `DecisionMade` with an id
/// whose `answer` is whole and which no run's spawn stamped, or a claim on one already asked, a
/// `DecisionMade` with an id whose `claim` names the question, whatever ground it shows.
pub fn concerns_a_question(event: &Event) -> bool {
    payload(event).is_some_and(|payload| {
        read_question(event, &payload).is_some()
            || read_answer(event, &payload).is_some()
            || claimed_on(event, &payload).is_some()
    })
}

/// [`crate::eventstore::EventStore::read_question_records`] answered from the type read alone: every
/// `DecisionMade` on `stream`, less each that concerns no question. The read of a backend that keeps
/// no index of those records.
pub fn question_records_by_type(
    store: &dyn crate::eventstore::EventStore,
    stream: &str,
) -> Result<Vec<Event>, crate::eventstore::Error> {
    let mut decisions = crate::run::read_decisions(store, stream)?;
    decisions.retain(concerns_a_question);
    Ok(decisions)
}

/// Whether `event` is an answer that says something, and so settles its question.
#[cfg(any(feature = "store", not(feature = "core")))]
pub(crate) fn settles(event: &Event) -> bool {
    payload(event)
        .and_then(|payload| read_answer(event, &payload))
        .is_some_and(|(_, answer)| answer.settles())
}

/// The id of the question the `DecisionMade` `event` of `payload` claims on, and its `claim`: the
/// question it raises, or the one `claim` names. `None` for one that claims nothing, has no id or
/// names no question.
fn claimed_on<'a>(event: &Event, payload: &'a Value) -> Option<(String, &'a Value)> {
    let claim = carried(payload, CLAIM_KEY)?;
    let id = said(payload, "id")?;
    let question = match read_question(event, payload) {
        Some(_) => id,
        None => said(claim, "question")?,
    };
    Some((question, claim))
}

/// The one renderer of a question, through [`QUESTION_LINE`]: its id, who asked, [`QUESTION_PIECE`]
/// when it was raised on a piece, when in UTC ([`utc`]), its spec, summary and quoted words, each
/// choice as a numbered [`QUESTION_CHOICE`], the one it recommends, while it is open whose it is
/// ([`QUESTION_THE_OWNERS`], [`QUESTION_THE_ORCHESTRATORS`]), and each of its answers
/// ([`answer_line`]) and then each claim on it ([`claim_line`]) in the order recorded, then, once for
/// each piece those claims hold, what any answer does ([`ANY_ANSWER_DOES`]). Its words and theirs
/// print as given.
pub fn line(asked: &Asked) -> String {
    let piece = (asked.piece.as_deref()).map_or_else(String::new, |piece| {
        fill(QUESTION_PIECE, &[("piece", piece)])
    });
    let choices = (asked.question.choices.iter().zip(1..))
        .map(|(choice, n)| {
            fill(
                QUESTION_CHOICE,
                &[
                    ("n", &n.to_string()),
                    ("choice", &choice.choice),
                    ("leads_to", &choice.leads_to),
                ],
            )
        })
        .collect::<Vec<_>>()
        .join("; ");
    let whose = match asked.the_owners_since() {
        Some(since) => fill(QUESTION_THE_OWNERS, &[("since", &utc(since))]),
        None if asked.is_open() => QUESTION_THE_ORCHESTRATORS.to_string(),
        None => String::new(),
    };
    let stands = asked.standing();
    let answers: String = (asked.answers.iter())
        .map(|answer| answer_line(answer, stands))
        .collect();
    let claims: String = asked.claims.iter().map(claim_line).collect();
    let does: String = (asked.held().into_iter())
        .map(|piece| fill(ANY_ANSWER_DOES, &[("piece", piece)]))
        .collect();
    fill(
        QUESTION_LINE,
        &[
            ("id", &asked.id),
            ("by", &asked.by),
            ("piece", &piece),
            ("at", &utc(asked.at)),
            ("spec", &asked.question.spec),
            ("summary", &asked.summary),
            ("quote", &asked.question.quote),
            ("choices", &choices),
            ("recommends", &asked.question.recommends),
            ("whose", &whose),
            ("answers", &answers),
            ("claims", &claims),
            ("does", &does),
        ],
    )
}

/// `answer` on its question's [`line`], with who and when, a line of the owner's passed on by when and in which
/// clone he typed it ([`ANSWER_TYPED_IN`]): an "I don't know" through
/// [`ANSWER_UNKNOWN_LINE`], a handing over to the owner with its reason through [`ANSWER_HANDED_LINE`],
/// any other through [`ANSWER_LINE`], marked [`ANSWER_REPLACED`] when it is not the one that `stands`, whichever
/// was recorded first.
fn answer_line(answer: &Answer, stands: Option<&Answer>) -> String {
    let typed = answer.his.as_ref();
    let typed = typed.and_then(|typed| Some((typed.at, typed.clone.as_ref()?)));
    let at = match typed {
        Some((at, (clone, host))) => {
            let typed = [("at", &*utc(at)), ("clone", clone), ("host", host)];
            fill(ANSWER_TYPED_IN, &typed)
        }
        None => utc(answer.at),
    };
    let (id, by, at) = (("id", &*answer.id), ("by", &*answer.by), ("at", &*at));
    let says = match &answer.form {
        Form::Says(says) => says,
        Form::Unknown => return fill(ANSWER_UNKNOWN_LINE, &[id, by, at]),
        Form::ForTheOwner(why) => return fill(ANSWER_HANDED_LINE, &[id, by, at, ("why", why)]),
    };
    let replaced = if stands == Some(answer) {
        ""
    } else {
        ANSWER_REPLACED
    };
    fill(
        ANSWER_LINE,
        &[id, by, at, ("says", says), ("replaced", replaced)],
    )
}

/// `claim` on its question's [`line`], through [`CLAIM_LINE`]: who made it, for which piece when it
/// is for one, when, its [`claim_state`] and its ground ([`ground_shown`]).
fn claim_line(claim: &Claim) -> String {
    let piece = (claim.piece.as_deref())
        .map_or_else(String::new, |piece| fill(CLAIM_PIECE, &[("piece", piece)]));
    fill(
        CLAIM_LINE,
        &[
            ("id", &claim.id),
            ("piece", &piece),
            ("by", &claim.by),
            ("at", &utc(claim.at)),
            ("state", &claim_state(claim)),
            ("ground", &ground_shown(claim)),
        ],
    )
}

/// THE THREE THINGS a claim is said to do: hold its piece ([`CLAIM_HOLDS`]), hold none and why
/// ([`CLAIM_HOLDS_NONE`]), or be not yet decided and what decides it ([`CLAIM_AWAITS_VERDICT`],
/// [`CLAIM_AWAITS_LANDING`]);
/// then, once a final verdict decided it, that it was upheld ([`CLAIM_UPHELD`]) or not mentioned
/// ([`CLAIM_NOT_MENTIONED`]). One it turned down says so as why it holds none.
fn claim_state(claim: &Claim) -> String {
    let said = match claim.judged {
        Some(Judged::Upheld) => CLAIM_UPHELD,
        Some(Judged::NotMentioned) => CLAIM_NOT_MENTIONED,
        Some(Judged::TurnedDown) | None => "",
    };
    claim_holds(claim) + said
}

/// What `claim` holds now, the first part of its [`claim_state`].
fn claim_holds(claim: &Claim) -> String {
    let piece = [("piece", claim.piece.as_deref().unwrap_or_default())];
    let unheld = match claim.state {
        ClaimState::Holds => return fill(CLAIM_HOLDS, &piece),
        ClaimState::AwaitsVerdict => return fill(CLAIM_AWAITS_VERDICT, &piece),
        ClaimState::AwaitsLanding => return fill(CLAIM_AWAITS_LANDING, &piece),
        ClaimState::HoldsNone(unheld) => unheld,
    };
    let why = match unheld {
        Unheld::NoGround(lacks) => fill(CLAIM_NONE_NO_GROUND, &[("lacks", lacks)]),
        Unheld::OtherRun => CLAIM_NONE_OTHER_RUN.to_string(),
        Unheld::Answered => CLAIM_NONE_ANSWERED.to_string(),
        Unheld::NotBuilder => CLAIM_NONE_NOT_BUILDER.to_string(),
        Unheld::NoPiece => CLAIM_NONE_NO_PIECE.to_string(),
        Unheld::OnNoPiece => CLAIM_NONE_ON_NO_PIECE.to_string(),
        Unheld::Landed => fill(CLAIM_NONE_LANDED, &piece),
        Unheld::TurnedDown => CLAIM_NONE_TURNED_DOWN.to_string(),
        Unheld::WentOn => fill(CLAIM_NONE_WENT_ON, &piece),
    };
    fill(CLAIM_HOLDS_NONE, &[("why", &why)])
}

/// The ground `claim` shows, its words as given, or nothing for one that shows none.
fn ground_shown(claim: &Claim) -> String {
    match &claim.ground {
        None => String::new(),
        Some(Ground::Contradiction(texts)) => {
            let texts: Vec<String> = (texts.iter())
                .map(|text| fill(CLAIM_TEXT, &[("quote", &text.quote), ("at", &text.at)]))
                .collect();
            fill(CLAIM_CONTRADICTION, &[("texts", &texts.join(", against "))])
        }
        Some(Ground::Forces(forces)) => fill(CLAIM_FORCES, &[("forces", forces)]),
        Some(Ground::Harm(harm)) => fill(CLAIM_HARM, &[("harm", harm)]),
        Some(Ground::Unclear { quote, readings }) => {
            let readings: Vec<String> = (readings.iter().zip(1..))
                .map(|(reading, n)| {
                    fill(
                        CLAIM_READING,
                        &[("n", &n.to_string()), ("reading", reading)],
                    )
                })
                .collect();
            let slots = [("quote", &**quote), ("readings", &readings.join("; "))];
            fill(CLAIM_UNCLEAR, &slots)
        }
    }
}

/// What whoever made the claim `event` carries is told of it at once, on one line ([`unbroken`]):
/// what it holds now ([`CLAIM_TOLD`], [`claim_state`]), or, when the log cannot be
/// read back, that the claim is recorded and why its hold is not known ([`CLAIM_UNREAD`]). `None`,
/// and `read` not called, for an event that claims nothing. `read` reads the log `event` was just
/// appended to, as [`read_log`] does.
pub fn told_of_claim(
    event: &Event,
    read: impl FnOnce() -> Result<Vec<Event>, String>,
) -> Option<String> {
    let payload = payload(event)?;
    let (question, _) = claimed_on(event, &payload)?;
    let told = |text, slot, value| said_of_question(&question, text, slot, value);
    let read = match read() {
        Ok(read) => read,
        Err(why) => return Some(told(CLAIM_UNREAD, "why", &why)),
    };
    let id = said(&payload, "id")?;
    let asked = asked(&read);
    let on = asked.iter().find(|asked| asked.id == question)?;
    let claim = on.claims.iter().rfind(|claim| claim.id == id)?;
    Some(told(CLAIM_TOLD, "state", &claim_state(claim)))
}

/// `text` on one line ([`unbroken`]), said of the question `question`, its `slot` filled with `value`.
fn said_of_question(question: &str, text: &str, slot: &str, value: &str) -> String {
    unbroken(&fill(text, &[("question", question), (slot, value)]))
}

/// What an answer met (spec 202), read back from the log once it was recorded
/// ([`met_by_answer`]): what whoever gave it is told ([`told_of_answer`]), and what it freed.
pub struct Met {
    question: String,
    /// Whether it says something, and so settles its question.
    settles: bool,
    /// What is told of each piece and claim, or why the log could not be read back.
    rows: Result<Vec<String>, String>,
    /// The run to bring back: it is not going, and the answer left a piece of it with no open
    /// question.
    pub frees: Option<Freed>,
}

/// A run that is not going, a piece of which an answer left with no open question that holds it, or
/// still may ([`left_open`]), and when the first claim so freed was made.
pub struct Freed {
    pub run: RunState,
    pub claimed_at: SystemTime,
}

/// What the answer the `DecisionMade` payload `record`, recorded at the position `at`, carries met:
/// for each piece its question held then, or could come to hold, that the piece is going or what it
/// still waits for ([`piece_told`]), or, of a claim that holds none now or is not yet decided, its
/// [`claim_state`], with any other open question on its piece. Of a claim another run made, whoever
/// answers its question first is told whose it is and what sets its piece going there, for a run of
/// another clone ([`ANSWER_OTHER_CLONE`]), and else that nothing does ([`ANSWER_OTHER_RUN`]); it frees
/// nothing. `None` for a record that answers nothing or hands its question to the owner, which ends no
/// wait, `read` not called, and for a question no piece waited for.
///
/// AN ANSWER BRINGS BACK A RUN THAT IS NOT GOING: where the run is held or `driven` says no driver is
/// at work on it, one that leaves a piece with no open question frees it ([`Met::frees`]), for the
/// caller to bring back. One that leaves each piece another open question, and an "I don't know",
/// free nothing.
///
/// Which claims the answer meets is what they held as it was recorded, so a piece the run set going
/// before `read` read the log back is still told of. `read` reads the log the answer was just
/// appended to, as [`read_log`] does.
pub fn met_by_answer(
    record: &Value,
    at: Position,
    read: impl FnOnce() -> Result<Vec<Event>, String>,
    driven: impl FnOnce() -> bool,
) -> Option<Met> {
    let (question, form) = parse_answer(carried(record, ANSWER_KEY)?).ok()?;
    if matches!(form, Form::ForTheOwner(_)) {
        return None;
    }
    let settles = form.settles();
    let read = match read() {
        Ok(read) => read,
        Err(why) => {
            return Some(Met {
                question,
                settles,
                rows: Err(why),
                frees: None,
            })
        }
    };
    let on = |asked: &[Asked]| asked.iter().find(|asked| asked.id == question).cloned();
    let until = read.partition_point(|event| event.position <= at);
    let met = on(&asked(&read[..until]))?;
    let now = asked(&read);
    // Whether the question was open until this answer.
    let first = settles && met.answers.iter().filter(|a| a.settles()).count() == 1;
    let run = CurrentRun::of(&read, None);
    let going = run.state().hold.is_none() && driven();
    let mut rows: Vec<String> = Vec::new();
    // When each claim whose piece this answer leaves no open question was made.
    let mut freed: Vec<SystemTime> = Vec::new();
    for (met, claim) in met.claims.iter().zip(on(&now)?.claims) {
        let Some(piece) = claim.piece.as_deref() else {
            continue;
        };
        let left = left_open(&now, piece);
        let told = match (met.state, claim.state) {
            (ClaimState::HoldsNone(Unheld::OtherRun), _) if first => {
                let slots = [("claim", &*claim.id), ("piece", piece)];
                vec![match anothers(&read[..until], &claim) {
                    Some((run, clone)) => {
                        let whose = [("run", run), ("clone", clone)];
                        fill(ANSWER_OTHER_CLONE, &[slots, whose].concat())
                    }
                    None => fill(ANSWER_OTHER_RUN, &slots),
                }]
            }
            (ClaimState::HoldsNone(_), _) => continue,
            (_, ClaimState::Holds) => {
                vec![piece_told(piece, &run.still_waits_for(piece, &now), going)]
            }
            (_, ClaimState::HoldsNone(Unheld::WentOn)) => vec![piece_told(piece, &[], going)],
            (_, state) => {
                let slots = [("claim", &*claim.id), ("state", &claim_state(&claim))];
                let mut told = vec![fill(ANSWER_CLAIM, &slots)];
                if !left.is_empty() && !matches!(state, ClaimState::HoldsNone(_)) {
                    told.push(piece_told(piece, &left, going));
                }
                told
            }
        };
        if settles && left.is_empty() && claim.may_hold(piece) {
            freed.push(claim.at);
        }
        for row in told {
            if !rows.contains(&row) {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    let first_claim = freed.into_iter().min().filter(|_| !going);
    let frees = (first_claim.zip(run.state.into_inner()))
        .map(|(claimed_at, run)| Freed { run, claimed_at });
    Some(Met {
        question,
        settles,
        rows: Ok(rows),
        frees,
    })
}

/// The run and the clone's path the record of `claim` in `read` names, where that clone is not the one
/// the last of `read`, the answer, was given in. `None` for one that names no run or no clone.
fn anothers<'a>(read: &'a [Event], claim: &Claim) -> Option<(&'a str, &'a str)> {
    let makes_it = |event: &&Event| {
        let payload = (event.recorded_at == claim.at).then(|| payload(event));
        let payload = payload.flatten();
        payload.is_some_and(|payload| said(&payload, "id").as_deref() == Some(&*claim.id))
    };
    let record = read.iter().find(makes_it)?;
    let clone = clone_of(record)?;
    let ours = read.last().and_then(clone_of) == Some(clone);
    let run = record.meta.get(META_RUN_ID).filter(|_| !ours)?;
    Some((run, clone.0))
}

/// WHAT WHOEVER ANSWERS IS TOLD at once (spec 202), on one line ([`unbroken`]), of what the answer
/// `met` ([`ANSWER_TOLD`], [`ANSWER_UNKNOWN_TOLD`]), ending, where the run it freed was to be brought
/// back, that it was (`brought_back`, [`ANSWER_BRINGS_BACK`]) or why the answer starts nothing
/// ([`ANSWER_STARTS_NOTHING`]). When the log could not be read back, that the answer is recorded and
/// why no more is known ([`ANSWER_UNREAD`]).
pub fn told_of_answer(met: &Met, brought_back: Option<Result<(), String>>) -> String {
    let told = |text, slot, value| said_of_question(&met.question, text, slot, value);
    let rows = match &met.rows {
        Ok(rows) => rows,
        Err(why) => return told(ANSWER_UNREAD, "why", why),
    };
    let became = brought_back.map(|back| match back {
        Ok(()) => ANSWER_BRINGS_BACK.to_string(),
        Err(why) => fill(ANSWER_STARTS_NOTHING, &[("why", &why)]),
    });
    let text = match met.settles {
        true => ANSWER_TOLD,
        false => ANSWER_UNKNOWN_TOLD,
    };
    let rows: Vec<&str> = rows.iter().chain(&became).map(String::as_str).collect();
    told(text, "told", &rows.join("; "))
}

/// What whoever answered is told of the piece `piece`: each of `what` it still waits for
/// ([`ANSWER_PIECE_WAITS`]); with none, that it is going ([`ANSWER_PIECE_GOING`]), or, when the run is
/// not `going`, that it goes on once the run does ([`ANSWER_PIECE_GOES_ON`]).
fn piece_told(piece: &str, what: &[String], going: bool) -> String {
    let text = match what.is_empty() {
        false => ANSWER_PIECE_WAITS,
        true if going => ANSWER_PIECE_GOING,
        true => ANSWER_PIECE_GOES_ON,
    };
    fill(text, &[("piece", piece), ("what", &what.join(", for "))])
}

/// [`line`] on one line ([`unbroken`]), for a list of questions.
pub fn one_line(asked: &Asked) -> String {
    unbroken(&line(asked))
}

/// What an agent started on a spec is told of the questions `asked` about it, through
/// [`QUESTIONS_ASKED`]: a [`QUESTIONS_ASKED_ROW`] each, in the order they were asked, none left out
/// for length and none joined to another. A row opens with the words of the answer that stands
/// ([`Asked::standing`]) or with [`QUESTIONS_ASKED_OPEN`], and its [`one_line`] follows whole, so
/// no word an asker wrote is where the block says what stands. Empty for none.
pub fn told(asked: &[Asked]) -> String {
    if asked.is_empty() {
        return String::new();
    }
    QUESTIONS_ASKED.to_string() + &asked.iter().map(told_row).collect::<String>()
}

/// The [`TOLD_ROW`] that tells of `question`, as [`told`] says it and as a seat of a spec's meeting is
/// handed it (`review::MeetingRecord::seat_prompt`).
pub(crate) fn told_row(question: &Asked) -> String {
    fill(TOLD_ROW, &[("told", &told_words(question))])
}

/// The [`QUESTIONS_ASKED_ROW`] of `question`, as [`told`] says it, and as an agent already at work is
/// told of an answer to it ([`crate::telling`]).
pub(crate) fn told_words(question: &Asked) -> String {
    let says = question.standing().and_then(|answer| answer.form.says());
    let stands = says.map_or_else(
        || QUESTIONS_ASKED_OPEN.to_string(),
        |says| fill(QUESTIONS_ASKED_STANDS, &[("says", &unbroken(says))]),
    );
    fill(
        QUESTIONS_ASKED_ROW,
        &[("stands", &stands), ("question", &one_line(question))],
    )
}

/// The questions of `asked` whose answers the piece `piece` went on with ([`Unheld::WentOn`]), a
/// [`QUESTIONS_ASKED_ROW`] each, in the order they were asked.
pub fn went_on_with(asked: &[Asked], piece: &str) -> String {
    claimed_so(asked, |claim| claim.went_on(piece))
        .map(told_row)
        .collect()
}

/// What an adjudicator is told of the claims on `piece` its verdict decides, those of `asked` that
/// wait for it ([`ClaimState::AwaitsVerdict`]), and how its verdict line decides each, through
/// [`CLAIMS_TO_DECIDE`]: a [`CLAIMS_TO_DECIDE_ROW`] for each question with one, in the order they
/// were asked, the claims' ids ahead of its [`one_line`]. Empty for none.
pub fn to_decide(asked: &[Asked], piece: &str) -> String {
    let waits = |claim: &&Claim| {
        claim.state == ClaimState::AwaitsVerdict && claim.piece.as_deref() == Some(piece)
    };
    let rows: String = (asked.iter())
        .filter_map(|question| {
            let waiting = question.claims.iter().filter(waits);
            let ids: Vec<String> = waiting.map(|claim| unbroken(&claim.id)).collect();
            let slots = [
                ("claims", &*ids.join(", ")),
                ("question", &one_line(question)),
            ];
            (!ids.is_empty()).then(|| fill(CLAIMS_TO_DECIDE_ROW, &slots))
        })
        .collect();
    if rows.is_empty() {
        return rows;
    }
    fill(CLAIMS_TO_DECIDE, &[("piece", piece)]) + &rows
}

/// The entry of `asked`, an open question that is the owner's, where what needs a person is listed (spec
/// 241): its [`one_line`], then what follows while nobody answers it, the pieces of the run its claims hold
/// ([`QUESTION_WAITED_ON`]) or that none waits on it ([`QUESTION_WAITED_ON_BY_NONE`]).
pub fn owners_entry(asked: &Asked) -> String {
    let pieces = asked.held_by_name();
    let waits = match pieces.is_empty() {
        true => QUESTION_WAITED_ON_BY_NONE.to_string(),
        false => unbroken(&fill(QUESTION_WAITED_ON, &[("pieces", &pieces)])),
    };
    one_line(asked) + &waits
}

/// The line of an open question where what is owed is listed, through [`QUESTION_OWED_LINE`]: its
/// age at `now` in whole seconds, 0 for one recorded later, then its [`one_line`].
pub fn owed_line(asked: &Asked, now: SystemTime) -> String {
    fill(
        QUESTION_OWED_LINE,
        &[
            ("age", &age_at(asked.at, now).as_secs().to_string()),
            ("question", &one_line(asked)),
        ],
    )
}

/// The emit guard's question step, which every emit surface runs through `check_emit`. It judges a
/// `DecisionMade` carrying `question` ([`refuse_a_question`]), `answer` ([`refuse_an_answer`]) or
/// `claim` ([`refuse_a_claim`]), one carrying several as the first of them, and passes every other
/// record. `held` reads the decisions,
/// lessons and findings the log holds under an id, and is called only for a record whose own shape
/// passes. `run` is the one read of the run `check_emit` makes for a stamped emit, `None` for the
/// operator's. `decisions` reads a log holding every `DecisionMade`, and is called only for a
/// question the operator restates, one handed to the owner and an answer that is not the owner's own.
pub fn refuse_emit(
    event: &Event,
    run: Option<&[Event]>,
    held: impl Fn(&str) -> Result<Vec<Event>, String>,
    decisions: impl Fn() -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let Some(payload) = payload(event) else {
        return Ok(());
    };
    if let Some(question) = carried(&payload, QUESTION_KEY) {
        refuse_a_question(event, &payload, question, run, held, decisions)
    } else if let Some(answer) = carried(&payload, ANSWER_KEY) {
        refuse_an_answer(event, &payload, answer, held, decisions)
    } else if let Some(claim) = carried(&payload, CLAIM_KEY) {
        refuse_a_claim(event, &payload, claim, held)
    } else {
        Ok(())
    }
}

/// The refusal `text` of the record shown as `id`, its `slot` filled with `value`.
fn refusal(id: &str, text: &str, slot: &str, value: &str) -> Result<(), String> {
    Err(fill(text, &[("id", id), (slot, value)]))
}

/// THE QUESTION RULE, for any writer: it refuses one with a blank id or lacking a part ([`parse`]),
/// naming the first it lacks ([`QUESTION_REFUSED_LACKS`]); then one that also carries `answer`, or
/// `governs`, `supersedes` or `owed`, through which it would read as a ruling
/// ([`QUESTION_REFUSED_RULES`]); then one whose id a record that is no question holds, whichever run
/// recorded it, since the two would read as one ([`QUESTION_REFUSED_HELD`]); then, given `run`, one
/// whose id a question recorded before the run's start holds, since [`asked`] would restate that
/// one ([`QUESTION_REFUSED_REPLACES`]), which the operator may do to any open question; then one
/// restating a question an answer stands for, since that answer was given to the words the question
/// has ([`QUESTION_REFUSED_ANSWERED`]). A `claim` beside it is refused for nothing: one that holds
/// no piece leaves the question standing, and whoever made it is told ([`told_of_claim`]).
fn refuse_a_question(
    event: &Event,
    payload: &Value,
    question: &Value,
    run: Option<&[Event]>,
    held: impl Fn(&str) -> Result<Vec<Event>, String>,
    decisions: impl Fn() -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let shown = shown_id(event);
    let refused = |text, slot, value| refusal(&shown, text, slot, value);
    let Some(id) = said(payload, "id") else {
        return refused(QUESTION_REFUSED_LACKS, "part", "id");
    };
    if let Err(part) = parse(question) {
        return refused(QUESTION_REFUSED_LACKS, "part", &part);
    }
    let field = (carried(payload, ANSWER_KEY).map(|_| ANSWER_KEY)).or_else(|| ruling_key(payload));
    if let Some(field) = field {
        return refused(QUESTION_REFUSED_RULES, "field", field);
    }
    let holders = held(&id)?;
    if let Some(holder) = holders.iter().find(|holder| !is_question(holder)) {
        return refused(QUESTION_REFUSED_HELD, "type", &holder.type_);
    }
    let start = run.and_then(current_run_start);
    if start.is_some_and(|start| holders.iter().any(|q| q.position < start.position)) {
        return Err(fill(QUESTION_REFUSED_REPLACES, &[("id", &shown)]));
    }
    if holders.is_empty() {
        return Ok(());
    }
    let asked = match run {
        Some(events) => asked(events),
        None => asked(&decisions()?),
    };
    if asked.iter().any(|q| q.id == id && !q.is_open()) {
        return Err(fill(QUESTION_REFUSED_ANSWERED, &[("id", &shown)]));
    }
    Ok(())
}

/// THE ANSWER RULE: only the orchestrator or a person answers, so it refuses any answer a run's
/// spawn stamped, whatever its shape and whatever name it gives ([`ANSWER_REFUSED_SPAWN`]); then
/// one with a blank id or lacking a part ([`parse_answer`]), naming the first it lacks
/// ([`ANSWER_REFUSED_LACKS`]); then one that also carries `claim`, or `governs`, `supersedes` or
/// `owed`, through which it would do more than settle its question ([`ANSWER_REFUSED_RULES`]); then one whose id any
/// record holds, an earlier answer included ([`ANSWER_REFUSED_HELD`]); then one naming an id no
/// question was raised under, a later ruling's under that id hiding none
/// ([`ANSWER_REFUSED_NO_QUESTION`]); then one that hands the owner a question an answer stands for, which
/// is nobody's, naming that answer ([`ANSWER_REFUSED_STANDS`]); then any other that is not the owner's own
/// ([`read_answer`]), an "I don't know" included, to a question an answer of his stands for, naming his
/// ([`ANSWER_REFUSED_HIS`]).
fn refuse_an_answer(
    event: &Event,
    payload: &Value,
    answer: &Value,
    held: impl Fn(&str) -> Result<Vec<Event>, String>,
    decisions: impl Fn() -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let shown = shown_id(event);
    let refused = |text, slot, value| refusal(&shown, text, slot, value);
    if stamp(event).is_some() {
        return Err(fill(ANSWER_REFUSED_SPAWN, &[("id", &shown)]));
    }
    let Some(id) = said(payload, "id") else {
        return refused(ANSWER_REFUSED_LACKS, "part", ANSWER_PART_ID);
    };
    let (question, form) = match parse_answer(answer) {
        Ok(read) => read,
        Err(part) => return refused(ANSWER_REFUSED_LACKS, "part", part),
    };
    let field = (carried(payload, CLAIM_KEY).map(|_| CLAIM_KEY)).or_else(|| ruling_key(payload));
    if let Some(field) = field {
        return refused(ANSWER_REFUSED_RULES, "field", field);
    }
    refuse_ids(
        &shown,
        &id,
        &question,
        held,
        [ANSWER_REFUSED_HELD, ANSWER_REFUSED_NO_QUESTION],
    )?;
    let hands_over = matches!(form, Form::ForTheOwner(_));
    let is_his = read_answer(event, payload).is_some_and(|(_, answer)| answer.his.is_some());
    if is_his && !hands_over {
        return Ok(());
    }
    let asked = asked(&decisions()?);
    let on = asked.iter().find(|asked| asked.id == question);
    let stands = on.and_then(Asked::standing);
    let Some(stands) = stands.filter(|stands| hands_over || stands.his.is_some()) else {
        return Ok(());
    };
    let text = match hands_over {
        true => ANSWER_REFUSED_STANDS,
        false => ANSWER_REFUSED_HIS,
    };
    let [question, answer] = [&question, &stands.id].map(|id| debug_escaped(id));
    let slots = [
        ("id", &*shown),
        ("question", &question),
        ("answer", &answer),
    ];
    Err(fill(text, &slots))
}

/// THE RULE ON A CLAIM MADE ON A QUESTION ALREADY ASKED, for any writer: it refuses one with a
/// blank id or naming no question ([`CLAIM_REFUSED_LACKS`]); then one that also carries `governs`,
/// `supersedes` or `owed`, through which it would read as a ruling ([`CLAIM_REFUSED_RULES`]); then
/// one whose ids [`refuse_ids`] refuses ([`CLAIM_REFUSED_HELD`], [`CLAIM_REFUSED_NO_QUESTION`]). It
/// refuses none for its ground: a claim that holds no piece lands and says so.
fn refuse_a_claim(
    event: &Event,
    payload: &Value,
    claim: &Value,
    held: impl Fn(&str) -> Result<Vec<Event>, String>,
) -> Result<(), String> {
    let shown = shown_id(event);
    let refused = |text, slot, value| refusal(&shown, text, slot, value);
    let Some(id) = said(payload, "id") else {
        return refused(CLAIM_REFUSED_LACKS, "part", ANSWER_PART_ID);
    };
    let Some(question) = said(claim, "question") else {
        return refused(CLAIM_REFUSED_LACKS, "part", ANSWER_PART_QUESTION);
    };
    if let Some(field) = ruling_key(payload) {
        return refused(CLAIM_REFUSED_RULES, "field", field);
    }
    refuse_ids(
        &shown,
        &id,
        &question,
        held,
        [CLAIM_REFUSED_HELD, CLAIM_REFUSED_NO_QUESTION],
    )
}

/// The ids of a record made to a question, an answer or a claim on it: refused by the first of
/// `refusals` when any record holds its own `id`, `shown` as a refusal prints it, and by the second
/// when no question was raised under the id `question` it names, a later ruling's under that id
/// hiding none.
fn refuse_ids(
    shown: &str,
    id: &str,
    question: &str,
    held: impl Fn(&str) -> Result<Vec<Event>, String>,
    [is_held, asks_none]: [&str; 2],
) -> Result<(), String> {
    if let Some(holder) = held(id)?.first() {
        return Err(fill(is_held, &[("id", shown), ("type", &holder.type_)]));
    }
    if !held(question)?.iter().any(is_question) {
        let question = debug_escaped(question);
        return Err(fill(asks_none, &[("id", shown), ("question", &question)]));
    }
    Ok(())
}

/// The first key of a ruling `payload` carries, of `governs`, `supersedes` and `owed`: one whose
/// value is not null, an empty text, which names no decision ([`superseded`]), or an empty list.
/// `resolves` is none of them: it closes the meeting on a spec's text only beside a `governs` naming
/// the spec ([`crate::review::meeting`]), so alone it rules nothing.
fn ruling_key(payload: &Value) -> Option<&'static str> {
    let rules = |key: &&str| match carried(payload, key) {
        None => false,
        Some(Value::String(named)) => superseded(named).is_some(),
        Some(Value::Array(named)) => !named.is_empty(),
        Some(_) => true,
    };
    ["governs", "supersedes", "owed"].into_iter().find(rules)
}

/// The id `event` gives ([`graph_node_id`]) as a refusal shows it ([`debug_escaped`]), empty for one
/// that is not text.
fn shown_id(event: &Event) -> String {
    debug_escaped(&graph_node_id(event).unwrap_or_default())
}

/// The one read of a `DecisionMade` of `payload` as a question: `None` for one that carries no
/// `question`, has no id or lacks a part ([`parse`]).
fn read_question(event: &Event, payload: &Value) -> Option<Asked> {
    let spawn = stamp(event);
    let question = parse(carried(payload, QUESTION_KEY)?).ok()?;
    Some(Asked {
        id: said(payload, "id")?,
        summary: said(payload, "summary").unwrap_or_default(),
        stated: vec![Stated {
            position: event.position,
            spec: question.spec.clone(),
        }],
        question,
        by: by(event, payload),
        piece: spawn.and_then(unit_of).map(str::to_string),
        run: (spawn.and_then(|_| said_run(event)?)).map(str::to_string),
        to_the_owner: spawn.is_none() && event.meta.contains_key(META_TO_THE_OWNER),
        at: event.recorded_at,
        answers: Vec::new(),
        claims: Vec::new(),
    })
}

/// `event`, about to be recorded, marked as the owner's to answer where it is a question raised at a
/// terminal ([`META_TO_THE_OWNER`]), and as it is where it is no question or a run's spawn stamped it.
pub fn raised_to_the_owner(event: Event) -> Event {
    match stamp(&event).is_none() && is_question(&event) {
        true => event.with_meta(META_TO_THE_OWNER, "true"),
        false => event,
    }
}

/// Who wrote the `DecisionMade` `event` of `payload`: the agent its stamps name ([`stamped_by`]), or
/// the [`name`] it gives.
fn by(event: &Event, payload: &Value) -> String {
    stamped_by(event).map_or_else(|| name(payload), str::to_string)
}

/// The agent the stamps of `event` name as its writer: the actor stamped on it, else the role of its
/// spawn ([`stamp`]).
pub fn stamped_by(event: &Event) -> Option<&str> {
    let actor = event.meta.get(META_ACTOR).map(String::as_str);
    actor
        .filter(|actor| !actor.is_empty())
        .or_else(|| stamp(event).map(spawn_role))
}

/// Who recorded `event`: the agent its stamps name ([`stamped_by`]), else `by`, the name its body gives,
/// else rigger where it is rigger's own ([`riggers_own`]).
#[cfg(any(feature = "store", not(feature = "core")))]
pub(crate) fn recorded_by<'a>(event: &'a Event, by: Option<&'a str>) -> Option<&'a str> {
    stamped_by(event).or(by).or_else(|| riggers_own(event))
}

/// Whether whoever drives a run made `event` at a terminal, its operator or an orchestrator: its stamps
/// name no agent and it is not rigger's own. The name its body gives says nothing of it.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn is_the_operators(event: &Event) -> bool {
    recorded_by(event, None).is_none()
}

/// Whose the decision `event` is: the owner's where it is an answer of his ([`read_answer`]), whoever passed it
/// on, else who recorded it ([`recorded_by`]), else the orchestrator whose terminal it was made at, `None` where
/// nothing says.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn recorder_of(event: &Event) -> Option<String> {
    let body = payload(event);
    let answer = body.as_ref().and_then(|body| read_answer(event, body));
    if let Some((_, answer)) = answer.filter(|(_, answer)| answer.his.is_some()) {
        return Some(answer.by);
    }
    let named = body.and_then(|body| said(&body, "by"));
    let by = recorded_by(event, named.as_deref()).map(str::to_string);
    by.or_else(|| Some(orchestrator_of(event)).filter(|name| !name.is_empty()))
}

/// What `event` holds where it is a `DecisionMade` made at a terminal, `None` for a run's spawn's and
/// for a record of any other type.
pub(crate) fn made_at_a_terminal(event: &Event) -> Option<Value> {
    stamp(event).is_none().then(|| payload(event))?
}

/// The one read of a `DecisionMade` of `payload` as an answer, beside the id of the question it
/// names: `None` for one that carries no `answer`, has no id or lacks a part ([`parse_answer`]),
/// and for one a run's spawn stamped, which the guard refuses and no reader takes should it reach
/// the log another way. WHICH ANSWERS ARE THE OWNER'S is decided here alone (spec 241): a word of his that an
/// orchestrator passed on ([`passed_on_at`]), and one whose `by` reads "owner" or "the owner", in any case of
/// letters.
fn read_answer(event: &Event, payload: &Value) -> Option<(String, Answer)> {
    if stamp(event).is_some() {
        return None;
    }
    let (question, form) = parse_answer(carried(payload, ANSWER_KEY)?).ok()?;
    let by = name(payload);
    let is_his_name = ["owner", "the owner"].contains(&&*by.trim().to_lowercase());
    let his = match passed_on_at(payload) {
        Some(at) => Some(Typed {
            at,
            clone: clone_of(event).map(owned),
        }),
        None => is_his_name.then_some(Typed {
            at: event.recorded_at,
            clone: None,
        }),
    };
    let answer = Answer {
        id: said(payload, "id")?,
        position: event.position,
        form,
        by: match his {
            Some(_) => QUESTION_OWNER.to_string(),
            None => by,
        },
        at: event.recorded_at,
        his,
    };
    Some((question, answer))
}

/// When the owner typed the line that the `DecisionMade` of `payload` passes on as his word, as
/// [`crate::messages::sent`] records it, `None` for any other record. It is read by its keys, since that module
/// is in no `core` lane and this fold is.
fn passed_on_at(payload: &Value) -> Option<SystemTime> {
    SystemTime::deserialize(payload.pointer("/message/passes/at")?).ok()
}

/// The `answer` that says `says` to the question `question`, as [`parse_answer`] reads it.
pub fn answer_saying(question: &str, says: &str) -> Value {
    serde_json::json!({"question": question, "says": says})
}

/// The id of the question the `DecisionMade` of `payload` answers, `None` where it answers none.
#[cfg(any(feature = "store", not(feature = "core")))]
pub(crate) fn question_answered(payload: &Value) -> Option<String> {
    let (question, _) = parse_answer(carried(payload, ANSWER_KEY)?).ok()?;
    Some(question)
}

/// The payload of a `DecisionMade`; `None` for any other event, and one that does not decode.
pub(crate) fn payload(event: &Event) -> Option<Value> {
    (event.type_ == TYPE_DECISION_MADE)
        .then(|| event.decode())
        .flatten()
}

/// What `object` carries under `key`, a `null` read as an absent one.
pub(crate) fn carried<'a>(object: &'a Value, key: &str) -> Option<&'a Value> {
    object.get(key).filter(|value| !value.is_null())
}

/// The spawn stamped on `event`; `None` for an unstamped one, the terminal's.
pub(crate) fn stamp(event: &Event) -> Option<&str> {
    let spawn = event.meta.get(META_SPAWN)?;
    (!spawn.is_empty()).then_some(spawn)
}

/// The name an unstamped record gives in its `by`, or [`QUESTION_NO_NAME`].
fn name(payload: &Value) -> String {
    said(payload, "by").unwrap_or_else(|| QUESTION_NO_NAME.to_string())
}

/// THE ANSWER'S SHAPE: the id of the question `answer` names, and its [`Form`]; or the first part it
/// lacks: the question's id, then exactly one of `says` and `for_the_owner`, each text that is not
/// blank, and `unknown`, which is `true`. `says` spelled as "I don't know", by its letters whatever
/// their case, is one, since those words settle nothing.
fn parse_answer(answer: &Value) -> Result<(String, Form), &'static str> {
    let question = said(answer, "question").ok_or(ANSWER_PART_QUESTION)?;
    let text = |key| said(answer, key).ok_or(ANSWER_PART_FORM);
    let is_unknown = |says: &str| {
        let letters = says.chars().filter(|c| c.is_alphabetic());
        letters.flat_map(char::to_lowercase).eq("idontknow".chars())
    };
    let forms = ["says", "unknown", "for_the_owner"].map(|key| carried(answer, key));
    let form = match forms {
        [Some(_), None, None] => match text("says")? {
            says if is_unknown(&says) => Form::Unknown,
            says => Form::Says(says),
        },
        [None, Some(Value::Bool(true)), None] => Form::Unknown,
        [None, None, Some(_)] => Form::ForTheOwner(text("for_the_owner")?),
        _ => return Err(ANSWER_PART_FORM),
    };
    Ok((question, form))
}

/// THE GROUND `claim` shows, or what it lacks to show the one it names, a `CLAIM_LACKS_` text: a
/// contradiction by both its texts, each quoted and with where it stands, or by the words that
/// force the break; harm by its name; unclear words by those words and two readings that differ.
fn parse_ground(claim: &Value) -> Result<Ground, &'static str> {
    let listed = |key: &str| claim.get(key).and_then(Value::as_array);
    match claim.get("ground").and_then(Value::as_str) {
        Some("contradiction") => {
            let cited = |text: &Value| {
                Some(Cited {
                    quote: said(text, "quote")?,
                    at: said(text, "at")?,
                })
            };
            let texts: Option<Vec<Cited>> =
                listed("texts").and_then(|texts| texts.iter().map(cited).collect());
            (texts
                .filter(|texts| texts.len() >= 2)
                .map(Ground::Contradiction))
            .or_else(|| said(claim, "forces").map(Ground::Forces))
            .ok_or(CLAIM_LACKS_CONTRADICTION)
        }
        Some("harm") => (said(claim, "harm").map(Ground::Harm)).ok_or(CLAIM_LACKS_HARM),
        Some("unclear") => {
            let readings: Vec<String> = (listed("readings").into_iter().flatten())
                .filter_map(|reading| words(reading.as_str()?))
                .collect();
            let differ = |first: &String| readings.iter().any(|r| r.trim() != first.trim());
            let quote = said(claim, "quote").filter(|_| readings.first().is_some_and(differ));
            quote
                .map(|quote| Ground::Unclear { quote, readings })
                .ok_or(CLAIM_LACKS_UNCLEAR)
        }
        _ => Err(CLAIM_LACKS_GROUND),
    }
}

/// THE SHAPE: `question` as a [`Question`], or the first part it lacks, in the order spec, quote,
/// choices, each choice's name and what it leads to, recommends. A part is lacking when it is
/// absent, blank or not text, and `recommends` also when it is none of the choices. It reads each
/// part by its key, so a question or a choice written as an array lacks every one.
fn parse(question: &Value) -> Result<Question, String> {
    let part = |key: &str| said(question, key).ok_or_else(|| key.to_string());
    let (spec, quote) = (part("spec")?, part("quote")?);
    let listed = question.get("choices").and_then(Value::as_array);
    let choices = (listed.filter(|listed| !listed.is_empty()))
        .ok_or("choices")?
        .iter()
        .enumerate()
        .map(|(n, choice)| {
            let part = |key: &str| said(choice, key).ok_or_else(|| format!("choices[{n}].{key}"));
            Ok(Choice {
                choice: part("choice")?,
                leads_to: part("leads_to")?,
            })
        })
        .collect::<Result<Vec<Choice>, String>>()?;
    let recommends = part("recommends")?;
    if !choices.iter().any(|choice| choice.choice == recommends) {
        return Err("recommends".to_string());
    }
    Ok(Question {
        spec,
        quote,
        choices,
        recommends,
    })
}

/// The text `object` holds under `key`, as given; `None` when it holds none, or only blanks.
pub(crate) fn said(object: &Value, key: &str) -> Option<String> {
    words(object.get(key)?.as_str()?)
}

/// `text` as given; `None` when it holds only blanks.
fn words(text: &str) -> Option<String> {
    (!text.trim().is_empty()).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::TYPE_LESSON_LEARNED;
    use crate::ledger::{
        TYPE_DAG_RECORDED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
        TYPE_UNIT_RESUMED, TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
    };
    use crate::prompt_surface::{CLAIM_LACKS_GROUND, CLAIM_LACKS_HARM};
    use crate::run::stamp::META_CLONE;
    use crate::run::TYPE_RUN_STARTED;
    use crate::spawn::{SpawnEvent, SpawnRequest, SpawnResult};
    use crate::test_support::{
        a_harm, a_question, already_asked, an_owed, an_unclear, answer_held_id_rows, answer_rows,
        answering, asking_about, at, broken_answer, claim_rows, claiming, claiming_an_answer,
        ev_at, ev_value, ground_rows, handing_over, held_id_rows, named, not_knowing, obligation,
        on_piece, positioned, question_rows, raising, run_started, stamped, told_line,
        waiting_hold, what_an_answer_does, ANSWER_ID, AS_SPACES, BREAKS_AND_CONTROLS, CLAIM_ID,
        QUESTION_ID,
    };
    use serde_json::json;
    use std::time::Duration;

    /// [`a_question`] as [`asked`] reads it, about `spec`.
    fn read_question(spec: &str) -> Question {
        let choice = |choice: &str, leads_to: &str| Choice {
            choice: choice.to_string(),
            leads_to: leads_to.to_string(),
        };
        Question {
            spec: spec.to_string(),
            quote: "holds no work".to_string(),
            choices: vec![
                choice("wait", "the piece stops"),
                choice("go on", "the piece lands"),
            ],
            recommends: "go on".to_string(),
        }
    }

    /// A `DecisionMade` carrying `data` at log position `secs`, recorded `secs` after the epoch,
    /// stamped by `spawn` when given.
    fn recorded(data: Value, secs: u64, spawn: Option<&str>) -> Event {
        let mut event = ev_at(secs, TYPE_DECISION_MADE, data);
        event.recorded_at = at(secs);
        match spawn {
            Some(spawn) => event.with_meta(META_SPAWN, spawn),
            None => event,
        }
    }

    /// The guard's answer to `event` over the run read `run`, which holds every record of its id.
    fn judged(event: &Event, run: Option<&[Event]>) -> Result<(), String> {
        judged_over(event, run, run.unwrap_or_default())
    }

    /// The guard's answer to `event` over the run read `run` and a log holding `log`.
    fn judged_over(event: &Event, run: Option<&[Event]>, log: &[Event]) -> Result<(), String> {
        let held = |id: &str| {
            let held = |e: &&Event| crate::run::graph_node_id(e).as_deref() == Some(id);
            Ok(log.iter().filter(held).cloned().collect())
        };
        refuse_emit(event, run, held, || Ok(log.to_vec()))
    }

    /// A QUESTION TAKES THE ID OF NO OTHER RECORD: one under the id a decision, a lesson or a
    /// finding holds is refused naming the holder's type, from the operator and from a run's spawn,
    /// whether the holder was recorded in the run or before it, and also when a question holds that
    /// id too.
    #[test]
    fn a_question_may_not_take_the_id_of_a_record_that_asks_none() {
        let started = || ev_at(2, TYPE_RUN_STARTED, json!({"run": "r"}));
        let owed = obligation("o-1", "rebuild");
        let refusal = fill(
            QUESTION_REFUSED_HELD,
            &[("id", "o-1"), ("type", TYPE_DECISION_MADE)],
        );
        let an_obligation = (TYPE_DECISION_MADE, owed, Err(refusal));
        for (type_, holder, answer) in held_id_rows().into_iter().chain([an_obligation]) {
            let id = holder["id"].as_str().unwrap();
            let question = |secs| recorded(raising(id, "wait?", &a_question()), secs, None);
            let held = |secs| ev_at(secs, type_, holder.clone());
            // (the case, the log)
            let cases = [
                ("before the run", vec![held(1), started()]),
                ("in the run", vec![started(), held(3)]),
                ("after a question", vec![started(), question(3), held(4)]),
                ("before a question", vec![started(), held(3), question(4)]),
            ];
            for (case, log) in cases {
                for run in [None, Some(&log[..])] {
                    assert_eq!(
                        judged_over(&question(9), run, &log),
                        answer,
                        "{id} {case}, by a spawn: {}",
                        run.is_some()
                    );
                }
            }
        }
    }

    /// A question whose holders cannot be read is refused with the read's error; a decision, a
    /// question lacking a part and one that rules read none.
    #[test]
    fn the_holders_are_read_for_a_whole_question_alone() {
        let refusal =
            |text: &str, slot: &str, value: &str| Err(fill(text, &[("id", "q-1"), (slot, value)]));
        let rows = [
            (
                raising("q-1", "s", &a_question()),
                Err("the read failed".to_string()),
            ),
            (json!({"id": "d-1"}), Ok(())),
            (
                json!({"id": "q-1", "question": {}}),
                refusal(QUESTION_REFUSED_LACKS, "part", "spec"),
            ),
            (
                json!({"id": "q-1", "question": a_question(), "governs": ["a.rs"]}),
                refusal(QUESTION_REFUSED_RULES, "field", "governs"),
            ),
        ];
        for (payload, answer) in rows {
            let event = recorded(payload.clone(), 1, None);
            let failed = || Err("the read failed".to_string());
            assert_eq!(
                refuse_emit(&event, None, |_| failed(), failed),
                answer,
                "{payload}"
            );
        }
    }

    /// THE EMIT GUARD answers each question row as the table says, stamped or not, and every row
    /// it passes reads as a question, so none lands that a reader takes for a decision.
    #[test]
    fn the_guard_refuses_a_question_lacking_a_part_and_every_one_it_passes_is_a_question() {
        for (case, payload, answer) in question_rows() {
            for spawn in [None, Some("u1/implementer#0")] {
                let event = recorded(payload.clone(), 1, spawn);
                assert_eq!(judged(&event, None), answer, "{case}, by {spawn:?}");
                if answer.is_ok() {
                    assert!(is_question(&event), "{case}, by {spawn:?}");
                }
            }
        }
    }

    /// The refusal's own words, for a question lacking a part, one that rules, one under another
    /// record's id and one that would replace an earlier run's: the text an agent or a person
    /// reads, whole.
    #[test]
    fn each_refusal_says_what_is_wrong_and_what_to_do() {
        let run = [
            recorded(raising("q-1", "s", &a_question()), 1, None),
            recorded(json!({"id": "d-1", "summary": "s"}), 1, None),
            ev_at(2, TYPE_RUN_STARTED, json!({"run": "r2"})),
        ];
        let lacking = json!({"id": "q\"1", "question": {"spec": "s.md"}});
        let ruling = json!({"id": "q-1", "question": a_question(), "owed": an_owed()});
        let taking = raising("d-1", "s", &a_question());
        let replacing = raising("q-1", "s", &a_question());
        // (the payload, the run read, the refusal)
        let cases = [
            (
                lacking,
                None,
                "refusing to emit DecisionMade \"q\\\"1\": its question lacks `quote`. A question \
                 has an `id` of its own and a `question` object of `spec`, the path of the spec \
                 it is about; `quote`, the words it is about; `choices`, a list of at least one \
                 object of `choice` and `leads_to`, what that choice leads to; and `recommends`, \
                 the one of those choices it recommends, spelled as its `choice` is. Each is text \
                 that is not blank.",
            ),
            (
                ruling,
                None,
                "refusing to emit DecisionMade \"q-1\": it carries both `question` and `owed`, and \
                 a question decides nothing. Raise the question without `owed`, and record a \
                 decision under an id of its own.",
            ),
            (
                taking,
                Some(&run[..]),
                "refusing to emit DecisionMade \"d-1\": a DecisionMade that asks no question holds \
                 that id, and this question would read as that record. Pick a new id.",
            ),
            (
                replacing,
                Some(&run[..]),
                "refusing to emit DecisionMade \"q-1\": a question raised before this run holds \
                 that id, and this one would replace it. Pick a new id.",
            ),
        ];
        for (payload, run, refusal) in cases {
            assert_eq!(
                judged(&recorded(payload, 9, None), run),
                Err(refusal.to_string())
            );
        }
    }

    /// AN EARLIER RUN'S QUESTION IS NEVER REPLACED by a run's spawn: over the run read its emit is
    /// judged by, an id a question recorded before the latest `RunStarted` holds is refused, and
    /// an id held by this run's question or by none, or any question's id when no run has started,
    /// passes. One answered since is refused as an earlier run's still.
    #[test]
    fn a_spawn_may_not_reuse_the_id_of_a_question_raised_before_its_run() {
        let question = |secs| recorded(raising("q-1", "s", &a_question()), secs, None);
        let started = |secs| ev_at(secs, TYPE_RUN_STARTED, json!({"run": format!("r{secs}")}));
        let answered = recorded(answering("a-1", "q-1", "wait"), 3, None);
        // (the case, the run read, whether the emit is refused)
        let cases = [
            ("no record", vec![], false),
            ("no run started", vec![question(1)], false),
            ("asked before the run", vec![question(1), started(2)], true),
            ("asked in the run", vec![started(1), question(2)], false),
            (
                "asked between two runs' starts",
                vec![started(1), question(2), started(3)],
                true,
            ),
            (
                "asked before the run and answered in it",
                vec![question(1), started(2), answered],
                true,
            ),
        ];
        for (case, run, refused) in cases {
            let emit = recorded(
                raising("q-1", "again", &a_question()),
                9,
                Some("p/implementer#0"),
            );
            let answer = if refused {
                Err(fill(QUESTION_REFUSED_REPLACES, &[("id", "q-1")]))
            } else {
                Ok(())
            };
            assert_eq!(judged(&emit, Some(&run)), answer, "{case}");
        }
        let other = recorded(raising("q-2", "s", &a_question()), 9, None);
        assert_eq!(judged(&other, Some(&[question(1), started(2)])), Ok(()));
    }

    /// Only a `DecisionMade` whose `question` is whole is a question, and the guard's question step
    /// judges nothing else.
    #[test]
    fn only_a_decision_carrying_a_whole_question_is_a_question() {
        let whole = || raising("q-1", "s", &a_question());
        // (the case, the event, whether it is a question)
        let cases = [
            ("a question", ev_value(TYPE_DECISION_MADE, whole()), true),
            (
                "a decision with no question",
                ev_value(TYPE_DECISION_MADE, json!({"id": "d"})),
                false,
            ),
            (
                "a question of null",
                ev_value(TYPE_DECISION_MADE, json!({"id": "d", "question": null})),
                false,
            ),
            (
                "a payload that is an array",
                ev_value(TYPE_DECISION_MADE, json!(["d", "s"])),
                false,
            ),
            (
                "a lesson carrying a question",
                ev_value(TYPE_LESSON_LEARNED, whole()),
                false,
            ),
        ];
        for (case, event, is) in cases {
            assert_eq!(is_question(&event), is, "{case}");
            assert_eq!(judged(&event, None), Ok(()), "{case}");
        }
        let partial = json!({"id": "q", "question": {"spec": "s.md"}});
        assert!(!is_question(&ev_value(TYPE_DECISION_MADE, partial)));
        let unnamed = json!({"question": a_question()});
        assert!(!is_question(&ev_value(TYPE_DECISION_MADE, unnamed)));
    }

    /// WHO ASKED, AND ON WHICH PIECE: the stamp's role and unit, whatever `by` the record gives;
    /// with no stamp, or an empty one, the `by` it gives, and `no name given` for one that gives
    /// none, a blank one or one that is not text.
    #[test]
    fn a_question_reads_who_asked_it_and_on_which_piece() {
        // (the stamp, the `by`, who asked, the piece)
        let cases = [
            (
                Some("u1/implementer#2"),
                json!("byran"),
                "implementer",
                Some("u1"),
            ),
            (
                Some("u1/lens:sdet#0~retry1"),
                Value::Null,
                "lens:sdet",
                Some("u1"),
            ),
            (Some("plan/replan#1"), Value::Null, "replan", Some("plan")),
            (Some("s-1"), Value::Null, "s-1", None),
            (Some(""), json!("byran"), "byran", None),
            (None, json!("byran"), "byran", None),
            (None, json!("  "), "no name given", None),
            (None, json!(7), "no name given", None),
            (None, Value::Null, "no name given", None),
        ];
        for (stamp, by, who, piece) in cases {
            let mut data = raising("q-1", "s", &a_question());
            data["by"] = by.clone();
            assert_eq!(
                asked(&[recorded(data, 7, stamp)]),
                [Asked {
                    id: "q-1".to_string(),
                    summary: "s".to_string(),
                    question: read_question("specs/x.md"),
                    by: who.to_string(),
                    piece: piece.map(str::to_string),
                    run: None,
                    to_the_owner: false,
                    at: at(7),
                    stated: vec![Stated {
                        position: 7,
                        spec: "specs/x.md".to_string(),
                    }],
                    answers: vec![],
                    claims: vec![],
                }],
                "stamped {stamp:?}, by {by}"
            );
        }
    }

    /// THE RUN A QUESTION WAS ASKED IN is the one its own record names where an agent asked it, and none for one
    /// asked at a terminal, whatever run its record names, or for one whose record names none.
    #[test]
    fn a_question_reads_the_run_of_the_agent_that_asked_it() {
        for (spawn, run, read) in [
            (Some("u1/implementer#0"), Some("r-1"), Some("r-1")),
            (Some("u1/implementer#0"), Some(""), None),
            (Some("u1/implementer#0"), None, None),
            (None, Some("r-1"), None),
        ] {
            let mut event = recorded(raising("q-1", "s", &a_question()), 7, spawn);
            if let Some(run) = run {
                event = event.with_meta(META_RUN_ID, run);
            }
            let asked = asked(&[event]).remove(0);
            assert_eq!(asked.run.as_deref(), read, "{spawn:?} {run:?}");
        }
    }

    /// THE FOLD over a log: each id once, in the order it was first asked, a restated one with its
    /// newest words, its first asker and time and the place and spec of each statement, and one a
    /// later record restates without `question`, or names in `supersedes`, still asked.
    #[test]
    fn the_fold_keeps_every_question_and_restates_one_in_place() {
        let about = |spec: &str| {
            let mut question = a_question();
            question["spec"] = json!(spec);
            question
        };
        let events = [
            recorded(
                raising("q-1", "first", &about("a.md")),
                1,
                Some("u1/implementer#0"),
            ),
            recorded(raising("q-2", "other", &about("b.md")), 2, None),
            ev_at(3, TYPE_RUN_STARTED, json!({"run": "r2"})),
            recorded(raising("q-1", "newer", &about("c.md")), 4, None),
            recorded(json!({"id": "q-2", "summary": "a decision"}), 5, None),
            recorded(json!({"id": "d-1", "supersedes": "q-1"}), 6, None),
            recorded(json!({"id": "q-3", "question": {"spec": "d.md"}}), 7, None),
        ];
        // `stated`: the place of each statement and the spec it was about, the first the asking.
        let read =
            |id: &str, summary: &str, by: &str, piece: Option<&str>, stated: &[(u64, &str)]| {
                let statement = |(position, spec): &(u64, &str)| Stated {
                    position: *position,
                    spec: spec.to_string(),
                };
                Asked {
                    id: id.to_string(),
                    summary: summary.to_string(),
                    question: read_question(stated[stated.len() - 1].1),
                    by: by.to_string(),
                    piece: piece.map(str::to_string),
                    run: None,
                    to_the_owner: false,
                    at: at(stated[0].0),
                    stated: stated.iter().map(statement).collect(),
                    answers: vec![],
                    claims: vec![],
                }
            };
        let moved = [(1, "a.md"), (4, "c.md")];
        assert_eq!(
            asked(&events),
            [
                read("q-1", "newer", "implementer", Some("u1"), &moved),
                read("q-2", "other", "no name given", None, &[(2, "b.md")]),
            ]
        );
    }

    /// A log whose question [`QUESTION_ID`] was asked at second 1, then `answers`, each `(its
    /// payload, the spawn stamped on it)`, a second apart from second 2.
    fn answered_log(answers: &[(Value, Option<&str>)]) -> Vec<Event> {
        let asked = recorded(raising(QUESTION_ID, "wait?", &a_question()), 1, None);
        let later = (answers.iter().zip(2..))
            .map(|((answer, spawn), secs)| recorded(answer.clone(), secs, *spawn));
        std::iter::once(asked).chain(later).collect()
    }

    /// WHICH ANSWER STANDS where none is the owner's: the latest that says something settles its question, whether its words
    /// are a choice or the answerer's own, and settles no other; an "I don't know" is kept with
    /// who said it and when, settles nothing and replaces nothing; and a record that reached the
    /// log stamped by a run's spawn, that is no whole answer, or that answers before its question
    /// was asked, is no answer. A question restated once answered, past the guard, stays settled
    /// and keeps the words its answer was given to.
    #[test]
    fn the_latest_answer_that_says_something_stands_and_an_unknown_settles_nothing() {
        let says = |id: &str, words: &str| (answering(id, QUESTION_ID, words), None);
        let unknown = |id: &str| (not_knowing(id, QUESTION_ID), None);
        let by = |(payload, spawn): (Value, Option<&'static str>), name: &str| {
            (named(payload, name), spawn)
        };
        let answer = |id: &str, says: Option<&str>, by: &str, secs| Answer {
            id: id.to_string(),
            form: says.map_or(Form::Unknown, |says| Form::Says(says.to_string())),
            by: by.to_string(),
            at: at(secs),
            position: secs,
            his: None,
        };
        let nameless = "no name given";
        let restated = (raising(QUESTION_ID, "wait longer?", &a_question()), None);
        // (the case, the records after the question, its answers, the id of the one that stands)
        type Row<'a> = (
            &'a str,
            Vec<(Value, Option<&'a str>)>,
            Vec<Answer>,
            Option<&'a str>,
        );
        let rows: Vec<Row> = vec![
            ("no answer", vec![], vec![], None),
            (
                "a choice, by a name",
                vec![by(says("a-1", "go on"), "byran")],
                vec![answer("a-1", Some("go on"), "byran", 2)],
                Some("a-1"),
            ),
            (
                "the answerer's own words, by a blank name",
                vec![by(says("a-1", "neither"), " ")],
                vec![answer("a-1", Some("neither"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "a later answer",
                vec![says("a-1", "wait"), by(says("a-2", "go on"), "byran")],
                vec![
                    answer("a-1", Some("wait"), nameless, 2),
                    answer("a-2", Some("go on"), "byran", 3),
                ],
                Some("a-2"),
            ),
            (
                "an I don't know",
                vec![by(unknown("a-1"), "byran")],
                vec![answer("a-1", None, "byran", 2)],
                None,
            ),
            (
                "those words said",
                vec![
                    says("a-1", "I don't know"),
                    says("a-2", " i don\u{2019}t KNOW. "),
                ],
                vec![
                    answer("a-1", None, nameless, 2),
                    answer("a-2", None, nameless, 3),
                ],
                None,
            ),
            (
                "words that only hold those",
                vec![says("a-1", "I don't know, so wait")],
                vec![answer("a-1", Some("I don't know, so wait"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "an I don't know after an answer",
                vec![says("a-1", "wait"), unknown("a-2")],
                vec![
                    answer("a-1", Some("wait"), nameless, 2),
                    answer("a-2", None, nameless, 3),
                ],
                Some("a-1"),
            ),
            (
                "an answer after an I don't know",
                vec![unknown("a-1"), says("a-2", "wait")],
                vec![
                    answer("a-1", None, nameless, 2),
                    answer("a-2", Some("wait"), nameless, 3),
                ],
                Some("a-2"),
            ),
            (
                "an answer to another question",
                vec![
                    (raising("q-2", "s", &a_question()), None),
                    (answering("a-1", "q-2", "wait"), None),
                ],
                vec![],
                None,
            ),
            (
                "a question restated once answered, past the guard",
                vec![says("a-1", "wait"), restated],
                vec![answer("a-1", Some("wait"), nameless, 2)],
                Some("a-1"),
            ),
            (
                "a stamped answer, one of no form, and a decision that supersedes the question",
                vec![
                    (
                        answering("a-1", QUESTION_ID, "wait"),
                        Some("u1/implementer#0"),
                    ),
                    (
                        json!({"id": "a-2", "answer": {"question": QUESTION_ID}}),
                        None,
                    ),
                    (json!({"id": "d-1", "supersedes": QUESTION_ID}), None),
                ],
                vec![],
                None,
            ),
        ];
        for (case, later, answers, stands) in rows {
            let log = answered_log(&later);
            let read = asked(&log);
            let question = read.iter().find(|q| q.id == QUESTION_ID).expect("asked");
            assert_eq!(question.answers, answers, "{case}");
            assert_eq!(question.summary, "wait?", "{case}");
            let stated: Vec<Position> = question.stated.iter().map(|s| s.position).collect();
            assert_eq!(stated, [1], "{case}: no statement once an answer stands");
            assert_eq!(question.standing().map(|a| a.id.as_str()), stands, "{case}");
            let is_open = open(&log).iter().any(|q| q.id == QUESTION_ID);
            assert_eq!(is_open, stands.is_none(), "{case}: whether it is open");
        }
        let printed = ANSWER_UNKNOWN_LINE
            .split('"')
            .nth(1)
            .expect("the words said");
        let said = answered_log(&[says("a-1", printed)]);
        assert_eq!(asked(&said)[0].standing(), None, "the words a line prints");
        let mut early = answered_log(&[says("a-1", "wait")]);
        early.reverse();
        assert_eq!(asked(&early)[0].answers, [], "answered before it was asked");
    }

    /// A word of the owner's that answers [`QUESTION_ID`] with `says` under `id`, typed at second `typed`, as
    /// passing it on records it.
    fn passed_on(id: &str, says: &str, typed: u64) -> Value {
        let mut passed = answering(id, QUESTION_ID, says);
        passed["message"] = json!({"passes": {"line": "l-1", "at": at(typed)}});
        passed
    }

    /// THE OWNER'S ANSWER STANDS OVER ANY OTHER'S (spec 241), whichever landed first and when they landed at one
    /// moment: of his, the one he typed last, one under his name typed as it was recorded and the later record
    /// where two were typed at once; with none of his that says something, the latest recorded. Every other
    /// answer that says something is shown as replaced. Another's answer is then refused, naming his, while
    /// his own is taken with the log's decisions unread; with none of his that stands, any is taken.
    #[test]
    fn the_answer_the_owner_typed_last_stands_over_any_others_whichever_landed_first() {
        let lead = |id: &str| named(answering(id, QUESTION_ID, "wait"), "lead");
        let his = |id: &str| named(answering(id, QUESTION_ID, "go on"), "the owner");
        let unsure = |id: &str| named(not_knowing(id, QUESTION_ID), "the owner");
        let line = |id: &str, typed| passed_on(id, "go on", typed);
        // (the case, each answer with the second it was recorded at, the one that stands, whether it is his)
        type Row = (&'static str, Vec<(Value, u64)>, &'static str, bool);
        let rows: Vec<Row> = vec![
            (
                "his after another's",
                vec![(lead("a-1"), 5), (his("a-2"), 6)],
                "a-2",
                true,
            ),
            (
                "his after another's, at one moment",
                vec![(lead("a-1"), 5), (his("a-2"), 5)],
                "a-2",
                true,
            ),
            (
                "another's after his, at one moment",
                vec![(his("a-1"), 5), (lead("a-2"), 5)],
                "a-1",
                true,
            ),
            (
                "a line of his beside another's, at one moment",
                vec![(line("a-1", 3), 5), (lead("a-2"), 5)],
                "a-1",
                true,
            ),
            (
                "a line of his typed before another's was recorded",
                vec![(lead("a-1"), 5), (line("a-2", 3), 6)],
                "a-2",
                true,
            ),
            (
                "two lines of his, the one typed last recorded last",
                vec![(line("a-1", 3), 5), (line("a-2", 4), 6)],
                "a-2",
                true,
            ),
            (
                "two lines of his, the one typed last recorded first",
                vec![(line("a-1", 4), 5), (line("a-2", 3), 6)],
                "a-1",
                true,
            ),
            (
                "two of his typed at once",
                vec![(line("a-1", 3), 5), (line("a-2", 3), 6)],
                "a-2",
                true,
            ),
            (
                "one under his name, and a line typed before it was recorded",
                vec![(his("a-1"), 5), (line("a-2", 4), 6)],
                "a-1",
                true,
            ),
            (
                "one under his name, and a line typed after it was recorded",
                vec![(his("a-1"), 5), (line("a-2", 6), 7)],
                "a-2",
                true,
            ),
            (
                "his I don't know after his answer",
                vec![(his("a-1"), 5), (unsure("a-2"), 6), (lead("a-3"), 6)],
                "a-1",
                true,
            ),
            (
                "his I don't know and no answer of his",
                vec![(lead("a-1"), 5), (unsure("a-2"), 6), (lead("a-3"), 7)],
                "a-3",
                false,
            ),
        ];
        for (case, answers, stands, is_his) in rows {
            let mut log = answered_log(&[]);
            for (n, (answer, secs)) in answers.iter().enumerate() {
                let mut event = recorded(answer.clone(), *secs, None);
                event.position = 2 + n as u64;
                log.push(event);
            }
            let question = &asked(&log)[0];
            assert_eq!(question.standing().unwrap().id, stands, "{case}");
            let shown = super::line(question);
            let shown: Vec<&str> = shown.split("; ").collect();
            for answer in question.answers.iter().filter(|answer| answer.settles()) {
                let opens = format!("{} answered by ", answer.id);
                let line = shown.iter().find(|part| part.starts_with(&opens));
                let is_replaced = line.expect("each is shown").ends_with(ANSWER_REPLACED);
                assert_eq!(is_replaced, answer.id != stands, "{case}: {}", answer.id);
            }

            let slots = [("id", "a-9"), ("question", QUESTION_ID), ("answer", stands)];
            let anothers = match is_his {
                true => Err(fill(ANSWER_REFUSED_HIS, &slots)),
                false => Ok(()),
            };
            for payload in [lead("a-9"), not_knowing("a-9", QUESTION_ID)] {
                let event = recorded(payload, 9, None);
                assert_eq!(judged_over(&event, None, &log), anothers, "{case}");
            }
            for payload in [his("a-9"), unsure("a-9"), line("a-9", 1)] {
                let held = |id: &str| {
                    let asked = log.iter().filter(|_| id == QUESTION_ID).take(1);
                    Ok(asked.cloned().collect())
                };
                let unread = || Err("read the decisions".to_string());
                let taken = refuse_emit(&recorded(payload, 9, None), None, held, unread);
                assert_eq!(taken, Ok(()), "{case}");
            }
        }
    }

    /// WHICH ANSWERS ARE THE OWNER'S (spec 241): one given at a terminal whose `by` reads "owner" or "the
    /// owner", in any case of letters, typed when it was recorded, whether it settles the question or is an "I
    /// don't know", and read as given by the owner; and none under another name or none.
    #[test]
    fn an_answer_is_the_owners_by_his_name_alone_however_its_letters_are_cased() {
        let his = Typed {
            at: at(2),
            clone: None,
        };
        for (name, is_his) in [
            ("owner", true),
            ("the owner", true),
            ("The owner", true),
            ("THE OWNER", true),
            (" Owner ", true),
            ("owners", false),
            ("theowner", false),
            ("the owner's seat", false),
            ("lead", false),
            (" ", false),
        ] {
            for payload in [
                answering("a-1", QUESTION_ID, "wait"),
                not_knowing("a-1", QUESTION_ID),
            ] {
                let read = asked(&answered_log(&[(named(payload.clone(), name), None)]));
                let answer = &read[0].answers[0];
                let by = match name {
                    _ if is_his => "the owner",
                    " " => QUESTION_NO_NAME,
                    name => name,
                };
                assert_eq!(answer.his, is_his.then(|| his.clone()), "{name:?}");
                assert_eq!(answer.by, by, "{name:?}");
            }
        }
    }

    /// WHOSE AN OPEN QUESTION IS (spec 241), and since when: the owner's since it was raised where rigger
    /// marked its first record and no spawn stamped it, else since it was first handed over, whatever
    /// another says to it or states again since; the orchestrator's until then, and again once the owner does
    /// not know, where he typed that no earlier than the question last became his; the owner's since it was
    /// handed over after that; and nobody's once an answer stands.
    #[test]
    fn an_open_question_is_the_owners_since_it_was_raised_or_handed_over_until_he_does_not_know() {
        let agent = Some("u1/implementer#0");
        let he_is_unsure = |id: &str| (named(not_knowing(id, QUESTION_ID), "the owner"), None);
        let typed_unsure_at = |secs: u64| (passed_on("m-1", "I don't know", secs), None);
        let hands = |id: &str| (handing_over(id, QUESTION_ID, "only he knows"), None);
        let unsure = (not_knowing("a-1", QUESTION_ID), None);
        let says = (answering("a-2", QUESTION_ID, "wait"), None);
        let again = (raising(QUESTION_ID, "wait?", &a_question()), None);
        // (the case, whether the question is marked, its spawn, the records after it from second 2 on,
        // since which second it is the owner's)
        type Row<'a> = (
            &'a str,
            bool,
            Option<&'a str>,
            Vec<(Value, Option<&'a str>)>,
            Option<u64>,
        );
        let rows: Vec<Row> = vec![
            ("raised at a terminal", true, None, vec![], Some(1)),
            ("raised before the mark", false, None, vec![], None),
            ("an agent's", false, agent, vec![], None),
            (
                "an agent's that carries the mark",
                true,
                agent,
                vec![],
                None,
            ),
            (
                "handed over twice",
                false,
                agent,
                vec![unsure.clone(), hands("h-1"), hands("h-2")],
                Some(3),
            ),
            (
                "raised at a terminal and handed over",
                true,
                None,
                vec![hands("h-1"), unsure.clone(), again.clone()],
                Some(1),
            ),
            (
                "not known to another and stated again since",
                false,
                agent,
                vec![hands("h-1"), unsure, again],
                Some(2),
            ),
            (
                "handed over by a run's spawn, past the guard",
                false,
                agent,
                vec![(hands("h-1").0, agent)],
                None,
            ),
            (
                "settled",
                true,
                None,
                vec![hands("h-1"), says.clone()],
                None,
            ),
            (
                "raised at a terminal and not known to him",
                true,
                None,
                vec![he_is_unsure("a-3")],
                None,
            ),
            (
                "handed over and not known to him",
                false,
                agent,
                vec![hands("h-1"), he_is_unsure("a-3")],
                None,
            ),
            (
                "not known to him before it was handed over",
                false,
                agent,
                vec![he_is_unsure("a-3"), hands("h-1")],
                Some(3),
            ),
            (
                "handed over again once he did not know",
                true,
                None,
                vec![
                    hands("h-1"),
                    he_is_unsure("a-3"),
                    hands("h-2"),
                    hands("h-3"),
                ],
                Some(4),
            ),
            (
                "his I don't know typed before the second handing over and passed on after it",
                false,
                agent,
                vec![hands("h-1"), hands("h-2"), typed_unsure_at(2)],
                Some(2),
            ),
            (
                "one typed as it was handed over the second time",
                false,
                agent,
                vec![hands("h-1"), hands("h-2"), typed_unsure_at(3)],
                None,
            ),
            (
                "one typed before a question raised at a terminal was handed over",
                true,
                None,
                vec![hands("h-1"), typed_unsure_at(1)],
                Some(1),
            ),
            (
                "one typed as it was raised at a terminal",
                true,
                None,
                vec![typed_unsure_at(1)],
                None,
            ),
            (
                "handed over as an answer landed",
                false,
                agent,
                vec![says, hands("h-1")],
                None,
            ),
        ];
        for (case, is_marked, spawn, later, since) in rows {
            let mut log = answered_log(&later);
            log[0] = recorded(raising(QUESTION_ID, "wait?", &a_question()), 1, spawn);
            if is_marked {
                log[0] = log[0].clone().with_meta(META_TO_THE_OWNER, "true");
            }
            for restated in &mut log[1..] {
                if is_question(restated) {
                    *restated = restated.clone().with_meta(META_TO_THE_OWNER, "true");
                }
            }
            let question = &asked(&log)[0];
            assert_eq!(question.the_owners_since(), since.map(at), "{case}");
            let whose = match since {
                Some(secs) => fill(QUESTION_THE_OWNERS, &[("since", &utc(at(secs)))]),
                None if question.is_open() => QUESTION_THE_ORCHESTRATORS.to_string(),
                None => String::new(),
            };
            let bare = line(&Asked {
                answers: vec![],
                to_the_owner: false,
                ..question.clone()
            });
            let bare = bare.strip_suffix(QUESTION_THE_ORCHESTRATORS).unwrap();
            let shown = line(question);
            let told = shown.strip_prefix(&format!("{bare}{whose}"));
            let told = told.unwrap_or_else(|| panic!("{case}: {shown}"));
            assert!(told.is_empty() || told.starts_with("; "), "{case}: {shown}");
            assert!(!told.contains("'s to answer"), "{case}: {shown}");
        }
    }

    /// WHAT EACH FORM OF AN ANSWER GIVES, and whether it settles its question: one that says something its words
    /// as given, and it alone settles; an "I don't know" nothing; and a handing over why, which are no words of
    /// an answer.
    #[test]
    fn each_form_of_an_answer_gives_its_words_or_why_and_words_alone_settle() {
        let rows = [
            (
                answering("a-1", QUESTION_ID, "wait"),
                (Some("wait"), None, true),
            ),
            (not_knowing("a-1", QUESTION_ID), (None, None, false)),
            (
                handing_over("a-1", QUESTION_ID, "only he knows"),
                (None, Some("only he knows"), false),
            ),
        ];
        for (payload, gives) in rows {
            let answered = &asked(&answered_log(&[(payload.clone(), None)]))[0].answers[0];
            let form = &answered.form;
            let read = (form.says(), form.for_the_owner(), answered.settles());
            assert_eq!(read, gives, "{payload}");
        }
    }

    /// SETTLED ALONE: an answer to one question leaves every other open, in the order they were
    /// asked.
    #[test]
    fn an_answer_settles_the_question_it_names_and_no_other() {
        let ask = |id: &str, secs| recorded(raising(id, "s", &a_question()), secs, None);
        let mut log = vec![ask("q-1", 1), ask("q-2", 2), ask("q-3", 3)];
        log.push(recorded(answering("a-1", "q-2", "wait"), 4, None));
        let ids = |questions: Vec<Asked>| questions.into_iter().map(|q| q.id).collect::<Vec<_>>();
        assert_eq!(ids(open(&log)), ["q-1", "q-3"]);
        assert_eq!(ids(asked(&log)), ["q-1", "q-2", "q-3"]);
    }

    /// THE EMIT GUARD answers the operator each answer row as the table says, over a log holding
    /// the question it names, a row refusable two ways with the first of them, and every row it
    /// passes reads as an answer, so none lands that a reader takes for a decision. A run's spawn's row is refused whatever it holds and whatever
    /// name it gives, and a row that reached the log so stamped reads as no answer.
    #[test]
    fn the_guard_takes_a_whole_answer_from_the_operator_alone() {
        let log = answered_log(&[]);
        for (case, payload, answer) in answer_rows() {
            let id = debug_escaped(payload["id"].as_str().unwrap());
            let event = recorded(payload.clone(), 9, None);
            assert_eq!(judged_over(&event, None, &log), answer, "{case}");
            assert!(answer.is_err() || concerns_a_question(&event), "{case}");
            let stamped = recorded(named(payload, "byran"), 9, Some("u1/implementer#0"));
            assert_eq!(
                judged_over(&stamped, Some(&log), &log),
                Err(fill(ANSWER_REFUSED_SPAWN, &[("id", &id)])),
                "{case}, by a spawn"
            );
            assert!(!concerns_a_question(&stamped), "{case}, by a spawn");
        }
    }

    /// AN ANSWER HAS AN ID OF ITS OWN: one under the id a decision, a lesson, a finding, its own
    /// question or an earlier answer holds is refused naming the holder's type. It answers a
    /// question whose id a later ruling holds too, and no record that asks none.
    #[test]
    fn an_answer_takes_no_held_id_and_names_a_record_that_asks() {
        let mut log = answered_log(&[(answering("a-1", QUESTION_ID, "wait"), None)]);
        log.push(recorded(
            json!({"id": QUESTION_ID, "summary": "ruled"}),
            5,
            None,
        ));
        let answer_to = |id: &str, question: &str| {
            judged_over(
                &recorded(answering(id, question, "go on"), 9, None),
                None,
                &log,
            )
        };
        let held = |id: &str| {
            Err(fill(
                ANSWER_REFUSED_HELD,
                &[("id", id), ("type", TYPE_DECISION_MADE)],
            ))
        };
        assert_eq!(answer_to("a-1", QUESTION_ID), held("a-1"));
        assert_eq!(answer_to(QUESTION_ID, QUESTION_ID), held(QUESTION_ID));
        assert_eq!(answer_to(ANSWER_ID, QUESTION_ID), Ok(()));
        assert_eq!(
            answer_to(ANSWER_ID, "a-1"),
            Err(fill(
                ANSWER_REFUSED_NO_QUESTION,
                &[("id", ANSWER_ID), ("question", "a-1")]
            )),
            "an answer asks nothing"
        );
        for (type_, holder, refusal) in answer_held_id_rows() {
            let id = holder["id"].as_str().unwrap();
            let log = [&log[..], &[ev_at(6, type_, holder.clone())]].concat();
            let answer = recorded(answering(id, QUESTION_ID, "go on"), 9, None);
            assert_eq!(judged_over(&answer, None, &log), refusal, "{id}");
        }
    }

    /// THE WORDS AN ANSWER WAS GIVEN TO ARE FIXED: a question restated under its id is refused, from
    /// the operator and from a spawn of the run that asked it, once an answer that says something
    /// stands for it, an "I don't know" said since included, and one that reached the log another
    /// way changes no word of it. One with no answer, only an "I don't know", or an answer to
    /// another question alone is restated.
    #[test]
    fn a_question_is_restated_until_an_answer_stands_and_never_after() {
        let refusal = "refusing to emit DecisionMade \"q-x\": the question that holds that id is \
                       answered, and its answer was given to the words it has. Raise this question \
                       under a new id.";
        let says = || (answering("a-1", QUESTION_ID, "wait"), None);
        let unknown = |id: &str| (not_knowing(id, QUESTION_ID), None);
        // (the case, the records after the question, whether an answer stands)
        let rows = [
            ("no answer", vec![], false),
            ("an I don't know", vec![unknown("a-1")], false),
            (
                "an answer to another question",
                vec![
                    (raising("q-2", "s", &a_question()), None),
                    (answering("a-1", "q-2", "wait"), None),
                ],
                false,
            ),
            ("an answer", vec![says()], true),
            (
                "an answer, then an I don't know",
                vec![says(), unknown("a-2")],
                true,
            ),
        ];
        let mut reworded = a_question();
        reworded["quote"] = json!("other words");
        let restated = |spawn| recorded(raising(QUESTION_ID, "stop?", &reworded), 9, spawn);
        for (case, later, settled) in rows {
            let started = ev_at(0, TYPE_RUN_STARTED, json!({"run": "r"}));
            let mut log = vec![started];
            log.extend(answered_log(&later));
            let expected = if settled {
                Err(refusal.to_string())
            } else {
                Ok(())
            };
            let by_spawn = restated(Some("u1/implementer#0"));
            assert_eq!(judged_over(&restated(None), None, &log), expected, "{case}");
            assert_eq!(
                judged_over(&by_spawn, Some(&log), &log),
                expected,
                "{case}, by a spawn"
            );
            log.push(by_spawn);
            let read = &asked(&log)[0];
            let words = (read.summary.as_str(), read.question.quote.as_str());
            let expected = if settled {
                ("wait?", "holds no work")
            } else {
                ("stop?", "other words")
            };
            assert_eq!(words, expected, "{case}, once on the log");
        }
    }

    /// The log's decisions are read for a question the operator restates alone: none for one under
    /// an id of its own, and a spawn's restatement is judged over the read of the run it came with.
    #[test]
    fn the_decisions_are_read_only_for_the_operators_restatement() {
        let log = answered_log(&[]);
        let judged = |id: &str, run: Option<&[Event]>| {
            let held = |id: &str| Ok(log.iter().filter(|_| id == QUESTION_ID).cloned().collect());
            let event = recorded(raising(id, "s", &a_question()), 9, None);
            refuse_emit(&event, run, held, || Err("read the decisions".to_string()))
        };
        assert_eq!(judged("q-new", None), Ok(()));
        assert_eq!(judged(QUESTION_ID, Some(&log)), Ok(()));
        assert_eq!(
            judged(QUESTION_ID, None),
            Err("read the decisions".to_string())
        );
    }

    /// The refusal's own words for each answer the guard refuses: the text a person or an agent
    /// reads, whole.
    #[test]
    fn each_refused_answer_says_what_is_wrong_and_what_to_do() {
        let log = answered_log(&[(json!({"id": "d-1", "summary": "s"}), None)]);
        // (the payload, the spawn stamped on it, the refusal)
        let cases = [
            (
                answering("a\"1", QUESTION_ID, "go on"),
                Some("u1/implementer#0"),
                "refusing to emit DecisionMade \"a\\\"1\": a run's spawn wrote it, and only the \
                 orchestrator or a person answers a question about a spec, at the terminal, \
                 whatever name the record gives. Record what you decided without `answer`.",
            ),
            (
                json!({"id": "a-1", "answer": {"question": QUESTION_ID}}),
                None,
                &*fill(ANSWER_REFUSED_LACKS, &[("id", "a-1"), ("part", ANSWER_PART_FORM)]),
            ),
            (
                json!({"id": "a-1", "owed": an_owed(),
                       "answer": {"question": QUESTION_ID, "says": "go on"}}),
                None,
                "refusing to emit DecisionMade \"a-1\": it carries both `answer` and `owed`, and an \
                 answer settles the question it names and nothing else. Answer without `owed`, and \
                 record a decision under an id of its own.",
            ),
            (
                answering("d-1", QUESTION_ID, "go on"),
                None,
                &*fill(ANSWER_REFUSED_HELD, &[("id", "d-1"), ("type", TYPE_DECISION_MADE)]),
            ),
            (
                answering("a-1", "q\"2", "go on"),
                None,
                "refusing to emit DecisionMade \"a-1\": it answers \"q\\\"2\", and no question on \
                 the log has that id. `rigger owed` lists each open question with its id.",
            ),
        ];
        for (payload, spawn, refusal) in cases {
            assert_eq!(
                judged_over(&recorded(payload, 9, spawn), None, &log),
                Err(refusal.to_string())
            );
        }
    }

    /// A QUESTION READS WITH ITS ANSWERS, after its own words and in the order they were
    /// recorded, each with its id, who and when: the one that stands, each earlier one marked
    /// replaced, and each "I don't know" as said and settling nothing, all on one line in a list.
    #[test]
    fn a_question_renders_each_answer_with_who_when_and_whether_it_was_replaced() {
        let says = |id: &str, words: &str| (answering(id, QUESTION_ID, words), None);
        let sam = |id: &str| (named(not_knowing(id, QUESTION_ID), "sam"), None);
        let unknown = |id: &str, secs: u32| {
            format!(
                "; {id} \"I don't know\" said by sam at 1970-01-01T00:00:0{secs}Z, which settles \
                 nothing"
            )
        };
        let answer = |id: &str, secs: u32, end: &str| {
            format!("; {id} answered by no name given at 1970-01-01T00:00:0{secs}Z: {end}")
        };
        // (the case, the answers, what the line ends with after the question)
        let rows = [
            ("no answer", vec![], String::new()),
            ("an I don't know", vec![sam("a-1")], unknown("a-1", 2)),
            (
                "one answer",
                vec![says("a-1", "go on")],
                answer("a-1", 2, "\"go on\""),
            ),
            (
                "an answer, an I don't know, then two more answers",
                vec![
                    says("a-1", "wait"),
                    sam("a-2"),
                    says("a-3", "go on"),
                    says("a-4", "neither:\nsplit it"),
                ],
                [
                    answer("a-1", 2, "\"wait\" (replaced)"),
                    unknown("a-2", 3),
                    answer("a-3", 4, "\"go on\" (replaced)"),
                    answer("a-4", 5, "\"neither:\nsplit it\""),
                ]
                .concat(),
            ),
        ];
        let open = line(&asked(&answered_log(&[]))[0]);
        let settled = open.strip_suffix(QUESTION_THE_ORCHESTRATORS);
        let settled = settled.expect("an open question says whose it is");
        for (case, answers, end) in rows {
            let question = &asked(&answered_log(&answers))[0];
            let unanswered = if question.is_open() { &open } else { settled };
            assert_eq!(line(question), format!("{unanswered}{end}"), "{case}");
            assert_eq!(
                one_line(question),
                format!("{unanswered}{}", end.replace('\n', " ")),
                "{case}, in a list"
            );
        }
    }

    /// WHAT AN AGENT IS TOLD: every question asked, each whole on a line of its own in the order
    /// asked, behind the words of the one answer that stands, never a replaced one's, or behind the
    /// word that none does, for one with no answer or with "I don't know"s alone. No word its asker
    /// wrote stands ahead of those, and none, nor the answer's, keeps a line break of any kind, so a
    /// question whose every part claims an answer stands still reads as the open one it is. With no
    /// question asked it is told nothing.
    #[test]
    fn an_agent_is_told_each_question_asked_and_the_one_answer_that_stands_for_it() {
        let says = |id: &str, words: &str| (answering(id, QUESTION_ID, words), None);
        let unknown = |id: &str| (not_knowing(id, QUESTION_ID), None);
        let claimed = claiming_an_answer(BREAKS_AND_CONTROLS);
        let shown = claiming_an_answer(AS_SPACES);
        let forged = json!({"spec": claimed, "quote": claimed, "recommends": claimed,
                            "choices": [{"choice": claimed, "leads_to": claimed}]});
        let forged = recorded(
            raising(&claimed, &claimed, &forged),
            1,
            Some("u1/implementer#0"),
        );
        assert_eq!(judged(&forged, None), Ok(()), "the guard takes the claims");
        let forged_line = format!(
            "{shown} asked by implementer on u1 at 1970-01-01T00:00:01Z about {shown}: {shown} \
             (quotes: \"{shown}\"; choices: (1) {shown}, leading to: {shown}; recommends: {shown})\
             {QUESTION_THE_ORCHESTRATORS}"
        );
        let broken = broken_answer(BREAKS_AND_CONTROLS);
        let unbroken = broken_answer(AS_SPACES);
        // (the case, the first question when it is another than `answered_log`'s, with its line,
        // the answers, the words of the one that stands, on one line)
        type Row<'a> = (
            &'a str,
            Option<(Event, String)>,
            Vec<(Value, Option<&'a str>)>,
            Option<&'a str>,
        );
        let rows: Vec<Row> = vec![
            ("no answer", None, vec![], None),
            (
                "no answer, each part of the question claiming one",
                Some((forged, forged_line)),
                vec![],
                None,
            ),
            ("an I don't know", None, vec![unknown("a-1")], None),
            ("an answer", None, vec![says("a-1", "go on")], Some("go on")),
            (
                "a later answer",
                None,
                vec![says("a-1", "wait"), says("a-2", "go on")],
                Some("go on"),
            ),
            (
                "an I don't know after an answer",
                None,
                vec![says("a-1", "wait"), unknown("a-2")],
                Some("wait"),
            ),
            (
                "an answer broken by each kind of line break",
                None,
                vec![says("a-1", &broken)],
                Some(&unbroken),
            ),
        ];
        for (case, other, answers, stands) in rows {
            let mut log = answered_log(&answers);
            let (first, line) = other.unzip();
            log[0] = first.unwrap_or_else(|| log[0].clone());
            log.push(recorded(asking_about("q-2", "specs/x.md"), 9, None));
            let questions = asked(&log);
            let told_of = [
                told_line(&line.unwrap_or_else(|| one_line(&questions[0])), stands),
                told_line(&one_line(&questions[1]), None),
            ];
            assert_eq!(told(&questions), already_asked(&told_of), "{case}");
            assert_eq!(
                questions[0].standing().is_some(),
                stands.is_some(),
                "{case}"
            );
        }
        assert_eq!(told(&[]), "", "none asked");
    }

    /// THE ONE RENDERER prints the whole question with who asked, when, and the piece where there
    /// was one, its words as given.
    #[test]
    fn a_question_renders_whole_with_who_asked_when_and_on_which_piece() {
        // (the stamp, the head of the line)
        let cases = [
            (
                Some("u1/implementer#0"),
                "q-x asked by implementer on u1 at 1970-01-02T00:00:01Z",
            ),
            (None, "q-x asked by no name given at 1970-01-02T00:00:01Z"),
        ];
        for (stamp, head) in cases {
            let event = recorded(raising(QUESTION_ID, "wait?", &a_question()), 86_401, stamp);
            assert_eq!(
                asked(&[event]).iter().map(line).collect::<Vec<_>>(),
                [format!(
                    "{head} about specs/x.md: wait? (quotes: \"holds no work\"; choices: (1) wait, \
                     leading to: the piece stops; (2) go on, leading to: the piece lands; \
                     recommends: go on){QUESTION_THE_ORCHESTRATORS}"
                )]
            );
        }
    }

    /// ONE TEST OF WHAT A QUESTION IS ABOUT: a question is about a spec when both paths name one
    /// file of the project, however each is written; two paths outside the project are one
    /// spec only when they read the same.
    #[test]
    fn a_question_is_about_the_spec_its_path_names_however_either_is_written() {
        // (the path the question gives, the spec, whether it is about it)
        let rows = [
            ("specs/x.md", "specs/x.md", true),
            ("./specs/x.md", "specs/x.md", true),
            ("specs/x.md", "./specs/../specs/x.md", true),
            ("/repo/specs/x.md", "specs/x.md", true),
            ("specs/x.md", "/repo/specs/x.md", true),
            ("specs/x.md", "specs/y.md", false),
            ("x.md", "specs/x.md", false),
            ("/other/specs/x.md", "specs/x.md", false),
            ("/other/x.md", "/other/x.md", true),
            ("/other/x.md", "/other/y.md", false),
            ("../x.md", "../x.md", true),
        ];
        for (path, spec, about) in rows {
            let [question] = &asked(&[recorded(asking_about("q-1", path), 1, None)])[..] else {
                panic!("one question");
            };
            assert_eq!(
                is_about(question, spec, Path::new("/repo")),
                about,
                "{path} about {spec}"
            );
        }
    }

    /// THE OPEN QUESTIONS ABOUT A RUN'S SPEC are those of every run, in the order they were asked,
    /// two on the same words apart: none for a run whose spec no question is about, and no answer
    /// at all for a run started with no spec or with no run started.
    #[test]
    fn the_open_questions_about_a_run_are_those_about_its_spec_from_any_run() {
        let ask = |id: &str, spec: &str, secs| recorded(asking_about(id, spec), secs, None);
        let start = |spec: &str, secs| {
            ev_at(
                secs,
                TYPE_RUN_STARTED,
                json!({"run": format!("r{secs}"), "spec": spec}),
            )
        };
        let log = |spec: &str| {
            vec![
                ask("q-before", "specs/x.md", 1),
                start("specs/z.md", 2),
                ask("q-earlier", "/repo/specs/x.md", 3),
                ask("q-other", "specs/y.md", 4),
                start(spec, 5),
                ask("q-now", "./specs/x.md", 6),
                ask("q-again", "./specs/x.md", 7),
            ]
        };
        let no_run = vec![ask("q-before", "specs/x.md", 1)];
        // (the case, the log, the ids open about its run)
        type Row<'a> = (&'a str, Vec<Event>, Option<&'a [&'a str]>);
        let rows: [Row; 5] = [
            (
                "a run several ask about",
                log("specs/x.md"),
                Some(&["q-before", "q-earlier", "q-now", "q-again"]),
            ),
            (
                "a run one asks about",
                log("specs/y.md"),
                Some(&["q-other"]),
            ),
            ("a run none asks about", log("specs/w.md"), Some(&[])),
            ("a run with no spec", log(""), None),
            ("no run", no_run, None),
        ];
        for (case, log, ids) in rows {
            let found = open_about_run(&log, Path::new("/repo"));
            let found: Option<Vec<&str>> =
                (found.as_ref()).map(|open| open.iter().map(|q| q.id.as_str()).collect());
            assert_eq!(found.as_deref(), ids, "{case}");
        }
    }

    /// A QUESTION LISTED AS OWED opens with its age in whole seconds, none for one recorded later
    /// than now, and prints on one line whatever line breaks its words hold.
    #[test]
    fn an_owed_question_prints_on_one_line_after_its_age_in_whole_seconds() {
        let [question] = &asked(&[recorded(asking_about("q-1", "s.md"), 100, None)])[..] else {
            panic!("one question");
        };
        assert!(
            line(question).contains("holds\nno work"),
            "its words are as given"
        );
        let ms = Duration::from_millis;
        for (now, age) in [
            (at(99), "0s"),
            (at(100), "0s"),
            (at(100) + ms(999), "0s"),
            (at(101), "1s"),
            (at(7300), "7200s"),
        ] {
            assert_eq!(
                owed_line(question, now),
                format!(
                    "{age} q-1 asked by no name given at 1970-01-01T00:01:40Z about s.md: wait? \
                     (quotes: \"holds no work\"; choices: (1) wait, leading to: the piece stops; \
                     (2) go on, leading to: the piece lands; recommends: go on)\
                     {QUESTION_THE_ORCHESTRATORS}"
                )
            );
        }
    }

    /// A `DecisionMade` for a [`run_of`], stamped by the spawn beside it when one is given.
    fn decided(data: Value, spawn: Option<&str>) -> Event {
        recorded(data, 0, spawn)
    }

    /// The claim `ground` on the question already asked, by `spawn` or at the terminal.
    fn claimed(ground: Value, spawn: Option<&str>) -> Event {
        decided(claiming(CLAIM_ID, QUESTION_ID, ground), spawn)
    }

    /// A log of the question [`QUESTION_ID`], asked before any run, then a run that plans in `plan`
    /// and `plan-critique` and owes the pieces `u1` and `u2`, then `later`, a second apart from second 4.
    fn run_of(later: Vec<Event>) -> Vec<Event> {
        let head = [
            decided(raising(QUESTION_ID, "wait?", &a_question()), None),
            ev_value(TYPE_RUN_STARTED, json!({"run": "r1"})),
            ev_value(
                TYPE_DAG_RECORDED,
                json!({"units": ["plan", "plan-critique", "u1", "u2"],
                       "planning": ["plan", "plan-critique"]}),
            ),
        ];
        let dated = |(mut event, secs): (Event, u64)| {
            event.position = secs;
            event.recorded_at = at(secs);
            event
        };
        head.into_iter().chain(later).zip(1..).map(dated).collect()
    }

    /// The request of the review spawn `id`, saying whether a final verdict ends its review.
    fn reviewing(id: &str, verdict_follows: bool) -> Event {
        let request = SpawnRequest {
            id: id.to_string(),
            verdict_follows,
            ..SpawnRequest::default()
        };
        request.to_event().expect("a request encodes")
    }

    /// The result the spawn `id` ended with, whose output is `words`.
    fn resulted(id: &str, words: &str) -> Event {
        (SpawnResult::ok(id, words).to_event()).expect("a result encodes")
    }

    /// Each claim on the one question of `log`: the piece it is for and what it holds.
    fn claims_of(log: &[Event]) -> Vec<(Option<String>, ClaimState)> {
        let [question] = &asked(log)[..] else {
            panic!("one question");
        };
        (question.claims.iter())
            .map(|claim| (claim.piece.clone(), claim.state))
            .collect()
    }

    /// WHAT A PIECE WENT ON WITH (spec 202): each question that held it until it went on with the
    /// answer, told as every question is, in the order they were asked, one that holds it still, or
    /// held another piece, not among them.
    #[test]
    fn a_piece_is_told_each_question_whose_answer_it_went_on_with() {
        let asks = |id: &str, piece: &str| {
            let claim = claiming(&format!("c-{id}"), id, on_piece(a_harm(), piece));
            [raising(id, "and?", &a_question()), claim].map(|asked| decided(asked, None))
        };
        let says = |question: &str| {
            decided(
                answering(&format!("a-{question}"), question, question),
                None,
            )
        };
        let went_on = |piece: &str| {
            let mark = json!({"id": piece, "status": "answered", "attempt": 1});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        let log = run_of(
            [
                ("q-1", "u1"),
                ("q-2", "u2"),
                ("q-3", "u1"),
                ("q-4", "u1"),
                ("q-5", "u1"),
            ]
            .iter()
            .flat_map(|(id, piece)| asks(id, piece))
            .chain(["q-3", "q-1", "q-2", "q-4"].map(says))
            .chain([went_on("u1"), went_on("u2")])
            .collect(),
        );
        let asked = asked(&log);
        let lines = |ids: &[&str]| -> String {
            (asked.iter())
                .filter(|question| ids.contains(&&*question.id))
                .map(|question| {
                    format!("\n- {}", told_line(&one_line(question), Some(&question.id)))
                })
                .collect()
        };
        let rows = [
            ("u1", lines(&["q-1", "q-3", "q-4"])),
            ("u2", lines(&["q-2"])),
            ("u3", String::new()),
        ];
        for (piece, told) in rows {
            assert_eq!(went_on_with(&asked, piece), told, "{piece}");
        }
    }

    /// WHAT A RUN WITH NOTHING LEFT BUT WAITING IS LEFT TO HAVE ANSWERED (spec 202): each open
    /// question that holds a piece, in the order they were asked, with each piece it holds once, a
    /// piece that never started included, then each piece handed back that no question holds. An
    /// answered question, one that holds nothing, and a question whose piece went on are not among
    /// them, and with none left the run has nothing to have answered, whatever else was handed back.
    #[test]
    fn a_run_is_left_to_have_answered_each_open_question_that_holds_a_piece() {
        let handed_back = |piece: &str| ev_value(TYPE_UNIT_ESCALATED, json!({"id": piece}));
        let ask = |id: &str| decided(raising(id, "and?", &a_question()), None);
        let claim = |id: &str, question: &str, piece: &str| {
            decided(claiming(id, question, on_piece(a_harm(), piece)), None)
        };
        let says =
            |question: &str| decided(answering(&format!("a-{question}"), question, "wait"), None);
        let went_on = json!({"id": "u1", "status": "answered", "attempt": 1});
        let left = |questions: &str, others: &str| Some(waiting_hold(questions, others).action);
        // (the case, the records after the run's start, what is left)
        let rows = [
            ("a question no claim names", vec![handed_back("u1")], None),
            (
                "two pieces, one claimed twice, and none of them started",
                vec![
                    claim("c-1", QUESTION_ID, "u2"),
                    claim("c-2", QUESTION_ID, "u1"),
                    claim("c-3", QUESTION_ID, "u2"),
                ],
                left("q-x (holds u1, u2)", ""),
            ),
            (
                "two questions on one piece, beside a piece no question holds",
                vec![
                    ask("q-a"),
                    claim("c-1", "q-a", "u1"),
                    claim("c-2", QUESTION_ID, "u1"),
                    handed_back("u1"),
                    handed_back("u2"),
                ],
                left(
                    "q-x (holds u1), q-a (holds u1)",
                    "; handed back for another reason: u2",
                ),
            ),
            (
                "one of a piece's two questions answered",
                vec![
                    ask("q-a"),
                    claim("c-1", "q-a", "u1"),
                    claim("c-2", QUESTION_ID, "u1"),
                    says(QUESTION_ID),
                    handed_back("u1"),
                ],
                left("q-a (holds u1)", ""),
            ),
            (
                "an answered piece that has not gone on is handed back for no other reason",
                vec![
                    ask("q-a"),
                    claim("c-1", QUESTION_ID, "u1"),
                    claim("c-2", "q-a", "u2"),
                    says(QUESTION_ID),
                    handed_back("u1"),
                    handed_back("u2"),
                ],
                left("q-a (holds u2)", ""),
            ),
            (
                "the one question answered",
                vec![
                    claim("c-1", QUESTION_ID, "u1"),
                    says(QUESTION_ID),
                    handed_back("u1"),
                    handed_back("u2"),
                ],
                None,
            ),
            (
                "the piece went on with its answer",
                vec![
                    claim("c-1", QUESTION_ID, "u1"),
                    handed_back("u1"),
                    says(QUESTION_ID),
                    ev_value(TYPE_UNIT_STATUS, went_on),
                ],
                None,
            ),
            (
                "a question whose id holds a line break",
                vec![ask("q\nb"), claim("c-1", "q\nb", "u1"), handed_back("u1")],
                left("q b (holds u1)", ""),
            ),
        ];
        for (case, later, expected) in rows {
            assert_eq!(left_to_answer(&run_of(later)), expected, "{case}");
        }
    }

    /// WHAT A PIECE HANDED BACK WAITS ON (spec 202): each question a claim holds it for, in the
    /// order they were asked, and those of them no answer stands for, and it reads so; a piece
    /// that is not handed back, or that no claim holds, waits on none. Once it has gone on with
    /// the answer to a question, the claim that held it for that question holds it no longer, and it
    /// reads as answered and by whom until the attempt the answer gave it ends.
    #[test]
    fn a_piece_handed_back_while_a_claim_holds_it_waits_on_its_questions_and_shows_those_left() {
        let builder = Some("u1/implementer#0");
        let handed_back = |piece: &str| ev_value(TYPE_UNIT_ESCALATED, json!({"id": piece}));
        let went_on = |piece: &str| {
            let mark = json!({"id": piece, "status": "answered", "attempt": 1});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        let claim = || claimed(a_harm(), builder);
        let ask_second = || decided(raising("q-2", "and?", &a_question()), None);
        let claim_second = || decided(claiming("c-2", "q-2", a_harm()), builder);
        let says =
            |question: &str| decided(answering(&format!("a-{question}"), question, "wait"), None);
        let waits = |questions: &[&str], left: &[&str]| {
            let answered = questions.iter().filter(|id| !left.contains(id));
            Waiting {
                questions: questions.iter().map(|id| id.to_string()).collect(),
                left: left.iter().map(|id| id.to_string()).collect(),
                answered: answered
                    .map(|id| (id.to_string(), "no name given".to_string()))
                    .collect(),
                going: false,
            }
        };
        let resumed = || {
            let grant = json!({"unit": "u1", "attempts_granted": 1, "by": "operator"});
            ev_value(TYPE_UNIT_RESUMED, grant)
        };
        let unmerged = || {
            let mark = json!({"id": "u1", "status": "ended-unmerged"});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        let gone_on = |questions: &[&str]| Waiting {
            going: true,
            ..waits(questions, &[])
        };
        let holds = what_an_answer_does("it");
        let left_one = format!("handed back for question q-x (left: q-x){holds}");
        let left_second = format!("handed back for question q-2 (left: q-2){holds}");
        let left_of_two = format!(
            "handed back for questions q-x, q-2 (left: q-2), answered by no name given (q-x){holds}"
        );
        let left_none =
            "handed back for question q-x (left: none), answered by no name given (q-x)";
        // (the case, the records after the run's start, each piece waiting and what it waits
        // on, and how each reads)
        type Row<'a> = (&'a str, Vec<Event>, Vec<(&'a str, Waiting)>, Vec<&'a str>);
        let rows: Vec<Row> = vec![
            (
                "a claim holds it and no answer stands",
                vec![claim(), handed_back("u1")],
                vec![("u1", waits(&["q-x"], &["q-x"]))],
                vec![&*left_one],
            ),
            (
                "its one question has an answer",
                vec![claim(), says("q-x"), handed_back("u1")],
                vec![("u1", waits(&["q-x"], &[]))],
                vec![left_none],
            ),
            (
                "two questions hold it and one has an answer",
                vec![
                    ask_second(),
                    claim_second(),
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                ],
                vec![("u1", waits(&["q-x", "q-2"], &["q-2"]))],
                vec![&*left_of_two],
            ),
            (
                "the orchestrator's claim names it",
                vec![claimed(on_piece(a_harm(), "u2"), None), handed_back("u2")],
                vec![("u2", waits(&["q-x"], &["q-x"]))],
                vec![&*left_one],
            ),
            (
                "a claim holds it but it is not handed back",
                vec![claim()],
                vec![],
                vec![],
            ),
            (
                "it was resumed by hand, and nothing has started on it since",
                vec![handed_back("u1"), resumed(), claim()],
                vec![("u1", waits(&["q-x"], &["q-x"]))],
                vec![&*left_one],
            ),
            (
                "it was resumed by hand, and an agent has started on it since",
                vec![
                    handed_back("u1"),
                    resumed(),
                    reviewing("u1/implementer#1", false),
                    claim(),
                ],
                vec![],
                vec![],
            ),
            (
                "it was resumed by hand, and went on with the answer",
                vec![
                    handed_back("u1"),
                    resumed(),
                    claim(),
                    says("q-x"),
                    went_on("u1"),
                ],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "its attempt ended with its work kept unmerged",
                vec![unmerged(), claim()],
                vec![("u1", waits(&["q-x"], &["q-x"]))],
                vec![&*left_one],
            ),
            (
                "its attempt ended unmerged, and it went on with the answer",
                vec![unmerged(), claim(), says("q-x"), went_on("u1")],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "it went on with the answer, and that attempt ended unmerged",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    unmerged(),
                ],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "it was resumed by hand and went on, and it is claimed on another question since",
                vec![
                    handed_back("u1"),
                    resumed(),
                    claim(),
                    says("q-x"),
                    went_on("u1"),
                    ask_second(),
                    claim_second(),
                ],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "its attempt ended unmerged and it went on, and it is claimed on another question since",
                vec![
                    unmerged(),
                    claim(),
                    says("q-x"),
                    went_on("u1"),
                    ask_second(),
                    claim_second(),
                ],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "its attempt ended unmerged, and an agent has started on it since",
                vec![unmerged(), reviewing("u1/implementer#1", false), claim()],
                vec![],
                vec![],
            ),
            (
                "its attempt ended unmerged, and no claim holds it",
                vec![unmerged()],
                vec![],
                vec![],
            ),
            (
                "it is handed back with no claim",
                vec![handed_back("u1")],
                vec![],
                vec![],
            ),
            (
                "the claim holds another piece",
                vec![claimed(on_piece(a_harm(), "u2"), None), handed_back("u1")],
                vec![],
                vec![],
            ),
            (
                "the claim came after the answer and holds none",
                vec![says("q-x"), claim(), handed_back("u1")],
                vec![],
                vec![],
            ),
            (
                "it went on with the answer, and is handed back with no other claim",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    handed_back("u1"),
                ],
                vec![],
                vec![],
            ),
            (
                "it went on with the answer, and the question is answered again",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    decided(answering("a-later", "q-x", "go on"), None),
                    handed_back("u1"),
                ],
                vec![],
                vec![],
            ),
            (
                "it went on with the answer",
                vec![claim(), says("q-x"), handed_back("u1"), went_on("u1")],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "it went on with the answers to two questions, one a later answer replaced",
                vec![
                    ask_second(),
                    claim_second(),
                    claim(),
                    says("q-x"),
                    says("q-2"),
                    handed_back("u1"),
                    went_on("u1"),
                    decided(
                        named(answering("a-later", "q-x", "go on"), "sam\nlee"),
                        None,
                    ),
                ],
                vec![(
                    "u1",
                    Waiting {
                        answered: vec![
                            ("q-x".to_string(), "sam\nlee".to_string()),
                            ("q-2".to_string(), "no name given".to_string()),
                        ],
                        ..gone_on(&["q-x", "q-2"])
                    },
                )],
                vec!["answered by sam lee (q-x), no name given (q-2)"],
            ),
            (
                "it went on, and that attempt failed",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    ev_value(
                        TYPE_UNIT_FAILED,
                        json!({"id": "u1", "attempts": 0, "attempt": 1}),
                    ),
                ],
                vec![],
                vec![],
            ),
            (
                "it went on and landed",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "u1"})),
                ],
                vec![],
                vec![],
            ),
            (
                "it went on, and is claimed on another question before it is handed back",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    ask_second(),
                    claim_second(),
                ],
                vec![("u1", gone_on(&["q-x"]))],
                vec!["answered by no name given (q-x)"],
            ),
            (
                "another piece went on",
                vec![claim(), says("q-x"), went_on("u2"), handed_back("u1")],
                vec![("u1", waits(&["q-x"], &[]))],
                vec![left_none],
            ),
            (
                "it went on, and is claimed on another question",
                vec![
                    claim(),
                    says("q-x"),
                    handed_back("u1"),
                    went_on("u1"),
                    ask_second(),
                    claim_second(),
                    handed_back("u1"),
                ],
                vec![("u1", waits(&["q-2"], &["q-2"]))],
                vec![&*left_second],
            ),
            (
                "it went on while one of its questions had no answer",
                vec![
                    claim(),
                    says("q-x"),
                    ask_second(),
                    claim_second(),
                    handed_back("u1"),
                    went_on("u1"),
                    handed_back("u1"),
                ],
                vec![("u1", waits(&["q-2"], &["q-2"]))],
                vec![&*left_second],
            ),
        ];
        for (case, later, want, lines) in rows {
            let log = run_of(later);
            let got = waiting(&log);
            let want: BTreeMap<String, Waiting> = (want.into_iter())
                .map(|(piece, waits)| (piece.to_string(), waits))
                .collect();
            assert_eq!(got, want, "{case}");
            let read: Vec<String> = got.values().map(Waiting::line).collect();
            assert_eq!(read, lines, "{case}");
            for (piece, waits) in got.iter().filter(|(_, waits)| !waits.going) {
                assert_eq!(holding(&asked(&log), piece), waits.questions, "{case}");
            }
            let run = crate::run::current_run(&log).to_vec();
            let after = [before_the_run(&log), run].concat();
            assert_eq!(
                waiting(&after),
                got,
                "{case}, its run read after what came before it"
            );
        }
    }

    /// WHAT A READER OF THE RUN ALONE READS BEFORE IT (spec 202): the records of a question, an
    /// answer or a claim from before the current run, in order, and no other record, nor any of the
    /// run's own, nor any at all when no run has started.
    #[test]
    fn the_records_of_questions_before_the_run_are_those_its_events_are_read_after() {
        let question = || decided(raising(QUESTION_ID, "wait?", &a_question()), None);
        let answer = || decided(answering("a-1", QUESTION_ID, "wait"), None);
        let claim = || claimed(a_harm(), Some("u1/implementer#0"));
        let plain = || decided(json!({"id": "d-1", "summary": "go on"}), None);
        let started = |run: &str| ev_value(TYPE_RUN_STARTED, json!({"run": run}));
        // (the case, the read, the positions of the records read before its run)
        let rows: Vec<(&str, Vec<Event>, Vec<u64>)> = vec![
            (
                "a question, a claim and an answer before the run, beside a plain decision",
                vec![
                    question(),
                    plain(),
                    started("r0"),
                    claim(),
                    answer(),
                    started("r1"),
                    plain(),
                ],
                vec![1, 4, 5],
            ),
            ("no run has started", vec![question(), claim()], vec![]),
            (
                "the run asks its own question",
                vec![plain(), started("r1"), question(), claim()],
                vec![],
            ),
        ];
        for (case, read, want) in rows {
            let read: Vec<Event> = (read.into_iter().zip(1..))
                .map(|(mut event, position)| {
                    event.position = position;
                    event
                })
                .collect();
            let got: Vec<u64> = (before_the_run(&read).iter())
                .map(|event| event.position)
                .collect();
            assert_eq!(got, want, "{case}");
        }
    }

    /// WHAT A CLAIM HOLDS, at the moment it is made and after: it holds its piece, an agent's the
    /// one its spawn is of and the orchestrator's the one it names, but for a claim that shows no
    /// ground, on a question already answered, for a piece that has landed or is none of the run's,
    /// or of unclear words by any but the piece's builders; and an agent that plans is at work on
    /// none, whatever else is so of its claim.
    #[test]
    fn a_claim_holds_its_piece_but_where_the_record_says_it_holds_none() {
        use ClaimState::{Holds, HoldsNone};
        let harm = |spawn| claimed(a_harm(), Some(spawn));
        let unclear = |spawn| claimed(an_unclear(), spawn);
        let named = |piece: &str| claimed(on_piece(a_harm(), piece), None);
        let landed = |piece: &str| ev_value(TYPE_UNIT_INTEGRATED, json!({"id": piece}));
        let taken_back = || ev_value(TYPE_UNIT_FAILED, json!({"id": "u1"}));
        let says = || decided(answering(ANSWER_ID, QUESTION_ID, "wait"), None);
        let unknown = || decided(not_knowing(ANSWER_ID, QUESTION_ID), None);
        let builder = "u1/implementer#0";
        let not_a_builder = || HoldsNone(Unheld::NotBuilder);
        let on_no_piece = || HoldsNone(Unheld::OnNoPiece);
        // (the case, the records after the run's start, the piece the claim is for, what it holds)
        type Row<'a> = (&'a str, Vec<Event>, Option<&'a str>, ClaimState);
        let rows: Vec<Row> = vec![
            ("a builder's", vec![harm(builder)], Some("u1"), Holds),
            (
                "an agent's that names another piece",
                vec![claimed(on_piece(a_harm(), "u2"), Some(builder))],
                Some("u1"),
                Holds,
            ),
            (
                "a planner's",
                vec![harm("plan/implementer#0")],
                None,
                on_no_piece(),
            ),
            (
                "a plan critic's whose review ends in a verdict",
                vec![
                    reviewing("plan-critique/adversary#0", true),
                    harm("plan-critique/adversary#0"),
                ],
                None,
                on_no_piece(),
            ),
            (
                "a planner's of unclear words that shows no ground, on an answered question",
                vec![
                    says(),
                    claimed(json!({"ground": "unclear"}), Some("plan/replan#1")),
                ],
                None,
                on_no_piece(),
            ),
            (
                "the orchestrator's, naming the plan",
                vec![named("plan")],
                Some("plan"),
                HoldsNone(Unheld::NoPiece),
            ),
            (
                "a conflict resolver's of harm",
                vec![harm("u1/implementer#0~retry1")],
                Some("u1"),
                Holds,
            ),
            (
                "a stamp that is of no piece",
                vec![harm("s-1")],
                None,
                on_no_piece(),
            ),
            (
                "the orchestrator's, naming one",
                vec![named("u2")],
                Some("u2"),
                Holds,
            ),
            (
                "the orchestrator's, naming one started and not in the plan",
                vec![
                    ev_value(TYPE_UNIT_STARTED, json!({"id": "u3"})),
                    named("u3"),
                ],
                Some("u3"),
                Holds,
            ),
            (
                "the orchestrator's, naming one of no unit",
                vec![named("u3")],
                Some("u3"),
                HoldsNone(Unheld::NoPiece),
            ),
            (
                "the orchestrator's, naming a blank",
                vec![named(" ")],
                None,
                HoldsNone(Unheld::NoPiece),
            ),
            (
                "the orchestrator's, naming none",
                vec![claimed(a_harm(), None)],
                None,
                HoldsNone(Unheld::NoPiece),
            ),
            (
                "one that shows no ground",
                vec![claimed(json!({"ground": "harm"}), Some(builder))],
                Some("u1"),
                HoldsNone(Unheld::NoGround(CLAIM_LACKS_HARM)),
            ),
            (
                "unclear words, by the implementer",
                vec![unclear(Some("u1/implementer#2"))],
                Some("u1"),
                Holds,
            ),
            (
                "unclear words, by the test author",
                vec![unclear(Some("u1/sdet-author#0"))],
                Some("u1"),
                Holds,
            ),
            (
                "unclear words, by a conflict resolver",
                vec![unclear(Some("u1/implementer#0~retry3"))],
                Some("u1"),
                not_a_builder(),
            ),
            (
                "unclear words, by a lens",
                vec![unclear(Some("u1/lens:sdet#0"))],
                Some("u1"),
                not_a_builder(),
            ),
            (
                "unclear words, by the orchestrator",
                vec![claimed(on_piece(an_unclear(), "u1"), None)],
                Some("u1"),
                not_a_builder(),
            ),
            (
                "answered before it",
                vec![says(), harm(builder)],
                Some("u1"),
                HoldsNone(Unheld::Answered),
            ),
            (
                "answered with an I don't know before it",
                vec![unknown(), harm(builder)],
                Some("u1"),
                Holds,
            ),
            (
                "answered after it",
                vec![harm(builder), says()],
                Some("u1"),
                Holds,
            ),
            (
                "landed before it",
                vec![landed("u1"), harm(builder)],
                Some("u1"),
                HoldsNone(Unheld::Landed),
            ),
            (
                "landed after it",
                vec![harm(builder), landed("u1")],
                Some("u1"),
                HoldsNone(Unheld::Landed),
            ),
            (
                "landed, then taken back",
                vec![landed("u1"), taken_back(), harm(builder)],
                Some("u1"),
                Holds,
            ),
            (
                "another piece landed",
                vec![harm(builder), landed("u2")],
                Some("u1"),
                Holds,
            ),
            (
                "a run record that cannot be read",
                vec![ev_value(TYPE_UNIT_STARTED, json!(7)), harm(builder)],
                Some("u1"),
                Holds,
            ),
        ];
        for (case, later, piece, state) in rows {
            assert_eq!(
                claims_of(&run_of(later)),
                [(piece.map(str::to_string), state)],
                "{case}"
            );
        }
    }

    /// A HOLD LASTS FOR THE RUN IT WAS CLAIMED IN: a claim made before the latest run started
    /// holds none, and one made again in that run holds.
    #[test]
    fn a_claim_holds_only_in_the_run_it_is_made_in() {
        let builder = Some("u1/implementer#0");
        let u1 = || Some("u1".to_string());
        let earlier = ClaimState::HoldsNone(Unheld::OtherRun);
        let mut log = run_of(vec![
            claimed(a_harm(), builder),
            ev_value(TYPE_RUN_STARTED, json!({"run": "r2"})),
        ]);
        assert_eq!(claims_of(&log), [(u1(), earlier)]);
        log.push(claimed(a_harm(), builder));
        assert_eq!(
            claims_of(&log),
            [(u1(), earlier), (u1(), ClaimState::Holds)]
        );
    }

    /// WHAT ANOTHER LIVE RUN CLAIMS OR GOES ON WITH IS ITS OWN (spec 215): given two runs live on one
    /// record, each with a piece and an agent of one name, when the other run claims this run's
    /// question among this run's records and goes on with its answer, then its claim holds nothing
    /// here, this run's own claim holds its piece still, and a reader of this run alone reads the
    /// other's claim with the records of other runs.
    #[test]
    fn another_live_runs_claim_and_its_going_on_touch_nothing_of_this_run() {
        let of = |run: &str, event: Event| stamped(event, [run, "/work", "host", "me"]);
        let start = |run: &str| of(run, ev_value(TYPE_RUN_STARTED, json!({"run": run})));
        let ask = decided(raising(QUESTION_ID, "wait?", &a_question()), None);
        let claim = |id: &str| {
            let claims = claiming(id, QUESTION_ID, a_harm());
            decided(claims, Some("u1/implementer#0"))
        };
        let says = decided(answering("a-1", QUESTION_ID, "wait"), None);
        let went_on = json!({"id": "u1", "status": "answered", "attempt": 1});
        let log = [
            start("theirs"),
            start("ours"),
            of("ours", ask),
            of("theirs", claim("c-theirs")),
            of("ours", claim("c-ours")),
            of("ours", says),
            of("theirs", ev_value(TYPE_UNIT_STATUS, went_on)),
        ];
        let [question] = &asked(&log)[..] else {
            panic!("one question");
        };
        let holds: Vec<(&str, bool)> = (question.claims.iter())
            .map(|claim| (claim.id.as_str(), claim.state == ClaimState::Holds))
            .collect();
        assert_eq!(holds, [("c-theirs", false), ("c-ours", true)]);
        assert_eq!(before_the_run(&log), [log[3].clone()]);
    }

    /// A CLAIM OF NO RUN IS READ IN ITS CLONE'S LAST (spec 215): given a claim a terminal recorded
    /// while its clone had no live run, whose record names the clone and no run, when it follows the
    /// start of that clone's run, or of one from before the stamps, then it is read in that run; made
    /// before that start, or by another clone, it holds nothing there.
    #[test]
    fn a_claim_of_no_run_is_read_in_the_run_its_clone_started_last() {
        let from = |clone: Option<&str>, event: Event| match clone {
            Some(clone) => event.with_meta(META_CLONE, clone),
            None => event,
        };
        let start = |of| from(of, run_started("r1", &[]));
        let claim = || from(Some("/work/a"), claimed(a_harm(), Some("u1/implementer#0")));
        let ask = decided(raising(QUESTION_ID, "wait?", &a_question()), None);
        // (the case, the start's clone, whether the claim follows the start, what it holds)
        let rows = [
            ("its clone's run", Some("/work/a"), true, true),
            ("a run from before the stamps", None, true, true),
            ("before its clone's run", Some("/work/a"), false, false),
            ("another clone's run", Some("/work/b"), true, false),
        ];
        for (case, of, follows, holds) in rows {
            let log = match follows {
                true => [ask.clone(), start(of), claim()],
                false => [ask.clone(), claim(), start(of)],
            };
            let state = asked(&log)[0].claims[0].state == ClaimState::Holds;
            assert_eq!(state, holds, "{case}");
        }
    }

    /// A REVIEWER'S CLAIM IS UNDECIDED UNTIL THE FINAL VERDICT of the review it is in, where its
    /// spawn's request says one follows: the verdict of the same piece and attempt, given in the
    /// claimant's own infra rerun or a later one and not in an earlier one, however each of the two
    /// was respawned, and no result that gives none. Once that attempt is over with no such
    /// verdict, charged as failed or followed by a later one's verdict, the claim holds. Where no
    /// verdict follows, and for the agent that gives it, it holds at once; one that holds none is
    /// never undecided.
    #[test]
    fn a_reviewers_claim_is_undecided_until_the_final_verdict_of_its_review() {
        use ClaimState::{AwaitsVerdict, Holds, HoldsNone};
        let approve = "{\"verdict\":\"approve\"}";
        let gave = |id: &str| resulted(id, approve);
        let rejected = |id: &str| resulted(id, "words\n{\"verdict\":\"reject\"}");
        let failed = |unit: &str, attempts: u32| {
            ev_value(TYPE_UNIT_FAILED, json!({"id": unit, "attempts": attempts}))
        };
        let failed_at = |unit: &str, attempts: u32, attempt: u32| {
            let failure = json!({"id": unit, "attempts": attempts, "attempt": attempt});
            ev_value(TYPE_UNIT_FAILED, failure)
        };
        let lens = "u1/lens:sdet#1";
        let reviewed = |id: &str, ground: Value, last: Vec<Event>| {
            [vec![reviewing(id, true), claimed(ground, Some(id))], last].concat()
        };
        let harm = |id: &str, last| reviewed(id, a_harm(), last);
        // (the case, the records after the run's start, what the claim holds)
        let rows = [
            (
                "a lens's, no verdict yet",
                harm(lens, vec![]),
                AwaitsVerdict,
            ),
            (
                "an adversary's, no verdict yet",
                harm("u1/adversary#0", vec![]),
                AwaitsVerdict,
            ),
            (
                "the verdict approves",
                harm(lens, vec![gave("u1/adjudicator#1")]),
                Holds,
            ),
            (
                "the verdict rejects",
                harm(lens, vec![rejected("u1/adjudicator#1")]),
                Holds,
            ),
            (
                "another piece's verdict",
                harm(lens, vec![gave("u2/adjudicator#1")]),
                AwaitsVerdict,
            ),
            (
                "an earlier attempt's verdict, of a later rerun",
                harm(lens, vec![gave("u1/adjudicator#0~retry3")]),
                AwaitsVerdict,
            ),
            (
                "a later attempt's verdict, of an earlier rerun",
                harm("u1/lens:sdet#1~retry3", vec![gave("u1/adjudicator#2")]),
                Holds,
            ),
            (
                "its attempt failed with no verdict",
                harm(lens, vec![failed("u1", 2)]),
                Holds,
            ),
            (
                "the attempt before its own failed",
                harm(lens, vec![failed("u1", 1)]),
                AwaitsVerdict,
            ),
            (
                "another piece's attempt failed",
                harm(lens, vec![failed("u2", 2)]),
                AwaitsVerdict,
            ),
            (
                "its attempt failed at no cost to the count",
                harm(lens, vec![failed_at("u1", 1, 1)]),
                Holds,
            ),
            (
                "the attempt before its own failed, and says which it was",
                harm(lens, vec![failed_at("u1", 1, 0)]),
                AwaitsVerdict,
            ),
            (
                "the verdict of a respawned adjudicator",
                harm(lens, vec![gave("u1/adjudicator#1~retry2")]),
                Holds,
            ),
            (
                "the verdict of the rerun after it",
                harm(lens, vec![gave("u1/adjudicator#1~retry3")]),
                Holds,
            ),
            (
                "the verdict of the rerun after it, a reject",
                harm(lens, vec![rejected("u1/adjudicator#1~retry3")]),
                Holds,
            ),
            (
                "a respawned lens's, of a rerun",
                harm(
                    "u1/lens:sdet#1~retry5",
                    vec![gave("u1/adjudicator#1~retry3")],
                ),
                Holds,
            ),
            (
                "a lens's of a rerun, the verdict before it",
                harm(
                    "u1/lens:sdet#1~retry3",
                    vec![gave("u1/adjudicator#1~retry2")],
                ),
                AwaitsVerdict,
            ),
            (
                "a result with no verdict",
                harm(lens, vec![resulted("u1/adjudicator#1", "words")]),
                AwaitsVerdict,
            ),
            (
                "a result that failed",
                harm(
                    lens,
                    vec![SpawnResult {
                        output: approve.to_string(),
                        ..SpawnResult::failed("u1/adjudicator#1", "stopped")
                    }
                    .to_event()
                    .expect("a result encodes")],
                ),
                AwaitsVerdict,
            ),
            (
                "a reviewer's own words",
                harm(lens, vec![gave(lens)]),
                AwaitsVerdict,
            ),
            (
                "no verdict follows",
                vec![reviewing(lens, false), claimed(a_harm(), Some(lens))],
                Holds,
            ),
            ("no request", vec![claimed(a_harm(), Some(lens))], Holds),
            (
                "a reviewer's of unclear words",
                reviewed(lens, an_unclear(), vec![]),
                HoldsNone(Unheld::NotBuilder),
            ),
            (
                "a reviewer's of a piece that landed",
                harm(
                    lens,
                    vec![ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "u1"}))],
                ),
                HoldsNone(Unheld::Landed),
            ),
        ];
        for (case, later, state) in rows {
            assert_eq!(
                claims_of(&run_of(later)),
                [(Some("u1".to_string()), state)],
                "{case}"
            );
        }
    }

    /// THE FINAL VERDICT DECIDES A REVIEWER'S CLAIM: a claim it upholds holds and one it does not
    /// mention holds, one it turns down holds nothing, whether it approves the work or rejects it,
    /// and the claim says which of the three it was from then on, whatever a later verdict says or
    /// the piece does. The verdict that decides is the first final one: not a reject that blames
    /// infrastructure, whose review is run again, unless the attempt fails with no other or is a
    /// lane its group counts lost; and not one after which its review asks the adjudicator again. A
    /// later lane's verdict decides no claim of an earlier lane's review. Only a claim made before
    /// the verdict is upheld or turned down by it, and only a reviewer's.
    #[test]
    fn the_final_verdict_of_its_review_decides_a_reviewers_claim_and_the_claim_says_how() {
        use ClaimState::{AwaitsVerdict, Holds, HoldsNone};
        use Judged::{NotMentioned, TurnedDown, Upheld};
        let lens = "u1/lens:sdet#1";
        let verdict_at = "u1/adjudicator#1";
        let turned_down = HoldsNone(Unheld::TurnedDown);
        let landed = || ev_value(TYPE_UNIT_INTEGRATED, json!({"id": "u1"}));
        let failed =
            |attempts: u32| ev_value(TYPE_UNIT_FAILED, json!({"id": "u1", "attempts": attempts}));
        let claim = || vec![reviewing(lens, true), claimed(a_harm(), Some(lens))];
        // The result of `id`: a verdict of `word` that lists the claims `lists` does.
        let says = |id: &str, word: &str, lists: Value| {
            let mut line = lists;
            line["verdict"] = json!(word);
            resulted(id, &format!("words\n{line}"))
        };
        let up = || json!({"claims_upheld": ["c-0", CLAIM_ID]});
        let down = || json!({"claims_turned_down": ["c-0", CLAIM_ID]});
        let silent = || json!({});
        let blames = |mut lists: Value| {
            lists["cause"] = json!("infra-fault");
            lists
        };
        let after = |records: Vec<Event>| [claim(), records].concat();
        // The mark a group records at the attempt of a lane it counts lost.
        let lane = |piece: &str, status: &str, attempt: u32| {
            let mark = json!({"id": piece, "status": status, "attempt": attempt});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        let lost = |attempt: u32| lane("u1", "speculation-rejected", attempt);
        // (the case, the records after the run's start, what the claim holds, what the verdict said)
        type Row<'a> = (&'a str, Vec<Event>, ClaimState, Option<Judged>);
        let mut rows: Vec<Row> = vec![
            ("no verdict yet", claim(), AwaitsVerdict, None),
            (
                "the attempt failed with no verdict",
                after(vec![failed(2)]),
                Holds,
                None,
            ),
            (
                "turned down after the attempt failed with no verdict",
                after(vec![failed(2), says("u1/adjudicator#2", "approve", down())]),
                Holds,
                None,
            ),
            (
                "turned down by the verdict of an attempt after it, its own not failed",
                after(vec![says("u1/adjudicator#2", "approve", down())]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "in both lists",
                after(vec![says(
                    verdict_at,
                    "approve",
                    json!({"claims_upheld": [CLAIM_ID], "claims_turned_down": [CLAIM_ID]}),
                )]),
                Holds,
                Some(Upheld),
            ),
            (
                "among the findings the verdict upholds and discards",
                after(vec![says(
                    verdict_at,
                    "approve",
                    json!({"upheld": [CLAIM_ID], "discarded": [CLAIM_ID]}),
                )]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "another claim alone in the lists",
                after(vec![says(
                    verdict_at,
                    "approve",
                    json!({"claims_upheld": ["c-0"], "claims_turned_down": ["c-1"]}),
                )]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "lists of another shape",
                after(vec![says(
                    verdict_at,
                    "approve",
                    json!({"claims_turned_down": CLAIM_ID}),
                )]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "a verdict line above one that gives no verdict",
                after(vec![resulted(
                    verdict_at,
                    "{\"verdict\":\"approve\"}\n{\"upheld\":[]}",
                )]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "turned down, then a later attempt's verdict says nothing",
                after(vec![
                    says(verdict_at, "reject", down()),
                    failed(2),
                    says("u1/adjudicator#2", "approve", silent()),
                ]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "turned down, then the review of a rerun after it upholds it",
                after(vec![
                    says(verdict_at, "approve", down()),
                    reviewing("u1/adjudicator#1~retry3", false),
                    says("u1/adjudicator#1~retry3", "approve", up()),
                ]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "turned down by an earlier rerun's verdict",
                vec![
                    reviewing("u1/lens:sdet#1~retry3", true),
                    claimed(a_harm(), Some("u1/lens:sdet#1~retry3")),
                    says("u1/adjudicator#1~retry2", "approve", down()),
                ],
                AwaitsVerdict,
                None,
            ),
            (
                "turned down by a reject that blames infrastructure",
                after(vec![says(verdict_at, "reject", blames(down()))]),
                AwaitsVerdict,
                None,
            ),
            (
                "turned down by one, and not mentioned by the rerun's verdict",
                after(vec![
                    says(verdict_at, "reject", blames(down())),
                    says("u1/adjudicator#1~retry3", "approve", silent()),
                ]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "turned down by one, and the attempt failed with no other",
                after(vec![says(verdict_at, "reject", blames(down())), failed(2)]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "upheld by one, and its lane is lost",
                after(vec![says(verdict_at, "reject", blames(up())), lost(1)]),
                Holds,
                Some(Upheld),
            ),
            (
                "turned down by one, and its lane is lost",
                after(vec![says(verdict_at, "reject", blames(down())), lost(1)]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "not mentioned by one, and its lane is lost",
                after(vec![says(verdict_at, "reject", blames(silent())), lost(1)]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "its lane is lost with no verdict",
                after(vec![lost(1)]),
                Holds,
                None,
            ),
            (
                "its lane's meeting ended with nobody ruling",
                after(vec![lane("u1", "speculation-unjudged", 1)]),
                Holds,
                None,
            ),
            (
                "the meeting of the lane before its own ended with nobody ruling",
                after(vec![lane("u1", "speculation-unjudged", 0)]),
                AwaitsVerdict,
                None,
            ),
            (
                "upheld by one, its lane lost, and turned down by a later lane's verdict",
                after(vec![
                    says(verdict_at, "reject", blames(up())),
                    lost(1),
                    says("u1/adjudicator#2", "approve", down()),
                ]),
                Holds,
                Some(Upheld),
            ),
            (
                "upheld by one, and the lanes before and after it are lost",
                after(vec![
                    lost(0),
                    says(verdict_at, "reject", blames(up())),
                    lost(2),
                ]),
                AwaitsVerdict,
                None,
            ),
            (
                "upheld by one, and another piece's lane is lost",
                after(vec![
                    says(verdict_at, "reject", blames(up())),
                    lane("u2", "speculation-rejected", 1),
                ]),
                AwaitsVerdict,
                None,
            ),
            (
                "upheld by one, and another mark of its lane",
                after(vec![
                    says(verdict_at, "reject", blames(up())),
                    lane("u1", "speculation-cancelled", 1),
                ]),
                AwaitsVerdict,
                None,
            ),
            (
                "turned down by an approve that names infrastructure",
                after(vec![says(verdict_at, "approve", blames(down()))]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "turned down by a verdict after which the adjudicator is asked again",
                after(vec![
                    says(verdict_at, "reject", down()),
                    reviewing("u1/adjudicator#1~retry1", false),
                ]),
                AwaitsVerdict,
                None,
            ),
            (
                "turned down by such a verdict, and upheld by the one asked for",
                after(vec![
                    says(verdict_at, "reject", down()),
                    reviewing("u1/adjudicator#1~retry1", false),
                    says("u1/adjudicator#1~retry1", "reject", up()),
                ]),
                Holds,
                Some(Upheld),
            ),
            (
                "turned down in a result the same spawn recorded again without a word of it",
                after(vec![
                    says(verdict_at, "approve", down()),
                    says(verdict_at, "approve", silent()),
                ]),
                Holds,
                Some(NotMentioned),
            ),
            (
                "made after the verdict that lists its id",
                vec![
                    reviewing(lens, true),
                    says(verdict_at, "approve", down()),
                    claimed(a_harm(), Some(lens)),
                ],
                Holds,
                Some(NotMentioned),
            ),
            (
                "turned down, and the piece landed",
                after(vec![says(verdict_at, "approve", down()), landed()]),
                turned_down,
                Some(TurnedDown),
            ),
            (
                "upheld, and the piece landed",
                after(vec![says(verdict_at, "approve", up()), landed()]),
                HoldsNone(Unheld::Landed),
                Some(Upheld),
            ),
            (
                "a builder's, turned down",
                vec![
                    claimed(a_harm(), Some("u1/implementer#1")),
                    says(verdict_at, "approve", down()),
                ],
                Holds,
                None,
            ),
            (
                "the adjudicator's own, turned down",
                vec![
                    reviewing(verdict_at, false),
                    claimed(a_harm(), Some(verdict_at)),
                    says(verdict_at, "approve", down()),
                ],
                Holds,
                None,
            ),
            (
                "a reviewer's of unclear words, upheld",
                vec![
                    reviewing(lens, true),
                    claimed(an_unclear(), Some(lens)),
                    says(verdict_at, "approve", up()),
                ],
                HoldsNone(Unheld::NotBuilder),
                None,
            ),
        ];
        // What a verdict says of the claim, and what it makes of it, whatever it makes of the work.
        for word in ["approve", "reject"] {
            for (lists, state, said) in [
                (up(), Holds, Upheld),
                (down(), turned_down, TurnedDown),
                (silent(), Holds, NotMentioned),
            ] {
                let mut records = after(vec![says(verdict_at, word, lists)]);
                if word == "reject" {
                    records.push(failed(2));
                }
                rows.push((word, records, state, Some(said)));
            }
        }
        for (case, later, state, said) in rows {
            let log = run_of(later);
            let [question] = &asked(&log)[..] else {
                panic!("{case}: one question");
            };
            let [claim] = &question.claims[..] else {
                panic!("{case}: one claim");
            };
            assert_eq!((claim.state, claim.judged), (state, said), "{case}");
        }
    }

    /// A CLAIM MADE DURING A LANDING IS UNDECIDED UNTIL THE LANDING ENDS (spec 202), and its claimant
    /// is told so: while no agent resolves a conflict in that landing, the claim holds the piece
    /// only if the landing ends without landing it, and nothing once it lands. A claim made before
    /// the landing, after it, or while an agent resolves a conflict in it, that agent's own
    /// included, holds at once, and so does one the landing starts such an agent after. An agent
    /// its host found silent is still at work: it is run again, under the same id.
    #[test]
    fn a_claim_made_during_a_landing_is_undecided_until_the_landing_ends() {
        let undecided =
            "whether it holds u1 is not yet decided; u1 is landing, and the claim holds \
                         it only if it does not land";
        let holds = "it holds u1";
        let landed = "it holds no piece, since u1 has landed";
        let marked = |piece: &str, status: &str| {
            ev_value(TYPE_UNIT_STATUS, json!({"id": piece, "status": status}))
        };
        let lands = |piece: &str| marked(piece, "landing-start");
        let over = |piece: &str| marked(piece, "landing-over");
        let ended = |kind: &str, piece: &str| ev_value(kind, json!({"id": piece, "attempts": 1}));
        let claim = || claimed(on_piece(a_harm(), "u1"), None);
        let resolver = "u1/implementer#0~retry1";
        let next_resolver = "u1/implementer#0~retry2";
        let starts = |id: &str| reviewing(id, false);
        let done = |id: &str| resulted(id, "resolved");
        let stalled = |id: &str| {
            let fault = SpawnResult::liveness_fault(id, "silent", "infra");
            fault.to_event().expect("a result encodes")
        };
        let lens = "u1/lens:sdet#0";
        let verdict = |lists: Value| {
            let mut line = lists;
            line["verdict"] = json!("approve");
            resulted("u1/adjudicator#0", &line.to_string())
        };
        // (the case, the records after the run's start, what the claimant is told its claim does)
        type Row<'a> = (&'a str, Vec<Event>, String);
        let rows: Vec<Row> = [
            ("made during it", vec![lands("u1"), claim()], undecided),
            (
                "made during it by an agent still at work on the piece",
                vec![lands("u1"), claimed(a_harm(), Some("u1/implementer#0"))],
                undecided,
            ),
            ("made before it", vec![claim(), lands("u1")], holds),
            (
                "made during another piece's",
                vec![lands("u2"), claim()],
                holds,
            ),
            (
                "it ended without landing",
                vec![lands("u1"), claim(), over("u1")],
                holds,
            ),
            (
                "it landed the piece",
                vec![lands("u1"), claim(), ended(TYPE_UNIT_INTEGRATED, "u1")],
                landed,
            ),
            (
                "it failed the piece's attempt",
                vec![lands("u1"), claim(), ended(TYPE_UNIT_FAILED, "u1")],
                holds,
            ),
            (
                "it handed the piece back",
                vec![lands("u1"), claim(), ended(TYPE_UNIT_ESCALATED, "u1")],
                holds,
            ),
            (
                "another piece's landing ended",
                vec![
                    lands("u2"),
                    lands("u1"),
                    claim(),
                    over("u2"),
                    ended(TYPE_UNIT_INTEGRATED, "u2"),
                    ended(TYPE_UNIT_FAILED, "u2"),
                    ended(TYPE_UNIT_ESCALATED, "u2"),
                ],
                undecided,
            ),
            (
                "another landing of the piece follows the one it was made in",
                vec![lands("u1"), claim(), over("u1"), lands("u1")],
                holds,
            ),
            (
                "made after it ended without landing",
                vec![lands("u1"), over("u1"), claim()],
                holds,
            ),
            (
                "made after it failed the piece's attempt",
                vec![lands("u1"), ended(TYPE_UNIT_FAILED, "u1"), claim()],
                holds,
            ),
            (
                "made after it handed the piece back",
                vec![lands("u1"), ended(TYPE_UNIT_ESCALATED, "u1"), claim()],
                holds,
            ),
            (
                "made during the one after it",
                vec![lands("u1"), over("u1"), lands("u1"), claim()],
                undecided,
            ),
            (
                "the landing is an earlier run's",
                vec![
                    lands("u1"),
                    ev_value(TYPE_RUN_STARTED, json!({"run": "r2"})),
                    ended(TYPE_UNIT_STARTED, "u1"),
                    claim(),
                ],
                holds,
            ),
            (
                "made while an agent resolves a conflict in it",
                vec![lands("u1"), starts(resolver), claim()],
                holds,
            ),
            (
                "made by that agent",
                vec![lands("u1"), claimed(a_harm(), Some(resolver))],
                holds,
            ),
            (
                "made once that agent's turn is over",
                vec![lands("u1"), starts(resolver), done(resolver), claim()],
                undecided,
            ),
            (
                "made once that agent's turn failed",
                vec![
                    lands("u1"),
                    starts(resolver),
                    (SpawnResult::failed(resolver, "stopped").to_event())
                        .expect("a result encodes"),
                    claim(),
                ],
                undecided,
            ),
            (
                "made once that agent stalled, before it is run again",
                vec![lands("u1"), starts(resolver), stalled(resolver), claim()],
                holds,
            ),
            (
                "made once that agent stalled, and its turn then ended",
                vec![
                    lands("u1"),
                    starts(resolver),
                    stalled(resolver),
                    claim(),
                    done(resolver),
                ],
                holds,
            ),
            (
                "made once that agent stalled and, run again, ended its turn",
                vec![
                    lands("u1"),
                    starts(resolver),
                    stalled(resolver),
                    done(resolver),
                    claim(),
                ],
                undecided,
            ),
            (
                "made once that agent's turn is over, a result that cannot be read on the log",
                vec![
                    lands("u1"),
                    starts(resolver),
                    done(resolver),
                    ev_value(TYPE_SPAWN_RESULT, json!("unreadable")),
                    claim(),
                ],
                undecided,
            ),
            (
                "made while a second such agent is at work",
                vec![
                    lands("u1"),
                    starts(resolver),
                    done(resolver),
                    starts(next_resolver),
                    claim(),
                ],
                holds,
            ),
            (
                "such an agent starts after it",
                vec![lands("u1"), claim(), starts(resolver)],
                holds,
            ),
            (
                "such an agent starts after it, and ends its turn",
                vec![lands("u1"), claim(), starts(resolver), done(resolver)],
                holds,
            ),
            (
                "another piece's such agent is at work",
                vec![
                    lands("u1"),
                    starts("u2/implementer#0~retry1"),
                    claim(),
                    starts("u2/implementer#0~retry2"),
                ],
                undecided,
            ),
            (
                "the rerun of the piece's builder is on the log, and is no such agent",
                vec![lands("u1"), starts("u1/implementer#0~retry4"), claim()],
                undecided,
            ),
            (
                "a reviewer's, its verdict still to come",
                vec![
                    reviewing(lens, true),
                    lands("u1"),
                    claimed(a_harm(), Some(lens)),
                ],
                "whether it holds u1 is not yet decided; the final verdict of the review decides it",
            ),
        ]
        .into_iter()
        .map(|(case, log, says)| (case, log, says.to_string()))
        .chain([
            (
                "a reviewer's, made after its review's verdict",
                vec![
                    reviewing(lens, true),
                    verdict(json!({})),
                    lands("u1"),
                    claimed(a_harm(), Some(lens)),
                ],
                format!(
                    "{undecided}, and the final verdict of the review did not mention the claim"
                ),
            ),
            (
                "a reviewer's its verdict turned down",
                vec![
                    reviewing(lens, true),
                    lands("u1"),
                    claimed(a_harm(), Some(lens)),
                    verdict(json!({"claims_turned_down": [CLAIM_ID]})),
                ],
                "it holds no piece, since the final verdict of the review turned the claim down"
                    .to_string(),
            ),
        ])
        .collect();
        for (case, later, says) in rows {
            let made = (later.iter().find(|event| event.type_ == TYPE_DECISION_MADE))
                .expect("one claim")
                .clone();
            let log = run_of(later);
            assert_eq!(
                told_of_claim(&made, || Ok(log.clone())),
                Some(format!("the claim on {QUESTION_ID}: {says}")),
                "{case}"
            );
            let held = match says == holds {
                true => vec![QUESTION_ID.to_string()],
                false => vec![],
            };
            assert_eq!(holding(&asked(&log), "u1"), held, "{case}");
        }
    }

    /// WHAT AN ADJUDICATOR IS TOLD OF THE CLAIMS ITS VERDICT DECIDES: each question with a claim on
    /// its piece that waits for the verdict, the ids of those claims ahead of the question's line,
    /// in the order they were asked, and how its verdict line says which it upholds and which it
    /// turns down, apart from the work; nothing of a claim on another piece or one already decided,
    /// and nothing at all where none waits.
    #[test]
    fn an_adjudicator_is_told_each_claim_that_waits_for_its_verdict_and_how_to_decide_it() {
        let lens = "u1/lens:sdet#0";
        let by = |id: &str, question: &str, spawn: &str| {
            decided(claiming(id, question, a_harm()), Some(spawn))
        };
        let log = run_of(vec![
            decided(raising("q-2", "and\nthis?", &a_question()), None),
            decided(raising("q-3", "this too?", &a_question()), None),
            reviewing(lens, true),
            reviewing("u2/adversary#0", true),
            by("c-1", QUESTION_ID, lens),
            by("c-2", "q-2", lens),
            by("c-3", "q-2", "u2/adversary#0"),
            by("c-4", "q-2", "u1/implementer#0"),
            by("c-5", "q-2", lens),
            by("c-6", "q-3", "u1/implementer#0"),
        ]);
        let asked = asked(&log);
        let [first, second, _] = &asked[..] else {
            panic!("three questions");
        };
        let told = |piece: &str, rows: &str| {
            format!(
                "\n\nCLAIMS YOUR VERDICT DECIDES. Each question below carries a claim that \
                 {piece} must not land until the question is answered, the claim's id first. Say \
                 what you make of each on your verdict line, by id and apart from the findings: in \
                 \"claims_upheld\":[\"<claim id>\"] when what it shows is so, in \
                 \"claims_turned_down\":[\"<claim id>\"] when it is not. A claim you uphold \
                 holds {piece}, and so does one you leave out; one you turn down holds nothing. A \
                 claim has no part in whether you approve or reject the work: judge that as if \
                 nobody had claimed.{rows}\n"
            )
        };
        let row = |ids: &str, question: &Asked| format!("\n- {ids}: {}", one_line(question));
        let mine = row("c-1", first) + &row("c-2, c-5", second);
        assert_eq!(to_decide(&asked, "u1"), told("u1", &mine));
        assert_eq!(to_decide(&asked, "u2"), told("u2", &row("c-3", second)));
        assert_eq!(to_decide(&asked, "u3"), "");
        let verdict = resulted("u1/adjudicator#0", "{\"verdict\":\"approve\"}");
        let decided = super::asked(&[log, vec![verdict]].concat());
        assert_eq!(to_decide(&decided, "u1"), "");
    }

    /// An adjudicator about to be asked again within its review is told the claims the verdict it
    /// replaces would otherwise have decided: the log reads as it will once its request lands
    /// ([`asked_once_requested`]). A spawn that respawns no verdict of the log reads it as it is.
    #[test]
    fn an_adjudicator_asked_again_is_told_the_claims_the_verdict_it_replaces_left_waiting() {
        let lens = "u1/lens:sdet#0";
        let made = run_of(vec![
            reviewing(lens, true),
            decided(claiming("c-1", QUESTION_ID, a_harm()), Some(lens)),
        ]);
        let waiting = to_decide(&asked(&made), "u1");
        assert_ne!(waiting, "", "the claim waits before any verdict");
        let reject = resulted("u1/adjudicator#0", "{\"verdict\":\"reject\"}");
        let rejected = [made, vec![reject]].concat();
        assert_eq!(
            to_decide(&asked(&rejected), "u1"),
            "",
            "the reject reads final"
        );
        // (the spawn about to be requested, what it is told)
        let rows = [
            ("u1/adjudicator#0~retry1", waiting.as_str()),
            ("u1/adjudicator#0~retry2", &waiting),
            ("u1/adjudicator#0", ""),
            ("u1/adjudicator#0~retry3", ""),
            ("u1/adjudicator#1", ""),
            ("u2/adjudicator#0~retry1", ""),
        ];
        for (spawn, told) in rows {
            let read = asked_once_requested(&rejected, spawn);
            assert_eq!(to_decide(&read, "u1"), told, "{spawn}");
        }
    }

    /// THE THREE GROUNDS: each claim that shows its ground holds, and prints with it; each that
    /// does not lands, holds none, and says what it lacks. A claim made beside its question is
    /// read with that question's id, asker and time.
    #[test]
    fn a_claim_shows_its_ground_or_says_what_it_lacks() {
        for (case, claim, shown) in ground_rows() {
            let mut payload = raising("q-1", "wait?", &a_question());
            payload["claim"] = claim;
            let event = recorded(payload, 5, Some("u1/implementer#0"));
            assert_eq!(judged(&event, None), Ok(()), "{case}: it lands");
            let read = asked(&[event]);
            let [question] = &read[..] else {
                panic!("{case}: one question");
            };
            let holds = shown.map_or_else(|_| String::new(), |_| what_an_answer_does("u1"));
            let (state, words) = match shown {
                Ok(ground) => (ClaimState::Holds, format!("it holds u1{ground}")),
                Err(lacks) => (
                    ClaimState::HoldsNone(Unheld::NoGround(lacks)),
                    format!("it holds no piece, since it does not show its ground: {lacks}"),
                ),
            };
            let [claim] = &question.claims[..] else {
                panic!("{case}: one claim");
            };
            assert_eq!(claim.state, state, "{case}");
            let unclaimed = line(&Asked {
                claims: vec![],
                ..question.clone()
            });
            assert_eq!(
                line(question),
                format!(
                    "{unclaimed}; q-1 claimed for u1 by implementer at 1970-01-01T00:00:05Z: \
                     {words}{holds}"
                ),
                "{case}"
            );
        }
    }

    /// WHEREVER A QUESTION SHOWS, each claim on it says one thing after the answers: the piece it
    /// holds, that it holds none and why, or that it is not yet decided and what decides it; and
    /// who made it, for which piece when it has one, and when. A question that holds a piece then
    /// says once of that piece what any answer does and what dropping it takes. In a list it is all
    /// on one line.
    #[test]
    fn a_question_renders_what_each_claim_on_it_holds() {
        let ground = " (harm that cannot be undone: every\nrow)";
        let harm = Ground::Harm("every\nrow".to_string());
        let claim = |piece: Option<&str>, state, judged| Claim {
            id: "c-1".to_string(),
            by: "sam".to_string(),
            piece: piece.map(str::to_string),
            ground: Some(harm.clone()),
            at: at(2),
            state,
            judged,
        };
        // (the piece, the state, what a verdict said of it, the words after when it was made, before its ground)
        let rows = [
            (
                Some("u1"),
                ClaimState::Holds,
                None,
                "it holds u1".to_string(),
            ),
            (
                Some("u1"),
                ClaimState::Holds,
                Some(Judged::Upheld),
                "it holds u1, and the final verdict of the review upheld the claim".to_string(),
            ),
            (
                Some("u1"),
                ClaimState::Holds,
                Some(Judged::NotMentioned),
                "it holds u1, and the final verdict of the review did not mention the claim"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::TurnedDown),
                Some(Judged::TurnedDown),
                "it holds no piece, since the final verdict of the review turned the claim down"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::Landed),
                Some(Judged::Upheld),
                "it holds no piece, since u1 has landed, and the final verdict of the review \
                 upheld the claim"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::AwaitsVerdict,
                None,
                "whether it holds u1 is not yet decided; the final verdict of the review decides \
                 it"
                .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::OtherRun),
                None,
                "it holds no piece, since it was made in another run, and a claim holds only \
                 in the run it is made in"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::Answered),
                None,
                "it holds no piece, since its question already had an answer when it was made"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::NotBuilder),
                None,
                "it holds no piece, since only the agents that write a piece's code and tests \
                 claim unclear words on it"
                    .to_string(),
            ),
            (
                None,
                ClaimState::HoldsNone(Unheld::NoPiece),
                None,
                "it holds no piece, since it names no piece of this run in `piece`".to_string(),
            ),
            (
                None,
                ClaimState::HoldsNone(Unheld::OnNoPiece),
                None,
                "it holds no piece, since the agent that made it is working on no piece of this run"
                    .to_string(),
            ),
            (
                Some("u1"),
                ClaimState::HoldsNone(Unheld::Landed),
                None,
                "it holds no piece, since u1 has landed".to_string(),
            ),
        ];
        let answered = answered_log(&[(answering("a-1", QUESTION_ID, "wait"), None)]);
        let answered = &asked(&answered)[0];
        for (piece, state, judged, words) in rows {
            let on = piece.map_or_else(String::new, |piece| format!(" for {piece}"));
            let question = Asked {
                claims: vec![
                    claim(piece, state, judged),
                    claim(Some("u2"), ClaimState::Holds, None),
                    claim(Some("u2"), ClaimState::Holds, None),
                ],
                ..answered.clone()
            };
            let on_u2 =
                format!("; c-1 claimed for u2 by sam at 1970-01-01T00:00:02Z: it holds u2{ground}");
            let held = match state {
                ClaimState::Holds => what_an_answer_does("u1"),
                _ => String::new(),
            };
            let shown = format!(
                "{}; c-1 claimed{on} by sam at 1970-01-01T00:00:02Z: {words}{ground}{on_u2}{on_u2}\
                 {held}{}",
                line(answered),
                what_an_answer_does("u2")
            );
            assert_eq!(line(&question), shown);
            assert_eq!(one_line(&question), shown.replace('\n', " "));
        }
    }

    /// THE GUARD ON A CLAIM: one on a question already asked has an id of its own no record holds,
    /// names a question the log holds and carries no ruling; one beside a question or alone lands
    /// whatever its ground, and an answer carries none. Each it passes is left out where records
    /// that concern a question are.
    #[test]
    fn the_guard_takes_a_claim_on_a_question_the_log_holds() {
        let log = answered_log(&[]);
        // The binary's decoder refuses this row before the guard reads it.
        let no_id = (
            "no id",
            json!({"claim": {"question": QUESTION_ID}}),
            Err(fill(
                CLAIM_REFUSED_LACKS,
                &[("id", ""), ("part", ANSWER_PART_ID)],
            )),
        );
        for (case, payload, answer) in claim_rows().into_iter().chain([no_id]) {
            let event = recorded(payload, 9, None);
            assert_eq!(judged_over(&event, None, &log), answer, "{case}");
            if answer.is_ok() {
                assert!(concerns_a_question(&event), "{case}");
                assert!(!is_question(&event), "{case}");
            }
        }
        let plain = recorded(json!({"id": "d-1", "claim": Value::Null}), 9, None);
        assert_eq!(judged_over(&plain, None, &log), Ok(()), "a null claim");
        assert!(!concerns_a_question(&plain), "a null claim");
    }

    /// THE CLAIMANT IS TOLD what its own claim, the latest under its id, holds now, on one line,
    /// or what decides it, and that it holds none once its piece went on with the answer; a record
    /// that claims nothing is told nothing, and one whose log cannot
    /// be read is told its claim is recorded and why its hold is not known.
    #[test]
    fn a_claimant_is_told_what_its_claim_holds() {
        let builder = Some("u1/implementer#0");
        let earlier = claimed(json!({"ground": "harm"}), builder);
        let told = |event: &Event, log: Vec<Event>| told_of_claim(event, || Ok(log));
        let harm = claimed(a_harm(), builder);
        assert_eq!(
            told(&harm, run_of(vec![earlier, harm.clone()])).as_deref(),
            Some("the claim on q-x: it holds u1")
        );
        let went_on = json!({"id": "u1", "status": "answered", "attempt": 1});
        let since = run_of(vec![
            harm.clone(),
            decided(answering(ANSWER_ID, QUESTION_ID, "wait"), None),
            ev_value(TYPE_UNIT_STATUS, went_on),
        ]);
        assert_eq!(
            told(&harm, since).as_deref(),
            Some("the claim on q-x: it holds no piece, since u1 went on with the answer")
        );
        let ungrounded = claimed(json!({}), builder);
        assert_eq!(
            told(&ungrounded, run_of(vec![ungrounded.clone()])),
            Some(format!(
                "the claim on q-x: it holds no piece, since it does not show its ground: \
                 {CLAIM_LACKS_GROUND}"
            ))
        );
        let mut beside = raising("q\n2", "wait?", &a_question());
        beside["claim"] = a_harm();
        let beside = decided(beside, builder);
        assert_eq!(
            told(&beside, run_of(vec![beside.clone()])).as_deref(),
            Some("the claim on q 2: it holds u1")
        );
        let failed = || Err("the read failed".to_string());
        assert_eq!(
            told_of_claim(&harm, failed).as_deref(),
            Some(
                "the claim on q-x is recorded, and what it holds could not be read: the read \
                 failed"
            )
        );
        for quiet in [
            json!({"id": "d-1"}),
            raising("q-1", "s", &a_question()),
            answering("a-1", "q-1", "wait"),
        ] {
            assert_eq!(told_of_claim(&decided(quiet, None), failed), None);
        }
    }

    /// What whoever records the answer `record` at `at` is told, the run it frees handed to
    /// `bring_back`, as `rigger emit` does.
    fn answered_so(
        record: &Value,
        at: Position,
        read: impl FnOnce() -> Result<Vec<Event>, String>,
        driven: impl FnOnce() -> bool,
        bring_back: impl FnOnce(&RunState, SystemTime) -> Result<(), String>,
    ) -> Option<String> {
        let met = met_by_answer(record, at, read, driven)?;
        let back = (met.frees.as_ref()).map(|freed| bring_back(&freed.run, freed.claimed_at));
        Some(told_of_answer(&met, back))
    }

    /// WHOEVER ANSWERS IS TOLD OF EACH PIECE ITS QUESTION HOLDS (spec 202), on one line: that it is
    /// going, or each thing it still waits for: a question left, the agents at work on it or the step
    /// it is at, or, for one that has not started, the pieces it needs. Of a claim not yet decided it
    /// is told the words the question shows for it. A question that holds nothing says nothing, a
    /// piece that went on before the log was read back is going all the same, and nothing is under way
    /// on one that is over, though not handed back: resumed by hand with no agent started on it since,
    /// or ended with its work kept unmerged.
    #[test]
    fn whoever_answers_is_told_that_the_piece_is_going_or_what_it_still_waits_for() {
        let builder = "u1/implementer#0";
        let marked = |piece: &str, status: &str| {
            let mark = json!({"id": piece, "status": status, "attempt": 1});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        let of = |kind: &str, piece: &str| ev_value(kind, json!({"id": piece}));
        let handed_back = |piece: &str| of(TYPE_UNIT_ESCALATED, piece);
        let started = |piece: &str| of(TYPE_UNIT_STARTED, piece);
        let claims = |piece: &str| claimed(on_piece(a_harm(), piece), None);
        let second = |piece: &str| {
            let claim = claiming("c-2", "q-2", on_piece(a_harm(), piece));
            [raising("q-2", "and?", &a_question()), claim].map(|asked| decided(asked, None))
        };
        let needing = |needs: Value| {
            let dag = json!({"units": ["u1", "u2", "u3"], "needs": needs});
            ev_value(TYPE_DAG_RECORDED, dag)
        };
        let lens = "u1/lens:sdet#0";
        let held = |reason: &str| {
            let hold = json!({"cause": "operator", "detail": reason, "action": "wait",
                              "by": "operator", "needs_person": true});
            ev_value(crate::run::TYPE_RUN_HELD, hold)
        };
        // A piece handed back out of attempts, its one builder over.
        let had_failed = || {
            vec![
                started("u1"),
                reviewing(builder, false),
                resulted(builder, "done"),
                ev_value(TYPE_UNIT_FAILED, json!({"id": "u1", "attempts": 1})),
                handed_back("u1"),
            ]
        };
        let resumed = |piece: &str| {
            let grant = json!({"unit": piece, "attempts_granted": 1, "by": "operator"});
            ev_value(TYPE_UNIT_RESUMED, grant)
        };
        let undecided = "claim c-x: whether it holds u1 is not yet decided;";
        // (the case, the records before the answer, those after it, what the answerer is told)
        type Row<'a> = (&'a str, Vec<Event>, Vec<Event>, Option<String>);
        let rows: Vec<Row> = [
            ("no claim is on it", vec![], vec![], None),
            (
                "its piece is handed back",
                vec![claims("u1"), handed_back("u1")],
                vec![],
                Some("u1 is going"),
            ),
            (
                "its piece went on before the read back",
                vec![claims("u1"), handed_back("u1")],
                vec![marked("u1", "answered")],
                Some("u1 is going"),
            ),
            (
                "its piece went on with an earlier answer",
                vec![
                    claims("u1"),
                    decided(answering("a-0", QUESTION_ID, "wait"), None),
                    handed_back("u1"),
                    marked("u1", "answered"),
                ],
                vec![],
                None,
            ),
            (
                "another question holds its piece",
                [vec![claims("u1"), handed_back("u1")], second("u1").to_vec()].concat(),
                vec![],
                Some("u1 still waits for an answer to q-2"),
            ),
            (
                "another question holds another piece",
                [vec![claims("u1"), handed_back("u1")], second("u2").to_vec()].concat(),
                vec![],
                Some("u1 is going"),
            ),
            (
                "an agent that never ended is on the piece, and another question holds it",
                [
                    vec![
                        started("u1"),
                        reviewing(builder, false),
                        reviewing("u2/implementer#0", false),
                        claimed(a_harm(), Some(builder)),
                    ],
                    second("u1").to_vec(),
                ]
                .concat(),
                vec![],
                Some("u1 still waits for an answer to q-2, for u1/implementer#0 to finish"),
            ),
            (
                "its builder ended and its checks run",
                vec![
                    started("u1"),
                    reviewing(builder, false),
                    claimed(a_harm(), Some(builder)),
                    resulted(builder, "done"),
                    marked("u1", "green"),
                ],
                vec![],
                Some("u1 still waits for its checks to finish"),
            ),
            (
                "it is between two agents of its review",
                vec![started("u1"), claims("u1"), marked("u1", "verified")],
                vec![],
                Some("u1 still waits for its review to finish"),
            ),
            (
                "the checks its approve leads to run",
                vec![started("u1"), claims("u1"), marked("u1", "reviewed")],
                vec![],
                Some("u1 still waits for its last checks to finish"),
            ),
            (
                "it has just started",
                vec![started("u1"), claims("u1")],
                vec![],
                Some("u1 still waits for the step it is at to finish"),
            ),
            (
                "it was resumed by hand, and no agent has started on it since",
                [had_failed(), vec![resumed("u1"), claims("u1")]].concat(),
                vec![],
                Some("u1 is going"),
            ),
            (
                "it was resumed by hand, and another question holds it",
                [
                    had_failed(),
                    vec![resumed("u1"), claims("u1")],
                    second("u1").to_vec(),
                ]
                .concat(),
                vec![],
                Some("u1 still waits for an answer to q-2"),
            ),
            (
                "it was approved on a stage that does not merge",
                vec![
                    started("u1"),
                    marked("u1", "reviewed"),
                    marked("u1", "ended-unmerged"),
                    claims("u1"),
                ],
                vec![],
                Some("u1 is going"),
            ),
            (
                "it was resumed by hand, and is between two agents",
                [
                    had_failed(),
                    vec![
                        resumed("u1"),
                        reviewing("u1/implementer#1", false),
                        resulted("u1/implementer#1", "done"),
                        claims("u1"),
                    ],
                ]
                .concat(),
                vec![],
                Some("u1 still waits for the step it is at to finish"),
            ),
            (
                "it has not started and needs pieces, one of them landed",
                vec![
                    needing(json!({"u1": ["u2", "u3"]})),
                    of(TYPE_UNIT_INTEGRATED, "u2"),
                    claims("u1"),
                ],
                vec![],
                Some("u1 still waits for u3 to land"),
            ),
            (
                "it has not started and needs none",
                vec![needing(json!({"u2": ["u1"]})), claims("u1")],
                vec![],
                Some("u1 is going"),
            ),
            (
                "it holds two pieces, one claimed twice",
                vec![
                    claims("u2"),
                    decided(claiming("c-3", QUESTION_ID, on_piece(a_harm(), "u1")), None),
                    decided(claiming("c-4", QUESTION_ID, on_piece(a_harm(), "u2")), None),
                    handed_back("u2"),
                    started("u1"),
                ],
                vec![],
                Some("u2 is going; u1 still waits for the step it is at to finish"),
            ),
            (
                "a claim that shows no ground is beside one that holds",
                vec![
                    claimed(on_piece(json!({}), "u2"), None),
                    decided(claiming("c-3", QUESTION_ID, on_piece(a_harm(), "u1")), None),
                    handed_back("u1"),
                ],
                vec![],
                Some("u1 is going"),
            ),
            (
                "its claim is not yet decided by the review it is in",
                vec![
                    started("u1"),
                    reviewing(lens, true),
                    claimed(a_harm(), Some(lens)),
                ],
                vec![],
                Some(&*format!(
                    "{undecided} the final verdict of the review decides it"
                )),
            ),
            (
                "its claim was made as the piece lands",
                vec![started("u1"), marked("u1", "landing-start"), claims("u1")],
                vec![],
                Some(&*format!(
                    "{undecided} u1 is landing, and the claim holds it only if it does not land"
                )),
            ),
            (
                "that landing landed the piece before the read back",
                vec![started("u1"), marked("u1", "landing-start"), claims("u1")],
                vec![of(TYPE_UNIT_INTEGRATED, "u1")],
                Some("claim c-x: it holds no piece, since u1 has landed"),
            ),
            (
                "that landing ended without landing it before the read back",
                vec![started("u1"), marked("u1", "landing-start"), claims("u1")],
                vec![marked("u1", "landing-over"), handed_back("u1")],
                Some("u1 is going"),
            ),
            (
                "the run is held",
                vec![claims("u1"), handed_back("u1"), held("a pause")],
                vec![],
                Some("u1 goes on once the run does; the answer starts nothing: it is held"),
            ),
        ]
        .into_iter()
        .map(|(case, before, after, told)| {
            let told = told.map(|told| format!("the answer to q-x is taken: {told}"));
            (case, before, after, told)
        })
        .collect();
        let answer = answering(ANSWER_ID, QUESTION_ID, "wait");
        for (case, before, after, told) in rows {
            // The records of `run_of`'s head are at 1 to 3.
            let at = u64::try_from(before.len()).unwrap() + 4;
            let log = run_of([before, vec![decided(answer.clone(), None)], after].concat());
            let read = || Ok(log.clone());
            let stays = |_: &RunState, _: SystemTime| Err("it is held".to_string());
            let said = answered_so(&answer, at, read, || true, stays);
            assert_eq!(said, told, "{case}");
        }
    }

    /// An "I don't know" settles nothing, and whoever says it is told what the piece still waits
    /// for, that very question among it, and nothing of a claim of an earlier run; and one whose log
    /// cannot be read back is told that its answer is recorded and why no more is known. A record
    /// that answers nothing is told nothing. None of them brings a run back.
    #[test]
    fn whoever_answers_is_told_so_whatever_the_answer_and_the_state_of_the_run() {
        let never = |_: &RunState, _: SystemTime| -> Result<(), String> {
            panic!("nothing is brought back")
        };
        let claim = || claimed(on_piece(a_harm(), "u1"), None);
        let unsure = not_knowing(ANSWER_ID, QUESTION_ID);
        let settles_nothing =
            "the \"I don't know\" to q-x is recorded, and settles nothing: u1 still waits for an \
             answer to q-x";
        for driven in [true, false] {
            for (second, told) in [
                (
                    ev_value(TYPE_UNIT_ESCALATED, json!({"id": "u1"})),
                    Some(settles_nothing),
                ),
                (ev_value(TYPE_RUN_STARTED, json!({"run": "r2"})), None),
            ] {
                let log = run_of(vec![claim(), second, decided(unsure.clone(), None)]);
                let said = answered_so(&unsure, 6, || Ok(log), || driven, never);
                assert_eq!(said.as_deref(), told);
            }
        }
        let failed = || Err("the read\nfailed".to_string());
        let answer = answering(ANSWER_ID, QUESTION_ID, "wait");
        assert_eq!(
            answered_so(&answer, 6, failed, || true, never).as_deref(),
            Some(
                "the answer to q-x is recorded, and what waits for it could not be read: the read \
                 failed"
            )
        );
        for quiet in [
            json!({"id": "d-1"}),
            raising("q-1", "s", &a_question()),
            claiming("c-1", "q-1", a_harm()),
            handing_over("h-1", QUESTION_ID, "only he knows"),
        ] {
            assert_eq!(answered_so(&quiet, 6, failed, || true, never), None);
        }
    }

    /// AN ANSWER BRINGS BACK A RUN THAT IS NOT GOING (spec 202): one that leaves a piece with no open
    /// question that holds it, or still may, brings the run back, whether or not a claim on it is
    /// decided yet and though another piece waits on, with the hold that stands and when the first
    /// claim it frees a piece of was made, and whoever answers is told so, or why it starts nothing.
    /// One that leaves each piece another open question brings nothing back and says which. A claim of
    /// an earlier run holds nothing any more, and whoever answers its question first is told that
    /// nothing sets that run's piece going.
    #[test]
    fn an_answer_brings_back_a_run_that_is_not_going_once_a_piece_has_no_question_left() {
        let lens = "u1/lens:sdet#0";
        let builder = "u1/implementer#0";
        let of = |kind: &str, piece: &str| ev_value(kind, json!({"id": piece}));
        let handed_back = |piece: &str| of(TYPE_UNIT_ESCALATED, piece);
        let claims = |id: &str, piece: &str| {
            decided(claiming(id, QUESTION_ID, on_piece(a_harm(), piece)), None)
        };
        let in_review = || vec![of(TYPE_UNIT_STARTED, "u1"), reviewing(lens, true)];
        let ask_second = || decided(raising("q-2", "and?", &a_question()), None);
        let second = || {
            let claim = claiming("c-2", "q-2", on_piece(a_harm(), "u1"));
            vec![ask_second(), decided(claim, None)]
        };
        let hold = |cause: &str| {
            let hold = json!({"cause": cause, "action": "wait", "by": "conductor"});
            ev_value(crate::run::TYPE_RUN_HELD, hold)
        };
        let next_run = || ev_value(TYPE_RUN_STARTED, json!({"run": "r2"}));
        let undecided = "claim c-x: whether it holds u1 is not yet decided; the final verdict of \
                         the review decides it";
        let of_an_earlier_run = "another run has started since claim c-x was made, so nothing \
                                 sets that run's u1 going";
        // (the case, the records before the answer, the first at 4, whether a driver is at work, the
        // cause of the hold and when the claim was made that the run is brought back with, `None`
        // where it is not, what the answerer is told ahead of what became of the run)
        type Brought<'a> = Option<(Option<&'a str>, u64)>;
        type Row<'a> = (&'a str, Vec<Event>, bool, Brought<'a>, Option<&'a str>);
        let waits = "waiting-for-answers";
        let goes_on = Some("u1 goes on once the run does");
        let and_second = &*format!("{undecided}; u1 still waits for an answer to q-2");
        let and_goes_on = &*format!("{of_an_earlier_run}; u1 goes on once the run does");
        let rows: Vec<Row> = vec![
            (
                "it holds itself for the question",
                vec![claims("c-x", "u1"), handed_back("u1"), hold(waits)],
                false,
                Some((Some(waits), 4)),
                goes_on,
            ),
            (
                "it holds itself and its driver has not ended yet",
                vec![claims("c-x", "u1"), handed_back("u1"), hold(waits)],
                true,
                Some((Some(waits), 4)),
                goes_on,
            ),
            (
                "it is held for another reason",
                vec![claims("c-x", "u1"), handed_back("u1"), hold("operator")],
                false,
                Some((Some("operator"), 4)),
                goes_on,
            ),
            (
                "no driver is at work on it",
                vec![handed_back("u1"), claims("c-x", "u1")],
                false,
                Some((None, 5)),
                goes_on,
            ),
            (
                "it is going",
                vec![claims("c-x", "u1"), handed_back("u1")],
                true,
                None,
                Some("u1 is going"),
            ),
            (
                "its driver died with an agent at work on the piece",
                vec![
                    of(TYPE_UNIT_STARTED, "u1"),
                    reviewing(builder, false),
                    claimed(a_harm(), Some(builder)),
                ],
                false,
                Some((None, 6)),
                Some("u1 still waits for u1/implementer#0 to finish"),
            ),
            (
                "its driver died before the claim was decided",
                [in_review(), vec![claimed(a_harm(), Some(lens))]].concat(),
                false,
                Some((None, 6)),
                Some(undecided),
            ),
            (
                "another question holds the piece",
                [vec![claims("c-x", "u1"), handed_back("u1")], second()].concat(),
                false,
                None,
                Some("u1 still waits for an answer to q-2"),
            ),
            (
                "another question holds the piece of a claim not yet decided",
                [in_review(), vec![claimed(a_harm(), Some(lens))], second()].concat(),
                false,
                None,
                Some(and_second),
            ),
            (
                "another question may come to hold the piece",
                [
                    in_review(),
                    vec![
                        claims("c-x", "u1"),
                        ask_second(),
                        decided(claiming("c-2", "q-2", a_harm()), Some(lens)),
                    ],
                ]
                .concat(),
                false,
                None,
                Some(
                    "u1 still waits for an answer to q-2 if its claim comes to hold, for \
                     u1/lens:sdet#0 to finish",
                ),
            ),
            (
                "one of its two pieces has another question",
                [
                    vec![claims("c-x", "u1"), claims("c-3", "u2")],
                    vec![handed_back("u1"), handed_back("u2")],
                    second(),
                ]
                .concat(),
                false,
                Some((None, 5)),
                Some("u1 still waits for an answer to q-2; u2 goes on once the run does"),
            ),
            (
                "it held two pieces, claimed one after the other",
                vec![
                    claims("c-x", "u2"),
                    claims("c-3", "u1"),
                    handed_back("u1"),
                    handed_back("u2"),
                ],
                false,
                Some((None, 4)),
                Some("u2 goes on once the run does; u1 goes on once the run does"),
            ),
            (
                "another run has started since",
                vec![claims("c-x", "u1"), handed_back("u1"), next_run()],
                false,
                None,
                Some(of_an_earlier_run),
            ),
            (
                "another run has started since, and is going",
                vec![claims("c-x", "u1"), handed_back("u1"), next_run()],
                true,
                None,
                Some(of_an_earlier_run),
            ),
            (
                "another run has started since, and is claimed too",
                vec![
                    claims("c-x", "u1"),
                    next_run(),
                    ev_value(TYPE_DAG_RECORDED, json!({"units": ["u1"]})),
                    claims("c-3", "u1"),
                    handed_back("u1"),
                ],
                false,
                Some((None, 7)),
                Some(and_goes_on),
            ),
            (
                "another run has started since its question was answered",
                vec![
                    claims("c-x", "u1"),
                    decided(answering("a-0", QUESTION_ID, "wait"), None),
                    next_run(),
                ],
                false,
                None,
                None,
            ),
            (
                "another run has started since a claim that names no piece",
                vec![claimed(a_harm(), None), next_run()],
                false,
                None,
                None,
            ),
        ];
        let answer = answering(ANSWER_ID, QUESTION_ID, "wait");
        for (case, before, driven, brought, told) in rows {
            let answered_at = u64::try_from(before.len()).unwrap() + 4;
            let log = run_of([before, vec![decided(answer.clone(), None)]].concat());
            for (outcome, became) in [
                (Ok(()), "the answer brings the run back"),
                (
                    Err("a person stopped it".to_string()),
                    "the answer starts nothing: a person stopped it",
                ),
            ] {
                let mut handed = None;
                let bring_back = |run: &RunState, claimed_at: SystemTime| {
                    let cause = run.hold.as_ref().map(|hold| hold.latest.cause.clone());
                    handed = Some((cause, claimed_at));
                    outcome
                };
                let read = || Ok(log.clone());
                let said = answered_so(&answer, answered_at, read, || driven, bring_back);
                let expected = told.map(|told| match brought {
                    Some(_) => format!("the answer to q-x is taken: {told}; {became}"),
                    None => format!("the answer to q-x is taken: {told}"),
                });
                let with = brought.map(|(cause, secs)| (cause.map(str::to_string), at(secs)));
                assert_eq!((said, handed), (expected, with), "{case}");
            }
        }
    }

    /// AN ANSWER TO ANOTHER CLONE'S CLAIM SAYS WHOSE THE PIECE IS (spec 215): given a claim made in a run
    /// of another clone, when a person answers its question where this clone's run began after it or this
    /// clone has started none, then they are told the run, its clone and what sets the piece going there,
    /// and nothing is brought back; of a claim of this clone's own earlier run, or of one from before the
    /// stamps, that nothing sets its piece going.
    #[test]
    fn an_answer_to_another_clones_claim_says_whose_it_is_and_brings_nothing_back() {
        let of = |run: &str, clone: &str, event: Event| stamped(event, [run, clone, "host", "me"]);
        let start = |run: &str, clone: &str| of(run, clone, run_started(run, &[]));
        let ask = || decided(raising(QUESTION_ID, "wait?", &a_question()), None);
        let claim = || claimed(a_harm(), Some("u1/implementer#0"));
        let theirs = "claim c-x is on u1 of run b-1 in the clone /work/b: nothing here sets it going, \
                      and while that run is live its own driver does, after `rigger release` there if \
                      the run is held";
        let earlier =
            "another run has started since claim c-x was made, so nothing sets that run's u1 \
                       going";
        let rows = [
            (
                "another clone's, this clone's run begun since",
                vec![
                    ask(),
                    of("b-1", "/work/b", claim()),
                    start("a-1", "/work/a"),
                ],
                theirs,
            ),
            (
                "another clone's, this clone having started none",
                vec![ask(), of("b-1", "/work/b", claim())],
                theirs,
            ),
            (
                "another clone's, the newest run from before the stamps",
                vec![
                    ask(),
                    of("b-1", "/work/b", claim()),
                    run_started("old", &[]),
                ],
                theirs,
            ),
            (
                "this clone's own earlier run's",
                vec![
                    ask(),
                    of("a-1", "/work/a", claim()),
                    start("a-2", "/work/a"),
                ],
                earlier,
            ),
            (
                "this clone's own earlier run's, the newest run from before the stamps",
                vec![
                    ask(),
                    of("a-1", "/work/a", claim()),
                    run_started("later", &[]),
                ],
                earlier,
            ),
            (
                "one from before the stamps",
                vec![
                    run_started("old", &[]),
                    ask(),
                    claim(),
                    start("a-1", "/work/a"),
                ],
                earlier,
            ),
        ];
        let answer = answering(ANSWER_ID, QUESTION_ID, "wait");
        for (case, mut log, told) in rows {
            // Given at a terminal of this clone, which marks it as the clone's.
            log.push(of("a-2", "/work/a", decided(answer.clone(), None)));
            let log = positioned(log);
            let at = log.last().unwrap().position;
            let never = |_: &RunState, _: SystemTime| panic!("{case}: nothing is brought back");
            let said = answered_so(&answer, at, || Ok(log), || false, never);
            let told = format!("the answer to q-x is taken: {told}");
            assert_eq!(said, Some(told), "{case}");
        }
    }

    /// WHETHER A PIECE'S ANSWERS HAVE COME (spec 202): each question that holds it, or still may, has
    /// one, and the piece has not gone on with them.
    #[test]
    fn a_piece_has_its_answers_once_each_question_that_may_hold_it_has_one() {
        let lens = "u1/lens:sdet#0";
        let claims = || claimed(on_piece(a_harm(), "u1"), None);
        let says =
            |question: &str| decided(answering(&format!("a-{question}"), question, "wait"), None);
        let second = |spawn: Option<&str>| {
            let claim = claiming("c-2", "q-2", on_piece(a_harm(), "u1"));
            let ask = decided(raising("q-2", "and?", &a_question()), None);
            vec![reviewing(lens, true), ask, decided(claim, spawn)]
        };
        let went_on = json!({"id": "u1", "status": "answered", "attempt": 1});
        let went_on = ev_value(TYPE_UNIT_STATUS, went_on);
        let first = || vec![says(QUESTION_ID)];
        let rows = [
            ("nothing claims it", vec![], first(), false),
            ("its question is open", vec![claims()], vec![], false),
            ("its question is answered", vec![claims()], first(), true),
            (
                "another that holds it is open",
                [vec![claims()], second(None)].concat(),
                first(),
                false,
            ),
            (
                "another that may come to hold it is open",
                [vec![claims()], second(Some(lens))].concat(),
                first(),
                false,
            ),
            (
                "both are answered, one of them undecided",
                [vec![claims()], second(Some(lens))].concat(),
                vec![says(QUESTION_ID), says("q-2")],
                true,
            ),
            (
                "it went on with its answer",
                vec![claims()],
                vec![says(QUESTION_ID), went_on],
                false,
            ),
        ];
        for (case, before, answers, expected) in rows {
            let asked = asked(&run_of([before, answers].concat()));
            assert_eq!(answered(&asked, "u1"), expected, "{case}");
        }
    }
}
