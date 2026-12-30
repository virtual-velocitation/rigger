//! `rigger say` (spec 216): the orchestrator of this clone tells those of the project's other clones
//! something, and reads what they told it. What is here is a clone's side of it: which record it reads
//! and which progress store keeps what it was given. A session of a host that runs `rigger hook tell`
//! is given the messages by it, one of any other host by `rigger say --read`, and both take them
//! through [`untold_messages`]; a running `rigger watch` prints them through its [`Bell`].

use super::*;
use rigger::message_store::{self, Heard};
use rigger::messages::{self, CloneId, Message};
use std::time::Duration;

/// How `rigger say` is given.
const SAY_USAGE: &str = "rigger say \"<text>\" | rigger say --read [--json]";

/// What `rigger say` is asked to do.
#[derive(Debug, PartialEq, Eq)]
enum Asked<'a> {
    Send(&'a str),
    Read { json: bool },
}

/// What `args` ask, or why they ask nothing. A text is one argument, so a shell never splits a message
/// into words of which some are lost.
fn asked(args: &[String]) -> Result<Asked<'_>, String> {
    let unknown = |arg: &String| format!("unknown argument {arg:?}");
    let refused = match args {
        [read, rest @ ..] if read == "--read" => match rest.iter().find(|arg| *arg != "--json") {
            None => {
                return Ok(Asked::Read {
                    json: !rest.is_empty(),
                })
            }
            Some(other) => unknown(other),
        },
        [flag, ..] if flag.starts_with("--") => unknown(flag),
        [text] if !text.trim().is_empty() => return Ok(Asked::Send(text)),
        [] | [_] => "expected a text".to_string(),
        many => format!("expected one text, in quotes, got {} arguments", many.len()),
    };
    Err(format!("say: {refused}: {SAY_USAGE}"))
}

/// `rigger say <text>` records `<text>` for the orchestrators of the project's other clones and prints
/// the message's id; `rigger say --read` prints what they said that no session of this clone was given,
/// as a session is told it or, with `--json`, as a list of whole messages, and it is given from then on.
/// Refused in a session of a run ([`in_a_runs_session`]).
pub(crate) fn cmd_say(args: &[String]) -> Res {
    let asked = asked(args)?;
    if in_a_runs_session() {
        return Err(
            "say: a session of a run sends no message and is given none: `rigger say` is for an \
             orchestrator at its terminal"
                .into(),
        );
    }
    let json = match asked {
        Asked::Send(text) => {
            return on_the_run(|_, store| {
                println!("said {}", message_store::say(store, text)?);
                Ok(())
            })
        }
        Asked::Read { json } => json,
    };
    let untold = untold_messages(IfMoved::Say)?;
    if json {
        let whole: Vec<_> = untold.iter().map(messages::view).collect();
        println!("{}", serde_json::Value::from(whole));
    } else if !untold.is_empty() {
        println!("{}", messages::words(&untold));
    }
    Ok(())
}

/// Whether this process runs in an agent's session: one that names its spawn, or was handed whose it is
/// ([`handed_stamp`]).
pub(super) fn in_a_runs_session() -> bool {
    std::env::var(rigger::driver::SPAWN_ENV).is_ok_and(|spawn| !spawn.is_empty())
        || handed_stamp().is_some()
}

/// The messages this clone was not given yet, given from now on ([`message_store::take`]); none where no
/// record stands yet. `if_moved` is what the caller does where the record moved.
pub(super) fn untold_messages(
    if_moved: IfMoved,
) -> Result<Vec<Message>, Box<dyn std::error::Error>> {
    let Some((loc, selection)) = if_any(require_store_dir(if_moved))? else {
        return Ok(Vec::new());
    };
    over_the_run_store_at(&loc, &selection, |store| {
        let stamp = clone_stamp(&loc);
        let clone = clone_named(&stamp);
        let progress = open_progress_backend(&loc)?;
        let progress = Namespaced::new(&progress, &loc.identity()?).stamped(Some(stamp));
        let record = record_name(&loc, &selection);
        Ok(message_store::take(store, &progress, &record, &clone)?)
    })
}

/// The clone `stamp` names, as a message names those it was sent to.
fn clone_named(stamp: &Stamp) -> CloneId {
    let (path, host) = stamp.clone_id();
    (path.to_string(), host.to_string())
}

/// The name the clone at `loc` knows its record by: the one it is set to, else its own file's.
fn record_name(loc: &StoreLocation, selection: &StoreSelection) -> String {
    let set_to = loc.set_to(selection);
    set_to.unwrap_or_else(|| EVENT_LOG.to_string())
}

/// How long a running watch waits between two looks for messages, so one is printed well within the
/// five seconds of its being recorded that spec 216 allows.
const LOOK_EVERY: Duration = Duration::from_secs(2);

/// THE BELL of one `rigger watch`: which messages it printed. It begins at what no session of the clone
/// was given and marks nothing, so a session is given each all the same.
#[derive(Default)]
pub(super) struct Bell {
    /// The record it reads, by [`record_name`], and how far; `None` before the first look.
    at: Option<(String, Heard)>,
}

impl Bell {
    /// The messages for this clone it has not printed. The clone's record is found anew each time, and
    /// on another record it goes on from what the clone was given and what it printed itself.
    pub(super) fn look(&mut self) -> Result<Vec<Message>, Box<dyn std::error::Error>> {
        let Some((loc, selection)) = store_to_report(IfMoved::Leave)? else {
            return Ok(Vec::new());
        };
        let record = record_name(&loc, &selection);
        let heard = match self.at.take() {
            Some((on, heard)) if on == record => heard,
            before => {
                let mut heard = given_here(&loc, &record)?;
                heard
                    .given
                    .extend(before.into_iter().flat_map(|(_, heard)| heard.given));
                heard
            }
        };
        let (_, heard) = self.at.insert((record, heard));
        let clone = clone_named(&clone_stamp(&loc));
        over_the_run_store_at(&loc, &selection, |store| Ok(heard.hear(store, &clone)?))
    }

    /// Print each message as it arrives, until the process ends. A look that fails is said on stderr,
    /// once for each reason in turn, and made again.
    pub(super) fn ring(mut self) {
        let mut unread = String::new();
        loop {
            let why = match self.look() {
                Ok(arrived) => {
                    for message in &arrived {
                        println!("{}", messages::line(message));
                    }
                    String::new()
                }
                Err(e) => e.to_string(),
            };
            if !why.is_empty() && why != unread {
                rigger::whole_line::say(format_args!(
                    "rigger: watch: messages not read, will retry: {why}"
                ));
            }
            unread = why;
            std::thread::sleep(LOOK_EVERY);
        }
    }
}

/// How far this clone was given the messages of `record` ([`Heard::of`]), from its progress store, which
/// is not made where it does not stand.
fn given_here(loc: &StoreLocation, record: &str) -> Result<Heard, Box<dyn std::error::Error>> {
    if !Path::new(&loc.file("progress.db")).exists() {
        return Ok(Heard::default());
    }
    let progress = open_progress_backend(loc)?;
    Ok(Heard::of(
        &Namespaced::new(&progress, &loc.identity()?),
        record,
    )?)
}
