//! MESSAGES BETWEEN ORCHESTRATORS (spec 216): what the orchestrator of one clone says to those of the
//! project's other clones. A message is a [`TYPE_DECISION_MADE`] made at a terminal, in the group
//! [`GROUP`], whose words are its summary and whose [`MESSAGE_KEY`] holds the clones that had recorded
//! when it was sent and, for one with labels (spec 223), what it is about and the clones that listened
//! to that then. An ask (spec 222) is a message that also carries `owed`, so it is an obligation
//! ([`crate::obligations`]) until a decision supersedes it, and an answer one that supersedes its ask
//! ([`Act`]). That two runs meet in a file is a message too, one no orchestrator sends: rigger itself does
//! ([`Saying::of`]). The summary opens with the ask an answer names and with the labels, so whatever
//! shows a decision by its summary shows them. This module holds who has recorded, by name ([`note`]), the
//! event that sends a message ([`sent`]), its reading back ([`message`]), the one rule of which clones it
//! is given to ([`Message::is_for`]), the words it is told in ([`line`], [`words`], [`view`]) and the emit
//! guard's refusal of one, and of a choice to listen ([`refuse_emit`]). Nothing here reads whom its words
//! name. It is pure and reads no clock: the store crate's `message_store` appends a message and keeps
//! what each clone was given.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::{superseded, LIST_SEP, TYPE_DECISION_MADE};
use crate::eventstore::{utc, Event, Revision, META_GROUP};
use crate::labels::{Kind, Label, Listens};
use crate::listening::{Asked, LISTENING_KEY};
use crate::obligations::{is_obligation, Owed};
use crate::prompt_surface::{
    debug_escaped, fill, ASK_CLOSES, ASK_OWNER, ASK_REASON, LISTENING_REFUSED_EMIT, MESSAGES,
    MESSAGE_ABOUT, MESSAGE_ANSWERS, MESSAGE_ASKS, MESSAGE_FROM_RIGGER, MESSAGE_LINE, MESSAGE_MEETS,
    MESSAGE_REFUSED_EMIT, MESSAGE_ROW,
};
use crate::questions::{made_at_a_terminal, payload, stamped_by};
use crate::reply::one_line;
use crate::run::live::{Meeting, Piece};
use crate::run::read::CARRY_OVER_TYPES;
use crate::run::stamp::{
    clone_of, made_by_rigger, orchestrator_of, owned, riggers_own, CloneId, Stamp,
    META_ORCHESTRATOR,
};
use crate::run::{graph_node_id, TYPE_RUN_STARTED};

/// The group every message is recorded in, so the store finds the new ones without reading the log.
pub const GROUP: &str = "messages";

/// The key a [`TYPE_DECISION_MADE`] carries whom a message was sent to under.
const MESSAGE_KEY: &str = "message";

/// The clones that have recorded, each beside the name its orchestrator carries.
pub type Named = BTreeMap<CloneId, String>;

/// Read into `named` what `record` says of who has recorded: its clone, and the name of that clone's
/// orchestrator where the orchestrator itself made it, starting a run or recording a decision, a lesson
/// or a finding. A run's driver and its agents keep the name the run was started under, so what they
/// record names only a clone that nothing else does.
pub fn note(named: &mut Named, record: &Event) {
    let Some(clone) = clone_of(record).map(owned) else {
        return;
    };
    let name = orchestrator_of(record);
    let type_ = record.type_.as_str();
    let is_its_own = || stamped_by(record).is_none() && riggers_own(record).is_none();
    if type_ == TYPE_RUN_STARTED || (CARRY_OVER_TYPES.contains(&type_) && is_its_own()) {
        named.insert(clone, name);
    } else {
        named.entry(clone).or_insert(name);
    }
}

