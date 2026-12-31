//! TELLING AN AGENT AT WORK WHAT CONCERNS ITS PIECE: what the operator records, an answer to a question
//! about the run's spec and a decision that governs it (spec 211), and each message about a file the
//! criteria of its piece name (spec 225), recorded after the agent's session began, each given
//! to that session once. This module holds the one fold of what a session is still to be told
//! ([`due`], for a [`Hearer`]), the words it is told ([`words`]) and the same for a program ([`view`]), the
//! entry on the run's log that says it was told
//! ([`entry`]) and the one test of whether a record is such an entry ([`is_a_telling`]). Where a
//! session began is [`crate::progress::at_work`]'s to say, what its agent listens to
//! [`crate::run::live::heard_by`]'s, and the writer that reads the log and
//! appends the entry is the store crate's `run_store::tell`. It is pure and reads no clock.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event, Position, Revision};
use crate::labels::Label;
use crate::messages::{self, message, Message};
use crate::progress::AtWork;
use crate::prompt_surface::{fill, MESSAGE_ROW, TELLING, TELLING_DECISION, TELLING_MESSAGES};
use crate::questions::{asked, is_about, settles, stamp, told_row};
use crate::review::governs_spec;
use crate::run::graph_node_id;
use crate::spawn::META_SPAWN;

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
        let mut about = message.about.iter();
        !is_its_own && about.any(|label| self.listens.iter().any(|heard| label.meets(heard)))
    }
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
}

impl Due {
    /// Whether it is a message, and no ruling of the operator's.
    pub fn is_a_message(&self) -> bool {
        matches!(self.what, What::Message(_))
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

/// WHAT `hearer` IS STILL TO BE TOLD, in the order recorded:
///
/// - each decision the operator recorded that governs its run's spec ([`governs_spec`]), past the point
///   the first session it continues began, since no launch tells of those;
/// - the answer that stands for each question about that spec
///   ([`crate::questions::Asked::standing`]), recorded past the point its own launch was told the
///   questions, so an "I don't know" and an answer already replaced are never told;
/// - each message it hears ([`Hearer::hears`]), whoever sent it and of whichever run, past the point the
///   first session it continues began.
///
/// None when it or a session it continues was told that record. A record is known by its
/// position, so one the operator states again under its id is told again. `events` holds, in log
/// order, every [`TYPE_DECISION_MADE`] since that first session began, and, where one of them is an
/// answer still to be told ([`holds_an_untold_answer`]), every record that concerns a question.
pub fn due(events: &[Event], hearer: &Hearer) -> Vec<Due> {
    let told = told_to(events, hearer.at);
    let mut due = rulings(events, hearer, &told);
    let since = hearer.at.began_at;
    let untold = events.iter().filter(|event| is_untold(event, since, &told));
    due.extend(untold.filter_map(|event| {
        let message = message(event).filter(|message| hearer.hears(message))?;
        Some(Due {
            id: message.id.clone(),
            position: event.position,
            what: What::Message(Box::new(message)),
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
/// recorded; then, a blank line apart, the messages, through [`TELLING_MESSAGES`], each whole
/// ([`messages::whole`]). The messages come last, so that nothing one spells stands ahead of the words that say
/// whose they are. A part with nothing in it is left out.
pub fn words(due: &[Due]) -> String {
    let (mut rulings, mut said) = (String::new(), String::new());
    for due in due {
        match &due.what {
            What::Ruling(row) => rulings += row,
            What::Message(message) => {
                said += &fill(MESSAGE_ROW, &[("message", &messages::whole(message))]);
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

/// `due` as a program reads it: a message as [`messages::view`] shows it, and what the operator recorded by its
/// id with the words that tell it in `ruling`.
pub fn view(due: &Due) -> Value {
    match &due.what {
        What::Ruling(row) => json!({"id": due.id, "ruling": row.trim_start_matches("\n- ")}),
        What::Message(message) => messages::view(message),
    }
}

/// THE ENTRY THAT SAYS A SESSION WAS TOLD: a [`TYPE_DECISION_MADE`] of `spawn`, whose session at work
/// is `at`, under an id no other telling has, its summary naming the session and each of `due` by id
/// and position, which [`TOLD_KEY`] holds for [`due`] to read. It holds none of the words
/// told, so nothing reads it as the ruling or the message it tells of. `None` when nothing is due.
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

    /// A ruling and a message are due past the revision the first session began at and an answer past the one
    /// the session's own launch was told the questions at: none at it, and one just past it.
    #[test]
    fn a_record_is_due_past_the_mark_of_its_kind_and_not_at_it() {
        let ruling = |at| {
            let id = format!("d-{at}");
            recorded(at, json!({"id": id, "governs": ["specs/x.md"]}))
        };
        let answer = |at| recorded(at, answering(&format!("a-{at}"), "q", "wait"));
        let question = recorded(1, asking_about("q", "specs/x.md"));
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
            .map(|due| (&*due.id, due.is_a_message()))
            .collect();
        assert_eq!(
            kinds,
            [(&*one, true), ("d", false), (&two, true), ("a", false)]
        );

        let rows = |of_messages: bool| {
            let its = both.iter().filter(|due| due.is_a_message() == of_messages);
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
