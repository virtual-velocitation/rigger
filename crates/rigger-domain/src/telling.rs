//! TELLING AN AGENT AT WORK WHAT CONCERNS ITS PIECE: what the operator records, an answer to a question
//! about the run's spec and a decision that governs it (spec 211), and each message about a file the
//! criteria of its piece name and each decision about one by an agent that does not work on that piece (spec
//! 225), recorded after the agent's session began, each given
//! to that session once. This module holds the one fold of what a session is still to be told
//! ([`due`], for a [`Hearer`]), the words it is told ([`words`]) and the same for a program ([`view`]), the
//! entry on the run's log that says it was told
//! ([`entry`]), the one test of whether a record is such an entry ([`is_a_telling`]) and the one rule of
//! what is listed among what peers decided ([`is_listed`]). Where a
//! session began is [`crate::progress::at_work`]'s to say, what its agent listens to
//! [`crate::run::live::heard_by`]'s, and the writer that reads the log and
//! appends the entry is the store crate's `run_store::tell`. It is pure and reads no clock.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event, Position, Revision};
use crate::labels::{Kind, Label};
use crate::listening::is_a_listening;
use crate::messages::{self, message, Message};
use crate::obligations::is_obligation;
use crate::progress::AtWork;
use crate::prompt_surface::{
    fill, MESSAGE_ROW, TELLING, TELLING_AGENTS_DECISION, TELLING_DECISION, TELLING_MESSAGES,
};
use crate::questions::{asked, concerns_a_question, is_about, settles, stamp, told_row};
use crate::review::{governs_spec, string_entries};
use crate::run::graph_node_id;
use crate::run::live::said_run;
use crate::run::stamp::clone_of;
use crate::spawn::{unit_of, META_SPAWN};

/// The key a [`TYPE_DECISION_MADE`] carries what a session was told under.
const TOLD_KEY: &str = "told";

/// What an [`entry`] says a session was told: the session, and each record.
#[derive(Serialize, Deserialize)]
struct Told {
    session: String,
    records: Vec<ToldRecord>,
}

