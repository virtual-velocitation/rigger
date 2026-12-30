//! MESSAGES BETWEEN ORCHESTRATORS (spec 216): what the orchestrator of one clone says to those of the
//! project's other clones. A message is a [`TYPE_DECISION_MADE`] made at a terminal, in the group
//! [`GROUP`], whose words are its summary and whose [`MESSAGE_KEY`] holds the clones that had recorded
//! when it was sent. This module holds the event that sends one ([`sent`]), its reading back
//! ([`message`]), the one rule of which clones it is given to ([`Message::is_for`]), the words it is
//! told in ([`line`], [`words`], [`view`]) and the emit guard's refusal of one ([`refuse_emit`]). Whom
//! a message is for is its words' alone, which nothing here reads. It is pure and reads no clock: the
//! store crate's `message_store` appends a message and keeps what each clone was given.

use std::collections::BTreeSet;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::{utc, Event, Revision, META_GROUP};
use crate::prompt_surface::{
    debug_escaped, fill, MESSAGES, MESSAGE_LINE, MESSAGE_REFUSED_EMIT, MESSAGE_ROW,
};
use crate::questions::stamp;
use crate::reply::one_line;
use crate::run::graph_node_id;
use crate::run::stamp::{clone_of, META_ORCHESTRATOR};

/// The group every message is recorded in, so the store finds the new ones without reading the log.
pub const GROUP: &str = "messages";

/// The key a [`TYPE_DECISION_MADE`] carries whom a message was sent to under.
const MESSAGE_KEY: &str = "message";

/// A clone, by its path and its host.
pub type CloneId = (String, String);

/// The clone `record` names, owned ([`clone_of`]).
pub fn clone_id_of(record: &Event) -> Option<CloneId> {
    clone_of(record).map(|(path, host)| (path.to_string(), host.to_string()))
}

/// What [`MESSAGE_KEY`] holds: every clone that had recorded when the message was sent.
#[derive(Serialize, Deserialize)]
struct Sent {
    recorded: BTreeSet<CloneId>,
}

/// One message as the log holds it: its words, who sent it from which clone and when, and the clones
/// that had recorded by then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub orchestrator: String,
    pub clone: CloneId,
    pub at: SystemTime,
    pub recorded: BTreeSet<CloneId>,
    pub revision: Revision,
}

impl Message {
    /// WHICH CLONES A MESSAGE IS GIVEN TO, decided here alone: each that had recorded on the project
    /// when it was sent, but its sender's.
    pub fn is_for(&self, clone: &CloneId) -> bool {
        self.recorded.contains(clone) && self.clone != *clone
    }
}

/// The event that sends `text`, whole, to the clones `recorded`, and the id of its own it is under.
pub fn sent(text: &str, recorded: &BTreeSet<CloneId>) -> (String, Event) {
    let mut event = Event::new(TYPE_DECISION_MADE, Vec::new()).with_meta(META_GROUP, GROUP);
    let id = format!("message-{}", event.id);
    let to = Sent {
        recorded: recorded.clone(),
    };
    let data = json!({
        "id": id,
        "summary": text,
        MESSAGE_KEY: to,
    });
    event.data = data.to_string().into_bytes();
    (id, event)
}

/// The message `event` is, `None` for any other record. A spawn's record is none: only an
/// orchestrator sends one.
pub fn message(event: &Event) -> Option<Message> {
    if event.type_ != TYPE_DECISION_MADE || stamp(event).is_some() {
        return None;
    }
    let mut data: Value = event.decode()?;
    let sent: Sent = serde_json::from_value(data.get_mut(MESSAGE_KEY)?.take()).ok()?;
    Some(Message {
        id: graph_node_id(event)?,
        text: data.get("summary")?.as_str()?.to_string(),
        orchestrator: event.meta.get(META_ORCHESTRATOR)?.clone(),
        clone: clone_id_of(event)?,
        at: event.recorded_at,
        recorded: sent.recorded,
        revision: event.revision,
    })
}

/// `message` on one line: its id, who sent it from which clone and when, and its words as [`one_line`]
/// clips them.
pub fn line(message: &Message) -> String {
    let (clone, host) = &message.clone;
    let slots = [
        ("id", &*message.id),
        ("orchestrator", &message.orchestrator),
        ("clone", clone),
        ("host", host),
        ("at", &utc(message.at)),
        ("text", &one_line(&message.text)),
    ];
    fill(MESSAGE_LINE, &slots)
}

/// What a session is told of `messages`: [`MESSAGES`], then each on a row of its own ([`line`]).
pub fn words(messages: &[Message]) -> String {
    let row = |message| fill(MESSAGE_ROW, &[("message", &line(message))]);
    MESSAGES.to_string() + &messages.iter().map(row).collect::<String>()
}

/// `message` as a program reads it, its words whole.
pub fn view(message: &Message) -> Value {
    let (clone, host) = &message.clone;
    json!({
        "id": message.id,
        "orchestrator": message.orchestrator,
        "clone": clone,
        "host": host,
        "at": utc(message.at),
        "text": message.text,
    })
}

