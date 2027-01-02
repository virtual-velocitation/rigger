//! MESSAGES BETWEEN ORCHESTRATORS (spec 216): what the orchestrator of one clone says to those of the
//! project's other clones. A message is a [`TYPE_DECISION_MADE`] in the group
//! [`GROUP`], whose words are its summary and whose [`MESSAGE_KEY`] holds the clones that had recorded
//! when it was sent and, for one with labels (spec 223), what it is about and the clones that listened
//! to that then. An ask (spec 222) is a message that also carries `owed`, so it is an obligation
//! ([`crate::obligations`]) until a decision supersedes it, and an answer one that supersedes its ask
//! ([`Act`]). That two runs meet in files is a message too, one no orchestrator sends: rigger itself does
//! ([`Saying::of`]), of each file once ([`Saying::left_of`], spec 245). And one passes on a line the owner typed in a session of its sender's clone (spec
//! 227), his word and no peer's ([`Saying::passing_on`]), of the lines the session's host keeps
//! ([`TypedLines`], [`chosen`]), which may be his answer to a question too (spec 241): that message also
//! carries the `answer` any answer does, which [`crate::questions`] reads. The summary opens with the ask an
//! answer names, with the labels and with the mark of the owner's word and the question it answers, so
//! whatever shows a decision by its summary shows them. An agent of a run sends one too (spec 225), which says its run, its role and the piece it works on ([`Agent`]), its summary
//! included, and is no orchestrator's: it neither asks nor answers. This module holds who has recorded, by name ([`note`]), the event that sends a message ([`sent`]), its reading back
//! ([`message`]), the one rule of which clones it is given to ([`Message::is_for`]), the words it is told
//! in ([`line()`], [`view`] and [`words`], which tells the owner's apart from what peers say, and [`whole`] for
//! an agent at work, which [`crate::telling`] picks them for), how much of what is unread one call hands a
//! reader ([`hand_over`], spec 245), the [`notice`] that names one without them,
//! what a push of one needs of a session's host ([`HostPush`]), every message of the record a page at a time,
//! with what closed each ask, and among them every question and each answer to one ([`Conversation`], spec 321),
//! and the emit guard's refusal of one, and of a choice to listen ([`refuse_emit`]). Nothing here reads whom its words
//! name. It is pure and reads no clock: `message_store` appends a message and
//! enters, on the same record, what each reader was given ([`crate::telling::receipt`], spec 245).

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::contextgraph::{superseded, LIST_SEP, TYPE_DECISION_MADE};
use crate::eventstore::{utc, Event, Position, Revision, META_GROUP};
use crate::labels::{Kind, Label, Listens};
use crate::listening::{self, LISTENING_KEY};
use crate::obligations::{is_obligation, Ledger, Owed};
use crate::prompt_surface::{
    debug_escaped, fill, ASK_CLOSES, ASK_OWNER, ASK_REASON, LISTENING_REFUSED_EMIT, MESSAGES,
    MESSAGE_ABOUT, MESSAGE_ABOUT_MORE, MESSAGE_AGENTS, MESSAGE_AGENTS_PIECE, MESSAGE_ANSWERS,
    MESSAGE_ASKS, MESSAGE_ASKS_OTHERS, MESSAGE_FROM_AGENT, MESSAGE_FROM_RIGGER, MESSAGE_LINE,
    MESSAGE_MEETS, MESSAGE_MEETS_TOLD, MESSAGE_NOTICE, MESSAGE_OWNERS, MESSAGE_REFUSED_EMIT,
    OWNERS_WORDS, OWNERS_WORD_ROW, TOLD_ROW, UNREAD_LEFT, UNREAD_TOO_LONG,
};
use crate::questions::{self, payload, question_on, recorder_of, stamp, stamped_by, Answer, Asked};
use crate::reply::{one_line, within_budget, LINE_BYTES};
use crate::run::live::{said_run, LiveRun, Meeting};
use crate::run::read::CARRY_OVER_TYPES;
use crate::run::stamp::{
    clone_of, made_by_rigger, orchestrator_of, owned, CloneId, Stamp, META_ORCHESTRATOR,
};
use crate::run::{graph_node_id, META_RUN_ID, TYPE_RUN_STARTED};
use crate::spawn::{spawn_role, META_SPAWN};
use crate::telling::receipt_of;

/// The group every message is recorded in, so the store finds the new ones without reading the log.
pub const GROUP: &str = "messages";

/// The key a [`TYPE_DECISION_MADE`] carries whom a message was sent to under.
const MESSAGE_KEY: &str = "message";

/// The clones that have recorded, each beside the name its orchestrator carries.
pub type Named = BTreeMap<CloneId, String>;

/// Read into `named` what `record` says of who has recorded: its clone, and the name of that clone's
/// orchestrator where the orchestrator itself made it, starting a run or recording a decision, a lesson
/// or a finding. A run's driver and its agents keep the name the run was started under, so what they
/// record names only a clone that nothing else does. A receipt of what a reader was given carries its
/// clone's stamp and is passed over (spec 245): to be given a message is not to have recorded.
pub fn note(named: &mut Named, record: &Event) {
    let Some(clone) = clone_of(record).map(owned) else {
        return;
    };
    if receipt_of(record).is_some() {
        return;
    }
    let name = orchestrator_of(record);
    let type_ = record.type_.as_str();
    if type_ == TYPE_RUN_STARTED
        || (CARRY_OVER_TYPES.contains(&type_) && questions::is_the_operators(record))
    {
        named.insert(clone, name);
    } else {
        named.entry(clone).or_insert(name);
    }
}

/// What the id of every message opens with.
const ID_OPENS: &str = "message-";

/// What a message does beside telling its words (spec 222).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Act {
    #[default]
    Tells,
    /// It asks, and is owed an answer until one is given or it is withdrawn.
    Asks,
    /// It answers the ask of this id, and so closes it: from the asker's own clone it withdraws it.
    Answers(String),
    /// It says that these two runs meet, which rigger itself says ([`Saying::of`]).
    Meets([LiveRun; 2]),
    /// It passes on this line the owner typed, its words his ([`Saying::passing_on`]).
    Passes(Passed),
}

/// Which line of the owner's a message passes on (spec 227): the id its session's host recorded it under,
/// when he typed it, and the id of the question it answers, where it answers one (spec 241).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Passed {
    pub line: String,
    pub at: SystemTime,
    /// Held by the record's own `answer`, which is read as any answer is.
    #[serde(skip)]
    pub answers: Option<String>,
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
            Act::Tells | Act::Asks | Act::Meets(_) | Act::Passes(_) => None,
        }
    }

    /// The two runs it says meet.
    pub fn meets(&self) -> Option<&[LiveRun; 2]> {
        match self {
            Act::Meets(runs) => Some(runs),
            Act::Tells | Act::Asks | Act::Answers(_) | Act::Passes(_) => None,
        }
    }

    /// The line of the owner's it passes on.
    pub fn passes(&self) -> Option<&Passed> {
        match self {
            Act::Passes(line) => Some(line),
            Act::Tells | Act::Asks | Act::Answers(_) | Act::Meets(_) => None,
        }
    }

    /// The question the line of the owner's it passes on answers (spec 241).
    pub fn answers_question(&self) -> Option<&str> {
        self.passes()?.answers.as_deref()
    }

    /// Whether it is said once on a record, however often it is asked for ([`Saying::left_of`]): that two runs
    /// meet in a file, and a line the owner typed, once for each question that line answers.
    pub fn is_said_once(&self) -> bool {
        self.meets().is_some() || self.passes().is_some()
    }

    /// Whether it passes on once more the line of the owner's `said` does, known by its host's id for it, since he
    /// may type the same words again. Passed on for a question, it repeats only
    /// that line passed on for that question; passed on plainly, that line passed on in any way.
    pub fn repeats(&self, said: &Act) -> bool {
        match (self, said) {
            (Act::Passes(passed), Act::Passes(before)) => {
                let answers_anew = passed.answers.is_some() && passed.answers != before.answers;
                passed.line == before.line && !answers_anew
            }
            _ => false,
        }
    }

    /// Whether rigger itself says it, and no orchestrator or agent.
    fn is_riggers(&self) -> bool {
        self.meets().is_some()
    }
}

/// What an orchestrator, an agent of a run or rigger itself says: its words, what they are about and what
/// they do.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Saying {
    pub text: String,
    pub about: BTreeSet<Label>,
    pub act: Act,
}

impl Saying {
    /// WHAT RIGGER ITSELF SAYS OF `meeting` (specs 222 and 245): the two runs, their orchestrators, how many files
    /// earlier notices of the two named, which is `told`, and how many and which these are, about both runs and
    /// each of these files.
    pub fn of(meeting: Meeting, told: usize) -> Self {
        let Meeting { runs, files } = meeting;
        let [one, other] = &runs;
        let of_runs = runs.each_ref().map(|one| (Kind::Run, &one.run));
        let about = files.iter().map(|file| (Kind::File, file)).chain(of_runs);
        let told = match told {
            0 => String::new(),
            told => fill(MESSAGE_MEETS_TOLD, &[("count", &told.to_string())]),
        };
        let slots = [
            ("run", &*one.run),
            ("orchestrator", &one.orchestrator),
            ("other_run", &other.run),
            ("other_orchestrator", &other.orchestrator),
            ("told", &told),
            ("new", &files.len().to_string()),
            (
                "files",
                &files.iter().cloned().collect::<Vec<_>>().join(LIST_SEP),
            ),
        ];
        Saying {
            text: fill(MESSAGE_MEETS, &slots),
            about: about.map(|(kind, of)| Label::new(kind, of)).collect(),
            act: Act::Meets(runs),
        }
    }

    /// WHAT OF IT IS STILL TO BE SAID behind `said`, the messages on the record: that two runs meet, in the files
    /// alone that no notice of those two is about, whichever pieces or driver it came from (spec 245), and
    /// anything else as it is. `Err` where nothing is left, with the id of the first notice of the two runs, or of
    /// the first message that passes on the same line of the owner's ([`Act::repeats`]).
    pub fn left_of(&self, said: &[Message]) -> Result<Cow<'_, Self>, String> {
        let Act::Meets(runs) = &self.act else {
            let first = said.iter().find(|said| self.act.repeats(&said.act));
            return first.map_or(Ok(Cow::Borrowed(self)), |first| Err(first.id.clone()));
        };
        let ids = |runs: &[LiveRun; 2]| runs.each_ref().map(|one| one.run.clone());
        let of_these = |said: &&Message| said.act.meets().map(ids) == Some(ids(runs));
        let earlier: Vec<&Message> = said.iter().filter(of_these).collect();
        let is_file = |label: &&Label| label.kind() == Kind::File;
        let told = earlier.iter().flat_map(|said| &said.about);
        let told: BTreeSet<&Label> = told.filter(is_file).collect();
        let new = self.about.iter().filter(is_file);
        let new = new.filter(|file| !told.contains(file));
        let files: BTreeSet<String> = new.map(|file| file.value().to_string()).collect();
        match earlier.first() {
            Some(first) if files.is_empty() => Err(first.id.clone()),
            _ => {
                let runs = runs.clone();
                Ok(Cow::Owned(Self::of(Meeting { runs, files }, told.len())))
            }
        }
    }
}

/// One line a person typed in a session, as the session's host recorded it (spec 227).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypedLine {
    /// The id its host recorded it under, that of no other line.
    pub id: String,
    /// Its words, whole and unchanged.
    pub text: String,
    /// When it was typed.
    pub at: SystemTime,
    /// `at` on this machine's own clock, `YYYY-MM-DD HH:MM:SS`.
    pub clock: String,
}

/// The lines a person typed in the session this process is run from, as its host recorded them. A host that
/// does not record who began a turn has none to answer, and the refusal says so.
pub trait TypedLines {
    fn typed(&self) -> Result<Vec<TypedLine>, String>;
}

/// A time of day on this machine's own clock, to the minute or to the second.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClockTime(String);

impl FromStr for ClockTime {
    type Err = String;

    fn from_str(given: &str) -> Result<Self, String> {
        let part = |part: &str, below: u8| {
            let digits = part.len() == 2 && part.bytes().all(|byte| byte.is_ascii_digit());
            digits && part.parse::<u8>().is_ok_and(|number| number < below)
        };
        let is_one = match given.split(':').collect::<Vec<_>>()[..] {
            [hour, minute] => part(hour, 24) && part(minute, 60),
            [hour, minute, second] => part(hour, 24) && part(minute, 60) && part(second, 60),
            _ => false,
        };
        match is_one {
            true => Ok(Self(given.to_string())),
            false => Err(format!("{given:?} is no time of day, HH:MM or HH:MM:SS")),
        }
    }
}