/// One record a session was told: its id, and the position that tells it from another record under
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
        !is_its_own && self.listens_to(message.about.iter().cloned())
    }

    /// Whether one of `about` is something it listens to.
    fn listens_to(&self, mut about: impl Iterator<Item = Label>) -> bool {
        about.any(|label| self.listens.iter().any(|heard| label.meets(heard)))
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
        let files = string_entries(&data["governs"]).map(|file| Label::new(Kind::File, file));
        if is_its_pieces || !self.listens_to(files) || !is_listed(event) {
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
    /// A record of the operator's, by the row that tells it.
    Ruling(String),
    Message(Box<Message>),
    /// A decision of an agent that does not work on its piece.
    Decision(Box<Decision>),
}

impl Due {
    /// Whether it is what others said or decided about its piece's files, and no ruling of the operator's.
    pub fn is_of_others(&self) -> bool {
        !matches!(self.what, What::Ruling(_))
    }
}

/// What `event` says a session was told; `None` for any other record. Only a spawn's record is one:
/// the operator's says nothing of what a session was given.
fn told(event: &Event) -> Option<Told> {
    if event.type_ != TYPE_DECISION_MADE || stamp(event).is_none() {
        return None;
    }
    let mut data: Value = event.decode()?;
    serde_json::from_value(data.get_mut(TOLD_KEY)?.take()).ok()
}

/// Whether `event` is the entry that says what a session was told ([`entry`]), which rules nothing
/// and is no agent's decision.
pub fn is_a_telling(event: &Event) -> bool {
    told(event).is_some()
}

/// Whether `event` is listed among what peers decided and found: every record but an obligation
/// ([`is_obligation`], spec 138), which is the operator's ledger, unless it is an ask,
/// which is listed as the message it is (spec 222), and a question about
/// a spec, an answer to one or a claim on one ([`concerns_a_question`], spec 201): a
/// question's recommendation would read as a ruling, and an answer or a claim reads with its
/// question; and the entry saying what a session at work was told ([`is_a_telling`], spec
/// 211) and a clone's choice of what it listens to ([`is_a_listening`], spec 223), which
/// rule nothing. The one rule the peer reads, `rigger prime` and what an agent at work is told of other
/// pieces' decisions ([`due`]) leave a record out by.
pub fn is_listed(event: &Event) -> bool {
    (!is_obligation(event) || message(event).is_some())
        && !concerns_a_question(event)
        && !is_a_telling(event)
        && !is_a_listening(event)
}

/// The positions of the records `events` say a session of `at` was told: the one at work or one it
/// continues, whose words it holds.
fn told_to(events: &[Event], at: &AtWork) -> HashSet<Position> {
    (events.iter().filter_map(told))
        .filter(|told| at.sessions.contains(&told.session))
        .flat_map(|told| told.records)
        .map(|record| record.position)
        .collect()
}

/// Whether `events` hold an answer that settles its question, recorded past the launch of `hearer`'s session
/// and told to no session of it: whether [`due`] reads the questions, which `events` must then hold.
/// It is so too of an answer [`due`] leaves out, a replaced one or one about another spec or none, but never
/// in a run of no spec, which no question is about.
pub fn holds_an_untold_answer(events: &[Event], hearer: &Hearer) -> bool {
    let at = hearer.at;
    !hearer.spec.is_empty() && untold_answer(events, at, &told_to(events, at))
}

/// [`holds_an_untold_answer`], `told` the positions already told.
fn untold_answer(events: &[Event], at: &AtWork, told: &HashSet<Position>) -> bool {
    (events.iter()).any(|event| is_untold(event, at.launched_at, told) && settles(event))
}

/// Whether `event` was recorded past revision `since` and is none of `told`.
fn is_untold(event: &Event, since: Revision, told: &HashSet<Position>) -> bool {
    event.revision > since && !told.contains(&event.position)
}

/// The other runs whose agents made a decision that `events` hold and that is still to be told `hearer`:
/// those [`due`] is to know of whether they are live.
pub fn runs_that_decided(events: &[Event], hearer: &Hearer) -> BTreeSet<String> {
    let anothers = |due: Due| match due.what {
        What::Decision(by) => Some(by.run).filter(|run| run != hearer.run),
        What::Ruling(_) | What::Message(_) => None,
    };
    let told = told_to(events, hearer.at);
    of_others(events, hearer, &told)
        .filter_map(anothers)
        .collect()
}

/// WHAT `hearer` IS STILL TO BE TOLD, in the order recorded:
///
/// - each decision the operator recorded that governs its run's spec ([`governs_spec`]), past the point
///   the first session it continues began, since no launch tells of those;
/// - the answer that stands for each question about that spec
///   ([`crate::questions::Asked::standing`]), recorded past the point its own launch was told the
///   questions, so an "I don't know" and an answer already replaced are never told;
/// - each message it hears ([`Hearer::hears`]), whoever sent it and of whichever run, past the point the
///   first session it continues began;
/// - each decision about its piece's files by an agent that does not work on that piece ([`Hearer::heeds`]),
///   past that same point, made in its own run or in one of `live`, runs live on the record.
///
/// None when it or a session it continues was told that record. A record is known by its
/// position, so one the operator states again under its id is told again. `events` holds, in log
/// order, every [`TYPE_DECISION_MADE`] since that first session began, and, where one of them is an
/// answer still to be told ([`holds_an_untold_answer`]), every record that concerns a question. `live` need
/// name none but those that decided something still to be told ([`runs_that_decided`]).
pub fn due(events: &[Event], hearer: &Hearer, live: &BTreeSet<String>) -> Vec<Due> {
    let told = told_to(events, hearer.at);
    let mut due = rulings(events, hearer, &told);
    due.extend(
        of_others(events, hearer, &told).filter(|due| match &due.what {
            What::Decision(by) => by.run == hearer.run || live.contains(&by.run),
            What::Ruling(_) | What::Message(_) => true,
        }),
    );
    due.sort_by_key(|due| due.position);
    due
}

/// What others said and decided, whichever run they are of, that concerns the piece of `hearer`, `told` the
/// positions already told.
fn of_others<'a>(
    events: &'a [Event],
    hearer: &'a Hearer,
    told: &'a HashSet<Position>,
) -> impl Iterator<Item = Due> + 'a {
    let since = hearer.at.began_at;
    let untold = (events.iter()).filter(move |event| is_untold(event, since, told));
    untold.filter_map(|event| {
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
    })
}

/// What the operator recorded for the spec of `hearer`'s run that [`due`] tells of, `told` the positions
/// already told; nothing for a run of no spec.
fn rulings(events: &[Event], hearer: &Hearer, told: &HashSet<Position>) -> Vec<Due> {
    let Hearer { at, spec, root, .. } = *hearer;
    if spec.is_empty() {
        return Vec::new();
    }
    let ruling = |event: &Event| {
        let operators = event.type_ == TYPE_DECISION_MADE && stamp(event).is_none();
        let governs = operators
            && is_untold(event, at.began_at, told)
            && governs_spec(&event.decode()?, spec, root);
        governs.then(|| {
            let id = graph_node_id(event).unwrap_or_default();
            let slots = [
                ("id", &*id),
                ("at", &utc(event.recorded_at)),
                ("record", &String::from_utf8_lossy(&event.data)),
            ];
            Due {
                position: event.position,
                what: What::Ruling(fill(TELLING_DECISION, &slots)),
                id,
            }
        })
    };
    let mut due: Vec<Due> = events.iter().filter_map(ruling).collect();
    if untold_answer(events, at, told) {
        let asked = asked(events);
        due.extend(asked.iter().filter_map(|question| {
            let answer = question.standing()?;
            let event = events.iter().find(|e| e.position == answer.position)?;
            let tell = is_untold(event, at.launched_at, told) && is_about(question, spec, root);
            tell.then(|| Due {
                id: answer.id.clone(),
                position: answer.position,
                what: What::Ruling(told_row(question)),
            })
        }));
    }
    due
}

