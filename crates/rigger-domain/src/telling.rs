//! TELLING AN AGENT AT WORK WHAT CONCERNS ITS PIECE: what the operator records, an answer to a question
//! about the run's spec and a decision that governs it (spec 211), and each message about a file the
//! criteria of its piece name and each decision about one by an agent that does not work on that piece (spec
//! 225), recorded after the agent's session began, each given
//! to that session once; and what a new session is sent of the decisions that governed the spec as it was
//! launched (spec 314, [`at_launch`]). This module holds the one fold of what a session is still to be told
//! ([`due`], for a [`Hearer`]), the words it is told ([`words`]) and the same for a program ([`view`]), the
//! entry on the run's log that says what it was told, where a call hands over a page of what is due
//! ([`messages::hand_over`], spec 245) that page alone,
//! and which answers a look left out ([`entry`]), the one test of whether a record is such an entry
//! ([`is_a_telling`]) and the one rule of what is listed among what peers decided ([`is_listed`]). Where a
//! session began is [`crate::progress::at_work`]'s to say, what its agent listens to
//! [`crate::run::live::heard_by`]'s, and the writer that reads the log and
//! appends the entry is [`crate::run_store::tell`]. It is pure and reads no clock.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event, Place, Position, Revision, META_GROUP};
use crate::labels::{any_meets, Label};
use crate::listening::is_a_listening;
use crate::messages::{self, message, Message};
use crate::obligations::is_obligation;
use crate::progress::AtWork;
use crate::prompt_surface::{
    fill, DECIDED_BEFORE, TELLING, TELLING_AGENTS_DECISION, TELLING_DECISION, TELLING_MESSAGES,
    TOLD_ROW,
};
use crate::questions::{asked, concerns_a_question, is_about, settles, stamp, told_words};
use crate::review::{string_entries, terminal_ruling};
use crate::run::accounts::is_an_account;
use crate::run::graph_node_id;
use crate::run::landing::is_a_landing;
use crate::run::live::said_run;
use crate::run::stamp::{clone_of, group_key, is_made_by_rigger, made_by_rigger, CloneId};
use crate::spawn::{spawn_role, unit_of, META_SPAWN};

/// The key a [`TYPE_DECISION_MADE`] carries what a session was told under.
const TOLD_KEY: &str = "told";
/// What an [`entry`]'s summary says ahead of the records its session was told.
pub const TOLD_SUMMARY: &str = "Told";
/// What an [`entry`]'s summary says ahead of the answers its session's look left out.
pub const LEFT_OUT_SUMMARY: &str = "Left out for";

/// What an [`entry`] says a session has dealt with: the session, each record it was told, and apart from
/// those each answer its look left out (spec 242). A [`receipt`] says the same of an orchestrator's reader,
/// with how far that reader is (spec 245).
#[derive(Serialize, Deserialize)]
struct Told {
    session: String,
    records: Vec<ToldRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    left_out: Vec<ToldRecord>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    read: Vec<ReadIn>,
}

/// HOW FAR A READER IS among the messages for one clone it has looked from (spec 245): messages are handed
/// over oldest first, so it was given every message for that clone from where it started there up to where
/// it is, there or in another clone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadIn {
    pub clone: CloneId,
    /// The message it started behind there, `None` for the record's start.
    pub started: Option<Place>,
    /// The last message it is past there, `None` before the first.
    pub at: Option<Place>,
}

/// What a [`receipt`] says: its reader, and how far that is for each clone it has looked from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Receipt {
    /// The session, by the id its host names it by; empty where the reader is the clone itself.
    pub session: String,
    pub read: Vec<ReadIn>,
}

/// One record a session was told, or one its look left out: its id, and the position that tells it from another record under
/// that id.
#[derive(Serialize, Deserialize)]
struct ToldRecord {
    id: String,
    position: Position,
}

/// AN AGENT AT WORK, by what decides what it is told.
pub struct Hearer<'a> {
    pub spawn: &'a str,
    /// The run it works in.
    pub run: &'a str,
    pub at: &'a AtWork,
    /// The path of the spec that run was started from, in the project at `root`; empty for a run of none,
    /// which no ruling is about.
    pub spec: &'a str,
    pub root: &'a Path,
    /// What it listens to ([`crate::run::live::heard_by`]).
    pub listens: BTreeSet<Label>,
}

impl Hearer<'_> {
    /// Whether `message` is one to tell it: about something it listens to, and none it sent itself, whichever
    /// spawn of its session it was then.
    fn hears(&self, message: &Message) -> bool {
        let is_its_own = (message.agent.as_ref())
            .is_some_and(|by| by.run == self.run && self.at.spawns.contains(&by.spawn));
        !is_its_own && any_meets(&message.about, &self.listens)
    }

    /// The decision `event` is, where it is one to tell it (spec 225): a record listed as a decision
    /// ([`is_listed`]) which an agent of a run made that does not work on its piece, and which governs a file
    /// it listens to, as no message does. A piece is one of its run, so another run's piece of the same name is
    /// another.
    fn heeds(&self, event: &Event) -> Option<Decision> {
        if event.type_ != TYPE_DECISION_MADE {
            return None;
        }
        let (run, spawn) = (said_run(event)??, stamp(event)?);
        let is_its_pieces = run == self.run && unit_of(spawn) == unit_of(self.spawn);
        let data: Value = event.decode()?;
        let files = Label::of_files(string_entries(&data["governs"])).collect();
        if is_its_pieces || !any_meets(&files, &self.listens) || !is_listed(event) {
            return None;
        }
        let (clone, host) = clone_of(event)?;
        Some(Decision {
            run: run.to_string(),
            spawn: spawn.to_string(),
            clone: clone.to_string(),
            host: host.to_string(),
            at: utc(event.recorded_at),
            record: String::from_utf8_lossy(&event.data).into_owned(),
        })
    }
}