/// What a message does beside telling its words (spec 222).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Act {
    #[default]
    Tells,
    /// It asks, and is owed an answer until one is given or it is withdrawn.
    Asks,
    /// It answers the ask of this id, and so closes it: from the asker's own clone it withdraws it.
    Answers(String),
    /// It says that these two pieces meet, which rigger itself says ([`Saying::of`]).
    Meets([Piece; 2]),
}

impl Act {
    /// The act of a message sent to ask, where `ask`, or to answer the ask `answers` names; refused for
    /// both.
    pub fn of(ask: bool, answers: Option<String>) -> Result<Self, String> {
        match (ask, answers) {
            (true, Some(_)) => Err("a message asks or it answers, not both".to_string()),
            (true, None) => Ok(Act::Asks),
            (false, Some(ask)) => Ok(Act::Answers(ask)),
            (false, None) => Ok(Act::Tells),
        }
    }

    /// The id of the ask it answers.
    pub fn answers(&self) -> Option<&str> {
        match self {
            Act::Answers(ask) => Some(ask),
            Act::Tells | Act::Asks | Act::Meets(_) => None,
        }
    }

    /// The two pieces it says meet.
    pub fn meets(&self) -> Option<&[Piece; 2]> {
        match self {
            Act::Meets(pieces) => Some(pieces),
            Act::Tells | Act::Asks | Act::Answers(_) => None,
        }
    }

    /// Whether rigger itself says it, and no orchestrator.
    fn is_riggers(&self) -> bool {
        self.meets().is_some()
    }
}

/// What an orchestrator, or rigger itself, says: its words, what they are about and what they do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saying {
    pub text: String,
    pub about: BTreeSet<Label>,
    pub act: Act,
}

impl Saying {
    /// WHAT RIGGER ITSELF SAYS OF `meeting` (spec 222): the two pieces, their runs, the orchestrators and
    /// the files the pieces share, about both runs and each of those files.
    pub fn of(meeting: Meeting) -> Self {
        let Meeting { pieces, files } = meeting;
        let [one, other] = &pieces;
        let runs = pieces.each_ref().map(|piece| (Kind::Run, &piece.run));
        let about = files.iter().map(|file| (Kind::File, file)).chain(runs);
        let slots = [
            ("piece", &*one.unit),
            ("run", &one.run),
            ("orchestrator", &one.orchestrator),
            ("other_piece", &other.unit),
            ("other_run", &other.run),
            ("other_orchestrator", &other.orchestrator),
            (
                "files",
                &files.iter().cloned().collect::<Vec<_>>().join(LIST_SEP),
            ),
        ];
        Saying {
            text: fill(MESSAGE_MEETS, &slots),
            about: about.map(|(kind, of)| Label::new(kind, of)).collect(),
            act: Act::Meets(pieces),
        }
    }
}

/// What [`MESSAGE_KEY`] holds: every clone that had recorded when the message was sent; the same clones
/// each with its name ([`Named`]), none on one from before labels; what one with labels adds; and the two
/// pieces one of rigger's own says meet, by which a pair is known as told. `recorded` is written still
/// because a rigger from before labels reads whom a message is for from it alone.
#[derive(Serialize, Deserialize)]
struct Sent {
    recorded: BTreeSet<CloneId>,
    named: Option<Vec<(CloneId, String)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    labelled: Option<Labelled>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meets: Option<[Piece; 2]>,
}

/// What a message with labels adds: the labels, the clones that listened to one of them when it was sent,
/// with the asker's for an answer, and its words, which its summary holds after the labels.
#[derive(Serialize, Deserialize)]
struct Labelled {
    about: BTreeSet<Label>,
    to: BTreeSet<CloneId>,
    text: String,
}

/// One message as the log holds it: its words, its labels, what it does, who sent it, an orchestrator or
/// rigger itself ([`MESSAGE_FROM_RIGGER`]), from which clone and when, and the clones it was sent to, its
/// sender's among them where that is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub about: BTreeSet<Label>,
    pub act: Act,
    pub orchestrator: String,
    pub clone: CloneId,
    pub at: SystemTime,
    pub to: BTreeSet<CloneId>,
    /// Who had recorded by then, `None` on a message from before labels.
    pub named: Option<Named>,
    pub revision: Revision,
}

