//! `rigger say` (spec 216): the orchestrator of this clone tells those of the project's other clones
//! something, all of them or those whose clone listens to what it is about (spec 223), asks them or
//! answers what one asked (spec 222), passes on a line the owner typed in its session as his word (spec
//! 227, [`pass_on`]) and as his answer to a question (spec 241), and reads what they told it. Inside a run it
//! posts what the agent at work there has to say, and reads what that agent is to be told (spec 225, [`whose_session`]). What is here is a clone's side
//! of it: which record it reads, and who reads, the session its host names or the clone itself where the host
//! names none (spec 245, [`reader_at`]). A session of a host that runs
//! `rigger hook tell` is given the messages by it, a page a call ([`untold_messages_in_time`]), one of any other
//! host, and one that would have all that is unread now, by
//! `rigger say --read` or the `rigger_messages` tool ([`read`]), and all take them through
//! [`untold_messages`], an agent's through [`guard::due_at_work`]; a running `rigger watch` prints its
//! reader's, or a notice of each, and `rigger mcp` pushes a notice of each to a session whose host takes one,
//! both through a [`Bell`].

use super::talk::{Did, Done};
use super::{
    guard, handed_stamp, if_any, on_the_run, open_progress_backend, over_the_run_store_at,
    relaunch, require_store_dir, session_spawn, store_to_report, this_clone, IfMoved, KeptStore,
    Namespaced, Path, Res, StoreLocation, StoreSelection, EVENT_LOG,
};
use rigger::claude_typed::TypedInSession;
use rigger::eventstore::utc;
use rigger::message_store::{self, Heard, Reader, Said};
use rigger::messages::{self, Act, ClockTime, Handed, Message, Saying, TypedLine, TypedLines};
use rigger::operator_lines::{self, ANSWERS_ONE_QUESTION, SAY_USAGE};
use rigger::questions;
use rigger_domain::reply::one_line;
use rigger_domain::telling;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::time::Duration;

/// What `rigger say` is asked to do.
#[derive(Debug, PartialEq, Eq)]
enum Asked {
    Send {
        saying: Saying,
        json: bool,
    },
    PassOn {
        at: Option<ClockTime>,
        answers: Option<String>,
        json: bool,
    },
    Read {
        json: bool,
    },
}

/// What `args` ask, or why they ask nothing.
fn asked(args: &[String]) -> Result<Asked, String> {
    let asked = match args {
        args if args.iter().any(|arg| arg == OWNER) => to_pass_on(args),
        [read, rest @ ..] if read == "--read" => match rest.iter().find(|arg| *arg != "--json") {
            None => Ok(Asked::Read {
                json: !rest.is_empty(),
            }),
            Some(other) => Err(unknown(other)),
        },
        args => to_send(args),
    };
    asked.map_err(|refused| format!("say: {refused}: {SAY_USAGE}"))
}

/// The flag that passes on the owner's word.
const OWNER: &str = "--owner";

/// The flag that names what is answered: an ask, or beside [`OWNER`] a question.
const ANSWERS: &str = "--answers";

/// The line of the owner's `args`, which hold [`OWNER`], ask to pass on: a time of day beside it names the
/// line, [`ANSWERS`] the question it answers (spec 241), and anything else would be words of the caller's, or
/// about them.
fn to_pass_on(args: &[String]) -> Result<Asked, String> {
    let mut at = None;
    let mut answers = None;
    let mut json = false;
    let own = args.iter().position(|arg| arg == OWNER);
    let mut beside = (args.iter().enumerate())
        .filter(|(i, _)| Some(*i) != own)
        .map(|(_, arg)| arg);
    while let Some(arg) = beside.next() {
        match arg.parse() {
            _ if arg == "--json" => json = true,
            _ if arg == ANSWERS => match beside.next() {
                Some(id) if answers.is_none() => answers = Some(id.clone()),
                _ => return Err(ANSWERS_ONE_QUESTION.to_string()),
            },
            Ok(time) if at.is_none() => at = Some(time),
            _ => return Err(operator_lines::owner_takes(arg)),
        }
    }
    Ok(Asked::PassOn { at, answers, json })
}

/// Why `arg` is refused.
pub(super) fn unknown(arg: &str) -> String {
    format!("unknown argument {arg:?}")
}