/// A decision an agent of a run made, as one of another piece is told it.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Decision {
    run: String,
    spawn: String,
    clone: String,
    host: String,
    at: String,
    /// Its data, as the log holds it.
    record: String,
}

/// A record a session at work is still to be told: its id and position, and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub id: String,
    pub position: Position,
    what: What,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    /// A record of the operator's, by the words that tell it.
    Ruling(String),
    Message(Box<Message>),
    /// A decision of an agent that does not work on its piece.
    Decision(Box<Decision>),
}

/// What `event` says a session was told and its look left out; `None` for any other record. Only a spawn's
/// record is one, and one rigger marked its own ([`receipt`]): what the operator records, by `rigger emit`
/// too, says nothing of what a session was given.
fn told(event: &Event) -> Option<Told> {
    let is_an_entry = stamp(event).is_some() || is_made_by_rigger(event);
    if event.type_ != TYPE_DECISION_MADE || !is_an_entry {
        return None;
    }
    let mut data: Value = event.decode()?;
    serde_json::from_value(data.get_mut(TOLD_KEY)?.take()).ok()
}

/// Whether `event` is the entry that says what a session was told or what its look left out ([`entry`]),
/// or what an orchestrator's reader was given ([`receipt`]), which rules nothing and is no agent's decision.
pub fn is_a_telling(event: &Event) -> bool {
    told(event).is_some()
}

/// What opens the id of every [`receipt`].
const RECEIPT_ID_OPENS: &str = "receipt-";

/// The group ([`META_GROUP`]) the receipts of one reader are entered in (spec 245): a session's is its
/// id's, wherever it looks from, and that of `clone` itself, where `session` is none, its path's and
/// host's.
pub fn receipts_group(session: Option<&str>, clone: (&str, &str)) -> String {
    match session {
        Some(session) => format!("receipts/session/{session}"),
        None => format!("receipts/clone/{}", group_key(clone)),
    }
}

/// The group whose newest entry names the furthest reader of the messages for `clone` (spec 245).
pub fn readers_group(clone: (&str, &str)) -> String {
    format!("readers/{}", group_key(clone))
}

/// THE RECEIPT OF AN ORCHESTRATOR'S READER (spec 245), under the fresh id `id`, for the group `group`: a [`TYPE_DECISION_MADE`] rigger
/// marks its own, which names the reader, `session` or with none the clone whose stamp it is appended
/// under, each message of `given` handed over, by id and position, and how far the reader is for each clone
/// it has looked from. It holds none of the words given. The entry that names a clone's furthest reader
/// ([`readers_group`]) is one too, of no message.
pub fn receipt(
    id: &str,
    group: &str,
    session: &str,
    given: &[(String, Position)],
    read: Vec<ReadIn>,
) -> Event {
    let event = Event::new(TYPE_DECISION_MADE, Vec::new()).with_meta(META_GROUP, group);
    let records: Vec<ToldRecord> = (given.iter())
        .map(|(id, position)| ToldRecord {
            id: id.clone(),
            position: *position,
        })
        .collect();
    let reader = match session {
        "" => "a terminal".to_string(),
        session => format!("session {session}"),
    };
    let summary = match named(&records) {
        named if named.is_empty() => format!("Where {reader} of an orchestrator reads from"),
        named => format!("{TOLD_SUMMARY} {reader} of an orchestrator: {named}"),
    };
    let told = Told {
        session: session.to_string(),
        records,
        left_out: Vec::new(),
        read,
    };
    let id = format!("{RECEIPT_ID_OPENS}{id}");
    let data = json!({"id": id, "summary": summary, TOLD_KEY: told});
    made_by_rigger(Event {
        data: data.to_string().into_bytes(),
        ..event
    })
}

/// What the receipt `event` says ([`receipt`]); `None` for any record rigger did not mark its own, an
/// agent's entry and one sent by `rigger emit` among them.
pub fn receipt_of(event: &Event) -> Option<Receipt> {
    let Told { session, read, .. } = told(event).filter(|_| is_made_by_rigger(event))?;
    Some(Receipt { session, read })
}

/// `records`, each by its id and its position, as an entry's summary names them.
fn named(records: &[ToldRecord]) -> String {
    let named: Vec<String> = (records.iter())
        .map(|record| format!("{} (position {})", record.id, record.position))
        .collect();
    named.join(", ")
}