impl Message {
    /// WHICH CLONES A MESSAGE IS GIVEN TO, decided here alone: each it was sent to ([`sent`]), but its
    /// sender's. One rigger itself sends is for the clone whose driver sent it too.
    pub fn is_for(&self, clone: &CloneId) -> bool {
        self.to.contains(clone) && (self.clone != *clone || self.act.is_riggers())
    }
}

/// The event by which the orchestrator of the clone `by` names, or rigger itself where two pieces meet, says
/// `saying`, its text whole, and the id of its own it is under. It goes to each clone that listens to one of
/// its labels ([`Listens::covering`]), by `listening`, what each listens to, and to `asker`, the clone whose
/// ask it answers; with no label, to every clone `named`, which a clone that asked is one of. An ask is owed
/// by the others, says who asked and how it is answered; an answer supersedes its ask; and what rigger says
/// is marked its own.
pub fn sent(
    saying: &Saying,
    by: &Stamp,
    asker: Option<&CloneId>,
    named: &Named,
    listening: &BTreeMap<CloneId, Listens>,
) -> (String, Event) {
    let Saying { text, about, act } = saying;
    let mut event = Event::new(TYPE_DECISION_MADE, Vec::new()).with_meta(META_GROUP, GROUP);
    let id = format!("message-{}", event.id);
    let hears = |listens: &Listens| {
        let mut about = about.iter();
        about.any(|label| listens.covering(label).next().is_some())
    };
    let hearing = listening.iter().filter(|(_, listens)| hears(listens));
    let labelled = (!about.is_empty()).then(|| Labelled {
        about: about.clone(),
        to: (hearing.map(|(clone, _)| clone).chain(asker))
            .cloned()
            .collect(),
        text: text.clone(),
    });
    let sent = Sent {
        recorded: named.keys().cloned().collect(),
        named: Some(named.clone().into_iter().collect()),
        labelled,
        meets: act.meets().cloned(),
    };
    let mut data = json!({
        "id": id,
        "summary": opening(act, about) + text,
        MESSAGE_KEY: sent,
    });
    match act {
        Act::Tells => {}
        Act::Asks => data["owed"] = json!(owed(&id, by)),
        Act::Answers(ask) => data["supersedes"] = json!(ask),
        Act::Meets(_) => event = made_by_rigger(event),
    }
    event.data = data.to_string().into_bytes();
    (id, event)
}

/// What the ask `id` of the orchestrator `by` names owes.
fn owed(id: &str, by: &Stamp) -> Owed {
    let (clone, host) = by.clone_id();
    let asker = [
        ("orchestrator", by.orchestrator()),
        ("clone", clone),
        ("host", host),
    ];
    Owed {
        owner: ASK_OWNER.to_string(),
        reason: fill(ASK_REASON, &asker),
        closes: closes(id),
    }
}

/// The command that closes the ask `id`.
fn closes(id: &str) -> String {
    fill(ASK_CLOSES, &[("id", id)])
}