/// The message `args` ask to send, its flags before its text or after it. A text is one argument, so a
/// shell never splits a message into words of which some are lost.
fn to_send(args: &[String]) -> Result<Asked, String> {
    let mut about = BTreeSet::new();
    let mut ask = false;
    let mut answers = None;
    let mut texts = Vec::new();
    let mut json = false;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--about" => {
                let label = args.next().ok_or("--about expects a label")?;
                about.insert(label.parse()?);
            }
            "--ask" => ask = true,
            ANSWERS => {
                let id = args.next().ok_or("--answers expects the id of an ask")?;
                if answers.replace(id.clone()).is_some() {
                    return Err("--answers is given once, for one ask".to_string());
                }
            }
            "--json" => json = true,
            flag if flag.starts_with("--") => return Err(unknown(flag)),
            text => texts.push(text),
        }
    }
    let act = Act::of(ask, answers)?;
    match texts[..] {
        [] => Err(NO_TEXT.to_string()),
        [text] => refuse_blank(text).map(|()| {
            let text = text.to_string();
            let saying = Saying { text, about, act };
            Asked::Send { saying, json }
        }),
        _ => Err(format!(
            "expected one text, in quotes, got {} arguments",
            texts.len()
        )),
    }
}

/// Why a message of no words is refused.
const NO_TEXT: &str = "expected a text";

/// Refuse `text` where it holds no words.
fn refuse_blank(text: &str) -> Result<(), String> {
    match text.trim().is_empty() {
        true => Err(NO_TEXT.to_string()),
        false => Ok(()),
    }
}

/// `rigger say <text>` records `<text>` for the orchestrators of the project's other clones, with
/// `--about` for those alone whose clone listens to one of its labels, and prints the message's id
/// ([`send`]); with `--ask` it asks them, which `rigger owed` lists until one of them answers it with
/// `--answers <id>` or this one withdraws it so; `rigger say --owner` passes on the newest line a person
/// typed in the session it is run in, or the one typed at the time given, as the owner's word, and with
/// `--answers <question>` as his answer to that question ([`pass_on`]);
/// `rigger say --read` prints what they said to this clone that the session it is run in was not given, or,
/// where its host names no session, that no reader of the clone was, as
/// a session is told it or, with `--json`, as a list of whole messages, and it is given from then on
/// ([`read`]). In an agent's session the message is the agent's, which neither asks nor answers, `--owner` is
/// refused, and `--read` prints what that agent is to be told and was not.
pub(crate) fn cmd_say(args: &[String]) -> Res {
    let (did, json) = match asked(args)? {
        Asked::Send { saying, json } => (send(&saying, None)?, json),
        Asked::PassOn { at, answers, json } => {
            let typed_here = TypedInSession::of_a_command;
            (pass_on(at.as_ref(), answers.as_deref(), typed_here)?, json)
        }
        Asked::Read { json } => (read(None, TypedInSession::of_a_command)?, json),
    };
    did.print(json);
    Ok(())
}

/// Say `saying`, for the agent of a run whose session this is or else the orchestrator, `bound` the spawn the
/// server that asks is bound to: the message's id. Refused where neither is there ([`whose_session`]), where an
/// agent asks or answers, and where it answers what is no ask.
pub(super) fn send(saying: &Saying, bound: Option<&str>) -> Did {
    refuse_blank(&saying.text).map_err(|why| format!("say: {why}"))?;
    let agent = whose_session(bound, SENT_FROM_NOWHERE, OF_NO_RUN)?;
    if agent.is_some() && matches!(saying.act, Act::Asks | Act::Answers(_)) {
        return Err(AN_AGENT_ASKS_NOTHING.into());
    }
    let (id, _) = said(saying, agent.as_deref())?;
    Ok(Done {
        words: format!("said {id}"),
        view: json!({ "id": id }),
    })
}

/// Pass on the newest line a person typed in the session `typed_here` reads, or the one typed at `at`, as the
/// owner's word (spec 227), and as his answer to the question `answers` where that is one (spec 241): the
/// message's id, with which line it is and when he typed it, and, as `told`, what an answer that a piece
/// waited for tells whoever gives it. Refused inside a run ([`NO_OWNERS_WORD`]), before the host's record is
/// looked for, where [`messages::chosen`] chooses no line, where the line is passed on already, for the same
/// question where it answers one, and where it answers no question, or one raised after he typed it.
pub(super) fn pass_on<L: TypedLines>(
    at: Option<&ClockTime>,
    answers: Option<&str>,
    typed_here: impl FnOnce() -> L,
) -> Did {
    if relaunch::inside_a_run() {
        return Err(NO_OWNERS_WORD.into());
    }
    let line = typed_here().typed();
    let line = line.and_then(|lines| messages::chosen(lines, at));
    let line = line.map_err(|why| format!("say: {why}"))?;
    let saying = Saying::passing_on(line.clone(), answers.map(String::from));
    let (id, told) = said(&saying, None)?;
    let TypedLine {
        text, at, clock, ..
    } = line;
    let mut words = format!(
        "said {id}, the line a person typed at {clock}: {}",
        one_line(&text)
    );
    let mut view = json!({ "id": id, "typed": utc(at), "text": text });
    if let Some(told) = told {
        words += &format!("\n{told}");
        view["told"] = json!(told);
    }
    Ok(Done { words, view })
}

