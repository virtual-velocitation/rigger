//! TELLING AN AGENT AT WORK WHAT THE OPERATOR RECORDS (spec 211): an answer to a question about the
//! run's spec and a decision that governs it, recorded after the agent's session began, each given
//! to that session once. This module holds the one fold of what a session is still to be told
//! ([`due`]), the words it is told ([`words`]), the entry on the run's log that says it was told
//! ([`entry`]) and the one test of whether a record is such an entry ([`is_a_telling`]). Where a
//! session began is [`crate::progress::at_work`]'s to say, and the writer that reads the log and
//! appends the entry is the store crate's `run_store::tell`. It is pure and reads no clock.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event, Position, Revision};
use crate::progress::AtWork;
use crate::prompt_surface::{fill, TELLING, TELLING_DECISION};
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

/// A record a session at work is still to be told: its id and position, and the row that tells it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Due {
    pub id: String,
    pub position: Position,
    row: String,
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

/// Whether `events` hold an answer that settles its question, recorded past the launch of `at` and
/// told to no session of it: whether [`due`] reads the questions, which `events` must then hold.
/// It is so too of an answer [`due`] leaves out, a replaced one or one about another spec.
pub fn holds_an_untold_answer(events: &[Event], at: &AtWork) -> bool {
    untold_answer(events, at, &told_to(events, at))
}

/// [`holds_an_untold_answer`], `told` the positions already told.
fn untold_answer(events: &[Event], at: &AtWork, told: &HashSet<Position>) -> bool {
    (events.iter()).any(|event| is_untold(event, at.launched_at, told) && settles(event))
}

/// Whether `event` was recorded past revision `since` and is none of `told`.
fn is_untold(event: &Event, since: Revision, told: &HashSet<Position>) -> bool {
    event.revision > since && !told.contains(&event.position)
}

/// WHAT THE SESSION `at` IS STILL TO BE TOLD of a run started from the spec at `spec`, a path in the
/// project at `root`, in the order recorded:
///
/// - each decision the operator recorded that governs the spec ([`governs_spec`]), past the point
///   the first session it continues began, since no launch tells of those;
/// - the answer that stands for each question about the spec
///   ([`crate::questions::Asked::standing`]), recorded past the point its own launch was told the
///   questions, so an "I don't know" and an answer already replaced are never told.
///
/// Neither when it or a session it continues was told that record. A record is known by its
/// position, so one the operator states again under its id is told again. `events` holds, in log
/// order, every [`TYPE_DECISION_MADE`] since that first session began, and, where one of them is an
/// answer still to be told ([`holds_an_untold_answer`]), every record that concerns a question.
pub fn due(events: &[Event], at: &AtWork, spec: &str, root: &Path) -> Vec<Due> {
    let told = told_to(events, at);
    let ruling = |event: &Event| {
        let operators = event.type_ == TYPE_DECISION_MADE && stamp(event).is_none();
        let governs = operators
            && is_untold(event, at.began_at, &told)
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
                row: fill(TELLING_DECISION, &slots),
                id,
            }
        })
    };
    let mut due: Vec<Due> = events.iter().filter_map(ruling).collect();
    if untold_answer(events, at, &told) {
        let asked = asked(events);
        due.extend(asked.iter().filter_map(|question| {
            let answer = question.standing()?;
            let event = events.iter().find(|e| e.position == answer.position)?;
            let tell = is_untold(event, at.launched_at, &told) && is_about(question, spec, root);
            tell.then(|| Due {
                id: answer.id.clone(),
                position: answer.position,
                row: told_row(question),
            })
        }));
        due.sort_by_key(|due| due.position);
    }
    due
}

/// What an agent at work is told of `due`, through [`TELLING`]: each whole, on a row of its own, in
/// order, an answer as an agent that starts later is given it and a decision as it was recorded.
pub fn words(due: &[Due]) -> String {
    TELLING.to_string() + &due.iter().map(|due| &*due.row).collect::<String>()
}

/// THE ENTRY THAT SAYS A SESSION WAS TOLD: a [`TYPE_DECISION_MADE`] of `spawn`, whose session at work
/// is `at`, under an id no other telling has, its summary naming the session and each of `due` by id
/// and position, which [`TOLD_KEY`] holds for [`due`] to read. It holds none of the operator's
/// words, so nothing reads it as the ruling it tells of. `None` when nothing is due.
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
    use crate::test_support::{answering, asking_about, ev_at};

    /// The session `s`, which continues `prior`, told the questions up to revision 5, the first of
    /// the two begun at revision 2.
    fn at_work() -> AtWork {
        AtWork {
            session: "s".to_string(),
            sessions: vec!["s".to_string(), "prior".to_string()],
            launched_at: 5,
            began_at: 2,
        }
    }

    /// The decision `data` at revision and position `at`.
    fn recorded(at: u64, data: Value) -> Event {
        let mut event = ev_at(at, TYPE_DECISION_MADE, data);
        event.revision = at as i64;
        event
    }

    fn ids(events: &[Event]) -> Vec<String> {
        let due = due(events, &at_work(), "specs/x.md", Path::new("/project"));
        due.into_iter().map(|due| due.id).collect()
    }

    /// A ruling is due past the revision the first session began at and an answer past the one the
    /// session's own launch was told the questions at: none at it, and one just past it.
    #[test]
    fn a_record_is_due_past_the_mark_of_its_kind_and_not_at_it() {
        let ruling = |at| {
            let id = format!("d-{at}");
            recorded(at, json!({"id": id, "governs": ["specs/x.md"]}))
        };
        let answer = |at| recorded(at, answering(&format!("a-{at}"), "q", "wait"));
        let question = recorded(1, asking_about("q", "specs/x.md"));
        // (what is recorded after the question, what is due)
        let rows = [
            (ruling(2), None),
            (ruling(3), Some("d-3")),
            (answer(5), None),
            (answer(6), Some("a-6")),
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
                row: String::new(),
            };
            let of = AtWork {
                session: session.to_string(),
                ..at_work()
            };
            let mut entry = entry(&[told], "u/implementer#0", &of).unwrap();
            entry.position = 7;
            entry.revision = 7;
            entry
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