/// The message `event` is, `None` for any other record. A spawn's record is none: only an
/// orchestrator or rigger itself sends one.
pub fn message(event: &Event) -> Option<Message> {
    let mut data = made_at_a_terminal(event)?;
    let sent: Sent = serde_json::from_value(data.get_mut(MESSAGE_KEY)?.take()).ok()?;
    let supersedes = data.get("supersedes").and_then(Value::as_str);
    let act = match (sent.meets, supersedes.and_then(superseded)) {
        (Some(pieces), _) => Act::Meets(pieces),
        (None, Some(ask)) => Act::Answers(ask.to_string()),
        (None, None) if is_obligation(event) => Act::Asks,
        (None, None) => Act::Tells,
    };
    let Labelled { about, to, text } = match sent.labelled {
        Some(labelled) => labelled,
        None => {
            let about = BTreeSet::new();
            let summary = data.get("summary")?.as_str()?;
            let text = summary.strip_prefix(&opening(&act, &about));
            Labelled {
                text: text.unwrap_or(summary).to_string(),
                about,
                to: sent.recorded,
            }
        }
    };
    Some(Message {
        id: graph_node_id(event)?,
        text,
        about,
        orchestrator: match act.is_riggers() {
            true => MESSAGE_FROM_RIGGER.to_string(),
            false => event.meta.get(META_ORCHESTRATOR)?.clone(),
        },
        act,
        clone: owned(clone_of(event)?),
        at: event.recorded_at,
        to,
        named: sent.named.map(|named| named.into_iter().collect()),
        revision: event.revision,
    })
}

/// What stands ahead of the words of a message that does `act` about `about`, wherever it is shown: the ask
/// it answers ([`MESSAGE_ANSWERS`]), then its labels ([`MESSAGE_ABOUT`]), nothing for neither.
fn opening(act: &Act, about: &BTreeSet<Label>) -> String {
    let answers = |ask| fill(MESSAGE_ANSWERS, &[("ask", ask)]);
    let answers = act.answers().map(answers).unwrap_or_default();
    if about.is_empty() {
        return answers;
    }
    let labels: Vec<String> = about.iter().map(Label::to_string).collect();
    answers + &fill(MESSAGE_ABOUT, &[("labels", &labels.join(LIST_SEP))])
}

/// `message` on one line: its id, who sent it from which clone and when, how it is answered where it asks
/// ([`MESSAGE_ASKS`]) or what it answers, its labels, and its words as [`one_line`] clips them.
pub fn line(message: &Message) -> String {
    let (clone, host) = &message.clone;
    let asks = match message.act {
        Act::Asks => fill(MESSAGE_ASKS, &[("closes", &closes(&message.id))]),
        Act::Tells | Act::Answers(_) | Act::Meets(_) => String::new(),
    };
    let slots = [
        ("id", &*message.id),
        ("orchestrator", &message.orchestrator),
        ("clone", clone),
        ("host", host),
        ("at", &utc(message.at)),
        (
            "text",
            &(asks + &opening(&message.act, &message.about) + &one_line(&message.text)),
        ),
    ];
    fill(MESSAGE_LINE, &slots)
}

/// What a session is told of `messages`: [`MESSAGES`], then each on a row of its own ([`line`]).
pub fn words(messages: &[Message]) -> String {
    let row = |message| fill(MESSAGE_ROW, &[("message", &line(message))]);
    MESSAGES.to_string() + &messages.iter().map(row).collect::<String>()
}

/// `message` as a program reads it, its words whole: whether it asks, and the id of the ask it answers,
/// null for none.
pub fn view(message: &Message) -> Value {
    let (clone, host) = &message.clone;
    json!({
        "id": message.id,
        "orchestrator": message.orchestrator,
        "clone": clone,
        "host": host,
        "at": utc(message.at),
        "about": message.about,
        "asks": message.act == Act::Asks,
        "answers": message.act.answers(),
        "text": message.text,
    })
}

/// What a session at this clone's terminal does by the tools of `rigger mcp` (spec 223), each act the one
/// its command does, refused as that is.
pub trait Talk {
    /// Say `saying`, as `rigger say --json` answers it.
    fn say(&self, saying: &Saying) -> Result<Value, String>;
    /// Do what `asked` asks, as `rigger listen --json` answers it.
    fn listen(&self, asked: Asked) -> Result<Value, String>;
    /// The [`words`] of the messages this clone was not given yet, given from now on; empty for none.
    fn untold(&self) -> Result<String, String>;
}