/// `saying` said on the project's record, by the spawn `agent` where that is one: its message's id, with what
/// whoever passes on an answer of the owner's is told of it ([`relaunch::take_answer`]), or why it is not sent.
fn said(
    saying: &Saying,
    agent: Option<&str>,
) -> Result<(String, Option<String>), Box<dyn std::error::Error>> {
    let question = saying.act.answers_question();
    on_the_run(|loc, store| {
        match message_store::say(store, saying, agent)? {
        Said::Sent(id, at) => {
            let told = question.and_then(|question| {
                let answer = questions::answer_saying(question, &saying.text);
                let record = json!({ questions::ANSWER_KEY: answer });
                relaunch::take_answer(store, &loc.dir, &record, at)
            });
            Ok((id, told))
        }
        Said::NoRun => Err(OF_NO_RUN.into()),
        Said::NoAsk => Err(no_ask(saying.act.answers().unwrap_or_default()).into()),
        Said::NoQuestion => {
            Err(operator_lines::answers_no_question(question.unwrap_or_default()).into())
        }
        Said::TypedBefore(raised) => {
            let (id, typed) = (question.unwrap_or_default(), saying.act.passes());
            let typed = typed.map(|line| utc(line.at)).unwrap_or_default();
            Err(operator_lines::answers_a_later_question(id, &typed, &utc(raised)).into())
        }
        Said::Already(first) => Err(format!(
            "say: the line is on the record already, as {first}, so nothing was sent; `rigger graph \
             --show {first}` reads it"
        )
        .into()),
    }
    })
}

/// Why an answer to `id` is refused where no ask has that id.
fn no_ask(id: &str) -> String {
    format!(
        "say: no ask on the project's record has the id {id:?}, so nothing was sent; `rigger owed` \
         lists each ask still open with its id"
    )
}

/// What the agent of a run whose session this is, or that of the spawn `bound` names, is to be told and was
/// not ([`guard::due_at_work`]), or else the messages the orchestrator's session `session_here` finds was not
/// given yet ([`untold_messages`]): all of it, given from now on. Refused where neither is there ([`whose_session`]), and
/// for an agent with no session at work.
pub(super) fn read(bound: Option<&str>, session_here: fn() -> TypedInSession) -> Did {
    if let Some(agent) = whose_session(bound, NONE_GIVEN, NONE_GIVEN_OF_NO_RUN)? {
        let due = guard::due_at_work(&agent, None)?.ok_or(NOT_AT_WORK)?;
        return Ok(Done {
            words: due.words,
            view: due.given.iter().map(telling::view).collect(),
        });
    }
    let untold = untold_messages(&session_here(), None, || Ok(()))?;
    Ok(Done {
        words: untold.words,
        view: untold.given.iter().map(messages::view).collect(),
    })
}

/// Why nothing is sent for a gate, or a session a run started for no agent.
const SENT_FROM_NOWHERE: &str =
    "say: nothing is sent from here: `rigger say` sends an orchestrator's message from its terminal, and \
     an agent's from the session a run started for it";

/// Why no message is sent for an agent whose run is not on the record, or that is of none, as a seat
/// of a spec's meeting is.
const OF_NO_RUN: &str =
    "say: an agent's message says which run it is from, and this session's is not on the project's \
     record, so nothing was sent";

/// Why an agent neither asks nor answers, and how it raises a question.
const AN_AGENT_ASKS_NOTHING: &str =
    "say: an agent of a run neither asks nor answers by a message, so nothing was sent: raise a question \
     about the run's spec as your task shows, by a DecisionMade that carries `question`, with the \
     rigger_emit tool or `rigger emit`";

/// Why the owner's word is passed on by no session of a run.
pub(super) const NO_OWNERS_WORD: &str =
    "say: a session of a run passes on no word of the owner's: `rigger say --owner` is for an \
     orchestrator at its terminal";

/// Why no message is given to a gate, or to a session a run started for no agent.
const NONE_GIVEN: &str =
    "say: no message is given here: `rigger say --read` gives an orchestrator's at its terminal, and an \
     agent's in the session a run started for it";