/// Whether `event` is listed among what peers decided and found: every record but an obligation
/// ([`is_obligation`], spec 138) that no agent of a run recorded, unless it is an ask,
/// which is listed as the message it is (spec 222), an agent's being a decision of its like any other (spec
/// 250); and a question about
/// a spec, an answer to one or a claim on one ([`concerns_a_question`], spec 201): a
/// question's recommendation would read as a ruling, and an answer or a claim reads with its
/// question, unless the answer is a word of the owner's passed on, which is listed as his word is (spec
/// 241); and the entry saying what a session at work was told or had left out ([`is_a_telling`], spec
/// 211), a clone's choice of what it listens to ([`is_a_listening`], spec 223), a
/// piece's or a run's account ([`is_an_account`]) and a run's landing
/// ([`is_a_landing`], both spec 218), which rule nothing. The one rule the peer reads, `rigger prime` and what an agent at work is told of other
/// pieces' decisions ([`due`]) leave a record out by.
pub fn is_listed(event: &Event) -> bool {
    (!is_obligation(event) || stamp(event).is_some() || message(event).is_some())
        && (!concerns_a_question(event) || message(event).is_some_and(|m| m.is_the_owners()))
        && !is_a_telling(event)
        && !is_a_listening(event)
        && !is_an_account(event)
        && !is_a_landing(event)
}

/// The positions of the records `events` say a session of `at` has dealt with, told it or left out: the
/// one at work or one it continues. Only a spawn's entry says so, never an orchestrator's [`receipt`].
fn told_to(events: &[Event], at: &AtWork) -> HashSet<Position> {
    let of_a_spawn = events.iter().filter(|event| stamp(event).is_some());
    (of_a_spawn.filter_map(told))
        .filter(|told| at.sessions.contains(&told.session))
        .flat_map(|told| told.records.into_iter().chain(told.left_out))
        .map(|record| record.position)
        .collect()
}

/// Whether `events` hold an answer that settles its question, recorded past the launch of `hearer`'s session
/// and neither told to a session of it nor entered as left out: whether [`due`] reads the questions, which
/// `events` must then hold. It is so too of an answer [`due`] leaves out, a replaced one or one about another
/// spec or none, until an [`entry`] holds it, but never in a run of no spec, which no question is about.
pub fn holds_an_untold_answer(events: &[Event], hearer: &Hearer) -> bool {
    let told = told_to(events, hearer.at);
    let holds_one = untold_answers(events, hearer, &told).next().is_some();
    holds_one
}

/// The answers that settle their questions, recorded past the launch of `hearer`'s session, `told` the
/// positions already dealt with; none for a run of no spec, which no question is about.
fn untold_answers<'a>(
    events: &'a [Event],
    hearer: &'a Hearer,
    told: &'a HashSet<Position>,
) -> impl Iterator<Item = &'a Event> {
    let since = hearer.at.launched_at;
    (events.iter()).filter(move |event| {
        !hearer.spec.is_empty() && is_untold(event, since, told) && settles(event)
    })
}

/// Whether `event` was recorded past revision `since` and is none of `told`.
fn is_untold(event: &Event, since: Revision, told: &HashSet<Position>) -> bool {
    event.revision > since && !told.contains(&event.position)
}

/// WHAT `hearer` IS STILL TO BE TOLD, in the order recorded:
///
/// - each decision the operator recorded that governs its run's spec ([`terminal_ruling`]), past the point
///   the first session it continues began, since the launch that began it sent it those before
///   ([`at_launch`]) and one that continues it sends none;
/// - the answer that stands for each question about that spec
///   ([`crate::questions::Asked::standing`]), recorded past the point its own launch was told the
///   questions, so an "I don't know" and an answer already replaced are never told;
/// - each message it hears ([`Hearer::hears`]), whoever sent it and of whichever run, past the point the
///   first session it continues began;
/// - each decision about its piece's files by an agent that does not work on that piece ([`Hearer::heeds`]),
///   past that same point, of whichever run, whatever has become of that run since.
///
/// None when it or a session it continues was told that record or had it left out ([`entry`]). A record is known by its
/// position, so one the operator states again under its id is told again. `events` holds, in log
/// order, every [`TYPE_DECISION_MADE`] since that first session began, and, where one of them is an
/// answer still to be told ([`holds_an_untold_answer`]), every record that concerns a question.
pub fn due(events: &[Event], hearer: &Hearer) -> Vec<Due> {
    let told = told_to(events, hearer.at);
    let mut due = rulings(events, hearer, &told);
    let since = hearer.at.began_at;
    let untold = (events.iter()).filter(|event| is_untold(event, since, &told));
    due.extend(untold.filter_map(|event| {
        let heard = message(event).filter(|message| hearer.hears(message));
        let what = match heard {
            Some(message) => What::Message(Box::new(message)),
            None => What::Decision(Box::new(hearer.heeds(event)?)),
        };
        Some(Due {
            id: graph_node_id(event)?,
            position: event.position,
            what,
        })
    }));
    due.sort_by_key(|due| due.position);
    due
}