/// Refuse an emitted decision that carries [`MESSAGE_KEY`] or [`LISTENING_KEY`], whoever emits it:
/// `rigger say` is the one way to send a message, so no agent sends one and none names its own
/// recipients, and `rigger listen` the one way a clone chooses what it listens to.
pub fn refuse_emit(event: &Event) -> Result<(), String> {
    let data = payload(event).unwrap_or_default();
    let refusal = if data.get(MESSAGE_KEY).is_some() {
        MESSAGE_REFUSED_EMIT
    } else if data.get(LISTENING_KEY).is_some() {
        LISTENING_REFUSED_EMIT
    } else {
        return Ok(());
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    Err(fill(refusal, &[("id", &id)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::obligations::{open, Obligation};
    use crate::spawn::META_SPAWN;
    use std::time::Duration;

    fn clone(name: &str) -> CloneId {
        (format!("/work/{name}"), "host".to_string())
    }

    fn labels(written: &[&str]) -> BTreeSet<Label> {
        written.iter().map(|text| text.parse().unwrap()).collect()
    }

    /// The clones `a` and `b`, as they had recorded when [`said`] sends.
    fn a_and_b() -> Named {
        ["a", "b"]
            .map(|name| (clone(name), format!("{name}'s")))
            .into()
    }

    /// `text` as the clone `/work/a`'s orchestrator `engine` sent it once `a` and `b` had recorded.
    fn said(text: &str) -> Event {
        said_about(&[], text)
    }

    /// [`said`], about `about`, where `a` and `b` each listen to `tag:both` and to a tag of their name.
    fn said_about(about: &[&str], text: &str) -> Event {
        said_to(Act::Tells, None, about, text)
    }

    /// [`said_about`], doing `act`, which the clone `asker` asked for.
    fn said_to(act: Act, asker: Option<&str>, about: &[&str], text: &str) -> Event {
        let listens = |name: &str| {
            let listens = Listens {
                chosen: labels(&[&format!("tag:{name}")]),
                given: labels(&["tag:both"]),
            };
            (clone(name), listens)
        };
        let listening = ["a", "b"].map(listens).into();
        let engine = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
        let (text, about) = (text.to_string(), labels(about));
        let saying = Saying { text, about, act };
        let asker = asker.map(clone);
        let sent = sent(&saying, &engine, asker.as_ref(), &a_and_b(), &listening);
        let mut event = engine.mark(sent.1);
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

    /// THE RECIPIENTS OF ONE WITH LABELS (spec 223): the clones that listen to one of them, whichever and
    /// however many meet, but the sender's; and none where nobody listens to any.
    #[test]
    fn a_message_with_labels_is_for_each_clone_that_listens_to_one_but_its_senders() {
        for (about, sent_to, is_for_b) in [
            (&["tag:b"][..], &["b"][..], true),
            (&["tag:nobodys", "tag:b", "tag:both"], &["a", "b"], true),
            (&["tag:a"], &["a"], false),
            (&["tag:nobodys", "topic:b"], &[], false),
        ] {
            let message = message(&said_about(about, "hi")).unwrap();
            let to: BTreeSet<_> = sent_to.iter().map(|name| clone(name)).collect();
            assert_eq!(message.to, to, "{about:?}");
            let given = ["a", "b", "c"].map(|name| message.is_for(&clone(name)));
            assert_eq!(given, [false, is_for_b, false], "{about:?}");
        }
    }

    /// AN ANSWER REACHES THE ASKER (spec 222): with labels it goes to the clone that asked as well as to
    /// those that listen to one, once where that is one of them; with none, to all, as any message does.
    #[test]
    fn an_answer_is_for_the_clone_that_asked_whatever_its_labels() {
        for (about, sent_to) in [
            (&["tag:nobodys"][..], &["c"][..]),
            (&["tag:b"], &["b", "c"]),
            (&["tag:both"], &["a", "b", "c"]),
            (&[], &["a", "b"]),
        ] {
            let answers = Act::Answers("message-1".to_string());
            let answer = message(&said_to(answers, Some("c"), about, "yes")).unwrap();
            let to: BTreeSet<_> = sent_to.iter().map(|name| clone(name)).collect();
            assert_eq!(answer.to, to, "{about:?}");
        }
    }

    /// WHAT RIGGER ITSELF SAYS WHERE TWO PIECES MEET (spec 222): it reads back whole, about both runs and
    /// each file, for each clone that listens to one of them, that of the driver that sent it too; it is from
    /// rigger itself, whatever name that driver records under, is marked rigger's own and is owed by nobody.
    #[test]
    fn a_notice_that_two_pieces_meet_is_riggers_own_and_for_the_clone_that_sent_it_too() {
        let piece = |run: &str, unit: &str, orchestrator: &str| Piece {
            run: run.to_string(),
            unit: unit.to_string(),
            orchestrator: orchestrator.to_string(),
        };
        let pieces = [piece("r-1", "u1", "engine"), piece("r-2", "u7", "rigger")];
        let files = ["b.rs", "a.rs"].map(String::from).into();
        let pieces_meet = pieces.clone();
        let saying = Saying::of(Meeting { pieces, files });
        let listens = |(name, label): (&str, &str)| {
            let given = labels(&[label]);
            (
                clone(name),
                Listens {
                    given,
                    ..Listens::default()
                },
            )
        };
        let listening = [
            ("a", "run:r-1"),
            ("b", "run:r-2"),
            ("c", "file:a.rs"),
            ("d", "run:r-3"),
        ];
        let listening = listening.map(listens).into();
        let driver = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
        let (_, event) = sent(&saying, &driver, None, &a_and_b(), &listening);
        let mut event = driver.mark(event);
        event.recorded_at = SystemTime::UNIX_EPOCH;

        let about = ["file:a.rs", "file:b.rs", "run:r-1", "run:r-2"];
        let text =
            "two live runs meet: the criteria of piece u1 of run r-1 (engine) and of piece u7 of \
                    run r-2 (rigger) both name a.rs, b.rs";
        let id = format!("message-{}", event.id);
        let read = Message {
            id: id.clone(),
            text: text.to_string(),
            about: labels(&about),
            act: Act::Meets(pieces_meet),
            orchestrator: "rigger itself".to_string(),
            clone: clone("a"),
            at: SystemTime::UNIX_EPOCH,
            to: ["a", "b", "c"].map(clone).into(),
            named: Some(a_and_b()),
            revision: event.revision,
        };
        let notice = message(&event).unwrap();
        assert_eq!(notice, read);
        let given = ["a", "b", "c", "d"].map(|name| notice.is_for(&clone(name)));
        assert_eq!(given, [true, true, true, false]);
        assert_eq!(riggers_own(&event), Some("rigger"));
        assert_eq!(riggers_own(&said("hi")), None, "an orchestrator's");
        assert_eq!(open(&[event], SystemTime::UNIX_EPOCH), []);
        assert_eq!(
            line(&notice),
            format!(
                "message {id} | from rigger itself (/work/a on host), 1970-01-01T00:00:00Z | about \
                 file:a.rs, file:b.rs, run:r-1, run:r-2 | {text}"
            )
        );
        let whole = json!({
            "id": id, "orchestrator": "rigger itself", "clone": "/work/a", "host": "host",
            "at": "1970-01-01T00:00:00Z", "about": about, "asks": false, "answers": null, "text": text,
        });
        assert_eq!(view(&notice), whole);
    }

    /// A message asks, answers or does neither, and not both.
    #[test]
    fn an_act_is_an_ask_or_an_answer_and_not_both() {
        let id = || Some("m".to_string());
        let both = Err("a message asks or it answers, not both".to_string());
        for (ask, answers, act) in [
            (false, None, Ok(Act::Tells)),
            (true, None, Ok(Act::Asks)),
            (false, id(), Ok(Act::Answers("m".to_string()))),
            (true, id(), both),
        ] {
            assert_eq!(Act::of(ask, answers.clone()), act, "{ask} {answers:?}");
        }
    }

    /// AN ASK IS OWED UNTIL ITS ANSWER (spec 222): one with labels or none is an open obligation of the
    /// other orchestrators that says who asked, its words and what closes it, and reads back as an ask
    /// whose line says how it is answered; its answer leaves nothing open and reads back as an answer to it,
    /// its words without the mark its summary opens with; and a message that does neither opens nothing.
    #[test]
    fn an_ask_is_open_until_its_answer_and_each_reads_back_as_it_was_sent() {
        for (about, opens) in [(&[][..], ""), (&["tag:b"], "about tag:b | ")] {
            let ask = said_to(Act::Asks, None, about, "may I?");
            let read = message(&ask).unwrap();
            let id = &read.id;
            let closes = format!("rigger say --answers {id} \"<text>\"");
            let owed = Obligation {
                id: id.clone(),
                summary: format!("{opens}may I?"),
                owed: Owed {
                    owner: "the other orchestrators".to_string(),
                    reason: "asked by engine (/work/a on host)".to_string(),
                    closes: closes.clone(),
                },
                age: Duration::ZERO,
            };
            let now = SystemTime::UNIX_EPOCH;
            assert_eq!(open(std::slice::from_ref(&ask), now), [owed]);
            let sent = "from engine (/work/a on host), 1970-01-01T00:00:00Z";
            let told = |message: &Message| {
                let view = view(message);
                let marks = (view["asks"].clone(), view["answers"].clone());
                (message.text.clone(), marks, line(message))
            };
            let asks =
                format!("message {id} | {sent} | asks, answer with `{closes}` | {opens}may I?");
            let marks = (json!(true), json!(null));
            assert_eq!(told(&read), ("may I?".to_string(), marks, asks));

            let answer = said_to(Act::Answers(id.clone()), Some("a"), about, "yes");
            let read = message(&answer).unwrap();
            let summary = answer.decode::<Value>().unwrap()["summary"].take();
            assert_eq!(summary, format!("answers {id} | {opens}yes"));
            let answers = format!("message {} | {sent} | answers {id} | {opens}yes", read.id);
            let marks = (json!(false), json!(id));
            assert_eq!(told(&read), ("yes".to_string(), marks, answers));
            assert_eq!(open(&[ask, answer], now), []);
            assert_eq!(open(&[said_about(about, "may I?")], now), []);
        }
    }

    /// WHOSE NAME IT IS (spec 223): a clone goes by the name on the newest run start or record its
    /// orchestrator made, whatever name the run's driver and agents record under since; one no such
    /// record names goes by the first there is; and a record of no clone names nobody.
    #[test]
    fn a_clone_goes_by_the_name_its_orchestrator_last_gave() {
        let record = |type_: &str, name: &str, meta: &[(&str, &str)]| {
            let event = meta
                .iter()
                .fold(Event::new(type_, b"{}".to_vec()), |event, (key, value)| {
                    event.with_meta(*key, *value)
                });
            Stamp::of_clone("/work/a", "host", Some(name.to_string())).mark(event)
        };
        let by_an_agent = [(META_SPAWN, "u/worker#0")];
        let by_rigger = [(crate::run::stamp::META_RIGGERS_OWN, "true")];
        let started = || record("RunStarted", "first", &[]);
        for (case, records, name) in [
            ("a run's start", vec![started()], Some("first")),
            (
                "a decision since",
                vec![started(), record("DecisionMade", "new", &[])],
                Some("new"),
            ),
            (
                "a run started since",
                vec![record("LessonLearned", "new", &[]), started()],
                Some("first"),
            ),
            (
                "what its driver, an agent and rigger record since",
                vec![
                    record("ReviewFinding", "new", &[]),
                    record("UnitStarted", "first", &[]),
                    record("DecisionMade", "first", &by_an_agent),
                    record("DecisionMade", "first", &by_rigger),
                ],
                Some("new"),
            ),
            (
                "what no orchestrator made",
                vec![
                    record("UnitStarted", "first", &[]),
                    record("UnitStarted", "later", &[]),
                ],
                Some("first"),
            ),
            (
                "one of no clone",
                vec![Event::new("DecisionMade", b"{}".to_vec())],
                None,
            ),
        ] {
            let mut named = Named::new();
            for record in &records {
                note(&mut named, record);
            }
            let expected = name.map(|name| (clone("a"), name.to_string()));
            assert_eq!(named, Named::from_iter(expected), "{case}");
        }
    }

    /// A message from before labels, whose key holds the clones that had recorded alone, is for them and
    /// is about nothing.
    #[test]
    fn a_message_from_before_labels_reads_as_it_did() {
        let mut event = said("hi");
        let before = json!({"id": "m", "summary": "hi", "message": {"recorded": [clone("b")]}});
        event.data = before.to_string().into_bytes();
        let message = message(&event).unwrap();
        let read = (&*message.text, message.about, message.to, message.named);
        assert_eq!(read, ("hi", labels(&[]), [clone("b")].into(), None));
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
            about: BTreeSet::new(),
            act: Act::Tells,
            orchestrator: "engine".to_string(),
            clone: clone("a"),
            at: SystemTime::UNIX_EPOCH,
            to: ["a", "b"].map(clone).into(),
            named: Some(a_and_b()),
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

    /// Every decision emitted with the key of a message or of a choice to listen is refused, whatever the
    /// key holds, and no other record.
    #[test]
    fn no_emit_carries_a_message_or_a_choice_to_listen() {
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
            (
                TYPE_DECISION_MADE,
                r#"{"id":"d","listening":null}"#,
                Some(
                    "refusing to emit DecisionMade \"d\": it carries `listening`, and what a clone \
                     listens to is chosen by `rigger listen` alone, run at an orchestrator's terminal"
                        .to_string(),
                ),
            ),
            ("LessonLearned", r#"{"id":"l","message":{}}"#, None),
        ] {
            assert_eq!(emitted(type_, data), why, "{type_} {data}");
        }
    }

    /// The words run to 480 bytes on the line and no further, a longer message cut to that with `...`;
    /// what a program reads holds them whole. Its labels stand ahead of them, never cut, there and in the
    /// record's summary.
    #[test]
    fn a_message_is_one_line_clipped_and_whole_in_its_view() {
        let both = &["to:docs", "tag:b"][..];
        for (about, listed, opens, text, told) in [
            (
                &[][..],
                &[][..],
                "",
                "a\n  b\tc ".to_string(),
                "a b c".to_string(),
            ),
            (&[], &[], "", "x".repeat(480), "x".repeat(480)),
            (&[], &[], "", "x".repeat(481), "x".repeat(477) + "..."),
            (
                both,
                &["tag:b", "to:docs"],
                "about tag:b, to:docs | ",
                "x".repeat(480),
                "x".repeat(480),
            ),
        ] {
            let event = said_about(about, &text);
            let summary = event.decode::<Value>().unwrap()["summary"].take();
            assert_eq!(summary, format!("{opens}{text}"));
            let message = message(&event).unwrap();
            let id = &message.id;
            let sent = "from engine (/work/a on host), 1970-01-01T00:00:00Z";
            assert_eq!(
                line(&message),
                format!("message {id} | {sent} | {opens}{told}")
            );
            let whole = json!({
                "id": id, "orchestrator": "engine", "clone": "/work/a", "host": "host",
                "at": "1970-01-01T00:00:00Z", "about": listed, "asks": false, "answers": null,
                "text": text,
            });
            assert_eq!(view(&message), whole);
        }
    }
}