/// Refuse an emitted decision that carries [`MESSAGE_KEY`], whoever emits it: `rigger say` is the one
/// way to send a message, so no agent sends one and none names its own recipients.
pub fn refuse_emit(event: &Event) -> Result<(), String> {
    let carries = |data: Value| data.get(MESSAGE_KEY).is_some();
    if event.type_ != TYPE_DECISION_MADE || !event.decode().is_some_and(carries) {
        return Ok(());
    }
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    Err(fill(MESSAGE_REFUSED_EMIT, &[("id", &id)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run::stamp::Stamp;
    use crate::spawn::META_SPAWN;

    fn clone(name: &str) -> CloneId {
        (format!("/work/{name}"), "host".to_string())
    }

    /// `text` as the clone `/work/a`'s orchestrator `engine` sent it to `a` and `b`.
    fn said(text: &str) -> Event {
        let recorded = ["a", "b"].map(clone).into();
        let engine = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
        let mut event = engine.mark(sent(text, &recorded).1);
        event.recorded_at = SystemTime::UNIX_EPOCH;
        event
    }

    /// THE RECIPIENTS: every clone that had recorded, by its path and its host, but the sender's; and
    /// none that had not, whatever the words say.
    #[test]
    fn a_message_is_for_each_clone_that_had_recorded_but_its_senders() {
        let message = message(&said("c: this is for you")).unwrap();
        let elsewhere = ("/work/b".to_string(), "other".to_string());
        for (to, is) in [
            (clone("a"), false),
            (clone("b"), true),
            (clone("c"), false),
            (elsewhere, false),
        ] {
            assert_eq!(message.is_for(&to), is, "{to:?}");
        }
    }

    /// A message reads back as it was sent; the same record of a spawn, of another type, naming no
    /// clone or orchestrator, or carrying no list of clones is none.
    #[test]
    fn only_an_orchestrators_record_of_a_message_is_one() {
        let event = said("one\ntwo");
        let id = format!("message-{}", event.id);
        let read = Message {
            id: id.clone(),
            text: "one\ntwo".to_string(),
            orchestrator: "engine".to_string(),
            clone: clone("a"),
            at: SystemTime::UNIX_EPOCH,
            recorded: ["a", "b"].map(clone).into(),
            revision: event.revision,
        };
        assert_eq!(message(&event), Some(read));
        let but = |change: &dyn Fn(&mut Event)| {
            let mut other = event.clone();
            change(&mut other);
            message(&other)
        };
        let agents = |e: &mut Event| {
            e.meta.insert(META_SPAWN.into(), "u/worker#0".into());
        };
        let unnamed = |e: &mut Event| {
            e.meta.remove(META_ORCHESTRATOR);
        };
        let unstamped = |e: &mut Event| {
            e.meta.remove(crate::run::stamp::META_CLONE);
        };
        let decision = |e: &mut Event| e.data = br#"{"id":"d","summary":"s"}"#.to_vec();
        let untyped = |e: &mut Event| e.type_ = "LessonLearned".to_string();
        let changes: [&dyn Fn(&mut Event); 5] =
            [&agents, &unnamed, &unstamped, &decision, &untyped];
        for (at, change) in changes.into_iter().enumerate() {
            assert_eq!(but(change), None, "change {at}");
        }
    }

    /// Every decision emitted with the key is refused, whatever the key holds, and no other record.
    #[test]
    fn no_emit_carries_a_message() {
        let emitted = |type_: &str, data: &str| {
            refuse_emit(&Event::new(type_, data.as_bytes().to_vec())).err()
        };
        let refused = |id: &str| {
            Some(format!(
                "refusing to emit DecisionMade \"{id}\": it carries `message`, and a message to the \
                 other orchestrators is sent by `rigger say` alone, run at an orchestrator's terminal"
            ))
        };
        for (type_, data, why) in [
            (TYPE_DECISION_MADE, r#"{"id":"d","summary":"s"}"#, None),
            (
                TYPE_DECISION_MADE,
                r#"{"id":"a\"b","message":null}"#,
                refused("a\\\"b"),
            ),
            (TYPE_DECISION_MADE, r#"{"message":{}}"#, refused("")),
            ("LessonLearned", r#"{"id":"l","message":{}}"#, None),
        ] {
            assert_eq!(emitted(type_, data), why, "{type_} {data}");
        }
    }

    /// The words run to 480 bytes on the line and no further, a longer message cut to that with `...`;
    /// what a program reads holds them whole.
    #[test]
    fn a_message_is_one_line_clipped_and_whole_in_its_view() {
        for (text, told) in [
            ("a\n  b\tc ".to_string(), "a b c".to_string()),
            ("x".repeat(480), "x".repeat(480)),
            ("x".repeat(481), "x".repeat(477) + "..."),
        ] {
            let message = message(&said(&text)).unwrap();
            let id = &message.id;
            let sent = "from engine (/work/a on host), 1970-01-01T00:00:00Z";
            assert_eq!(line(&message), format!("message {id} | {sent} | {told}"));
            let whole = json!({
                "id": id, "orchestrator": "engine", "clone": "/work/a", "host": "host",
                "at": "1970-01-01T00:00:00Z", "text": text,
            });
            assert_eq!(view(&message), whole);
        }
    }
}