impl ClockTime {
    /// Whether `line` was typed in this minute, or this second, of any day.
    fn fits(&self, line: &TypedLine) -> bool {
        let (_, of_day) = line.clock.split_once(' ').unwrap_or_default();
        of_day.starts_with(&self.0)
    }
}

/// How many words of a line name it beside its time where two fit one time.
const FIRST_WORDS: usize = 8;

/// THE LINE TO PASS ON, of `lines`: the newest by when it was typed, or the one typed at `at`. Refused where
/// there is none, where two fit `at`, each named, and where the line holds no words, never passed over for an
/// older one.
pub fn chosen(lines: Vec<TypedLine>, at: Option<&ClockTime>) -> Result<TypedLine, String> {
    const NONE: &str = "the host's record of this session holds no line a person typed";
    let mut fit = lines;
    fit.sort_by_key(|line| line.at);
    if let Some(time) = at {
        fit.retain(|line| time.fits(line));
        if fit.len() > 1 {
            let named = |line: &TypedLine| {
                let words = line.text.split_whitespace().take(FIRST_WORDS);
                format!("{} ({})", line.clock, words.collect::<Vec<_>>().join(" "))
            };
            let named: Vec<_> = fit.iter().map(named).collect();
            return Err(format!(
                "more than one line a person typed fits {}, and a time two share names neither; give \
                 the second of one: {}",
                time.0,
                named.join(LIST_SEP)
            ));
        }
    }
    let line = fit.pop().ok_or_else(|| match at {
        None => NONE.to_string(),
        Some(time) => format!("{NONE} at {}", time.0),
    })?;
    match line.text.trim().is_empty() {
        true => Err(format!(
            "the line a person typed at {} holds no words",
            line.clock
        )),
        false => Ok(line),
    }
}

impl Saying {
    /// THE OWNER'S WORD (spec 227): `line`, which he typed in a session of the sender's clone, for every
    /// clone, so about nothing, and his answer to the question `answers` where that is one (spec 241).
    pub fn passing_on(line: TypedLine, answers: Option<String>) -> Self {
        let TypedLine { id, text, at, .. } = line;
        Saying {
            text,
            about: BTreeSet::new(),
            act: Act::Passes(Passed {
                line: id,
                at,
                answers,
            }),
        }
    }
}

/// The agent of a run that sent a message (spec 225).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agent {
    pub run: String,
    pub spawn: String,
    /// The piece of the run it works on, `None` for one that works on none ([`crate::run::live::piece_of`]).
    pub piece: Option<String>,
}

impl Agent {
    /// Who it is, as a message of its own says it ([`MESSAGE_FROM_AGENT`]), on one line.
    fn said(&self) -> String {
        let piece = self.piece.as_deref();
        let piece = piece.map(|unit| fill(MESSAGE_AGENTS_PIECE, &[("unit", unit)]));
        let slots = [
            ("role", spawn_role(&self.spawn)),
            ("run", &self.run),
            ("piece", &piece.unwrap_or_default()),
        ];
        one_line(&fill(MESSAGE_FROM_AGENT, &slots))
    }
}

/// What [`MESSAGE_KEY`] holds: every clone that had recorded when the message was sent; the same clones
/// each with its name ([`Named`]), none on one from before labels; what one with labels adds; the two
/// runs one of rigger's own says meet, by which its files are known as told of those two; the line an owner's word
/// passes on, by which that line is known as passed on, the question it answers standing in the record's own
/// `answer`; and the piece the agent that sent it works on, whose run and spawn its record is stamped with. `recorded` is written still
/// because a rigger from before labels reads whom a message is for from it alone.
#[derive(Serialize, Deserialize)]
struct Sent {
    recorded: BTreeSet<CloneId>,
    named: Option<Vec<(CloneId, String)>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    labelled: Option<Labelled>,
    #[serde(skip_serializing_if = "Option::is_none")]
    meets: Option<[Met; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    passes: Option<Passed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    piece: Option<String>,
}

/// One of the two runs a notice says meet. `unit` named a piece of it before spec 245, and is written still, empty,
/// because a rigger from before that reads no notice without it.
#[derive(Serialize, Deserialize)]
struct Met {
    run: String,
    unit: String,
    orchestrator: String,
}

/// What a message with labels adds: the labels, the clones that listened to one of them when it was sent,
/// with the asker's for an answer, and its words, which its summary holds after the labels.
#[derive(Serialize, Deserialize)]
struct Labelled {
    about: BTreeSet<Label>,
    to: BTreeSet<CloneId>,
    text: String,
}

/// One message as the log holds it: its words, its labels, what it does, who sent it, an orchestrator, an
/// agent of its run or rigger itself ([`MESSAGE_FROM_RIGGER`]), from which clone and when, and the clones
/// it was sent to, its sender's among them where that is one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub text: String,
    pub about: BTreeSet<Label>,
    pub act: Act,
    pub orchestrator: String,
    /// The agent that sent it, `None` where no agent did.
    pub agent: Option<Agent>,
    pub clone: CloneId,
    pub at: SystemTime,
    pub to: BTreeSet<CloneId>,
    /// Who had recorded by then, `None` on a message from before labels.
    pub named: Option<Named>,
    pub revision: Revision,
}

impl Message {
    /// WHICH CLONES A MESSAGE IS GIVEN TO, decided here alone: each it was sent to ([`sent`]), but its
    /// sender's. One rigger itself sends is for the clone whose driver sent it too, and an agent's for the
    /// clone of its own run, whose orchestrator did not send it.
    pub fn is_for(&self, clone: &CloneId) -> bool {
        self.to.contains(clone) && !(self.is_an_orchestrators() && self.clone == *clone)
    }

    /// Whether an orchestrator sent it: no agent did, nor rigger itself. An owner's word is one, which an
    /// orchestrator passes on ([`Self::is_the_owners`]).
    pub fn is_an_orchestrators(&self) -> bool {
        !self.act.is_riggers() && self.agent.is_none()
    }

    /// Whether its words are the owner's own, and no peer's (spec 227).
    pub fn is_the_owners(&self) -> bool {
        self.act.passes().is_some()
    }

    /// Whose words it holds.
    pub fn sender(&self) -> Sender {
        match &self.act {
            Act::Meets(_) => Sender::Rigger,
            Act::Passes(_) => Sender::Owner,
            Act::Tells | Act::Asks | Act::Answers(_) if self.agent.is_some() => Sender::Agent,
            Act::Tells | Act::Asks | Act::Answers(_) => Sender::Orchestrator,
        }
    }
}

/// Whose words a message holds: an orchestrator's own, an agent's of a run, rigger's own or the owner's, which
/// an orchestrator passed on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Sender {
    Orchestrator,
    Agent,
    Rigger,
    Owner,
}