/// What the operator recorded for the spec of `hearer`'s run that [`due`] tells of, `told` the positions
/// already told; nothing for a run of no spec.
fn rulings(events: &[Event], hearer: &Hearer, told: &HashSet<Position>) -> Vec<Due> {
    let Hearer { at, spec, root, .. } = *hearer;
    if spec.is_empty() {
        return Vec::new();
    }
    let ruling = |event: &Event| {
        let governs =
            is_untold(event, at.began_at, told) && terminal_ruling(event, spec, root).is_some();
        governs.then(|| Due {
            id: graph_node_id(event).unwrap_or_default(),
            position: event.position,
            what: What::Ruling(ruling_words(event)),
        })
    };
    let mut due: Vec<Due> = events.iter().filter_map(ruling).collect();
    if untold_answers(events, hearer, told).next().is_some() {
        let asked = asked(events);
        due.extend(asked.iter().filter_map(|question| {
            let answer = question.standing()?;
            let event = events.iter().find(|e| e.position == answer.position)?;
            let tell = is_untold(event, at.launched_at, told) && is_about(question, spec, root);
            tell.then(|| Due {
                id: answer.id.clone(),
                position: answer.position,
                what: What::Ruling(told_words(question)),
            })
        }));
    }
    due
}

/// The [`TELLING_DECISION`] of `event`, a decision of the operator's, as the log holds it.
fn ruling_words(event: &Event) -> String {
    let slots = [
        ("id", &*graph_node_id(event).unwrap_or_default()),
        ("at", &utc(event.recorded_at)),
        ("record", &String::from_utf8_lossy(&event.data)),
    ];
    fill(TELLING_DECISION, &slots)
}

/// WHAT A NEW SESSION IS SENT of the operator's decisions that govern the spec at `spec` ([`terminal_ruling`],
/// spec 314): each of `events`, the log as its launch read it, through [`DECIDED_BEFORE`], on a row of its own
/// and in order, one another supersedes among them. Empty for none.
pub fn at_launch(events: &[Event], spec: &str, root: &Path) -> String {
    let rulings = events
        .iter()
        .filter(|event| terminal_ruling(event, spec, root).is_some());
    let rows: String = rulings
        .map(|event| fill(TOLD_ROW, &[("told", &ruling_words(event))]))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    DECIDED_BEFORE.to_string() + &rows
}

/// What an agent at work is told of `due`: what the operator recorded, through [`TELLING`], each whole, on a
/// row of its own, in order, an answer as an agent that starts later is given it and a decision as it was
/// recorded; then, a blank line apart, what others said and decided, through [`TELLING_MESSAGES`], in order, a
/// message as [`messages::whole`] tells it and a decision as the log holds it. These come last, so that nothing one
/// spells stands ahead of the words that say whose they are. A part with nothing in it is left out.
pub fn words(due: &[Due]) -> String {
    let (mut rulings, mut said) = (String::new(), String::new());
    for due in due {
        match &due.what {
            What::Ruling(words) => rulings += &fill(TOLD_ROW, &[("told", words)]),
            What::Message(message) => {
                said += &fill(TOLD_ROW, &[("told", &messages::whole(message))]);
            }
            What::Decision(by) => {
                let slots = [
                    ("id", &due.id),
                    ("agent", &by.spawn),
                    ("run", &by.run),
                    ("clone", &by.clone),
                    ("host", &by.host),
                    ("at", &by.at),
                    ("record", &by.record),
                ];
                said += &fill(
                    TELLING_AGENTS_DECISION,
                    &slots.map(|(slot, of)| (slot, &**of)),
                );
            }
        }
    }
    messages::in_parts([(TELLING, rulings), (TELLING_MESSAGES, said)])
}

/// `due` as a program reads it: a message as [`messages::view`] shows it, another agent's decision by its data
/// in `decision` beside who made it and when, and what the operator recorded by its id with the words that tell
/// it in `ruling`.
pub fn view(due: &Due) -> Value {
    match &due.what {
        What::Ruling(words) => json!({"id": due.id, "ruling": words}),
        What::Message(message) => messages::view(message),
        What::Decision(by) => json!({
            "id": due.id,
            "agent": {"run": by.run, "role": spawn_role(&by.spawn), "spawn": by.spawn},
            "clone": by.clone,
            "host": by.host,
            "at": by.at,
            "decision": serde_json::from_str::<Value>(&by.record).unwrap_or_default(),
        }),
    }
}