/// Why no message is given to an agent that is of no run, as a seat of a spec's meeting is.
const NONE_GIVEN_OF_NO_RUN: &str =
    "say: an agent is given the messages sent to its run, and this session was started for none, so \
     nothing is given";

/// Why an agent whose session is not at work, by the record, is given nothing.
const NOT_AT_WORK: &str =
    "say: the project's record shows no session of this agent at work, so nothing is given: an agent is \
     given what is said while its session works";

/// WHOSE SESSION THIS IS, who says something from it and is given what others say: the agent of a run, by its
/// spawn, the one `bound` names or the one this session was started for, or `None` for the orchestrator at its
/// terminal. Refused as `nowhere` says for a gate and for a session a run started for no agent, and as
/// `of_no_run` says for an agent handed no run.
fn whose_session(
    bound: Option<&str>,
    nowhere: &'static str,
    of_no_run: &'static str,
) -> Result<Option<String>, &'static str> {
    let is_a_gate = std::env::var_os(rigger::gate::STORE_FENCE_ENV).is_some();
    match session_spawn(bound).filter(|_| !is_a_gate) {
        Some(_) if handed_stamp().is_some_and(|handed| handed.run().is_none()) => Err(of_no_run),
        None if relaunch::inside_a_run() => Err(nowhere),
        spawn => Ok(spawn),
    }
}

/// WHO READS THE MESSAGES for the clone at `loc` (spec 245): the session `session` names, by the id its host
/// gives it, or the clone itself where it names none, as at a bare terminal.
fn reader_at(loc: &StoreLocation, session: &TypedInSession) -> Reader {
    Reader::of(session.session().map(String::from), this_clone(loc))
}

/// The messages the clone at `loc` is marked as given in its own progress store, as a rigger from before
/// the receipts left them ([`message_store::marked_given`]): none where that store does not stand, which
/// is not made here. The one read of those marks, for a look and for a move alike.
pub(super) fn marked_here(loc: &StoreLocation) -> Result<Vec<String>, rigger::eventstore::Error> {
    if !Path::new(&loc.file("progress.db")).exists() {
        return Ok(Vec::new());
    }
    let unread = |e: String| rigger::eventstore::Error::Backend(e);
    let progress = open_progress_backend(loc).map_err(|e| unread(e.to_string()))?;
    let identity = loc.identity().map_err(unread)?;
    message_store::marked_given(&Namespaced::new(&progress, &identity))
}

/// The messages the session `session` names, or this clone where it names none, was not given yet, a page
/// of `page` units of them or, with none, all, given
/// from now on ([`message_store::take`]); none where no record stands yet. What it was given is entered on
/// the record, so a file whose record moved is refused ([`IfMoved::Refuse`]). `opened` is asked once the
/// record is open, before anything is given: its error ends the look.
fn untold_messages(
    session: &TypedInSession,
    page: Option<usize>,
    opened: impl FnOnce() -> Res,
) -> Result<Handed<Message>, Box<dyn std::error::Error>> {
    let Some((loc, selection)) = if_any(require_store_dir(IfMoved::Refuse))? else {
        return Ok(Handed::default());
    };
    over_the_run_store_at(&loc, &selection, |store| {
        opened()?;
        let reader = reader_at(&loc, session);
        let marked = || marked_here(&loc);
        Ok(message_store::take(store, &reader, &marked, page)?)
    })
}

/// How long a session's tool call is held for the project's record to open.
const OPENS_WITHIN: Duration = Duration::from_secs(2);

/// [`untold_messages`] for the hook every tool call waits on, of the session `session` its payload names,
/// refused where the record is not open
/// within [`OPENS_WITHIN`]. The look goes on only if this one still waits as the record opens, so one
/// given up on gives nothing and its messages stay due.
pub(super) fn untold_messages_in_time(
    session: TypedInSession,
    page: Option<usize>,
) -> Result<Handed<Message>, Box<dyn std::error::Error>> {
    // Of no capacity: what is sent on it is taken by this one, or refused once this one is gone.
    let (open, opened) = sync_channel(0);
    let look = std::thread::spawn(move || {
        untold_messages(&session, page, || Ok(open.send(())?)).map_err(|e| e.to_string())
    });
    if opened.recv_timeout(OPENS_WITHIN) == Err(RecvTimeoutError::Timeout) {
        return Err(format!(
            "the project's record did not answer within {} seconds",
            OPENS_WITHIN.as_secs()
        )
        .into());
    }
    let looked = look.join();
    Ok(looked.unwrap_or_else(|panicked| std::panic::resume_unwind(panicked))?)
}