/// The event by which the orchestrator of the clone `by` names, `agent` of a run of that clone, or rigger
/// itself where two runs meet, says `saying`, its text whole, and the id of its own it is under, made of the
/// fresh `id`. It goes
/// to each clone that listens to one of its labels ([`Listens::hears`]), by `listening`, what each listens to,
/// and to `asker`, the clone whose ask it answers; with no label, to every clone `named`, which a clone that asked is one of. An ask is owed
/// by the others, says who asked and how it is answered; an answer supersedes its ask; what rigger says is
/// marked its own; an owner's word says that it is his, and where and when he typed it, and carries his
/// `answer` where it answers a question ([`questions::answer_saying`]); and an agent's says who that is, and
/// carries its spawn and its run.
pub fn sent(
    id: &str,
    saying: &Saying,
    by: &Stamp,
    agent: Option<&Agent>,
    asker: Option<&CloneId>,
    named: &Named,
    listening: &BTreeMap<CloneId, Listens>,
) -> (String, Event) {
    let Saying { text, about, act } = saying;
    let mut event = Event::new(TYPE_DECISION_MADE, Vec::new()).with_meta(META_GROUP, GROUP);
    let id = format!("{ID_OPENS}{id}");
    let hearing = listening.iter().filter(|(_, listens)| listens.hears(about));
    let labelled = (!about.is_empty()).then(|| Labelled {
        about: about.clone(),
        to: (hearing.map(|(clone, _)| clone).chain(asker))
            .cloned()
            .collect(),
        text: text.clone(),
    });
    let met = |LiveRun { run, orchestrator }: LiveRun| Met {
        run,
        unit: String::new(),
        orchestrator,
    };
    let sent = Sent {
        recorded: named.keys().cloned().collect(),
        named: Some(named.clone().into_iter().collect()),
        labelled,
        meets: act.meets().map(|runs| runs.clone().map(met)),
        passes: act.passes().cloned(),
        piece: agent.and_then(|agent| agent.piece.clone()),
    };
    let mut data = json!({
        "id": id,
        "summary": summary_opening(agent, act, about, by.clone_id()) + text,
        MESSAGE_KEY: sent,
    });
    match act {
        Act::Tells => {}
        Act::Passes(passed) => {
            if let Some(question) = &passed.answers {
                data[questions::ANSWER_KEY] = questions::answer_saying(question, text);
            }
        }
        Act::Asks => data["owed"] = json!(owed(&id, by)),
        Act::Answers(ask) => data["supersedes"] = json!(ask),
        Act::Meets(_) => event = made_by_rigger(event),
    }
    if let Some(Agent { run, spawn, .. }) = agent {
        event = event
            .with_meta(META_SPAWN, spawn)
            .with_meta(META_RUN_ID, run);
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

/// The message `event` is, `None` for any other record.
pub fn message(event: &Event) -> Option<Message> {
    let mut data = payload(event)?;
    let sent: Sent = serde_json::from_value(data.get_mut(MESSAGE_KEY)?.take()).ok()?;
    let supersedes = data.get("supersedes").and_then(Value::as_str);
    let act = match (sent.meets, sent.passes, supersedes.and_then(superseded)) {
        (Some(met), _, _) => Act::Meets(met.map(|met| LiveRun {
            run: met.run,
            orchestrator: met.orchestrator,
        })),
        (None, Some(line), _) => Act::Passes(Passed {
            answers: questions::question_answered(&data),
            ..line
        }),
        (None, None, Some(ask)) => Act::Answers(ask.to_string()),
        (None, None, None) if is_obligation(event) => Act::Asks,
        (None, None, None) => Act::Tells,
    };
    let clone = clone_of(event)?;
    let agent = match stamp(event) {
        None => None,
        Some(spawn) => Some(Agent {
            run: said_run(event)??.to_string(),
            spawn: spawn.to_string(),
            piece: sent.piece,
        }),
    };
    let Labelled { about, to, text } = match sent.labelled {
        Some(labelled) => labelled,
        None => {
            let about = BTreeSet::new();
            let summary = data.get("summary")?.as_str()?;
            let opens = summary_opening(agent.as_ref(), &act, &about, clone);
            let text = summary.strip_prefix(&opens);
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
        agent,
        act,
        clone: owned(clone),
        at: event.recorded_at,
        to,
        named: sent.named.map(|named| named.into_iter().collect()),
        revision: event.revision,
    })
}

/// What the summary of a message opens with: who sent it, where that is `agent` ([`MESSAGE_AGENTS`]), since
/// a record is shown by its summary without its sender, then its [`opening`].
fn summary_opening(
    agent: Option<&Agent>,
    act: &Act,
    about: &BTreeSet<Label>,
    (clone, host): (&str, &str),
) -> String {
    let from = agent.map(|agent| {
        let from = [("agent", &*agent.said()), ("clone", clone), ("host", host)];
        fill(MESSAGE_AGENTS, &from)
    });
    from.unwrap_or_default() + &opening(act, &about_labels(about), (clone, host))
}

/// What stands ahead of the words of a message from `clone` that does `act`, wherever they are
/// shown: the mark of the owner's word it passes on ([`MESSAGE_OWNERS`]), the ask, or for his word the question,
/// it answers ([`MESSAGE_ANSWERS`]), then `about`, its labels as they are shown there ([`about_labels`],
/// [`about_on_a_line`]), nothing for none of them.
fn opening(act: &Act, about: &str, (clone, host): (&str, &str)) -> String {
    let owners = act.passes().map(|Passed { at, .. }| {
        let typed = [("typed", &*utc(*at)), ("clone", clone), ("host", host)];
        fill(MESSAGE_OWNERS, &typed)
    });
    let answers = act.answers().or(act.answers_question());
    let answers = answers.map(|id| fill(MESSAGE_ANSWERS, &[("ask", id)]));
    owners.unwrap_or_default() + &answers.unwrap_or_default() + about
}

/// The labels `about` as a message is shown with them all ([`shown_about`]).
fn about_labels(about: &BTreeSet<Label>) -> String {
    shown_about(about.iter().map(Label::to_string).collect())
}

/// The labels `about` as a session's line shows them (spec 245), cut as its words are: the first of them that
/// fit whole in [`LINE_BYTES`], and how many more there are ([`MESSAGE_ABOUT_MORE`]).
fn about_on_a_line(about: &BTreeSet<Label>) -> String {
    let labels = about.iter().map(Label::to_string);
    let size = |label: &String| label.len() + LIST_SEP.len();
    let mut shown = within_budget(labels, about.len(), LINE_BYTES + LIST_SEP.len(), size);
    let more = about.len() - shown.len();
    if more > 0 {
        shown.push(fill(MESSAGE_ABOUT_MORE, &[("count", &more.to_string())]));
    }
    shown_about(shown)
}

/// `labels` on [`MESSAGE_ABOUT`], nothing for none.
fn shown_about(labels: Vec<String>) -> String {
    match labels.is_empty() {
        true => String::new(),
        false => fill(MESSAGE_ABOUT, &[("labels", &labels.join(LIST_SEP))]),
    }
}

/// Who `message` is from, on one line: the agent that sent it ([`Agent::said`]), else its orchestrator's name,
/// which for one of rigger's own is [`MESSAGE_FROM_RIGGER`].
fn sender(message: &Message) -> String {
    match &message.agent {
        Some(agent) => agent.said(),
        None => one_line(&message.orchestrator),
    }
}

/// `message` without its words (spec 226): its id, its labels and who sent it ([`MESSAGE_NOTICE`]).
pub fn notice(message: &Message) -> String {
    let slots = [
        ("id", &*message.id),
        ("about", &about_labels(&message.about)),
        ("sender", &sender(message)),
    ];
    fill(MESSAGE_NOTICE, &slots)
}

/// `message` on one line: its id, who sent it from which clone and when, how it is answered where it asks
/// ([`MESSAGE_ASKS`]), what it opens with ([`opening`]), its labels cut ([`about_on_a_line`]), and its words.
/// Its sender's name, the clone's path and
/// the words are each as [`one_line`] clips them, so none lays out a line that reads as another's.
pub fn line(message: &Message) -> String {
    let asks = fill(MESSAGE_ASKS, &[("closes", &closes(&message.id))]);
    let about = about_on_a_line(&message.about);
    told(message, &asks, &about, &one_line(&message.text))
}

/// `message` as an agent of a run is told it (spec 225): as [`line()`] tells it, but its labels and its words
/// whole, their line breaks kept, and an ask as one it does not answer ([`MESSAGE_ASKS_OTHERS`]). Rigger's own
/// notice, whose files the record holds, is told as that line (spec 245).
pub fn whole(message: &Message) -> String {
    if message.act.is_riggers() {
        return line(message);
    }
    let about = about_labels(&message.about);
    told(message, MESSAGE_ASKS_OTHERS, &about, &message.text)
}

/// `message` on [`MESSAGE_LINE`], `asks` ahead of its words where it asks, `about` its labels and `text` what is
/// told of them.
fn told(message: &Message, asks: &str, about: &str, text: &str) -> String {
    let (clone, host) = (&*one_line(&message.clone.0), &*message.clone.1);
    let asks = match message.act {
        Act::Asks => asks,
        Act::Tells | Act::Answers(_) | Act::Meets(_) | Act::Passes(_) => "",
    };
    let opens = opening(&message.act, about, (clone, host));
    let slots = [
        ("id", &*message.id),
        ("sender", &sender(message)),
        ("clone", clone),
        ("host", host),
        ("at", &utc(message.at)),
        ("text", &format!("{asks}{opens}{text}")),
    ];
    fill(MESSAGE_LINE, &slots)
}

/// What a session is told of `messages`: the owner's words under [`OWNERS_WORDS`], each whole after its mark
/// ([`opening`]), then the others under [`MESSAGES`], each on a row of its own ([`line()`]), as [`in_parts`] lays
/// them out.
pub fn words(messages: &[Message]) -> String {
    let (owners, peers): (Vec<_>, Vec<_>) = messages.iter().partition(|m| m.is_the_owners());
    let whole = |message: &Message| {
        let (clone, host) = &message.clone;
        let about = about_labels(&message.about);
        let word = opening(&message.act, &about, (clone, host)) + &message.text;
        fill(OWNERS_WORD_ROW, &[("id", &message.id), ("word", &word)])
    };
    let on_a_line = |message: &Message| fill(TOLD_ROW, &[("told", &line(message))]);
    in_parts([
        (OWNERS_WORDS, owners.into_iter().map(whole).collect()),
        (MESSAGES, peers.into_iter().map(on_a_line).collect()),
    ])
}

/// `parts`, each its lead-in with its rows after it, a blank line between two; one with no rows is left out.
pub(crate) fn in_parts(parts: [(&str, String); 2]) -> String {
    let parts = parts.into_iter().filter(|(_, rows)| !rows.is_empty());
    let parts: Vec<String> = parts
        .map(|(lead_in, rows)| lead_in.to_string() + &rows)
        .collect();
    parts.join("\n\n")
}

/// What one call hands a reader of what it was not given yet ([`hand_over`]).
#[derive(Debug)]
pub struct Handed<T> {
    /// What it is given, which alone counts as read.
    pub given: Vec<T>,
    /// The words it is told, empty where nothing is unread.
    pub words: String,
}

impl<T> Default for Handed<T> {
    /// Nothing, where nothing is unread.
    fn default() -> Self {
        Handed {
            given: Vec::new(),
            words: String::new(),
        }
    }
}

/// WHAT ONE CALL HANDS OVER of `unread`, oldest first, `words` telling any of them (spec 245): all of it where
/// its host shows a text of any length, `page` being none, or where the words come to no more UTF-16 units
/// than `page`; else as many of the oldest as come to no more behind [`UNREAD_LEFT`], which counts the
/// others; and where not even the first does, none, and [`UNREAD_TOO_LONG`] with how many are unread.
pub fn hand_over<T: Clone>(
    unread: &[T],
    words: impl Fn(&[T]) -> String,
    page: Option<usize>,
) -> Handed<T> {
    let fits = |words: &str| page.is_none_or(|page| words.encode_utf16().count() <= page);
    let counting = |text: &str, count: usize| fill(text, &[("count", &count.to_string())]);
    let all = words(unread);
    if fits(&all) {
        let given = unread.to_vec();
        return Handed { given, words: all };
    }
    let parts = (1..unread.len()).map(|given| {
        let (given, left) = unread.split_at(given);
        let words = counting(UNREAD_LEFT, left.len()) + "\n\n" + &words(given);
        (given, words)
    });
    // One more record takes more than its count gives back, so the first part too long ends them.
    match parts.take_while(|(_, words)| fits(words)).last() {
        Some((given, words)) => Handed {
            given: given.to_vec(),
            words,
        },
        None => Handed {
            given: Vec::new(),
            words: counting(UNREAD_TOO_LONG, unread.len()),
        },
    }
}

/// `message` as a program reads it, its words whole: the agent that sent it, by its run, its role and the
/// piece it works on, null where no agent did, beside its run's orchestrator, whether it asks, the id of the
/// ask it answers or, for an owner's word, of the question, null for none, whether its words are the owner's
/// own and when he typed them, null for any other's.
pub fn view(message: &Message) -> Value {
    let (clone, host) = &message.clone;
    let agent = message.agent.as_ref().map(|agent| {
        let Agent { run, spawn, piece } = agent;
        agent_view(Some(run), Some(spawn_role(spawn)), piece.as_deref())
    });
    json!({
        "id": message.id,
        "orchestrator": message.orchestrator,
        "agent": agent,
        "clone": clone,
        "host": host,
        "at": utc(message.at),
        "about": message.about,
        "asks": message.act == Act::Asks,
        "answers": message.act.answers().or(message.act.answers_question()),
        "owner": message.is_the_owners(),
        "typed": message.act.passes().map(|passed| utc(passed.at)),
        "text": message.text,
    })
}

/// An agent of the run `run` as a program reads it, by its role and the piece it works on, each null where
/// that is not recorded or there is none.
pub fn agent_view(run: Option<&str>, role: Option<&str>, piece: Option<&str>) -> Value {
    json!({"run": run, "role": role, "piece": piece})
}

/// Whether `event`, a decision, is of what a [`Conversation`] reads: a message, one that may close an ask or
/// open it again, standing under a message's id or superseding one, or one that states a question or answers
/// one ([`question_on`]).
pub fn is_of_the_conversation(event: &Event) -> bool {
    let data = payload(event).unwrap_or_default();
    let mut ids = ["id", "supersedes"]
        .iter()
        .filter_map(|key| data[key].as_str());
    ids.any(|id| id.starts_with(ID_OPENS)) || question_on(event).is_some()
}

/// How many rows a page holds at most.
pub const MESSAGES_PAGE: usize = 200;

/// Which page of the messages is asked for (spec 321), a question and an answer to one being named and placed
/// as a message is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sought {
    /// The newest.
    Newest,
    /// The one next older than this place on the log.
    Before(Position),
    /// The rows recorded after this place, the oldest first.
    After(Position),
    /// The one that ends with the row of this id.
    EndingWith(String),
}

/// A page of the messages, oldest first, beside how many rows there are in all, before its first and after its
/// last.
#[derive(Debug, PartialEq, Eq)]
pub struct Page<'a> {
    pub held: usize,
    pub older: usize,
    pub newer: usize,
    /// The id the page was asked to end with, where no row has it.
    pub missing: Option<String>,
    pub rows: Vec<Row<'a>>,
    /// Of a page asked for after a place, each row at or before it that reads otherwise than it did there: an
    /// ask closed or opened again, a question stated again or answered, one whose meetings are others.
    pub changed: Vec<Row<'a>>,
}

/// Where a message or a question stands in the specs' meetings: its place in each, by the meeting's spec.
pub type Stands = BTreeMap<String, Position>;

/// Where each stands, by its id.
pub type Standing = BTreeMap<String, Stands>;

/// One row of a page: its place on the log, what was said there and where that stands in the meetings.
#[derive(Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub place: Position,
    pub said: Spoken<'a>,
    pub stands: Stands,
}

/// What a row holds.
#[derive(Debug, PartialEq, Eq)]
pub enum Spoken<'a> {
    /// A message, and what closed it, `None` for an open ask and for one that asks nothing.
    Message {
        message: &'a Message,
        closed: Option<Closed>,
    },
    /// A question, at the place it was first asked, who asked ([`recorder_of`]) and whether an agent did. Its
    /// claims are left out ([`asked_on`]).
    Question {
        asked: Box<Asked>,
        by: Option<String>,
        is_agents: bool,
    },
    /// An answer to the question of this id that is no message, and who gave it ([`recorder_of`]).
    Answer {
        question: String,
        answer: Answer,
        by: Option<String>,
    },
}

/// The first record that closed an ask, by its id, and what it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Closed {
    pub by: ClosedBy,
    pub id: String,
}

/// What closed an ask: an answer, its asker's own withdrawal, or a decision that is no message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ClosedBy {
    Answer,
    Withdrawal,
    Decision,
}

/// EVERY MESSAGE ON THE RECORD (spec 321), in the order sent, with what closed each ask by the fold
/// `rigger owed` lists what is open by ([`Ledger`]), and among them every question and each answer to one, as
/// [`questions::asked`] reads them. A word of the owner's that is an answer too (spec 241) is one row, the
/// message's.
#[derive(Default)]
pub struct Conversation {
    messages: Vec<(Position, Message)>,
    ledger: Ledger,
    /// Every record that states a question or answers one ([`question_on`]).
    stated: Vec<Event>,
    /// Who made each of those records, by its place ([`recorder_of`]), and whether an agent did.
    stated_by: BTreeMap<Position, (Option<String>, bool)>,
    /// The questions as `stated` leaves them ([`asked_on`]).
    asked: Vec<Asked>,
    /// Every row, by its place.
    held: Vec<(Position, Held)>,
}