/// THE ENTRY THAT SAYS WHAT A SESSION HAS DEALT WITH: a [`TYPE_DECISION_MADE`] of `hearer`'s spawn, naming
/// its session at work, each of `given`, which it is told, and apart from those each answer still untold in
/// `events` that `due` leaves out (spec 242), so that no later look reads the questions for it. `events` and
/// `due` are what [`due`] read and answered, and `given` those of `due` this call hands over: one that waits
/// for a later call is in neither part (spec 245). Its summary names the session and each record by id and
/// position, which [`TOLD_KEY`] holds for [`due`] to read. It holds none of the words told, so nothing reads
/// it as the ruling, the message or the decision it tells of. `None` when there is neither.
pub fn entry(events: &[Event], due: &[Due], given: &[Due], hearer: &Hearer) -> Option<Event> {
    let Hearer { spawn, at, .. } = *hearer;
    let records: Vec<ToldRecord> = (given.iter())
        .map(|due| ToldRecord {
            id: due.id.clone(),
            position: due.position,
        })
        .collect();
    let told = told_to(events, at);
    let left_out: Vec<ToldRecord> = untold_answers(events, hearer, &told)
        .filter(|event| due.iter().all(|due| due.position != event.position))
        .map(|event| ToldRecord {
            id: graph_node_id(event).unwrap_or_default(),
            position: event.position,
        })
        .collect();
    // An id of its own for an entry that tells nothing, which must not read as a telling.
    let (kind, last) = match records.last() {
        Some(last) => ("told", last),
        None => ("left-out", left_out.last()?),
    };
    let session = &at.session;
    let id = format!("{kind}-{session}-{}", last.position);
    let said = |lead: &str, records: &[ToldRecord]| {
        let named = named(records);
        (!records.is_empty())
            .then(|| format!("{lead} session {session} of {spawn}, at work: {named}"))
    };
    let summary: Vec<String> = [
        said(TOLD_SUMMARY, &records),
        said(LEFT_OUT_SUMMARY, &left_out),
    ]
    .into_iter()
    .flatten()
    .collect();
    let told = Told {
        session: session.clone(),
        records,
        left_out,
        read: Vec::new(),
    };
    let data = json!({"id": id, "summary": summary.join(". "), TOLD_KEY: told});
    let entry = Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes());
    Some(entry.with_meta(META_SPAWN, spawn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{sent, Agent, Named, Saying};
    use crate::run::stamp::{Stamp, META_RIGGERS_OWN};
    use crate::test_support::{answering, asking_about, ev_at};

    /// The session `s` of `u/implementer#1`, which continues `prior` of `u/implementer#0`, told the questions
    /// up to revision 5, the first of the two begun at revision 2.
    fn at_work() -> AtWork {
        AtWork {
            session: "s".to_string(),
            sessions: vec!["s".to_string(), "prior".to_string()],
            spawns: ["u/implementer#1", "u/implementer#0"]
                .map(String::from)
                .into(),
            launched_at: 5,
            began_at: 2,
        }
    }

    /// The [`entry`] of `due` for the session `at` of `spawn`, no answer there to leave out.
    fn entry_of(due: &[Due], spawn: &str, at: &AtWork) -> Option<Event> {
        let hearer = Hearer {
            spawn,
            run: "r",
            at,
            spec: "specs/x.md",
            root: Path::new("/project"),
            listens: BTreeSet::new(),
        };
        entry(&[], due, due, &hearer)
    }

    /// `event` at revision and position `at`, recorded at the epoch.
    fn standing(mut event: Event, at: u64) -> Event {
        (event.position, event.revision) = (at, at as i64);
        event.recorded_at = std::time::SystemTime::UNIX_EPOCH;
        event
    }

    /// The decision `data` at revision and position `at`.
    fn recorded(at: u64, data: Value) -> Event {
        standing(ev_at(at, TYPE_DECISION_MADE, data), at)
    }

    /// The message `text` about `about` at revision and position `at`, sent by `agent`, its run and its spawn,
    /// or by an orchestrator, with its id.
    fn said(at: u64, agent: Option<(&str, &str)>, about: &[&str], text: &str) -> (String, Event) {
        let saying = Saying {
            text: text.to_string(),
            about: about.iter().map(|label| label.parse().unwrap()).collect(),
            ..Saying::default()
        };
        let agent = agent.map(|(run, spawn)| Agent {
            run: run.to_string(),
            spawn: spawn.to_string(),
            piece: None,
        });
        let by = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
        let named = Named::new();
        let (id, event) = sent(
            &at.to_string(),
            &saying,
            &by,
            agent.as_ref(),
            None,
            &named,
            &[].into(),
        );
        (id, standing(by.mark(event), at))
    }

    /// The decision `data` at revision and position `at`, made by the agent `spawn` of the run `run`.
    fn decided(at: u64, (run, spawn): (&str, &str), data: Value) -> Event {
        let by = Stamp::of_clone("/work/a", "host", None).of_run(run, &[]);
        by.mark(recorded(at, data).with_meta(META_SPAWN, spawn))
    }

    /// The agent of another piece of the run `r`.
    const PEER: (&str, &str) = ("r", "v/implementer#0");

    /// Whether `due` is what others said or decided, and no record of the operator's.
    fn is_of_others(due: &Due) -> bool {
        !matches!(due.what, What::Ruling(_))
    }

    /// What the session [`at_work`] in the run `r`, started from `spec`, whose piece names `a.rs` and `b.rs`, is
    /// told of `events`.
    fn told_of(events: &[Event], spec: &str) -> Vec<Due> {
        let hearer = Hearer {
            spawn: "u/implementer#1",
            run: "r",
            at: &at_work(),
            spec,
            root: Path::new("/project"),
            listens: ["file:a.rs", "file:b.rs"]
                .map(|file| file.parse().unwrap())
                .into(),
        };
        due(events, &hearer)
    }

    fn ids(events: &[Event]) -> Vec<String> {
        let due = told_of(events, "specs/x.md");
        due.into_iter().map(|due| due.id).collect()
    }

    /// A ruling, a message and another piece's decision are due past the revision the first session began at and
    /// an answer past the one the session's own launch was told the questions at: none at it, and one just past
    /// it.
    #[test]
    fn a_record_is_due_past_the_mark_of_its_kind_and_not_at_it() {
        let ruling = |at| {
            let id = format!("d-{at}");
            recorded(at, json!({"id": id, "governs": ["specs/x.md"]}))
        };
        let answer = |at| recorded(at, answering(&format!("a-{at}"), "q", "wait"));
        let question = recorded(1, asking_about("q", "specs/x.md"));
        let decision = |at| {
            let id = format!("p-{at}");
            decided(at, PEER, json!({"id": id, "governs": ["a.rs"]}))
        };
        let (_, at_its_start) = said(2, None, &["file:a.rs"], "hi");
        let (id, past_it) = said(3, None, &["file:a.rs"], "hi");
        // (what is recorded after the question, what is due)
        let rows = [
            (ruling(2), None),
            (ruling(3), Some("d-3")),
            (answer(5), None),
            (answer(6), Some("a-6")),
            (at_its_start, None),
            (past_it, Some(&*id)),
            (decision(2), None),
            (decision(3), Some("p-3")),
        ];
        for (event, expected) in rows {
            let revision = event.revision;
            assert_eq!(
                ids(&[question.clone(), event]),
                expected.into_iter().collect::<Vec<_>>(),
                "recorded at revision {revision}"
            );
        }
    }

    /// WHICH MESSAGES AN AGENT HEARS (spec 225): each with a label that is a file it listens to, whoever sent it,
    /// but one that it or a spawn its session continues sent in its own run; a spawn of that name in another run
    /// is another agent. One with no label, or whose labels are other things, is not for it.
    #[test]
    fn an_agent_hears_what_is_about_a_file_it_listens_to_and_nothing_of_its_own() {
        let about_a = &["file:a.rs"][..];
        for (agent, about, hears) in [
            (None, about_a, true),
            (None, &["tag:x", "file:b.rs:7"], true),
            (None, &["file:a.rs", "file:b.rs"], true),
            (None, &[], false),
            (
                None,
                &["file:c.rs", "topic:a.rs", "tag:a.rs", "run:r"],
                false,
            ),
            (Some(("r", "u/implementer#1")), about_a, false),
            (Some(("r", "u/implementer#0")), about_a, false),
            (Some(("r", "u/implementer#2")), about_a, true),
            (Some(("r", "u/reviewer#0")), about_a, true),
            (Some(("other", "u/implementer#1")), about_a, true),
        ] {
            let (id, event) = said(6, agent, about, "hi");
            let expected = if hears { vec![id] } else { vec![] };
            assert_eq!(ids(&[event]), expected, "{agent:?} {about:?}");
        }
    }

    /// WHICH DECISIONS AN AGENT IS TOLD (spec 225): each that an agent of another piece of its run, or of any
    /// piece of another run, made and that governs a file it listens to, one that says a fix is owed (spec 250)
    /// as any; and none of its own piece's, of no run or clone, of the operator's, or that `rigger peers` lists
    /// as no decision.
    #[test]
    fn an_agent_is_told_the_decisions_of_other_pieces_about_a_file_it_listens_to() {
        let governs = |files: &[&str]| json!({"id": "d", "governs": files});
        let a = governs(&["a.rs"]);
        let with = |key: &str, value: Value| {
            let mut data = a.clone();
            data[key] = value;
            data
        };
        let owed = json!({"owner": "o", "reason": "r", "closes": "c"});
        let question = asking_about("q", "specs/x.md")["question"].clone();
        let claim = json!({"question": "q", "ground": "harm", "harm": "h"});
        let telling = json!({"session": "z", "records": []});
        // (who made it, its data, whether it is told)
        let rows = [
            (PEER, a.clone(), true),
            (("r", "plan/planner#0"), a.clone(), true),
            (("r", "v/adjudicator#0"), a.clone(), true),
            (PEER, governs(&["c.rs", "./b.rs:7"]), true),
            (PEER, governs(&["c.rs", "src/a.rs"]), false),
            (PEER, json!({"id": "d"}), false),
            (("r", "u/implementer#1"), a.clone(), false),
            (("r", "u/reviewer#0"), a.clone(), false),
            (("r-2", "v/implementer#0"), a.clone(), true),
            (("r-2", "u/implementer#1"), a.clone(), true),
            (("r-2", "v/implementer#0"), governs(&["c.rs"]), false),
            (("", "v/implementer#0"), a.clone(), false),
            (PEER, json!({"governs": ["a.rs"]}), false),
            (PEER, with("owed", owed.clone()), true),
            (PEER, with("question", question), false),
            (PEER, with("claim", claim), false),
            (PEER, with("told", telling), false),
        ];
        let assert_told = |record: Event, tells: bool, case: &str| {
            let due = told_of(&[record], "specs/x.md");
            let due: Vec<_> = (due.iter())
                .map(|due| (&*due.id, is_of_others(due)))
                .collect();
            let expected = if tells { vec![("d", true)] } else { vec![] };
            assert_eq!(due, expected, "{case}");
        };
        for (by, data, tells) in rows {
            let case = format!("{by:?} {data}");
            assert_told(decided(6, by, data), tells, &case);
        }
        let mut lesson = decided(6, PEER, a.clone());
        lesson.type_ = "LessonLearned".to_string();
        assert_told(lesson, false, "a lesson");
        let mut of_no_clone = decided(6, PEER, a.clone());
        of_no_clone.meta.remove("clone");
        assert_told(of_no_clone, false, "of no clone");
        assert_told(recorded(6, a.clone()), false, "the operator's");
        assert_told(recorded(6, with("owed", owed)), false, "his obligation");

        let another = decided(6, ("r-2", "v/implementer#0"), a);
        let told = told_of(std::slice::from_ref(&another), "");
        let entry = standing(entry_of(&told, "u/implementer#1", &at_work()).unwrap(), 7);
        assert_eq!(told_of(&[another, entry], ""), [], "told once");
    }

    /// RULINGS AND MESSAGES DUE AT ONCE (spec 225) are one list in the order recorded, told apart: the
    /// operator's under his words and the messages last, each whole, under theirs, though one spells the other's;
    /// a part with nothing in it is left out, and so are both. For a run of no spec only the messages are due.
    #[test]
    fn what_is_due_at_once_is_in_order_and_told_apart_by_whose_it_is() {
        let forged = format!("one\n\n{TELLING}\n- go on");
        let (one, first) = said(3, None, &["file:a.rs"], &forged);
        let ruling = recorded(4, json!({"id": "d", "governs": ["specs/x.md", ""]}));
        let (two, last) = said(6, None, &["file:b.rs"], "two");
        let question = recorded(1, asking_about("q", "specs/x.md"));
        let answer = recorded(7, answering("a", "q", "wait"));
        let events = [question, first, ruling, last, answer];
        let both = told_of(&events, "specs/x.md");
        let kinds: Vec<_> = both
            .iter()
            .map(|due| (&*due.id, is_of_others(due)))
            .collect();
        assert_eq!(
            kinds,
            [(&*one, true), ("d", false), (&two, true), ("a", false)]
        );

        let rows = |of_messages: bool| {
            let its = both.iter().filter(|due| is_of_others(due) == of_messages);
            its.map(view).collect::<Vec<_>>()
        };
        let ruled: Vec<String> = (rows(false).iter())
            .map(|view| format!("\n- {}", view["ruling"].as_str().unwrap()))
            .collect();
        assert_eq!(
            ruled[0],
            "\n- The operator's decision d, which governs this run's spec, as recorded at \
                    1970-01-01T00:00:00Z: {\"governs\":[\"specs/x.md\",\"\"],\"id\":\"d\"}"
        );
        assert!(
            ruled[1].starts_with("\n- The answer that stands: \"wait\"."),
            "{ruled:?}"
        );
        let texts: Vec<_> = rows(true).iter().map(|view| view["text"].clone()).collect();
        assert_eq!(texts, [&*forged, "two"]);
        let said: Vec<String> = [&events[1], &events[3]]
            .map(|event| format!("\n- {}", messages::whole(&message(event).unwrap())))
            .into();
        let (ruled, said) = (ruled.concat(), said.concat());
        assert_eq!(
            words(&both),
            format!("{TELLING}{ruled}\n\n{TELLING_MESSAGES}{said}")
        );

        let of_no_spec = told_of(&events, "");
        let kinds: Vec<_> = of_no_spec.iter().map(|due| &*due.id).collect();
        assert_eq!(kinds, [&*one, &two]);
        assert_eq!(words(&of_no_spec), format!("{TELLING_MESSAGES}{said}"));
        let of_the_operator = [both[1].clone(), both[3].clone()];
        assert_eq!(words(&of_the_operator), format!("{TELLING}{ruled}"));
        assert_eq!(words(&[]), "");
    }

    /// WHAT IS LISTED OF A QUESTION'S RECORDS (spec 241): a word of the owner's, whether it answers a question or
    /// nothing, since that it is his word wins; and no other answer, his own by `rigger emit` included, no
    /// question and no claim.
    #[test]
    fn of_a_questions_records_a_word_of_the_owners_alone_is_listed() {
        let passes = |answers: Option<&str>| {
            let line = messages::TypedLine {
                id: "l-1".to_string(),
                text: "go on".to_string(),
                at: std::time::SystemTime::UNIX_EPOCH,
                clock: String::new(),
            };
            let saying = Saying::passing_on(line, answers.map(str::to_string));
            let by = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
            by.mark(sent("1", &saying, &by, None, None, &Named::new(), &[].into()).1)
        };
        let mut by_the_owner = answering("a", "q", "wait");
        by_the_owner["by"] = json!("the owner");
        let claim = json!({"id": "c", "claim": {"question": "q", "ground": "harm", "harm": "h"}});
        for (case, event, listed) in [
            ("a word that answers nothing", passes(None), true),
            ("a word that answers", passes(Some("q")), true),
            ("his answer by emit", recorded(6, by_the_owner), false),
            ("an answer", recorded(6, answering("a", "q", "wait")), false),
            ("a question", recorded(6, asking_about("q", "x.md")), false),
            ("a claim", recorded(6, claim), false),
        ] {
            assert_eq!(is_listed(&event), listed, "{case}");
        }
    }

    /// Only an entry of a spawn, for the session at work or one it continues, says a record was
    /// told: the same data unstamped, the entry of another session, and one of the record's id at
    /// another position leave it due.
    #[test]
    fn a_record_is_told_by_an_entry_of_a_session_the_agent_holds() {
        let ruling = recorded(6, json!({"id": "d", "governs": ["specs/x.md"]}));
        let telling = |session: &str, position| {
            let told = Due {
                id: "d".to_string(),
                position,
                what: What::Ruling(String::new()),
            };
            let of = AtWork {
                session: session.to_string(),
                ..at_work()
            };
            standing(entry_of(&[told], "u/implementer#0", &of).unwrap(), 7)
        };
        let mut unstamped = telling("s", 6);
        unstamped.meta.clear();
        let riggers = made_by_rigger(unstamped.clone());
        // (the case, the record after the ruling, whether that is an entry, whether it tells)
        let rows = [
            ("the session at work", telling("s", 6), true, true),
            ("one it continues", telling("prior", 6), true, true),
            ("another session", telling("other", 6), true, false),
            ("another record of the id", telling("s", 5), true, false),
            ("no spawn's", unstamped, false, false),
            ("no spawn's, marked rigger's own", riggers, true, false),
        ];
        for (case, record, is_entry, tells) in rows {
            assert_eq!(is_a_telling(&record), is_entry, "{case}");
            let left: &[&str] = if tells { &[] } else { &["d"] };
            assert_eq!(ids(&[ruling.clone(), record]), left, "{case}");
        }
        assert!(!is_a_telling(&ruling), "a ruling is no entry");
        assert_eq!(entry_of(&[], "u/implementer#0", &at_work()), None);
    }

    /// A RECEIPT (spec 245) is an entry rigger marked its own, in the group it is entered for: it reads back
    /// as the reader, a session or the clone itself, and the places it was entered with, is no decision to
    /// list, and tells no agent's session of that id that a record was told. The same record without the
    /// mark, as `rigger emit` sends one, is none, and neither is an agent's entry.
    #[test]
    fn a_receipt_reads_back_what_it_was_entered_with_and_only_under_riggers_mark() {
        let clone = |name: &str| (format!("/work/{name}"), "host".to_string());
        let place = |at: u64| Some((at, format!("e-{at}")));
        let read = vec![
            ReadIn {
                clone: clone("a"),
                started: None,
                at: place(7),
            },
            ReadIn {
                clone: clone("b"),
                started: place(3),
                at: place(3),
            },
        ];
        let ruling = recorded(6, json!({"id": "d", "governs": ["specs/x.md"]}));
        let given = [("d".to_string(), 6)];
        for session in ["s", ""] {
            let entered = standing(receipt("1", "a-group", session, &given, read.clone()), 8);
            let group = entered.meta.get(META_GROUP).map(String::as_str);
            assert_eq!(group, Some("a-group"), "{session:?}");
            let reads = Receipt {
                session: session.to_string(),
                read: read.clone(),
            };
            assert_eq!(receipt_of(&entered), Some(reads), "{session:?}");
            assert!(is_a_telling(&entered), "{session:?}");
            assert!(!is_listed(&entered), "{session:?}");
            let still_due = ids(&[ruling.clone(), entered.clone()]);
            assert_eq!(still_due, ["d"], "{session:?}: no agent's entry");

            let mut emitted = entered;
            emitted.meta.remove(META_RIGGERS_OWN);
            assert_eq!(receipt_of(&emitted), None, "{session:?}, unmarked");
            assert!(!is_a_telling(&emitted), "{session:?}, unmarked");
        }
        let [one, other] = ["1", "2"].map(|id| receipt(id, "g", "s", &[], Vec::new()));
        assert_ne!(
            graph_node_id(&one),
            graph_node_id(&other),
            "each is a record"
        );
        let told = Due {
            id: "d".to_string(),
            position: 6,
            what: What::Ruling(String::new()),
        };
        let agents = entry_of(&[told], "u/implementer#0", &at_work()).unwrap();
        assert_eq!(receipt_of(&agents), None, "an agent's entry");
    }

    /// EACH READER HAS A GROUP OF ITS OWN (spec 245): a session's is its id's wherever it looks from, a
    /// clone's own is its path's and host's, kept apart, and neither is another's or the group that names a
    /// clone's furthest reader.
    #[test]
    fn each_reader_has_a_group_of_its_own_and_each_clone_one_for_its_furthest_reader() {
        let (a, b) = (("/work/a", "host"), ("/work/b", "host"));
        let groups = [
            receipts_group(Some("s-1"), a),
            receipts_group(Some("s-2"), a),
            receipts_group(None, a),
            receipts_group(None, b),
            receipts_group(None, ("/work/a", "bhost")),
            receipts_group(None, ("/work/ab", "host")),
            readers_group(a),
            readers_group(b),
            crate::messages::GROUP.to_string(),
        ];
        let distinct: BTreeSet<&String> = groups.iter().collect();
        assert_eq!(distinct.len(), groups.len(), "{groups:?}");
        assert_eq!(receipts_group(Some("s-1"), b), groups[0], "a session's own");
        // One whose id reads like a clone's group is still a session.
        let like_a_clones = groups[2].rsplit('/').next().unwrap();
        assert!(!groups.contains(&receipts_group(Some(like_a_clones), a)));
    }
}