/// The name the clone at `loc` knows its record by: the one it is set to, else its own file's.
fn record_name(loc: &StoreLocation, selection: &StoreSelection) -> String {
    let set_to = loc.set_to(selection);
    set_to.unwrap_or_else(|| EVENT_LOG.to_string())
}

/// How long a [`Bell`] waits between two looks for messages, so one is printed well within the
/// five seconds of its being recorded that spec 216 allows.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// THE BELL of one `rigger watch`, or of one `rigger mcp` that pushes: which messages it told of. It begins
/// where its reader stands ([`Heard::of`]), its session's receipts or the clone's furthest reader's where its
/// host names no session, and marks nothing, so a session is given each all the same.
pub(super) struct Bell {
    /// The session it rings for, asked at each look, since a server outlives the session it was started in.
    session: fn() -> TypedInSession,
    /// The record it reads, by [`record_name`], and whom it reads for; `None` before the first look.
    reads: Option<(String, Reader)>,
    /// How far it is through that record.
    heard: Heard,
    /// What it reads that record through.
    pub(super) store: KeptStore,
}

/// The messages one look of a [`Bell`] finds, or why it failed.
type Looked = Result<Vec<Message>, Box<dyn std::error::Error>>;

impl Bell {
    /// The bell of the session `session` finds this process is of.
    pub(super) fn of(session: fn() -> TypedInSession) -> Self {
        Bell {
            session,
            reads: None,
            heard: Heard::default(),
            store: KeptStore::default(),
        }
    }

    /// The messages for this clone it has not told its reader of. The clone's record is found anew each
    /// time: on another record it goes on from where its reader stands there and from what it told of
    /// itself, and for another session from where that one stands alone.
    pub(super) fn look(&mut self) -> Looked {
        let Some((loc, selection)) = store_to_report(IfMoved::Leave)? else {
            return Ok(Vec::new());
        };
        self.look_at(&loc, &selection)
    }

    /// [`Self::look`], at the clone's record `loc` and `selection` say.
    pub(super) fn look_at(&mut self, loc: &StoreLocation, selection: &StoreSelection) -> Looked {
        self.hear_at(loc, selection, false)
    }

    /// [`look`](Self::look), without what its reader was handed since it landed
    /// ([`Heard::hear_ungiven`]).
    pub(super) fn look_ungiven(&mut self) -> Looked {
        let Some((loc, selection)) = store_to_report(IfMoved::Leave)? else {
            return Ok(Vec::new());
        };
        self.hear_at(&loc, &selection, true)
    }

    /// What it hears at the clone's record `loc` and `selection` say, less what its reader was handed by
    /// now where `ungiven`. Its place on a record it did not read before, or for a reader it did not read
    /// for, replaces the one it had only once it is read; what it told of goes with it to another record
    /// of the same reader, and not to another reader, who is told of what waits for it.
    fn hear_at(
        &mut self,
        loc: &StoreLocation,
        selection: &StoreSelection,
        ungiven: bool,
    ) -> Looked {
        let reads = (
            record_name(loc, selection),
            reader_at(loc, &(self.session)()),
        );
        let marked = || marked_here(loc);
        let Bell {
            reads: read_before,
            heard,
            store,
            ..
        } = self;
        store.over(loc, selection, handed_stamp(), |store| {
            if read_before.as_ref() != Some(&reads) {
                let mut from = Heard::of(store, &reads.1, &marked)?;
                if read_before
                    .as_ref()
                    .is_some_and(|(_, reader)| *reader == reads.1)
                {
                    from.told.extend(heard.told.drain());
                }
                (*read_before, *heard) = (Some(reads.clone()), from);
            }
            Ok(match ungiven {
                true => heard.hear_ungiven(store, &reads.1, &marked)?,
                false => heard.hear(store, &reads.1)?,
            })
        })
    }

    /// Print each message `look` finds as it arrives, as `told` tells it, until the process ends. A look that
    /// fails is said on stderr as `rigger <by>`'s, once for each reason in turn, and made again.
    pub(super) fn ring(
        mut self,
        by: &str,
        look: fn(&mut Self) -> Looked,
        told: fn(&Message) -> String,
    ) {
        let mut unread = String::new();
        loop {
            let why = match look(&mut self) {
                Ok(arrived) => {
                    for message in &arrived {
                        println!("{}", told(message));
                    }
                    String::new()
                }
                Err(e) => e.to_string(),
            };
            if !why.is_empty() && why != unread {
                rigger::whole_line::say(format_args!(
                    "rigger: {by}: messages not read, will retry: {why}"
                ));
            }
            unread = why;
            std::thread::sleep(LOOK_EVERY);
        }
    }
}