/// What a row of a [`Conversation`] is, by its index among the messages, among the questions, or among the
/// answers to one of those. A later record moves none: each question and each answer is read after the last.
enum Held {
    Message(usize),
    Question(usize),
    Answer(usize, usize),
}

/// What the rows of a [`Conversation`] are read from once what was recorded at `at` was.
struct Moment<'a> {
    at: Position,
    asked: Cow<'a, [Asked]>,
    standing: Standing,
}

/// The questions `stated` holds, without their claims: what one holds is read from the run's other records, and
/// no row shows it.
fn asked_on(stated: &[Event]) -> Vec<Asked> {
    let mut asked = questions::asked(stated);
    asked.iter_mut().for_each(|one| one.claims.clear());
    asked
}

impl Conversation {
    /// Read `events`, the next on the log that are of it ([`is_of_the_conversation`]).
    pub fn read(&mut self, events: &[Event]) {
        let stated_before = self.stated.len();
        for event in events {
            self.ledger.read(event);
            if let Some(message) = message(event) {
                self.messages.push((event.position, message));
            }
            if question_on(event).is_some() {
                let by = (recorder_of(event), stamped_by(event).is_some());
                self.stated_by.insert(event.position, by);
                self.stated.push(event.clone());
            }
        }
        if self.stated.len() > stated_before {
            self.asked = asked_on(&self.stated);
        }
        let messages =
            (self.messages.iter().enumerate()).map(|(n, (place, _))| (*place, Held::Message(n)));
        let questions = self.asked.iter().enumerate().flat_map(|(n, asked)| {
            let first = asked.stated.iter().take(1);
            let first = first.map(move |stated| (stated.position, Held::Question(n)));
            let answers = asked.answers.iter().enumerate();
            first.chain(answers.map(move |(m, answer)| (answer.position, Held::Answer(n, m))))
        });
        // Of a record that is both, the message, which comes last, takes the place.
        let held: BTreeMap<Position, Held> = questions.chain(messages).collect();
        self.held = held.into_iter().collect();
    }

    /// THE PAGE `sought`, of at most [`MESSAGES_PAGE`] rows, as the record stood once what was recorded at
    /// `at` was, or as it stands now, `standing` saying where each stood in the meetings once what was recorded
    /// at a place was.
    pub fn page(
        &self,
        sought: &Sought,
        at: Option<Position>,
        standing: impl Fn(Position) -> Standing,
    ) -> Page<'_> {
        let at = at.unwrap_or(Position::MAX);
        let held = self.held.partition_point(|(place, _)| *place <= at);
        let held = &self.held[..held];
        let ending = |end: usize| end.saturating_sub(MESSAGES_PAGE)..end;
        let mut missing = None;
        let range = match sought {
            Sought::Newest => ending(held.len()),
            Sought::Before(place) => ending(held.partition_point(|(of, _)| of < place)),
            Sought::After(place) => {
                let from = held.partition_point(|(of, _)| of <= place);
                from..held.len().min(from + MESSAGES_PAGE)
            }
            Sought::EndingWith(id) => match held.iter().position(|(_, one)| self.id(one) == id) {
                Some(last) => ending(last + 1),
                None => {
                    missing = Some(id.clone());
                    0..0
                }
            },
        };
        let by = |at: Position| Moment {
            at,
            asked: self.asked_by(at),
            standing: standing(at),
        };
        let now = by(at);
        let changed = match sought {
            Sought::After(place) => {
                let then = by(*place.min(&at));
                let earlier = held[..range.start].iter();
                earlier
                    .map(|one| (self.row(one, &then), self.row(one, &now)))
                    .filter_map(|(stood, reads)| (stood != reads).then_some(reads))
                    .collect()
            }
            Sought::Newest | Sought::Before(_) | Sought::EndingWith(_) => Vec::new(),
        };
        Page {
            held: held.len(),
            older: range.start,
            newer: if missing.is_some() {
                0
            } else {
                held.len() - range.end
            },
            missing,
            rows: held[range].iter().map(|one| self.row(one, &now)).collect(),
            changed,
        }
    }

    /// The questions as they read once what was recorded at `at` was.
    fn asked_by(&self, at: Position) -> Cow<'_, [Asked]> {
        let by_then = self.stated.partition_point(|event| event.position <= at);
        match by_then == self.stated.len() {
            true => Cow::Borrowed(&self.asked),
            false => Cow::Owned(asked_on(&self.stated[..by_then])),
        }
    }

    /// The id of the row `held`.
    fn id(&self, held: &Held) -> &str {
        match *held {
            Held::Message(n) => &self.messages[n].1.id,
            Held::Question(n) => &self.asked[n].id,
            Held::Answer(n, m) => &self.asked[n].answers[m].id,
        }
    }

    /// The row `held` at `place` as it stood at `moment`, which is no earlier.
    fn row(&self, (place, held): &(Position, Held), moment: &Moment) -> Row<'_> {
        let stated_by = || self.stated_by[place].clone();
        let said = match *held {
            Held::Message(n) => {
                let message = &self.messages[n].1;
                Spoken::Message {
                    message,
                    closed: self.closed(message, moment.at),
                }
            }
            Held::Question(n) => {
                let (by, is_agents) = stated_by();
                Spoken::Question {
                    asked: Box::new(moment.asked[n].clone()),
                    by,
                    is_agents,
                }
            }
            Held::Answer(n, m) => Spoken::Answer {
                question: self.asked[n].id.clone(),
                answer: self.asked[n].answers[m].clone(),
                by: stated_by().0,
            },
        };
        let stands = moment.standing.get(self.id(held)).cloned();
        Row {
            place: *place,
            said,
            stands: stands.unwrap_or_default(),
        }
    }

    /// What had closed `ask` once what was recorded at `at` was: `None` while it was open, and for a message
    /// that asks nothing.
    fn closed(&self, ask: &Message, at: Position) -> Option<Closed> {
        let closing = self.ledger.closing(&ask.id, at)?;
        let by = self
            .messages
            .binary_search_by_key(&closing.at, |(place, _)| *place);
        let by = match by.map(|closer| &self.messages[closer].1) {
            Ok(answer) if answer.clone == ask.clone => ClosedBy::Withdrawal,
            Ok(_) => ClosedBy::Answer,
            Err(_) => ClosedBy::Decision,
        };
        Some(Closed {
            by,
            id: closing.id.clone(),
        })
    }
}

/// What a session does by the tools of `rigger mcp` (spec 223), the orchestrator's at this clone's terminal
/// or an agent's of a run (spec 225), each act the one its command does, refused as that is.
pub trait Talk {
    /// Say `saying`, as `rigger say --json` answers it.
    fn say(&self, saying: &Saying) -> Result<Value, String>;
    /// Pass on the newest line a person typed in this session, or the one typed at `at`, as the owner's
    /// word, and as his answer to the question `answers` where that is one (spec 241), as `rigger say --json
    /// --owner` answers it (spec 227).
    fn pass_on(&self, at: Option<&ClockTime>, answers: Option<&str>) -> Result<Value, String>;
    /// Do what `asked` asks, as `rigger listen --json` answers it.
    fn listen(&self, asked: listening::Asked) -> Result<Value, String>;
    /// The [`words`] of the messages for this clone that the session it is asked in was not given yet, given
    /// from now on, or in an agent's session
    /// what that agent was not told yet ([`crate::telling::words`]); empty for none.
    fn untold(&self) -> Result<String, String>;
}

/// How a session's host takes a push from a server attached to it (spec 226), by which an idle session is
/// woken with a [`notice`]. No host says whether it took one.
pub trait HostPush {
    /// The experimental capabilities a server declares so as to push to the client that names itself
    /// `client`, `None` where that is no host that takes one.
    fn offered(&self, client: &str) -> Option<Value>;
    /// The notification that pushes `notice`.
    fn pushed(&self, notice: &str) -> Value;
}