/// What an agent at work is told of `due`: what the operator recorded, through [`TELLING`], each whole, on a
/// row of its own, in order, an answer as an agent that starts later is given it and a decision as it was
/// recorded; then, a blank line apart, what others said and decided, through [`TELLING_MESSAGES`], in order, a
/// message whole ([`messages::whole`]) and a decision as the log holds it. These come last, so that nothing one
/// spells stands ahead of the words that say whose they are. A part with nothing in it is left out.
pub fn words(due: &[Due]) -> String {
    let (mut rulings, mut said) = (String::new(), String::new());
    for due in due {
        match &due.what {
            What::Ruling(row) => rulings += row,
            What::Message(message) => {
                said += &fill(MESSAGE_ROW, &[("message", &messages::whole(message))]);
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
    let parts = [(TELLING, rulings), (TELLING_MESSAGES, said)].into_iter();
    let parts = parts.filter(|(_, rows)| !rows.is_empty());
    let parts: Vec<String> = parts
        .map(|(lead_in, rows)| lead_in.to_string() + &rows)
        .collect();
    parts.join("\n\n")
}

/// `due` as a program reads it: a message as [`messages::view`] shows it, another agent's decision by its data
/// in `decision` beside who made it and when, and what the operator recorded by its id with the words that tell
/// it in `ruling`.
pub fn view(due: &Due) -> Value {
    match &due.what {
        What::Ruling(row) => json!({"id": due.id, "ruling": row.trim_start_matches("\n- ")}),
        What::Message(message) => messages::view(message),
        What::Decision(by) => json!({
            "id": due.id,
            "agent": {"run": by.run, "spawn": by.spawn},
            "clone": by.clone,
            "host": by.host,
            "at": by.at,
            "decision": serde_json::from_str::<Value>(&by.record).unwrap_or_default(),
        }),
    }
}

/// THE ENTRY THAT SAYS A SESSION WAS TOLD: a [`TYPE_DECISION_MADE`] of `spawn`, whose session at work
/// is `at`, under an id no other telling has, its summary naming the session and each of `due` by id
/// and position, which [`TOLD_KEY`] holds for [`due`] to read. It holds none of the words
/// told, so nothing reads it as the ruling, the message or the decision it tells of. `None` when nothing is due.
pub fn entry(due: &[Due], spawn: &str, at: &AtWork) -> Option<Event> {
    let last = due.last()?;
    let named: Vec<String> = (due.iter())
        .map(|due| format!("{} (position {})", due.id, due.position))
        .collect();
    let session = &at.session;
    let told = Told {
        session: session.clone(),
        records: (due.iter())
            .map(|due| ToldRecord {
                id: due.id.clone(),
                position: due.position,
            })
            .collect(),
    };
    let data = json!({
        "id": format!("told-{session}-{}", last.position),
        "summary": format!("Told session {session} of {spawn}, at work: {}", named.join(", ")),
        TOLD_KEY: told,
    });
    let entry = Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes());
    Some(entry.with_meta(META_SPAWN, spawn))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::messages::{sent, Agent, Named, Saying};
    use crate::run::stamp::Stamp;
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
        let (id, event) = sent(&saying, &by, agent.as_ref(), None, &named, &[].into());
        (id, standing(by.mark(event), at))
    }

    /// The decision `data` at revision and position `at`, made by the agent `spawn` of the run `run`.
    fn decided(at: u64, (run, spawn): (&str, &str), data: Value) -> Event {
        let by = Stamp::of_clone("/work/a", "host", None).of_run(run, &[]);
        by.mark(recorded(at, data).with_meta(META_SPAWN, spawn))
    }

    /// The agent of another piece of the run `r`.
    const PEER: (&str, &str) = ("r", "v/implementer#0");

    /// What the session [`at_work`] in the run `r`, started from `spec`, whose piece names `a.rs` and `b.rs`, is
    /// told of `events` while the run `live` is live beside its own, and the other runs asked about.
    fn told_beside(events: &[Event], spec: &str) -> (Vec<Due>, BTreeSet<String>) {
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
        let live = ["live".to_string()].into();
        let asked = runs_that_decided(events, &hearer);
        (due(events, &hearer, &live), asked)
    }

    /// What [`told_beside`] tells.
    fn told_of(events: &[Event], spec: &str) -> Vec<Due> {
        told_beside(events, spec).0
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
    /// piece of a run live beside it, made and that governs a file it listens to, asked of no run but that of
    /// such a decision whether it is live; and none of its own piece's, of a run no longer live, of no run or
    /// clone, of the operator's, or that `rigger peers` lists as no decision.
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
        // (who made it, its data, whether it is told, the other run asked whether it is live)
        type Row<'a> = ((&'a str, &'a str), Value, bool, &'a [&'a str]);
        let rows: [Row; 18] = [
            (PEER, a.clone(), true, &[]),
            (("r", "plan/planner#0"), a.clone(), true, &[]),
            (("r", "v/adjudicator#0"), a.clone(), true, &[]),
            (PEER, governs(&["c.rs", "./b.rs:7"]), true, &[]),
            (PEER, governs(&["c.rs", "src/a.rs"]), false, &[]),
            (PEER, json!({"id": "d"}), false, &[]),
            (("r", "u/implementer#1"), a.clone(), false, &[]),
            (("r", "u/reviewer#0"), a.clone(), false, &[]),
            (("live", "v/implementer#0"), a.clone(), true, &["live"]),
            (("live", "u/implementer#1"), a.clone(), true, &["live"]),
            (("over", "v/implementer#0"), a.clone(), false, &["over"]),
            (("live", "v/implementer#0"), governs(&["c.rs"]), false, &[]),
            (("", "v/implementer#0"), a.clone(), false, &[]),
            (PEER, json!({"governs": ["a.rs"]}), false, &[]),
            (PEER, with("owed", owed), false, &[]),
            (PEER, with("question", question), false, &[]),
            (PEER, with("claim", claim), false, &[]),
            (PEER, with("told", telling), false, &[]),
        ];
        let assert_told = |record: Event, tells: bool, asked: &[&str], case: &str| {
            let (due, runs) = told_beside(&[record], "specs/x.md");
            let due: Vec<_> = (due.iter())
                .map(|due| (&*due.id, due.is_of_others()))
                .collect();
            let expected = if tells { vec![("d", true)] } else { vec![] };
            assert_eq!(due, expected, "{case}");
            assert_eq!(
                runs,
                asked.iter().map(|run| run.to_string()).collect(),
                "{case}"
            );
        };
        for (by, data, tells, asked) in rows {
            let case = format!("{by:?} {data}");
            assert_told(decided(6, by, data), tells, asked, &case);
        }
        let mut lesson = decided(6, PEER, a.clone());
        lesson.type_ = "LessonLearned".to_string();
        assert_told(lesson, false, &[], "a lesson");
        let mut of_no_clone = decided(6, PEER, a.clone());
        of_no_clone.meta.remove("clone");
        assert_told(of_no_clone, false, &[], "of no clone");
        assert_told(recorded(6, a.clone()), false, &[], "the operator's");

        let another = decided(6, ("live", "v/implementer#0"), a);
        let told = told_of(std::slice::from_ref(&another), "");
        let entry = standing(entry(&told, "u/implementer#1", &at_work()).unwrap(), 7);
        let again = told_beside(&[another, entry], "");
        assert_eq!(
            again,
            (vec![], [].into()),
            "told once, and asked about no more"
        );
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
            .map(|due| (&*due.id, due.is_of_others()))
            .collect();
        assert_eq!(
            kinds,
            [(&*one, true), ("d", false), (&two, true), ("a", false)]
        );

        let rows = |of_messages: bool| {
            let its = both.iter().filter(|due| due.is_of_others() == of_messages);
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
            standing(entry(&[told], "u/implementer#0", &of).unwrap(), 7)
        };
        let mut unstamped = telling("s", 6);
        unstamped.meta.clear();
        // (the case, the record after the ruling, whether that is an entry, whether it tells)
        let rows = [
            ("the session at work", telling("s", 6), true, true),
            ("one it continues", telling("prior", 6), true, true),
            ("another session", telling("other", 6), true, false),
            ("another record of the id", telling("s", 5), true, false),
            ("no spawn's", unstamped, false, false),
        ];
        for (case, record, is_entry, tells) in rows {
            assert_eq!(is_a_telling(&record), is_entry, "{case}");
            let left: &[&str] = if tells { &[] } else { &["d"] };
            assert_eq!(ids(&[ruling.clone(), record]), left, "{case}");
        }
        assert!(!is_a_telling(&ruling), "a ruling is no entry");
        assert_eq!(entry(&[], "u/implementer#0", &at_work()), None);
    }
}