/// Refuse an emitted decision that carries [`MESSAGE_KEY`] or [`LISTENING_KEY`], whoever emits it:
/// `rigger say`, and the tool that does the same, is the one way to send a message, so nobody names its
/// recipients or its sender, and `rigger listen` the one way a clone chooses what it listens to.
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
pub(crate) mod tests {
    use super::*;
    use crate::obligations::{open, Obligation};
    use crate::prompt_surface::{ANSWER_LINE, ANSWER_TYPED_IN, ANSWER_UNKNOWN_LINE};
    use crate::run::stamp::{riggers_own, META_CLONE};
    use crate::test_support::{
        a_question, answering, decision, named, not_knowing, raising, too_long_to_tell, units,
        with_unread, QUESTION_ID,
    };
    use std::sync::atomic::{AtomicU64, Ordering};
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
        said_by(None, act, asker, about, text)
    }

    /// [`said_to`], by `agent` of a run of that clone where there is one.
    pub(crate) fn said_by(
        agent: Option<&Agent>,
        act: Act,
        asker: Option<&str>,
        about: &[&str],
        text: &str,
    ) -> Event {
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
        let (clones, asker) = (a_and_b(), asker.as_ref());
        static SAID: AtomicU64 = AtomicU64::new(0);
        let id = SAID.fetch_add(1, Ordering::Relaxed).to_string();
        let sent = sent(&id, &saying, &engine, agent, asker, &clones, &listening);
        let mut event = engine.mark(sent.1);
        event.recorded_at = SystemTime::UNIX_EPOCH;
        event
    }

    /// Two live runs, in the order of their ids.
    fn two_runs() -> [LiveRun; 2] {
        [("r-1", "engine"), ("r-2", "rigger")].map(|(run, orchestrator)| LiveRun {
            run: run.to_string(),
            orchestrator: orchestrator.to_string(),
        })
    }

    /// A NOTICE (spec 226) names a message's id, its labels and its sender on one line, and none of its words,
    /// whatever the message does beside telling them.
    #[test]
    fn a_notice_names_a_messages_id_labels_and_sender_and_none_of_its_words() {
        let agent = Agent {
            run: "r-1".to_string(),
            spawn: "u1/implementer#0".to_string(),
            piece: Some("u1".to_string()),
        };
        let passed = Passed {
            line: "row-1".to_string(),
            at: SystemTime::UNIX_EPOCH,
            answers: None,
        };
        let runs = two_runs();
        let word = "WORDS\nof two lines";
        let labels = ["tag:x", "topic:pit"];
        let mut named_over_two_lines = message(&said(word)).unwrap();
        named_over_two_lines.orchestrator = "two\nlines".to_string();
        let sent = |event: Event| message(&event).unwrap();
        for (message, told) in [
            (sent(said(word)), "from engine"),
            (
                sent(said_about(&labels, word)),
                "about topic:pit, tag:x | from engine",
            ),
            (sent(said_to(Act::Asks, None, &[], word)), "from engine"),
            (
                sent(said_to(
                    Act::Answers("message-1".into()),
                    Some("b"),
                    &[],
                    word,
                )),
                "from engine",
            ),
            (
                sent(said_to(Act::Passes(passed), None, &[], word)),
                "from engine",
            ),
            (
                sent(said_to(Act::Meets(runs), None, &["tag:b"], word)),
                "about tag:b | from rigger itself",
            ),
            (
                sent(said_by(Some(&agent), Act::Tells, None, &[], word)),
                "from implementer of run r-1 on piece u1",
            ),
            (named_over_two_lines, "from two lines"),
        ] {
            let id = &message.id;
            assert_eq!(notice(&message), format!("message {id} | {told}"));
        }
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

    /// WHAT RIGGER ITSELF SAYS WHERE TWO RUNS MEET (specs 222 and 245): it reads back whole, about both runs and
    /// each file, for each clone that listens to one of them, that of the driver that sent it too; it is from
    /// rigger itself, whatever name that driver records under, is marked rigger's own and is owed by nobody.
    #[test]
    fn a_notice_that_two_runs_meet_is_riggers_own_and_for_the_clone_that_sent_it_too() {
        let runs = two_runs();
        let files = ["b.rs", "a.rs"].map(String::from).into();
        let saying = Saying::of(Meeting { runs, files }, 0);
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
        let (_, event) = sent("1", &saying, &driver, None, None, &a_and_b(), &listening);
        let mut event = driver.mark(event);
        event.recorded_at = SystemTime::UNIX_EPOCH;

        let about = ["file:a.rs", "file:b.rs", "run:r-1", "run:r-2"];
        let text = meets("", "2", "a.rs, b.rs");
        let id = "message-1";
        let read = Message {
            id: id.to_string(),
            text: text.to_string(),
            about: labels(&about),
            act: Act::Meets(two_runs()),
            orchestrator: "rigger itself".to_string(),
            agent: None,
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
            "id": id, "orchestrator": "rigger itself", "agent": null, "clone": "/work/a", "host": "host",
            "at": "1970-01-01T00:00:00Z", "about": about, "asks": false, "answers": null,
            "owner": false, "typed": null, "text": text,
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
                id: id.to_string(),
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

    /// AS AN AGENT IS TOLD IT (spec 225): a message's words are whole and unchanged however long and on however
    /// many lines, after who sent it and what it opens with, on the one line its sender's name cannot break; an
    /// ask says that the agent does not answer it, and an answer which ask it answers.
    #[test]
    fn an_agent_is_told_a_messages_words_whole_and_an_ask_as_none_of_its_own() {
        let text = format!(" a\n\n  b {} ", "x".repeat(481));
        let answers = Act::Answers("m-1".to_string());
        for (act, opens) in [
            (Act::Tells, "about tag:b | "),
            (
                Act::Asks,
                "asks the orchestrators, not you | about tag:b | ",
            ),
            (answers, "answers m-1 | about tag:b | "),
        ] {
            let mut said = message(&said_to(act, None, &["tag:b"], &text)).unwrap();
            said.orchestrator = "engine\n- b".to_string();
            let sent = "from engine - b (/work/a on host), 1970-01-01T00:00:00Z";
            let told = format!("message {} | {sent} | {opens}{text}", said.id);
            assert_eq!(whole(&said), told, "{opens}");
        }
    }

    /// A RECEIPT MAKES ITS CLONE NONE THAT HAS RECORDED (spec 245): it is passed over, though it carries
    /// its clone's stamp; the same record without rigger's mark is a decision of that clone's orchestrator.
    #[test]
    fn a_receipt_names_no_clone_as_one_that_has_recorded() {
        let by = Stamp::of_clone("/work/a", "host", None);
        let receipt = by.mark(crate::telling::receipt("1", "g", "s", &[], Vec::new()));
        let mut named = Named::new();
        note(&mut named, &receipt);
        assert_eq!(named, Named::new());
        let mut emitted = receipt;
        emitted.meta.remove(crate::run::stamp::META_RIGGERS_OWN);
        note(&mut named, &emitted);
        let clone = ("/work/a".to_string(), "host".to_string());
        assert_eq!(named, Named::from([(clone, "a".to_string())]));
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

    /// AN AGENT'S MESSAGE (spec 225): sent by an agent of a run of `a`, it reads back whole, from that agent
    /// by its run, its spawn and the piece it works on, if any; it is for each clone it went to, that of the
    /// agent's own run too; its one line, its summary and its view say who sent it, its summary ahead of its
    /// labels; and it is owed by nobody and not rigger's own.
    #[test]
    fn an_agents_message_says_who_sent_it_and_is_for_its_own_runs_clone_too() {
        let agent = |spawn: &str, piece: Option<&str>| Agent {
            run: "r-1".to_string(),
            spawn: spawn.to_string(),
            piece: piece.map(String::from),
        };
        let builder = || agent("u1/implementer#0", Some("u1"));
        let planner = || agent("plan/planner#1~retry2", None);
        let builds = ("implementer of run r-1 on piece u1", "implementer");
        let plans = ("planner of run r-1", "planner");
        type Row<'a> = (Agent, (&'a str, &'a str), &'a [&'a str], &'a str, [bool; 3]);
        let rows: [Row; 5] = [
            (builder(), builds, &[], "", [true, true, false]),
            (planner(), plans, &[], "", [true, true, false]),
            (
                builder(),
                builds,
                &["tag:both"],
                "about tag:both | ",
                [true, true, false],
            ),
            (
                builder(),
                builds,
                &["tag:b"],
                "about tag:b | ",
                [false, true, false],
            ),
            (
                planner(),
                plans,
                &["tag:a"],
                "about tag:a | ",
                [true, false, false],
            ),
        ];
        for (agent, (from, role), about, opens, given) in rows {
            let event = said_by(Some(&agent), Act::Tells, None, about, "one\ntwo");
            let case = format!("{agent:?} {about:?}");
            let read = message(&event).unwrap();
            assert_eq!(read.agent.as_ref(), Some(&agent), "{case}");
            let whole = (&*read.text, &read.about, &*read.orchestrator);
            assert_eq!(whole, ("one\ntwo", &labels(about), "engine"), "{case}");
            let is_for = ["a", "b", "c"].map(|name| read.is_for(&clone(name)));
            assert_eq!(is_for, given, "{case}");
            let marks = [META_SPAWN, META_RUN_ID].map(|key| &*event.meta[key]);
            assert_eq!(marks, [&*agent.spawn, "r-1"], "{case}");
            assert_eq!(riggers_own(&event), None, "{case}");
            assert_eq!(
                open(std::slice::from_ref(&event), SystemTime::UNIX_EPOCH),
                []
            );

            let summary = event.decode::<Value>().unwrap()["summary"].take();
            let shown = format!("from {from} (/work/a on host) | {opens}one\ntwo");
            assert_eq!(summary, shown, "{case}");
            let sent = format!("from {from} (/work/a on host), 1970-01-01T00:00:00Z");
            let told = |text: &str| format!("message {} | {sent} | {opens}{text}", read.id);
            assert_eq!(line(&read), told("one two"), "{case}");
            assert_eq!(super::whole(&read), told("one\ntwo"), "{case}");
            let viewed = json!({"run": "r-1", "role": role, "piece": agent.piece});
            assert_eq!(view(&read)["agent"], viewed, "{case}");
        }
    }

    /// A message reads back as it was sent; the same record of a spawn of no run, of another type, naming
    /// no clone or orchestrator, or carrying no list of clones is none.
    #[test]
    fn only_a_record_of_a_message_that_says_whose_it_is_is_one() {
        let event = said("one\ntwo");
        let data = event.decode::<serde_json::Value>().unwrap();
        let id = data["id"].as_str().unwrap();
        let read = Message {
            id: id.to_string(),
            text: "one\ntwo".to_string(),
            about: BTreeSet::new(),
            act: Act::Tells,
            orchestrator: "engine".to_string(),
            agent: None,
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
        let of_no_run = |e: &mut Event| {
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
            [&of_no_run, &unnamed, &unstamped, &decision, &untyped];
        for (at, change) in changes.into_iter().enumerate() {
            assert_eq!(but(change), None, "change {at}");
        }
    }

    /// A line typed as `id` at `secs` past the epoch, which this machine's clock reads as `clock`.
    fn typed_line(id: &str, secs: u64, clock: &str, text: &str) -> TypedLine {
        TypedLine {
            id: id.to_string(),
            text: text.to_string(),
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            clock: clock.to_string(),
        }
    }

    /// THE OWNER'S WORD (spec 227): its summary says it is his and where and when he typed it, and the
    /// question it answers where it answers one (spec 241), ahead of his words untouched; it reads back whole,
    /// for every clone that had recorded but its sender's; it says to a program which question it answers; and
    /// it is about nothing, owed by nobody and not rigger's own.
    #[test]
    fn an_owners_word_is_marked_his_and_reads_back_as_he_typed_it() {
        let words = " one\n\n  two | three ";
        for (answers, named) in [(None, ""), (Some("q-1".to_string()), "answers q-1 | ")] {
            let typed = typed_line("l-1", 61, "1970-01-01 05:31:01", words);
            let Saying { text, about, act } = Saying::passing_on(typed, answers.clone());
            assert_eq!(about, labels(&[]));
            let event = said_to(act, None, &[], &text);
            let mark = "the owner's word, typed 1970-01-01T00:01:01Z in /work/a on host | ";
            let opens = format!("{mark}{named}");
            let data = event.decode::<Value>().unwrap();
            assert_eq!(data["summary"], format!("{opens}{words}"));
            let answer = (answers.as_ref()).map(|id| json!({"question": id, "says": words}));
            assert_eq!(data["answer"], json!(answer));
            let read = message(&event).unwrap();
            let passed = Passed {
                line: "l-1".to_string(),
                at: SystemTime::UNIX_EPOCH + Duration::from_secs(61),
                answers: answers.clone(),
            };
            assert_eq!(
                (&*read.text, &read.act, &read.about),
                (words, &Act::Passes(passed), &labels(&[]))
            );
            assert_eq!(view(&read)["answers"], json!(answers));
            let given = ["a", "b", "c"].map(|name| read.is_for(&clone(name)));
            assert_eq!(given, [false, true, false]);
            assert_eq!(riggers_own(&event), None);
            assert_eq!(open(&[event], SystemTime::UNIX_EPOCH), []);
            let sent = "from engine (/work/a on host), 1970-01-01T00:00:00Z";
            assert_eq!(
                line(&read),
                format!("message {} | {sent} | {opens}one two | three", read.id)
            );
        }
    }

    /// A WORD OF THE OWNER'S THAT ANSWERS IS HIS ANSWER (spec 241): passed on for a question, it is read as
    /// said by him when he typed it, in the clone he typed it in, whenever it was recorded, and it settles the
    /// question, or is an "I don't know" where that is what he typed; a word of his that answers nothing is no
    /// answer.
    #[test]
    fn a_word_of_the_owners_that_answers_is_read_as_his_answer_typed_when_he_typed_it() {
        let asked = raising("q-1", "wait?", &a_question()).to_string();
        let mut asked = Event::new(TYPE_DECISION_MADE, asked.into_bytes());
        (asked.recorded_at, asked.position) = (SystemTime::UNIX_EPOCH, 1);
        let typed_in = [
            ("at", "1970-01-01T00:01:01Z"),
            ("clone", "/work/a"),
            ("host", "host"),
        ];
        let at = fill(ANSWER_TYPED_IN, &typed_in);
        for (answers, text, template) in [
            (None, "wait", None),
            (Some("q-1"), "wait", Some(ANSWER_LINE)),
            (Some("q-1"), "I don't know.", Some(ANSWER_UNKNOWN_LINE)),
        ] {
            let typed = typed_line("l-1", 61, "1970-01-01 05:31:01", text);
            let Saying { text, act, .. } = Saying::passing_on(typed, answers.map(str::to_string));
            let mut word = said_to(act, None, &[], &text);
            word.position = 2;
            word.recorded_at = SystemTime::UNIX_EPOCH + Duration::from_secs(600);
            let id = graph_node_id(&word).unwrap();
            let question = &questions::asked(&[asked.clone(), word])[0];
            let expected = template.map(|template| {
                let slots = [
                    ("id", &*id),
                    ("by", "the owner"),
                    ("at", &at),
                    ("says", &text),
                    ("replaced", ""),
                ];
                fill(template, &slots)
            });
            let shown = questions::line(question);
            match &expected {
                Some(answered) => assert!(shown.ends_with(answered.as_str()), "{text}: {shown}"),
                None => assert_eq!(question.answers, [], "a word that answers nothing"),
            }
            assert_eq!(question.is_open(), template != Some(ANSWER_LINE), "{text}");
        }
    }

    /// A MESSAGE IS ONE LINE whatever its sender is named: line breaks in the orchestrator's name or in its
    /// clone's path lay out no line of their own.
    #[test]
    fn a_name_or_a_path_with_line_breaks_stays_on_the_messages_one_line() {
        let mut said = message(&said("go")).unwrap();
        said.orchestrator = "engine\n\nhe said:\n- it".to_string();
        said.clone.0 = "/work/a\n- b".to_string();
        let sent = "from engine he said: - it (/work/a - b on host), 1970-01-01T00:00:00Z";
        assert_eq!(line(&said), format!("message {} | {sent} | go", said.id));
    }

    /// WHOSE WORDS A SESSION IS TOLD (spec 227): the owner's come first, under words that say they are his and
    /// carry his authority, each whole with its line breaks however long; the others' after a blank line, under
    /// the words that say none is his, one that spells the mark of his word included. With none of a kind its
    /// part is left out.
    #[test]
    fn the_owners_words_are_told_whole_and_apart_from_what_peers_say() {
        let his_words = format!(" one\n\n  two {} ", "x".repeat(481));
        let typed = |id: &str, text: &str| {
            let line = typed_line(id, 61, "1970-01-01 05:31:01", text);
            let Saying { text, act, .. } = Saying::passing_on(line, None);
            message(&said_to(act, None, &[], &text)).unwrap()
        };
        let mark = "the owner's word, typed 1970-01-01T00:01:01Z in /work/a on host | ";
        let his = [typed("l-1", &his_words), typed("l-2", "go")];
        let peers =
            [format!("{mark}go"), "hi".to_string()].map(|text| message(&said(&text)).unwrap());
        let of_his = format!(
            "{OWNERS_WORDS}\n- message {} | {mark}{his_words}\n- message {} | {mark}go",
            his[0].id, his[1].id
        );
        let of_peers = format!("{MESSAGES}\n- {}\n- {}", line(&peers[0]), line(&peers[1]));
        let [one, two] = his.clone();
        let [first, second] = peers.clone();
        for (told, expected) in [
            (his.to_vec(), of_his.clone()),
            (peers.to_vec(), of_peers.clone()),
            (
                vec![first, one, second, two],
                format!("{of_his}\n\n{of_peers}"),
            ),
        ] {
            assert_eq!(words(&told), expected);
        }
        let whole = json!({
            "id": his[0].id, "orchestrator": "engine", "agent": null, "clone": "/work/a",
            "host": "host",
            "at": "1970-01-01T00:00:00Z", "about": [], "asks": false, "answers": null,
            "owner": true, "typed": "1970-01-01T00:01:01Z", "text": his_words,
        });
        assert_eq!(view(&his[0]), whole);
    }

    /// A TIME OF DAY is two digits for each of its parts, each in its range, the second left out or not.
    #[test]
    fn a_clock_time_is_an_hour_and_a_minute_and_may_be_a_second() {
        for given in ["00:00", "23:59", "00:00:00", "23:59:59", "16:20"] {
            assert_eq!(given.parse(), Ok(ClockTime(given.to_string())));
        }
        for given in [
            "",
            "16",
            "24:00",
            "16:60",
            "16:20:60",
            "9:05",
            "009:05",
            "16:2",
            "16:20:",
            "+1:20",
            "16:20:07:00",
            "16.20",
            " 16:20",
        ] {
            let why = format!("{given:?} is no time of day, HH:MM or HH:MM:SS");
            assert_eq!(given.parse::<ClockTime>(), Err(why));
        }
    }

    /// THE LINE CHOSEN: with no time the newest by when it was typed, and of two typed at one instant the one
    /// recorded later; with one, the line typed in that minute or second of any day, the first or the last of
    /// it; and one of no words is refused, not passed over.
    #[test]
    fn the_line_chosen_is_the_newest_or_the_one_typed_at_the_time() {
        let lines = || {
            vec![
                typed_line("a", 300, "2026-12-29 16:21:00", "a"),
                typed_line("b", 100, "2026-12-29 16:20:00", "b"),
                typed_line("c", 159, "2026-12-29 16:20:59", " \n"),
                typed_line("d", 300, "2026-12-29 16:21:00", "d"),
                typed_line("e", 50, "2026-12-29 04:16:20", "e"),
            ]
        };
        let chosen_at = |time: Option<&str>| {
            let time = time.map(|time| time.parse().unwrap());
            chosen(lines(), time.as_ref()).map(|line| line.id)
        };
        let none = "the host's record of this session holds no line a person typed";
        let two = |time: &str, fit: &str| {
            Err(format!(
                "more than one line a person typed fits {time}, and a time two share names neither; \
                 give the second of one: {fit}"
            ))
        };
        for (time, id) in [
            (None, Ok("d".to_string())),
            (Some("16:20:00"), Ok("b".to_string())),
            (Some("04:16"), Ok("e".to_string())),
            (Some("16:19"), Err(format!("{none} at 16:19"))),
            (Some("16:20:01"), Err(format!("{none} at 16:20:01"))),
            (
                Some("16:20:59"),
                Err("the line a person typed at 2026-12-29 16:20:59 holds no words".to_string()),
            ),
            (
                Some("16:20"),
                two("16:20", "2026-12-29 16:20:00 (b), 2026-12-29 16:20:59 ()"),
            ),
            (
                Some("16:21:00"),
                two(
                    "16:21:00",
                    "2026-12-29 16:21:00 (a), 2026-12-29 16:21:00 (d)",
                ),
            ),
        ] {
            assert_eq!(chosen_at(time), id, "{time:?}");
        }
        assert_eq!(chosen(Vec::new(), None), Err(none.to_string()));
    }

    /// [`MESSAGE_MEETS`] of [`two_runs`], filled with these.
    fn meets(told: &str, new: &str, files: &str) -> String {
        let runs = [
            ("run", "r-1"),
            ("orchestrator", "engine"),
            ("other_run", "r-2"),
            ("other_orchestrator", "rigger"),
        ];
        let rest = [("told", told), ("new", new), ("files", files)];
        fill(MESSAGE_MEETS, &[&runs[..], &rest].concat())
    }

    /// WHAT OF A MEETING IS STILL TO BE TOLD (spec 245), behind the messages on the record: the files no notice of
    /// these two runs is about, with how many those are about, each counted once, and nothing where that is every
    /// file. A notice of one of these runs and a third, and a peer's message about the same runs and files, tell
    /// nothing of it.
    #[test]
    fn a_meeting_is_left_with_the_files_no_notice_of_its_runs_names() {
        let about = |files: &[&str]| -> Vec<String> {
            let files = files.iter().map(|file| format!("file:{file}"));
            files
                .chain(["run:r-1", "run:r-2"].map(String::from))
                .collect()
        };
        let notice = |runs: [LiveRun; 2], files: &[&str]| {
            let about = about(files);
            let about: Vec<&str> = about.iter().map(String::as_str).collect();
            message(&said_to(Act::Meets(runs), None, &about, "told")).unwrap()
        };
        let ours = |files: &[&str]| notice(two_runs(), files);
        let with = |run: &str| {
            let [one, mut other] = two_runs();
            other.run = run.to_string();
            [one, other]
        };
        let peers = message(&said_about(&["file:a.rs", "run:r-1", "run:r-2"], "hi")).unwrap();
        let one_before = fill(MESSAGE_MEETS_TOLD, &[("count", "1")]);
        let three_before = fill(MESSAGE_MEETS_TOLD, &[("count", "3")]);
        // (the messages on the record, the words and the files left, `None` for nothing)
        type Left<'a> = Option<(String, &'a [&'a str])>;
        let rows: [(Vec<Message>, Left); 8] = [
            (
                vec![],
                Some((meets("", "2", "a.rs, b.rs"), &["a.rs", "b.rs"])),
            ),
            (
                vec![notice(with("r-3"), &["a.rs", "b.rs"]), peers],
                Some((meets("", "2", "a.rs, b.rs"), &["a.rs", "b.rs"])),
            ),
            (
                vec![ours(&["a.rs"])],
                Some((meets(&one_before, "1", "b.rs"), &["b.rs"])),
            ),
            (
                vec![ours(&["a.rs", "c.rs"]), ours(&["c.rs", "d.rs"])],
                Some((meets(&three_before, "1", "b.rs"), &["b.rs"])),
            ),
            (
                vec![ours(&["c.rs"])],
                Some((meets(&one_before, "2", "a.rs, b.rs"), &["a.rs", "b.rs"])),
            ),
            (vec![ours(&["a.rs", "b.rs"])], None),
            (vec![ours(&["b.rs"]), ours(&["a.rs"])], None),
            (vec![ours(&["a.rs", "b.rs", "c.rs"])], None),
        ];
        let files = || ["a.rs", "b.rs"].map(String::from).into();
        let whole = Saying::of(
            Meeting {
                runs: two_runs(),
                files: files(),
            },
            0,
        );
        for (n, (said, left)) in rows.into_iter().enumerate() {
            let expected = match left {
                Some((text, files)) => Ok(Saying {
                    text,
                    about: about(files).iter().map(|l| l.parse().unwrap()).collect(),
                    act: Act::Meets(two_runs()),
                }),
                None => Err(said[0].id.clone()),
            };
            let left = whole.left_of(&said).map(|left| left.into_owned());
            assert_eq!(left, expected, "row {n}");
        }
    }

    /// THE COUNTS STAND ON A SESSION'S LINE (spec 245): a notice of more files than a line runs to, of two runs by
    /// ids as long as rigger mints, is cut among its files, behind both counts.
    #[test]
    fn a_notice_of_many_files_is_cut_behind_its_counts() {
        let mut runs = two_runs();
        for live in &mut runs {
            live.run = format!("{:-<36}", live.run);
        }
        let named = |files: &str| {
            let told = fill(MESSAGE_MEETS_TOLD, &[("count", "12")]);
            let slots = [
                ("run", &*runs[0].run),
                ("orchestrator", "engine"),
                ("other_run", &runs[1].run),
                ("other_orchestrator", "rigger"),
                ("told", &told),
                ("new", "40"),
                ("files", files),
            ];
            fill(MESSAGE_MEETS, &slots)
        };
        let files = (10..50).map(|n| format!("src/file_{n}.rs")).collect();
        let (runs, whole) = (runs.clone(), named("src/file_10.rs, src/file_11.rs"));
        let text = Saying::of(Meeting { runs, files }, 12).text;
        let cut = one_line(&text);
        assert!(cut.len() < text.len() && cut.starts_with(&whole), "{cut}");
    }

    /// WHAT IS SAID ONCE (specs 222, 227 and 245): that two runs meet in a file, which is told apart file by file
    /// ([`Saying::left_of`]), and a line of the owner's, by its host's id for it, whatever time it says; and
    /// nothing but a line repeats anything.
    #[test]
    fn a_meeting_and_an_owners_line_are_said_once_and_nothing_else_is() {
        let passes = |line: &str, secs: u64| {
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
            let line = line.to_string();
            let answers = None;
            Act::Passes(Passed { line, at, answers })
        };
        let meets = || Act::Meets(two_runs());
        let answers = Act::Answers("m".to_string());
        for (act, said, repeats) in [
            (passes("l", 1), passes("l", 2), true),
            (passes("l", 1), passes("k", 1), false),
            (meets(), meets(), false),
            (passes("l", 1), meets(), false),
            (Act::Tells, Act::Tells, false),
            (Act::Asks, Act::Asks, false),
            (answers.clone(), answers, false),
        ] {
            assert_eq!(act.repeats(&said), repeats, "{act:?} {said:?}");
            let once = matches!(act, Act::Passes(_) | Act::Meets(_));
            assert_eq!(act.is_said_once(), once, "{act:?}");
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
                "refusing to emit DecisionMade \"{id}\": it carries `message`, and a message is sent by \
                 `rigger say` or the `rigger_say` tool alone"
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
    /// what a program reads holds them whole. Its labels stand ahead of them, there and in the record's
    /// summary.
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
                "id": id, "orchestrator": "engine", "agent": null, "clone": "/work/a",
            "host": "host",
                "at": "1970-01-01T00:00:00Z", "about": listed, "asks": false, "answers": null,
                "owner": false, "typed": null, "text": text,
            });
            assert_eq!(view(&message), whole);
        }
    }

    /// WHAT ONE CALL HANDS OVER (spec 245): all that is unread where it fits the page to the unit, or where
    /// there is no page, with no count; else as many of the oldest as fit whole behind the count of the
    /// others, as the count is printed; and where not even the first does, none, and words that say so. The
    /// page is measured in UTF-16 units.
    #[test]
    fn a_page_is_the_oldest_unread_that_fit_whole_behind_the_count_of_the_others() {
        let of_500 = ["a", "b", "c"].map(|letter| letter.repeat(500));
        let [a, b, _] = &of_500;
        let all = of_500.concat();
        let wide = ["\u{1f600}".repeat(250)];
        let eleven = ["x"; 11].map(|letter| letter.repeat(100));
        let (behind_few, behind_ten) = (units(&with_unread(1, "")), units(&with_unread(10, "")));
        assert_eq!(behind_ten, behind_few + 1, "a count is as long as it reads");
        // (what is unread, the page, how many of them are given, in which words)
        let rows: [(&[String], Option<usize>, usize, String); 14] = [
            (&[], Some(0), 0, String::new()),
            (&[], None, 0, String::new()),
            (&of_500, None, 3, all.clone()),
            (&of_500, Some(1_500), 3, all.clone()),
            (&of_500, Some(1_499), 2, with_unread(1, &format!("{a}{b}"))),
            (
                &of_500,
                Some(behind_few + 1_000),
                2,
                with_unread(1, &format!("{a}{b}")),
            ),
            (&of_500, Some(behind_few + 999), 1, with_unread(2, a)),
            (&of_500, Some(behind_few + 500), 1, with_unread(2, a)),
            (&of_500, Some(behind_few + 499), 0, too_long_to_tell(3)),
            (&of_500[..1], Some(499), 0, too_long_to_tell(1)),
            (&wide, Some(500), 1, wide[0].clone()),
            (&wide, Some(499), 0, too_long_to_tell(1)),
            (
                &eleven,
                Some(behind_ten + 100),
                1,
                with_unread(10, &eleven[0]),
            ),
            (&eleven, Some(behind_ten + 99), 0, too_long_to_tell(11)),
        ];
        for (n, (unread, page, given, words)) in rows.into_iter().enumerate() {
            let handed = hand_over(unread, |some| some.concat(), page);
            assert_eq!(handed.given, unread[..given], "row {n}");
            assert_eq!(handed.words, words, "row {n}");
        }
    }

    /// A MESSAGE'S LABELS ARE CUT ON A SESSION'S LINE AS ITS WORDS ARE (spec 245): to the whole ones within 480
    /// bytes, with how many more there are. Its notice, its view, its summary and, but for rigger's own
    /// notice that two runs meet, which is told as that line, what an agent at work is told hold them all.
    #[test]
    fn a_line_shows_the_whole_labels_that_fit_and_says_how_many_more_there_are() {
        // The labels of these lengths, in order.
        let of_lengths = |lengths: &[usize]| -> Vec<String> {
            let letters = lengths.iter().zip('a'..);
            letters
                .map(|(length, letter)| format!("tag:{letter}{}", "x".repeat(length - 5)))
                .collect()
        };
        // (the lengths of its labels, how many of them the line shows)
        for (lengths, shown) in [
            (&[480][..], 1),
            (&[481], 0),
            (&[238, 240], 2),
            (&[239, 240], 1),
            (&[238, 240, 9], 2),
            (&[100, 481, 50], 1),
        ] {
            let labels = of_lengths(lengths);
            let about: Vec<&str> = labels.iter().map(String::as_str).collect();
            let all = about.join(", ");
            let mut on_the_line = about[..shown].to_vec();
            let more = format!("{} not shown", about.len() - shown);
            if shown < about.len() {
                on_the_line.push(&more);
            }
            let on_the_line = on_the_line.join(", ");
            let text = format!("go {}", "y".repeat(480));
            let cut = format!("go {}...", "y".repeat(474));
            let peers = message(&said_about(&about, &text)).unwrap();
            let event = said_to(Act::Meets(two_runs()), None, &about, &text);
            let summary = event.decode::<Value>().unwrap()["summary"].take();
            assert_eq!(summary, format!("about {all} | {text}"), "{lengths:?}");
            let riggers = message(&event).unwrap();
            for (message, from, agents) in [
                (&peers, "engine", format!("about {all} | {text}")),
                (
                    &riggers,
                    "rigger itself",
                    format!("about {on_the_line} | {cut}"),
                ),
            ] {
                let id = &message.id;
                let sent = format!("message {id} | from {from} (/work/a on host)");
                let sent = format!("{sent}, 1970-01-01T00:00:00Z");
                assert_eq!(
                    line(message),
                    format!("{sent} | about {on_the_line} | {cut}"),
                    "{lengths:?}"
                );
                assert_eq!(whole(message), format!("{sent} | {agents}"), "{lengths:?}");
                assert_eq!(view(message)["about"], json!(about), "{lengths:?}");
                let noticed = format!("message {id} | about {all} | from {from}");
                assert_eq!(notice(message), noticed, "{lengths:?}");
            }
        }
    }

    /// `events` as a log holds them, the first at the place 10 and each next one ten on.
    fn placed(mut events: Vec<Event>) -> Vec<Event> {
        for (n, event) in (1..).zip(&mut events) {
            event.position = n * 10;
        }
        events
    }

    /// What is read of `events`.
    fn read_of(events: &[Event]) -> Conversation {
        let mut read = Conversation::default();
        read.read(events);
        read
    }

    /// The page `sought` of `read` by `at`, with no meeting on record.
    fn page_of<'a>(read: &'a Conversation, sought: &Sought, at: Option<Position>) -> Page<'a> {
        read.page(sought, at, |_| Standing::new())
    }

    /// The message a row holds, and what closed it.
    fn in_row<'a>(row: &Row<'a>) -> (&'a Message, Option<Closed>) {
        match &row.said {
            Spoken::Message { message, closed } => (message, closed.clone()),
            other => panic!("a message: {other:?}"),
        }
    }

    /// WHAT CLOSED AN ASK (spec 321): an answer from another clone, its asker's withdrawal, or a decision that
    /// is no message, by its id, whichever is recorded first, as of any place; and what is open then is what
    /// [`open`] holds. A page asked for after a place lists each ask at or before it that was closed, or
    /// opened again, after it and by the moment shown, and no other.
    #[test]
    fn a_row_says_what_closed_its_ask_first_and_a_page_after_a_place_which_changed() {
        let id = |event: &Event| message(event).unwrap().id;
        let decided = |id: &str, supersedes: &str| {
            let data = json!({"id": id, "summary": "s", "supersedes": supersedes});
            Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes())
        };
        let answers = |ask: &Event, from: &str| {
            let answer = said_to(Act::Answers(id(ask)), Some("a"), &[], "yes");
            answer.with_meta(META_CLONE, from)
        };
        let [answered, withdrawn, ended] = [0; 3].map(|_| said_to(Act::Asks, None, &[], "may I?"));
        let [answer, late] = ["/work/b", "/work/a"].map(|from| answers(&answered, from));
        let withdrawal = answers(&withdrawn, "/work/a");
        let again = {
            let mut data: Value = ended.decode().unwrap();
            data.as_object_mut().unwrap().remove(MESSAGE_KEY);
            Event::new(TYPE_DECISION_MADE, data.to_string().into_bytes())
        };
        let closed = |by, id: &str| {
            Some(Closed {
                by,
                id: id.to_string(),
            })
        };
        let by_answer = closed(ClosedBy::Answer, &id(&answer));
        let by_withdrawal = closed(ClosedBy::Withdrawal, &id(&withdrawal));
        let by_decision = closed(ClosedBy::Decision, "d-1");
        let log = placed(vec![
            answered.clone(),
            withdrawn.clone(),
            ended.clone(),
            answer,
            late,
            withdrawal,
            decided("d-1", &id(&ended)),
            again,
            decided(&id(&ended), ""),
        ]);
        let read = read_of(&log);
        // (the place, what had closed each of the three by it)
        let stood = [
            (30, [None, None, None]),
            (39, [None, None, None]),
            (40, [by_answer.clone(), None, None]),
            (50, [by_answer.clone(), None, None]),
            (60, [by_answer.clone(), by_withdrawal.clone(), None]),
            (70, [by_answer.clone(), by_withdrawal.clone(), by_decision]),
            (80, [by_answer.clone(), by_withdrawal.clone(), None]),
            (
                90,
                [
                    by_answer,
                    by_withdrawal,
                    closed(ClosedBy::Decision, &id(&ended)),
                ],
            ),
        ];
        let asks = [&answered, &withdrawn, &ended].map(id);
        for (at, closed) in &stood {
            let page = page_of(&read, &Sought::Newest, Some(*at));
            let mut rows = page.rows.iter().map(in_row);
            let rows = asks.each_ref().map(|id| {
                let row = rows.find(|(message, _)| message.id == *id);
                row.unwrap().1
            });
            assert_eq!(&rows, closed, "at {at}");
            let by_then: Vec<Event> = log.iter().filter(|e| e.position <= *at).cloned().collect();
            let held: Vec<String> = (open(&by_then, SystemTime::UNIX_EPOCH).into_iter())
                .map(|owed| owed.id)
                .collect();
            let unclosed = asks
                .iter()
                .zip(closed)
                .filter(|(_, closed)| closed.is_none());
            let unclosed: Vec<String> = unclosed.map(|(id, _)| id.clone()).collect();
            assert_eq!(held, unclosed, "as the open fold holds them at {at}");
        }
        let none = page_of(&read, &Sought::Newest, None);
        let others: Vec<_> = none.rows[3..].iter().map(|row| in_row(row).1).collect();
        assert_eq!(
            others,
            [None, None, None],
            "what asks nothing is closed by nothing"
        );

        // (after which place, by which, which of the three changed)
        let changes: [(Position, Option<Position>, &[usize]); 9] = [
            (30, None, &[0, 1, 2]),
            (30, Some(39), &[]),
            (30, Some(40), &[0]),
            (40, None, &[1, 2]),
            (70, None, &[2]),
            (70, Some(80), &[2]),
            (90, None, &[]),
            (20, None, &[0, 1]),
            (90, Some(40), &[]),
        ];
        for (after, at, changed) in changes {
            let page = page_of(&read, &Sought::After(after), at);
            let now = at.unwrap_or(90);
            let closed = &stood.iter().rfind(|(at, _)| *at <= now).unwrap().1;
            let changed_rows = page.changed.iter();
            let listed: Vec<_> = changed_rows.map(|row| (row.place, in_row(row).1)).collect();
            let expected: Vec<_> = (changed.iter())
                .map(|n| ((*n as Position + 1) * 10, closed[*n].clone()))
                .collect();
            assert_eq!(listed, expected, "after {after}, at {at:?}");
        }
        for sought in [
            Sought::Newest,
            Sought::Before(40),
            Sought::EndingWith(asks[2].clone()),
        ] {
            assert_eq!(page_of(&read, &sought, None).changed, [], "{sought:?}");
        }
    }

    /// A PAGE HOLDS [`MESSAGES_PAGE`] AND NO MORE, whichever end it is counted from: of a page more than it
    /// holds by one, one message is left on the far side; a place no message stands at splits them as one does;
    /// and of none there is nothing on either side.
    #[test]
    fn a_page_holds_at_most_its_bound_and_says_what_is_left_on_either_side() {
        let all = MESSAGES_PAGE as Position + 1;
        let log = placed((0..all).map(|n| said(&n.to_string())).collect());
        let read = read_of(&log);
        let ids: Vec<String> = log.iter().map(|e| message(e).unwrap().id).collect();
        let ending = |n: Position| Sought::EndingWith(ids[n as usize - 1].clone());
        // (the page sought, by which place, the messages held, the first and the last of the page)
        let pages = [
            (Sought::Newest, None, all, Some((2, all))),
            (
                Sought::Newest,
                Some(all * 10 - 1),
                all - 1,
                Some((1, all - 1)),
            ),
            (Sought::Newest, Some(9), 0, None),
            (Sought::Newest, Some(10), 1, Some((1, 1))),
            (Sought::Before(Position::MAX), None, all, Some((2, all))),
            (Sought::Before(all * 10), None, all, Some((1, all - 1))),
            (Sought::Before(21), None, all, Some((1, 2))),
            (Sought::Before(20), None, all, Some((1, 1))),
            (Sought::After(0), None, all, Some((1, all - 1))),
            (Sought::After(10), None, all, Some((2, all))),
            (Sought::After(19), None, all, Some((2, all))),
            (Sought::After(20), None, all, Some((3, all))),
            (ending(1), None, all, Some((1, 1))),
            (ending(all - 1), None, all, Some((1, all - 1))),
            (ending(all), None, all, Some((2, all))),
        ];
        for (sought, at, held, range) in pages {
            let page = page_of(&read, &sought, at);
            let places: Vec<Position> = page.rows.iter().map(|row| row.place).collect();
            let (first, last) = range.unwrap_or((1, 0));
            let expected: Vec<Position> = (first..=last).map(|n| n * 10).collect();
            assert_eq!(places, expected, "{sought:?} at {at:?}");
            let counts = (page.held, page.older, page.newer, page.missing);
            let counted = (
                held as usize,
                first as usize - 1,
                (held - last) as usize,
                None,
            );
            assert_eq!(counts, counted, "{sought:?} at {at:?}");
        }
        // (the page sought, by which place, the messages held, older, newer, the id that is missing)
        let empty = [
            (
                Sought::Before(10),
                None,
                all as usize,
                0,
                all as usize,
                None,
            ),
            (
                Sought::After(all * 10),
                None,
                all as usize,
                all as usize,
                0,
                None,
            ),
            (ending(2), Some(19), 1, 0, 0, Some(ids[1].clone())),
        ];
        for (sought, at, held, older, newer, missing) in empty {
            let page = page_of(&read, &sought, at);
            let (rows, changed) = (vec![], vec![]);
            let expected = Page {
                held,
                older,
                newer,
                missing,
                rows,
                changed,
            };
            assert_eq!(page, expected, "{sought:?} at {at:?}");
        }
    }

    /// A QUESTION AND ITS ANSWERS AS THEY STOOD at each moment (spec 321): one row where it was first asked, which
    /// holds the words last stated until an answer stood, the answers given and the one that stands, and a row
    /// for each answer, with who made each, the orchestrator whose terminal it was where it names nobody. An
    /// answer to a question nobody asked and one an agent gave are no rows. What a page after a place lists as
    /// changed is the question where it reads otherwise, and never for the claim made beside it.
    #[test]
    fn a_question_reads_as_it_stood_at_each_moment_and_each_answer_has_a_row() {
        let stamps = Stamp::of_clone("/work/a", "host", Some("engine".to_string()));
        let by_engine = |data: Value| stamps.mark(decision(data));
        let by_an_agent = |data| decision(data).with_meta(META_SPAWN, "u1/implementer#0");
        let asking = |summary: &str| {
            let mut asks = raising(QUESTION_ID, summary, &a_question());
            asks["claim"] = json!({"ground": "harm", "harm": "the log is lost"});
            by_an_agent(asks).with_meta(META_RUN_ID, "r-1")
        };
        let log = placed(vec![
            asking("first?"),
            by_engine(not_knowing("a-1", QUESTION_ID)),
            asking("second?"),
            by_engine(named(answering("a-2", QUESTION_ID, "wait"), "byran")),
            asking("too late?"),
            decision(answering("a-3", QUESTION_ID, "go on")),
            by_engine(answering("a-4", "q-none", "wait")),
            by_an_agent(answering("a-5", QUESTION_ID, "wait")),
        ]);
        let read = read_of(&log);
        // Each row in short: its place, its id, who made it, and what it asks with its answers and the one that
        // stands, or what it says.
        let in_short = |row: &Row| match &row.said {
            Spoken::Question {
                asked,
                by,
                is_agents,
            } => {
                assert_eq!((is_agents, &asked.run), (&true, &Some("r-1".to_string())));
                let answers: Vec<&str> = asked.answers.iter().map(|one| &*one.id).collect();
                let stands = asked.standing().map(|one| &*one.id);
                let says = format!("{} {answers:?} {stands:?}", asked.summary);
                (row.place, asked.id.clone(), by.clone(), says)
            }
            Spoken::Answer {
                question,
                answer,
                by,
            } => {
                assert_eq!(question, QUESTION_ID);
                let says = format!("{:?}", answer.form.says());
                (row.place, answer.id.clone(), by.clone(), says)
            }
            Spoken::Message { .. } => panic!("no message is on record"),
        };
        let asked = |says: &str| {
            let by = Some("implementer".to_string());
            (10, QUESTION_ID.to_string(), by, says.to_string())
        };
        let answered = |place, id: &str, by: Option<&str>, says: &str| {
            (
                place,
                id.to_string(),
                by.map(String::from),
                says.to_string(),
            )
        };
        let answers = [
            answered(20, "a-1", Some("engine"), "None"),
            answered(40, "a-2", Some("byran"), "Some(\"wait\")"),
            answered(60, "a-3", None, "Some(\"go on\")"),
        ];
        // (from which place on, the question as it reads, how many of the answers are given)
        let stood = [
            (10, asked("first? [] None"), 0),
            (20, asked("first? [\"a-1\"] None"), 1),
            (30, asked("second? [\"a-1\"] None"), 1),
            (40, asked("second? [\"a-1\", \"a-2\"] Some(\"a-2\")"), 2),
            (
                60,
                asked("second? [\"a-1\", \"a-2\", \"a-3\"] Some(\"a-3\")"),
                3,
            ),
        ];
        let by_then = |at: Position| stood.iter().rfind(|(from, ..)| *from <= at);
        let places = [9, 10, 19, 20, 29, 30, 39, 40, 50, 59, 60, 70, 80];
        for at in places {
            let page = page_of(&read, &Sought::Newest, Some(at));
            let rows: Vec<_> = page.rows.iter().map(in_short).collect();
            let expected = by_then(at)
                .map(|(_, question, given)| [&[question.clone()][..], &answers[..*given]].concat());
            assert_eq!(rows, expected.unwrap_or_default(), "by {at}");
            for after in places {
                let page = page_of(&read, &Sought::After(after), Some(at));
                let changed: Vec<_> = page.changed.iter().map(in_short).collect();
                let (then, now) = (by_then(after.min(at)), by_then(at));
                let expected = now.filter(|now| then.is_some_and(|then| then != *now));
                let expected: Vec<_> = expected
                    .map(|(_, asked, _)| asked.clone())
                    .into_iter()
                    .collect();
                assert_eq!(changed, expected, "after {after}, by {at}");
            }
        }
        for (id, last) in [(QUESTION_ID, 1), ("a-1", 2), ("a-3", 4)] {
            let page = page_of(&read, &Sought::EndingWith(id.to_string()), None);
            let counts = (page.held, page.older, page.rows.len(), page.newer);
            assert_eq!(counts, (4, 0, last, 4 - last), "{id}");
        }
    }

    /// A WORD OF THE OWNER'S THAT ANSWERS IS ONE ROW (spec 241), his message, counted once and named by its id, and
    /// the question he answered reads as answered by it, or, where he typed that he does not know, is open still
    /// with that among its answers; by an earlier moment it has none.
    #[test]
    fn a_word_of_the_owners_that_answers_is_one_row_and_its_question_reads_as_answered() {
        for (says, settles) in [("wait", true), ("I don't know", false)] {
            let answers = Act::Passes(Passed {
                line: "row-1".to_string(),
                at: SystemTime::UNIX_EPOCH,
                answers: Some(QUESTION_ID.to_string()),
            });
            let log = placed(vec![
                decision(raising(QUESTION_ID, "wait?", &a_question())),
                said_to(answers, None, &[], says),
                said("after"),
            ]);
            let word = message(&log[1]).unwrap();
            let read = read_of(&log);
            // The answers the question of `row` has, and the one that stands.
            let answered = |row: &Row| match &row.said {
                Spoken::Question { asked, .. } => {
                    let answers = asked.answers.iter().map(|one| one.id.clone());
                    let stands = asked.standing().map(|one| one.id.clone());
                    (row.place, answers.collect::<Vec<_>>(), stands)
                }
                other => panic!("a question: {other:?}"),
            };
            let now = (10, vec![word.id.clone()], settles.then(|| word.id.clone()));

            let page = page_of(&read, &Sought::EndingWith(word.id.clone()), None);
            let counts = (page.held, page.older, page.rows.len(), page.newer);
            assert_eq!(counts, (3, 0, 2, 1), "{says}");
            assert_eq!(answered(&page.rows[0]), now, "{says}");
            assert_eq!(in_row(&page.rows[1]), (&word, None), "{says}");

            let since = page_of(&read, &Sought::After(10), None);
            let places: Vec<Position> = since.rows.iter().map(|row| row.place).collect();
            assert_eq!(places, [20, 30], "{says}");
            let changed: Vec<_> = since.changed.iter().map(answered).collect();
            assert_eq!(changed, [now], "{says}");
            let then = page_of(&read, &Sought::Newest, Some(19));
            let then: Vec<_> = then.rows.iter().map(answered).collect();
            assert_eq!(then, [(10, vec![], None)], "{says}");
        }
    }

    /// A ROW WHOSE MEETINGS ARE OTHERS THAN THEY WERE IS CHANGED, a question's or a message's: a page after a place
    /// asks where each stood by that place, or by the moment shown where that is earlier, and by that moment.
    #[test]
    fn a_row_that_stands_in_other_meetings_than_it_did_is_changed() {
        let message = said("in a meeting");
        let id = graph_node_id(&message).unwrap();
        let question = decision(raising(QUESTION_ID, "wait?", &a_question()));
        let read = read_of(&placed(vec![question, message]));
        let (nine, ten) = ("specs/9-a.md", "specs/10-b.md");
        // The question stands in one from 30 on and elsewhere in it from 50 on, and the message in one until 40.
        let standing = |at: Position| -> Standing {
            let question = match at {
                ..30 => vec![],
                30..50 => vec![(nine.to_string(), 10)],
                50.. => vec![(nine.to_string(), 50)],
            };
            let message = (at < 40).then(|| (ten.to_string(), 20));
            let message = message.into_iter().collect();
            [
                (QUESTION_ID.to_string(), question.into_iter().collect()),
                (id.clone(), message),
            ]
            .into()
        };
        let of = |spec: &str, place| Stands::from([(spec.to_string(), place)]);
        let none = Stands::new;
        // (after which place, by which, each row that changed, by its place, and where it stands now)
        type Case = (Position, Option<Position>, Vec<(Position, Stands)>);
        let cases: [Case; 7] = [
            (20, Some(29), vec![]),
            (20, Some(30), vec![(10, of(nine, 10))]),
            (30, Some(39), vec![]),
            (30, Some(40), vec![(20, none())]),
            (30, None, vec![(10, of(nine, 50)), (20, none())]),
            (50, None, vec![]),
            (50, Some(20), vec![]),
        ];
        for (after, at, expected) in cases {
            let page = read.page(&Sought::After(after), at, standing);
            let changed = page.changed.into_iter();
            let changed: Vec<_> = changed.map(|row| (row.place, row.stands)).collect();
            assert_eq!(changed, expected, "after {after}, by {at:?}");
        }
        let now = read.page(&Sought::Newest, Some(30), standing).rows;
        let now: Vec<Stands> = now.into_iter().map(|row| row.stands).collect();
        assert_eq!(now, [of(nine, 10), of(ten, 20)]);
    }

    /// WHOSE WORDS A MESSAGE HOLDS, and what a conversation reads: each message, each decision under a message's
    /// id or that supersedes one, and each question and answer to one, and no other record.
    #[test]
    fn a_message_says_whose_words_it_holds_and_what_is_read_is_told_from_the_rest() {
        let agent = Agent {
            run: "r-1".to_string(),
            spawn: "u1/implementer#0".to_string(),
            piece: None,
        };
        let passed = Passed {
            line: "row-1".to_string(),
            at: SystemTime::UNIX_EPOCH,
            answers: None,
        };
        for (agent, act, sender) in [
            (None, Act::Tells, Sender::Orchestrator),
            (None, Act::Asks, Sender::Orchestrator),
            (
                None,
                Act::Answers("message-1".to_string()),
                Sender::Orchestrator,
            ),
            (Some(&agent), Act::Tells, Sender::Agent),
            (None, Act::Meets(two_runs()), Sender::Rigger),
            (None, Act::Passes(passed), Sender::Owner),
        ] {
            let event = said_by(agent, act.clone(), None, &[], "hi");
            assert_eq!(message(&event).unwrap().sender(), sender, "{act:?}");
            assert!(is_of_the_conversation(&event), "{act:?}");
        }
        let record = |type_: &str, data: Value| Event::new(type_, data.to_string().into_bytes());
        for (type_, data, bears) in [
            (
                TYPE_DECISION_MADE,
                json!({"id": "d", "supersedes": "message-1"}),
                true,
            ),
            (TYPE_DECISION_MADE, json!({"id": "message-1"}), true),
            (
                TYPE_DECISION_MADE,
                json!({"id": "d", "supersedes": "d-0"}),
                false,
            ),
            (
                TYPE_DECISION_MADE,
                json!({"id": "d", "summary": "message-1"}),
                false,
            ),
            (TYPE_RUN_STARTED, json!({"id": "message-1"}), false),
            (TYPE_DECISION_MADE, raising("q", "s", &a_question()), true),
            (TYPE_DECISION_MADE, answering("a", "q", "wait"), true),
            (TYPE_DECISION_MADE, not_knowing("a", "q"), true),
            (
                TYPE_DECISION_MADE,
                json!({"id": "c", "claim": {"question": "q"}}),
                false,
            ),
        ] {
            assert_eq!(
                is_of_the_conversation(&record(type_, data.clone())),
                bears,
                "{data}"
            );
        }
    }
}
