//! The store half of [`rigger_domain::messages`] (spec 216): [`say`] sends a message on the project's
//! record, one with labels to the clones that listen to what it is about as it lands (spec 223), an
//! answer to the clone that asked as well (spec 222), [`tell_of_meetings`] sends rigger's own where two
//! live runs meet in a file, once for each pair of pieces, a line of the owner's is passed on once
//! (spec 227), and once for each question on the record it answers (spec 241), an agent's says the run it
//! is at work in and its piece there (spec 225), and [`take`] answers the messages a clone was not given yet
//! and marks them given. What a clone was given is its own to know, so the mark is kept in the clone's progress store, on a stream
//! of its own ([`GIVEN`]), and never on the project's record. Every look for a clone's messages costs
//! the last one read and those sent since ([`EventStore::read_group`]), never the record; and a page of
//! them all asked for again and again costs what was recorded since the last asking ([`HeldMessages`],
//! spec 321).

use std::collections::{BTreeMap, HashSet};
use std::time::SystemTime;

use rigger_domain::contextgraph::TYPE_DECISION_MADE;
use rigger_domain::messages::{
    is_of_the_conversation, message, note, sent, Act, Agent, Conversation, Message, Named, Saying,
    GROUP,
};
use rigger_domain::questions::is_question;
use rigger_domain::run::live::{meetings, piece_of, Piece};
use rigger_domain::run::read::{
    listening_by, read_chosen, read_current_run, read_on, read_records, read_standing_runs,
};
use rigger_domain::run::stamp::CloneId;
use rigger_os::host::clone_is_gone;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::eventstore::{
    newest_of_group, Direction, Error, Event, EventStore, ExpectedRevision, Kept, Place, Position,
    Revision, NO_STREAM,
};
use crate::progress::TYPE_AGENT_PROGRESS;
use crate::run::STREAM;

/// How many records [`note_from`] holds at once while it reads who has recorded.
const BATCH: usize = 500;

/// What came of a message asked for ([`say`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// It is sent, under this id, and landed at this place on the log.
    Sent(String, Position),
    /// It answers no ask on the record, and is not sent.
    NoAsk,
    /// It passes on the owner's answer to an id no question on the record has, and is not sent (spec 241).
    NoQuestion,
    /// The owner typed the line it passes on as his answer before the question was raised, which was then, and
    /// it is not sent.
    TypedBefore(SystemTime),
    /// It is an agent's whose run is not on the record, and is not sent.
    NoRun,
    /// The message of this id says it already, of what is said once ([`Act::is_said_once`]), and it is not
    /// sent again.
    Already(String),
}

/// SEND `saying` for the orchestrator `store` is for ([`EventStore::whose`]), for the agent of its run that is
/// the spawn `spawn`, where one is named (spec 225), or for rigger itself, to each clone that listens to one of its labels, or with none to every clone that has recorded on the project. An
/// answer goes to the clone that asked whatever its labels, and one that names no ask on the record ([`asker`])
/// is not sent. An ask stays one whatever closed it, so that is read once. A line of the owner's that answers a
/// question is sent where that question is on the record and was first raised by when he typed the line
/// ([`raised_at`]), which no later record changes. Nor is a message of two pieces that
/// meet, or of a line of the owner's, sent where the record holds one already, for the same question where it
/// answers one: that is asked as it lands, since
/// two may send it at once. An agent's run is read once, for the piece it works on ([`piece_of`]), and none is
/// sent for an agent whose run is not on the record. A store that names nobody is refused.
///
/// The clones that have recorded are those of the newest message, its sender's with them, and those of each
/// record since, so a send reads what was recorded after the last one and only the first, or one after a
/// message from before labels, reads the record whole. One with labels reads beside that what each clone
/// chose to listen to ([`read_chosen`]) and the live runs ([`read_standing_runs`]). It lands right behind the
/// last record read, so a clone that records first while it is sent is among them, and what each listens to
/// is what it listens to as the message lands. One overtaken by another record reads the choices again and,
/// of the rest, only what landed since ([`read_on`]).
pub fn say(store: &dyn EventStore, saying: &Saying, spawn: Option<&str>) -> Result<Said, Error> {
    let Some(by) = store.whose() else {
        return Err(Error::Backend("a message has no sender".to_string()));
    };
    let agent = match spawn {
        None => None,
        Some(spawn) => match read_current_run(store, STREAM)? {
            (_, run) if run.is_empty() => return Ok(Said::NoRun),
            (records, run) => Some(Agent {
                run,
                piece: piece_of(&records, spawn).map(String::from),
                spawn: spawn.to_string(),
            }),
        },
    };
    let asker = match saying.act.answers() {
        None => None,
        Some(ask) => match asker(store, ask)? {
            None => return Ok(Said::NoAsk),
            asked => asked,
        },
    };
    if let Act::Passes(passed) = &saying.act {
        if let Some(question) = &passed.answers {
            match raised_at(store, question)? {
                None => return Ok(Said::NoQuestion),
                Some(raised) if passed.at < raised => return Ok(Said::TypedBefore(raised)),
                Some(_) => {}
            }
        }
    }
    let (mut named, mut from) = named_by_the_newest(store)?;
    let mut last = NO_STREAM;
    let mut runs: Option<Vec<Event>> = None;
    loop {
        last = note_from(store, &mut named, from)?.unwrap_or(last);
        if saying.act.is_said_once() {
            let said = messages(store)?;
            if let Some(first) = said.into_iter().find(|said| saying.act.repeats(&said.act)) {
                return Ok(Said::Already(first.id));
            }
        }
        let listening = match saying.about.is_empty() {
            true => BTreeMap::new(),
            false => {
                let chosen = read_chosen(store, STREAM)?;
                let runs = match &mut runs {
                    Some(runs) => {
                        read_on(store, STREAM, runs, from)?;
                        runs
                    }
                    None => {
                        let read = read_standing_runs(store, STREAM, clone_is_gone, |_| true)?;
                        runs.insert(read)
                    }
                };
                // shortcut: each try folds the live runs whole, 0.12 s for 40,000 records; fold on from the
                // last try once a record takes appends faster than that
                listening_by(runs, &named, &chosen, clone_is_gone)
            }
        };
        let (id, event) = sent(
            saying,
            by,
            agent.as_ref(),
            asker.as_ref(),
            &named,
            &listening,
        );
        let landed = store.append(STREAM, ExpectedRevision::after(last), &[event]);
        match landed {
            Ok(appended) => return appended.one("the message").map(|at| Said::Sent(id, at)),
            Err(Error::Conflict { actual, .. }) => {
                from = last + 1;
                last = last.max(actual);
            }
            Err(e) => return Err(e),
        }
    }
}

/// TELL THE CLONES OF EACH MEETING (spec 222) of the run `store` is for with another live run on the record
/// ([`meetings`]) that they were not told of: a message of rigger's own for each pair of pieces
/// ([`Saying::of`]), naming no file a glob of `list_files` matches. Where that run meets none, only the
/// live runs are read. A store that names nobody is for no run.
pub fn tell_of_meetings(store: &dyn EventStore, list_files: &[String]) -> Result<(), Error> {
    let Some(by) = store.whose() else {
        return Ok(());
    };
    let runs = read_standing_runs(store, STREAM, clone_is_gone, |_| true)?;
    let mut meetings = meetings(&runs, by, list_files, clone_is_gone);
    if meetings.is_empty() {
        return Ok(());
    }
    let told = told_to_meet(store)?;
    meetings.retain(|meeting| !told.contains(&meeting.pieces));
    for meeting in meetings {
        say(store, &Saying::of(meeting), None)?;
    }
    Ok(())
}

/// Every message on the record, in the order sent.
fn messages(store: &dyn EventStore) -> Result<Vec<Message>, Error> {
    let group = store.read_group(STREAM, GROUP, 0)?;
    Ok(group.iter().filter_map(message).collect())
}

/// THE MESSAGES A PAGE ASKED FOR AGAIN AND AGAIN IS ANSWERED FROM (spec 321): what was read of them on the
/// project's record, kept between one asking and the next.
pub struct HeldMessages {
    /// Every decision that is a message, may close an ask, or states or answers a question
    /// ([`is_of_the_conversation`]).
    decisions: Kept,
    /// How many of them `read` holds.
    read_from: usize,
    read: Conversation,
}

impl Default for HeldMessages {
    /// None read yet.
    fn default() -> Self {
        HeldMessages {
            decisions: Kept::new(STREAM, &[TYPE_DECISION_MADE], is_of_the_conversation),
            read_from: 0,
            read: Conversation::default(),
        }
    }
}

impl HeldMessages {
    /// Every message on the record of `store` as it stands now, with every question and answer. Only what was
    /// recorded since the last asking is read, and no event where nothing was. One that fails leaves what was
    /// held, and the next reads what it missed.
    pub fn read(&mut self, store: &dyn EventStore) -> Result<&Conversation, Error> {
        self.decisions.read(store)?;
        let events = self.decisions.events();
        if events.len() > self.read_from {
            self.read.read(&events[self.read_from..]);
        }
        self.read_from = events.len();
        Ok(&self.read)
    }

    /// Where the last decision read stands, whether it is kept or not ([`Kept::last`]).
    pub fn last(&self) -> Option<&Place> {
        self.decisions.last()
    }
}

/// Each pair of pieces a message on the record says meet.
fn told_to_meet(store: &dyn EventStore) -> Result<Vec<[Piece; 2]>, Error> {
    let messages = messages(store)?.into_iter();
    Ok(messages
        .filter_map(|message| message.act.meets().cloned())
        .collect())
}

/// The clone that sent the ask `id`; `None` where no ask on the record has that id.
fn asker(store: &dyn EventStore, id: &str) -> Result<Option<CloneId>, Error> {
    let records = read_records(store, STREAM, id)?;
    let mut asks = records.iter().filter_map(message);
    Ok(asks.find(|sent| sent.act == Act::Asks).map(|ask| ask.clone))
}

/// When the question `id` was first raised; `None` where no question on the record has that id.
fn raised_at(store: &dyn EventStore, id: &str) -> Result<Option<SystemTime>, Error> {
    let records = read_records(store, STREAM, id)?;
    let raised = records.iter().find(|record| is_question(record));
    Ok(raised.map(|record| record.recorded_at))
}

/// Who has recorded on the project, each clone beside the name its orchestrator carries, read as [`say`]
/// reads it.
pub(crate) fn who_recorded(store: &dyn EventStore) -> Result<Named, Error> {
    let (mut named, from) = named_by_the_newest(store)?;
    note_from(store, &mut named, from)?;
    Ok(named)
}

/// Who had recorded by the newest message, and its revision; nobody and the record's start where none
/// says so.
fn named_by_the_newest(store: &dyn EventStore) -> Result<(Named, Revision), Error> {
    let since = newest(store)?.and_then(|last| Some((last.named?, last.revision)));
    Ok(since.unwrap_or((Named::new(), 0)))
}

/// [`note`] in `named` each record from the revision `from` on: the last one's revision, `None` where
/// there is none.
fn note_from(
    store: &dyn EventStore,
    named: &mut Named,
    from: Revision,
) -> Result<Option<Revision>, Error> {
    let mut last = None;
    store.read_stream_batched(STREAM, from, BATCH, &mut |events, _| {
        events.iter().for_each(|event| note(named, event));
        last = events.last().map(|event| event.revision).or(last);
        Ok(())
    })?;
    Ok(last)
}

/// The newest message on the project's record.
fn newest(store: &dyn EventStore) -> Result<Option<Message>, Error> {
    let newest = newest_of_group(store, STREAM, GROUP)?;
    Ok(newest.as_ref().and_then(message))
}

/// The stream of a clone's progress store that says which messages the clone was given.
const GIVEN: &str = "messages-given";

/// One entry of [`GIVEN`]: which record the clone read, the last message it read there, and the messages
/// it was given then.
#[derive(Serialize, Deserialize)]
struct Given {
    record: String,
    last: Option<Place>,
    ids: Vec<String>,
}

/// How far a reader is through the messages of one record.
#[derive(Default)]
pub struct Heard {
    /// The last message read, `None` before the first.
    last: Option<Place>,
    /// The messages given already, on whichever record: a place is one record's own, so where the clone
    /// changed its record, or that was put back to an earlier copy, their ids alone say so.
    pub given: HashSet<String>,
}

impl Heard {
    /// How far the clone whose progress store is `progress` was given the messages of `record`, the name
    /// that clone knows its record by.
    pub fn of(progress: &dyn EventStore, record: &str) -> Result<Self, Error> {
        Ok(heard_at(progress, record)?.1)
    }

    /// THE MESSAGES SENT SINCE that are for `clone` ([`Message::is_for`]), in the order sent, and past
    /// which this reader now is. It reads from the last message it read on; where that one no longer
    /// stands at its place the record was put back to an earlier copy, and is read from its start.
    pub fn hear(&mut self, store: &dyn EventStore, clone: &CloneId) -> Result<Vec<Message>, Error> {
        let place = |event: &Event| (event.position, event.id.clone());
        let before = self.last.as_ref().map_or(0, |(at, _)| at.saturating_sub(1));
        let mut read = store.read_group(STREAM, GROUP, before)?;
        if self.last.is_some() && read.first().map(place) == self.last {
            read.remove(0);
        } else {
            if before > 0 {
                read = store.read_group(STREAM, GROUP, 0)?;
            }
            self.last = None;
        }
        self.last = read.last().map(place).or(self.last.take());
        Ok(read
            .iter()
            .filter_map(message)
            .filter(|message| message.is_for(clone) && self.given.insert(message.id.clone()))
            .collect())
    }
}

/// [`Heard::of`], and the revision of the entry it was read from, [`NO_STREAM`] for none.
fn heard_at(progress: &dyn EventStore, record: &str) -> Result<(Revision, Heard), Error> {
    let Some(last) = progress.last_position(GIVEN, TYPE_AGENT_PROGRESS)? else {
        return Ok((NO_STREAM, Heard::default()));
    };
    let entries = entries(progress)?;
    let newest = entries.last().filter(|given| given.record == record);
    let heard = Heard {
        last: newest.and_then(|given| given.last.clone()),
        given: entries.into_iter().flat_map(|given| given.ids).collect(),
    };
    Ok((last, heard))
}

/// The entries of [`GIVEN`], oldest first.
fn entries(progress: &dyn EventStore) -> Result<Vec<Given>, Error> {
    let events = progress.read_stream(GIVEN, 0, Direction::Forward)?;
    let given = |event: &Event| {
        let mut data: serde_json::Value = event.decode()?;
        serde_json::from_value(data.get_mut("given")?.take()).ok()
    };
    Ok(events.iter().filter_map(given).collect())
}

/// Every message the clone whose progress store is `progress` was given, on whichever record.
pub fn given_ids(progress: &dyn EventStore) -> Result<Vec<String>, Error> {
    let entries = entries(progress)?;
    Ok(entries.into_iter().flat_map(|given| given.ids).collect())
}

/// Say in `progress` that the clone was given the messages `ids`, for a progress store begun afresh as
/// the clone changes its record.
pub fn keep_given(progress: &dyn EventStore, ids: Vec<String>) -> Result<(), Error> {
    let kept = Given {
        record: String::new(),
        last: None,
        ids,
    };
    let entry = entry(kept, "kept which messages this clone was given");
    let kept = progress.append(GIVEN, ExpectedRevision::Any, &[entry])?;
    kept.one("the messages a clone was given").map(drop)
}

/// The entry of [`GIVEN`] that says `given`, whose line of progress is `activity`.
fn entry(given: Given, activity: &str) -> Event {
    let data = json!({"id": "rigger say", "activity": activity, "given": given});
    Event::new(TYPE_AGENT_PROGRESS, data.to_string().into_bytes())
}

/// WHAT A CLONE WAS NOT GIVEN YET, MARKED GIVEN: the messages for `clone` on `store`, the record it
/// knows by the name `record`, that no session of it was given, `progress` being the clone's own
/// progress store. The mark lands right behind the one it was read from, so of calls made at once one
/// is given a message. A clone nothing was sent on the record of since costs that look alone.
pub fn take(
    store: &dyn EventStore,
    progress: &dyn EventStore,
    record: &str,
    clone: &CloneId,
) -> Result<Vec<Message>, Error> {
    loop {
        let (last, mut heard) = heard_at(progress, record)?;
        let before = heard.last.clone();
        let messages = heard.hear(store, clone)?;
        if heard.last == before {
            return Ok(messages);
        }
        let given = Given {
            record: record.to_string(),
            last: heard.last,
            ids: messages.iter().map(|message| message.id.clone()).collect(),
        };
        let activity = format!("gave a session {} message(s)", messages.len());
        let marked = [entry(given, &activity)];
        match progress.append(GIVEN, ExpectedRevision::after(last), &marked) {
            Ok(marked) => {
                return marked
                    .one("the messages a session was given")
                    .map(|_| messages)
            }
            Err(Error::Conflict { .. }) => {}
            Err(e) => return Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::eventstore::namespace::Namespaced;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::META_GROUP;
    use crate::listening_store::{listen, stop};
    use crate::test_support::{
        a_question, answering, append_decisions, raising, CountedRead, ReadCountingStore,
    };
    use rigger_domain::labels::{Kind, Label, Listens};
    use rigger_domain::messages::{Passed, Sought, Spoken, Standing};
    use rigger_domain::run::live::{LiveRun, Meeting};
    use rigger_domain::run::stamp::{made_by_rigger, riggers_own, Stamp, META_ORCHESTRATOR};

    fn memory() -> Store {
        Store::open(":memory:").unwrap()
    }

    fn clone(name: &str) -> CloneId {
        (format!("/work/{name}"), "host".to_string())
    }

    /// `store` as the clone `name` appends to it.
    fn of<'a>(store: &'a dyn EventStore, name: &str) -> Namespaced<'a> {
        let (path, host) = clone(name);
        Namespaced::new(store, "p").stamped(Some(Stamp::of_clone(&path, &host, None)))
    }

    /// SEND `text` with no label.
    fn say(store: &dyn EventStore, text: &str) -> Result<String, Error> {
        say_about(store, text, BTreeSet::new())
    }

    /// SEND `text` about the labels `about`.
    fn say_about(
        store: &dyn EventStore,
        text: &str,
        about: BTreeSet<Label>,
    ) -> Result<String, Error> {
        match say_to(store, text, about, Act::Tells)? {
            Said::Sent(id, _) => Ok(id),
            other => panic!("a message that answers nothing is sent: {other:?}"),
        }
    }

    /// SEND `text` about the labels `about`, doing `act`.
    fn say_to(
        store: &dyn EventStore,
        text: &str,
        about: BTreeSet<Label>,
        act: Act,
    ) -> Result<Said, Error> {
        let text = text.to_string();
        super::say(store, &Saying { text, about, act }, None)
    }

    /// Have the clone `name` record something on `store`.
    fn records(store: &dyn EventStore, name: &str) {
        let work = Event::new("Work", b"{}".to_vec());
        let store = of(store, name);
        store
            .append(STREAM, ExpectedRevision::Any, &[work])
            .unwrap();
    }

    /// The clones the newest message on `store` says had recorded.
    fn recorded(store: &dyn EventStore) -> Vec<String> {
        let named = newest(&of(store, "a")).unwrap().unwrap().named.unwrap();
        named.into_keys().map(|(path, _)| path).collect()
    }

    fn texts(messages: Vec<Message>) -> Vec<String> {
        messages.into_iter().map(|m| m.text).collect()
    }

    /// WHO HAD RECORDED, AT WHAT COST: the first message reads the record whole, and each later one
    /// from the message before it, whose clones and whose sender it keeps, so a send costs what was
    /// recorded since.
    #[test]
    fn a_send_reads_what_was_recorded_since_the_last_message() {
        let backend = memory();
        for name in ["a", "b", "a"] {
            records(&backend, name);
        }
        let counted = ReadCountingStore::new(&backend);
        let mut read = 0;
        let mut costs = |said: &str| {
            say(&of(&counted, "s"), said).unwrap();
            let cost = counted.materialized() - read;
            read += cost;
            cost
        };
        assert_eq!(costs("first"), 3, "the record whole");
        assert_eq!(recorded(&backend), ["/work/a", "/work/b"]);
        records(&backend, "c");
        assert_eq!(costs("second"), 1 + 2, "the message, and from it on");
        assert_eq!(
            recorded(&backend),
            ["/work/a", "/work/b", "/work/c", "/work/s"]
        );
        assert_eq!(costs("third"), 1 + 1);
    }

    /// ASKED AGAIN AND AGAIN FOR ALL THE MESSAGES (spec 321), each asking looks up the newest decision and reads
    /// what was recorded since the last, an ask's closing by a decision included, and no event where nothing
    /// was. One that fails, at the look or at the read, loses nothing: what it missed is in the next.
    #[test]
    fn each_asking_for_the_messages_reads_what_was_recorded_since_and_a_failed_one_loses_nothing() {
        let backend = memory();
        let mut held = HeldMessages::default();
        let emit = |data| append_decisions(&of(&backend, "b"), STREAM, [data]);
        let decide =
            |supersedes: &str| emit(json!({"id": "d-1", "summary": "s", "supersedes": supersedes}));
        let told = |read: &Conversation| -> Vec<(String, Option<String>)> {
            let page = read.page(&Sought::Newest, None, |_| Standing::new());
            let rows = page.rows.into_iter().map(|row| match row.said {
                Spoken::Message { message, closed } => {
                    (message.text.clone(), closed.map(|closed| closed.id))
                }
                Spoken::Question { asked, .. } => {
                    let stands = asked.standing().map(|answer| answer.id.clone());
                    (asked.id, stands)
                }
                Spoken::Answer { answer, .. } => (answer.id, None),
            });
            rows.collect()
        };
        let mut asked = |answered: usize| {
            let store = ReadCountingStore::new(&backend).capped(answered);
            let read = held.read(&of(&store, "a")).map(told).ok();
            let materialized = |read: &CountedRead| match read {
                CountedRead::Typed { materialized, .. } => Some(*materialized),
                _ => None,
            };
            (
                read,
                store
                    .reads()
                    .iter()
                    .filter_map(materialized)
                    .collect::<Vec<_>>(),
            )
        };
        let row = |text: &str, closed: Option<&str>| (text.to_string(), closed.map(String::from));
        assert_eq!(asked(2), (Some(vec![]), vec![]), "an empty record");
        say(&of(&backend, "a"), "first").unwrap();
        records(&backend, "b");
        let about = BTreeSet::new();
        let Said::Sent(ask, _) = say_to(&of(&backend, "a"), "may I?", about, Act::Asks).unwrap()
        else {
            panic!("an ask is sent");
        };
        let open = vec![row("first", None), row("may I?", None)];
        assert_eq!(asked(2), (Some(open.clone()), vec![2]), "what is there");
        assert_eq!(asked(2), (Some(open.clone()), vec![]), "nothing since");
        records(&backend, "b");
        assert_eq!(asked(2), (Some(open), vec![]), "nothing of a message since");

        decide(&ask);
        assert_eq!(asked(0), (None, vec![]), "the look fails");
        assert_eq!(asked(1), (None, vec![0]), "the read fails");
        let closed = vec![row("first", None), row("may I?", Some("d-1"))];
        assert_eq!(
            asked(2),
            (Some(closed.clone()), vec![1]),
            "the next reads it"
        );
        decide("d-0");
        assert_eq!(
            asked(2),
            (Some(closed.clone()), vec![1]),
            "one that bears on none"
        );
        let again = (Some(closed.clone()), vec![]);
        assert_eq!(asked(2), again, "and is not read again");

        // A question, and then its answer, are read as messages are.
        emit(raising("q-1", "wait?", &a_question()));
        let open = [&closed[..], &[row("q-1", None)]].concat();
        assert_eq!(asked(2), (Some(open.clone()), vec![1]), "a question");
        emit(answering("a-1", "q-1", "wait"));
        assert_eq!(asked(1), (None, vec![0]), "its answer, and the read fails");
        let given = [row("q-1", Some("a-1")), row("a-1", None)];
        let answered = [&closed[..], &given].concat();
        assert_eq!(asked(2), (Some(answered.clone()), vec![1]), "its answer");
        assert_eq!(asked(2), (Some(answered), vec![]), "nothing since");
    }

    /// A clone that records first while a message is being sent is among those it is for, and its record
    /// stands before the message.
    #[test]
    fn a_record_that_lands_while_a_message_is_sent_is_read_first() {
        let backend = memory();
        records(&backend, "a");
        let counted = ReadCountingStore::new(&backend);
        // The look for the newest message, then the read of the record.
        counted.after_call(1, |inner| records(inner, "late"));
        say(&of(&counted, "a"), "hi").unwrap();
        assert_eq!(recorded(&backend), ["/work/a", "/work/late"]);
        let log = of(&backend, "a");
        let log = log.read_stream(STREAM, 0, Direction::Forward).unwrap();
        let types: Vec<_> = log.iter().map(|e| e.type_.as_str()).collect();
        assert_eq!(types, ["Work", "Work", "DecisionMade"]);
    }

    /// A MESSAGE FROM BEFORE LABELS names no orchestrator, so the send after one reads the record whole
    /// again, and the next only what was recorded since.
    #[test]
    fn a_send_after_a_message_from_before_labels_reads_the_record_whole_once() {
        let backend = memory();
        records(&backend, "a");
        say(&of(&backend, "s"), "old").unwrap();
        let log = of(&backend, "s").read_stream(STREAM, 0, Direction::Forward);
        let mut log = log.unwrap();
        let mut data: serde_json::Value = log[1].decode().unwrap();
        data["message"].as_object_mut().unwrap().remove("named");
        log[1].data = data.to_string().into_bytes();
        let before = memory();
        Namespaced::new(&before, "p")
            .append(STREAM, ExpectedRevision::NoStream, &log)
            .unwrap();
        let counted = ReadCountingStore::new(&before);
        let mut read = 0;
        for cost in [1 + 2, 1 + 1] {
            say(&of(&counted, "s"), "new").unwrap();
            assert_eq!(counted.materialized() - read, cost);
            read = counted.materialized();
            assert_eq!(recorded(&before), ["/work/a", "/work/s"]);
        }
    }

    /// WHAT A CLONE LISTENS TO AS THE MESSAGE LANDS (spec 223): a clone whose run starts while a message
    /// about it is sent is given it; one whose run is over by then is not; and the clone goes by the name
    /// its orchestrator last gave, not the one its run was started under.
    #[test]
    fn a_message_goes_to_the_clones_that_listen_to_its_labels_as_it_lands() {
        let as_console = |type_: &str, data: &str| {
            let event = Event::new(type_, data.as_bytes().to_vec());
            event
                .with_meta("run_id", "r-1")
                .with_meta(META_ORCHESTRATOR, "console")
        };
        let append = |store: &dyn EventStore, event: Event| {
            let store = of(store, "b");
            store
                .append(STREAM, ExpectedRevision::Any, &[event])
                .unwrap();
        };
        let started = || as_console("RunStarted", r#"{"run":"r-1","spec":"specs/7-x.md"}"#);
        let about = |label: &str| BTreeSet::from([label.parse().unwrap()]);
        let backend = memory();
        for name in ["a", "b", "c"] {
            records(&backend, name);
        }
        let hears = |label: &str| {
            say_about(&of(&backend, "a"), "hi", about(label)).unwrap();
            let sent = newest(&of(&backend, "a")).unwrap().unwrap();
            let to: Vec<_> = sent.to.into_iter().map(|(path, _)| path).collect();
            to
        };
        assert_eq!(hears("run:r-1"), [""; 0]);
        let counted = ReadCountingStore::new(&backend);
        // The two reads that find the newest message, that of the record and that of what each clone
        // chose, then that of the runs' starts.
        counted.after_call(4, |inner| append(inner, started()));
        say_about(&of(&counted, "a"), "hi", about("run:r-1")).unwrap();
        let sent = newest(&of(&backend, "a")).unwrap().unwrap();
        assert_eq!(sent.to, [clone("b")].into());

        append(&backend, as_console("UnitStarted", r#"{"id":"u1"}"#));
        assert_eq!(hears("spec:7"), ["/work/b"]);
        assert_eq!(hears("to:console"), ["/work/b"]);
        say(&of(&backend, "b"), "I am b now").unwrap();
        append(&backend, as_console("UnitStarted", r#"{"id":"u2"}"#));
        assert_eq!(hears("to:console"), [""; 0]);
        assert_eq!(hears("to:b"), ["/work/b"]);
        for unit in ["u1", "u2"] {
            let landed = format!(r#"{{"id":"{unit}"}}"#);
            append(&backend, as_console("UnitIntegrated", &landed));
        }
        assert_eq!(hears("spec:7"), [""; 0], "the run is done");
    }

    /// A SEND OVERTAKEN READS ON FROM WHERE IT WAS: a labelled send another record lands ahead of reads that
    /// record and none of the live run's again, so one on a busy record costs what lands beside it; and the
    /// run done by that record listens to nothing as the message lands.
    #[test]
    fn a_labelled_send_that_is_overtaken_reads_only_what_landed_since() {
        let backend = memory();
        let of_the_run = |type_: &str, data: &str| {
            let event = Event::new(type_, data.as_bytes().to_vec()).with_meta("run_id", "r-1");
            let store = of(&backend, "b");
            store
                .append(STREAM, ExpectedRevision::Any, &[event])
                .unwrap();
        };
        of_the_run("RunStarted", r#"{"run":"r-1","spec":"specs/7-x.md"}"#);
        of_the_run("UnitStarted", r#"{"id":"u1"}"#);
        let counted = ReadCountingStore::new(&backend);
        // The look for the newest message, the record, what each clone chose, the runs' starts, the runs.
        counted.after_call(4, |_| of_the_run("UnitIntegrated", r#"{"id":"u1"}"#));
        let about = BTreeSet::from(["spec:7".parse().unwrap()]);
        say_about(&of(&counted, "a"), "hi", about).unwrap();
        let read = 2 + 1 + 2;
        let on = 1 + 1;
        assert_eq!(counted.materialized(), read + on);
        let sent = newest(&of(&backend, "a")).unwrap().unwrap();
        assert_eq!(sent.to, BTreeSet::new());
    }

    /// A CHOICE MADE WHILE A MESSAGE IS SENT (spec 223): a clone that chooses a label once the send has read
    /// what each chose is given the message, and one that ends its choice then is not. A label
    /// chosen twice is chosen once.
    #[test]
    fn a_choice_made_or_ended_while_a_message_is_sent_counts() {
        let backend = memory();
        for name in ["a", "b", "c"] {
            records(&backend, name);
        }
        let label: Label = "topic:x".parse().unwrap();
        listen(&of(&backend, "b"), &clone("b"), &label).unwrap();
        let counted = ReadCountingStore::new(&backend);
        // The look for the newest message, that of the record, then that of what each clone chose.
        counted.after_call(2, |inner| {
            let (b, c) = (clone("b"), clone("c"));
            assert!(listen(&of(inner, "c"), &c, &label).unwrap());
            assert!(!listen(&of(inner, "c"), &c, &label).unwrap());
            let (had, left) = stop(&of(inner, "b"), &b, &label).unwrap();
            let given = BTreeSet::from(["to:b".parse().unwrap()]);
            let chosen = BTreeSet::new();
            assert_eq!((had, left), (true, Listens { chosen, given }));
        });
        say_about(&of(&counted, "a"), "hi", [label.clone()].into()).unwrap();
        let sent = newest(&of(&backend, "a")).unwrap().unwrap();
        assert_eq!(sent.to, [clone("c")].into());
    }

    /// THE SENDER IS WHOSE THE STORE IS: an ask says it is asked by the clone that sent it, and through a
    /// store that names nobody nothing is sent.
    #[test]
    fn a_message_is_from_whom_its_store_is_for() {
        let backend = memory();
        let ask = |store: &dyn EventStore| say_to(store, "may I?", BTreeSet::new(), Act::Asks);
        let refused = ask(&Namespaced::new(&backend, "p")).unwrap_err();
        assert_eq!(
            refused.to_string(),
            Error::Backend("a message has no sender".to_string()).to_string()
        );
        let asks = || {
            let read = of(&backend, "a").read_group(STREAM, GROUP, 0).unwrap();
            let owed =
                |ask: &Event| ask.decode::<serde_json::Value>().unwrap()["owed"]["reason"].clone();
            read.iter().map(owed).collect::<Vec<_>>()
        };
        assert_eq!(asks(), [""; 0]);
        ask(&of(&backend, "b")).unwrap();
        assert_eq!(asks(), ["asked by b (/work/b on host)"]);
    }

    /// WHAT AN ANSWER COSTS AND WHERE IT GOES (spec 222): it reads its ask by its id beside what any send
    /// reads and goes to the clone that asked, though that listens to none of its labels; one that names a
    /// message that is no ask, or no record, is not sent.
    #[test]
    fn an_answer_goes_to_the_clone_that_asked_and_one_to_no_ask_is_not_sent() {
        let backend = memory();
        let about = || BTreeSet::from(["tag:nobodys".parse().unwrap()]);
        let ask = say_to(&of(&backend, "a"), "may I?", about(), Act::Asks);
        let Said::Sent(ask, _) = ask.unwrap() else {
            panic!("an ask is sent");
        };
        let told = say(&of(&backend, "a"), "hi").unwrap();
        let head = || newest(&of(&backend, "a")).unwrap().unwrap();
        for id in [&told, "message-none", ""] {
            let act = Act::Answers(id.to_string());
            let sent = say_to(&of(&backend, "b"), "yes", about(), act).unwrap();
            assert_eq!((sent, head().id), (Said::NoAsk, told.clone()), "{id:?}");
        }
        let counted = ReadCountingStore::new(&backend);
        let answers = Act::Answers(ask);
        say_to(&of(&counted, "b"), "yes", about(), answers.clone()).unwrap();
        let answer = head();
        assert_eq!((answer.act, answer.to), (answers, [clone("a")].into()));
        // The ask, the newest message, and the record from that on.
        assert_eq!(counted.materialized(), 1 + 1 + 1);
    }

    /// `store` as the driver of the run `r-<name>` of the clone `name` has it.
    fn driver<'a>(store: &'a dyn EventStore, name: &str) -> Namespaced<'a> {
        let (path, host) = clone(name);
        let by = Stamp::of_clone(&path, &host, None).of_run(&format!("r-{name}"), &[]);
        Namespaced::new(store, "p").stamped(Some(by))
    }

    /// Have the run `r-<name>` of each clone in `names` start on `store`.
    fn runs_start(store: &dyn EventStore, names: &[&str]) {
        for name in names {
            let start = serde_json::json!({ "run": format!("r-{name}") });
            let start = Event::new("RunStarted", start.to_string().into_bytes());
            let store = driver(store, name);
            store
                .append(STREAM, ExpectedRevision::Any, &[start])
                .unwrap();
        }
    }

    /// Have the run of the clone `name` start the piece `unit`, whose criterion names `files`.
    fn piece_starts(store: &dyn EventStore, name: &str, unit: &str, files: &[&str]) {
        let started = serde_json::json!({"id": unit, "spec_criterion": "it works"});
        let named = serde_json::json!({"id": unit, "precise": files});
        let records = [("UnitStarted", started), ("BlastRadiusComputed", named)]
            .map(|(type_, data)| Event::new(type_, data.to_string().into_bytes()));
        let store = driver(store, name);
        store
            .append(STREAM, ExpectedRevision::Any, &records)
            .unwrap();
    }

    /// Look for the meetings of the run of the clone `name`, whose workflow lists `list_files`.
    fn look(store: &dyn EventStore, name: &str, list_files: &[&str]) {
        let list: Vec<String> = list_files.iter().map(|glob| glob.to_string()).collect();
        tell_of_meetings(&driver(store, name), &list).unwrap();
    }

    /// Each notice on `store`, in the order sent, as `run run, <told before>: file file`, its files those of its
    /// labels; each is worded as [`Saying::of`] words these.
    fn told(store: &dyn EventStore) -> Vec<String> {
        let told = |message: Message| {
            let runs = message.act.meets()?.clone();
            let files = message
                .about
                .iter()
                .filter(|label| label.kind() == Kind::File);
            let files: BTreeSet<String> = files.map(|file| file.value().to_string()).collect();
            let worded = |before: &usize| {
                let (runs, files) = (runs.clone(), files.clone());
                Saying::of(Meeting { runs, files }, *before).text == message.text
            };
            let before = (0..10).find(worded).expect("the words of a notice");
            let files: Vec<&str> = files.iter().map(String::as_str).collect();
            let [one, other] = &runs;
            Some(format!(
                "{} {}, {before}: {}",
                one.run,
                other.run,
                files.join(" ")
            ))
        };
        let messages = messages(&of(store, "a")).unwrap();
        messages.into_iter().filter_map(told).collect()
    }

    /// EACH FILE ONCE, HOWEVER TWO DRIVERS INTERLEAVE (spec 245): where the other one's look runs whole between any
    /// two reads of this one's, and one has seen a file the other has not, since a piece that names it started in
    /// between or since the other's workflow lists the file, the notices together name each file once, the later
    /// one only what the earlier did not, and both clones are given each.
    #[test]
    fn two_drivers_that_look_at_once_tell_of_each_file_once() {
        // (the files the other's piece names, those of one it starts in between, those its workflow lists, the
        // notices)
        type Row<'a> = (&'a [&'a str], &'a [&'a str], &'a [&'a str], &'a [&'a str]);
        let rows: [Row; 3] = [
            (&["x.rs", "y.rs"], &[], &[], &["r-a r-b, 0: x.rs y.rs"]),
            (&["x.rs"], &["y.rs"], &[], &["r-a r-b, 0: x.rs y.rs"]),
            (
                &["x.rs", "y.rs"],
                &[],
                &["x.rs"],
                &["r-a r-b, 0: y.rs", "r-a r-b, 1: x.rs"],
            ),
        ];
        for (named, since, listed, notices) in rows {
            let meeting = || {
                let backend = memory();
                runs_start(&backend, &["a", "b"]);
                piece_starts(&backend, "a", "u1", &["x.rs", "y.rs"]);
                piece_starts(&backend, "b", "u7", named);
                backend
            };
            let alone = meeting();
            let counted = ReadCountingStore::new(&alone);
            look(&counted, "a", &[]);
            let reads = counted.reads().len();
            for at in 0..reads {
                let case = format!("{named:?} {since:?} {listed:?} behind read {at}");
                let (backend, looked) = (meeting(), std::sync::atomic::AtomicBool::new(false));
                let counted = ReadCountingStore::new(&backend);
                counted.after_call(at, |inner| {
                    piece_starts(inner, "b", "u8", since);
                    look(inner, "b", listed);
                    looked.store(true, std::sync::atomic::Ordering::SeqCst);
                });
                look(&counted, "a", &[]);
                assert!(looked.load(std::sync::atomic::Ordering::SeqCst), "{case}");
                assert_eq!(told(&backend), notices, "{case}");
                for sent in messages(&of(&backend, "a")).unwrap() {
                    assert_eq!(sent.to, ["a", "b"].map(clone).into(), "{case}");
                }
            }
        }
    }

    /// PASS ON, as `store` appends, the line `line` the owner typed at `at`, as the answer to `answers` where
    /// that names a question.
    fn pass_on_at(
        store: &dyn EventStore,
        line: &str,
        at: std::time::SystemTime,
        answers: Option<&str>,
    ) -> Said {
        let passed = Passed {
            line: line.to_string(),
            at,
            answers: answers.map(String::from),
        };
        say_to(store, "go", BTreeSet::new(), Act::Passes(passed)).unwrap()
    }

    /// A LINE ANSWERS EACH QUESTION ONCE (spec 241): passed on plainly or as the answer to one question, it is
    /// taken for each question it has not answered yet, by the clone that passed it on or another, and for none
    /// twice; passed on in any way it is not sent plainly again, and another line answers the same question.
    #[test]
    fn a_line_of_the_owners_is_passed_on_once_for_each_question_it_answers() {
        let backend = memory();
        for id in ["q-1", "q-2"] {
            let asks = raising(id, "wait?", &a_question());
            append_decisions(&of(&backend, "b"), STREAM, [asks]);
        }
        let now = std::time::SystemTime::now();
        let mut sent = Vec::new();
        // (the clone, the line, the question, which of those sent before it repeats)
        for (name, line, answers, repeats) in [
            ("a", "l-1", None, None),
            ("a", "l-1", Some("q-1"), None),
            ("a", "l-1", Some("q-1"), Some(1)),
            ("b", "l-1", Some("q-1"), Some(1)),
            ("b", "l-1", Some("q-2"), None),
            ("a", "l-1", Some("q-2"), Some(2)),
            ("a", "l-1", None, Some(0)),
            ("a", "l-2", Some("q-1"), None),
            ("a", "l-2", None, Some(3)),
        ] {
            let case = format!("{line} for {answers:?} by {name}");
            match (pass_on_at(&of(&backend, name), line, now, answers), repeats) {
                (Said::Sent(id, _), None) => sent.push(id),
                (said, Some(first)) => {
                    assert_eq!(said, Said::Already(sent[first].clone()), "{case}");
                }
                (said, None) => panic!("{case} is sent: {said:?}"),
            }
        }
        let messages = messages(&of(&backend, "a")).unwrap();
        let ids: Vec<String> = messages.into_iter().map(|message| message.id).collect();
        assert_eq!(ids, sent);
    }

    /// WHAT A LINE ANSWERS (spec 241): a question on the record, whoever asked it, where the line was typed no
    /// earlier than that was first raised, its stating again counting for nothing. For an id no question has, a
    /// decision's, an answer's or an ask's among them, and for a line from before the question, nothing is sent;
    /// and what is sent says where on the log it landed.
    #[test]
    fn a_line_answers_a_question_on_the_record_raised_by_when_it_was_typed() {
        let backend = memory();
        let ask = say_to(&of(&backend, "b"), "may I?", BTreeSet::new(), Act::Asks);
        let Said::Sent(ask, _) = ask.unwrap() else {
            panic!("an ask is sent");
        };
        let asks = || raising("q-1", "wait?", &a_question());
        append_decisions(&of(&backend, "b"), STREAM, [asks()]);
        let others = [
            json!({"id": "d-1", "summary": "s"}),
            answering("a-1", "q-1", "go"),
            raising("q-2", "wait?", &a_question()),
        ];
        append_decisions(&of(&backend, "b"), STREAM, others);
        append_decisions(&of(&backend, "b"), STREAM, [asks()]);
        let log = |store: &Store| of(store, "a").read_stream(STREAM, 0, Direction::Forward);
        let before = log(&backend).unwrap();
        let raised = before[1].recorded_at;
        let (later, instant) = (
            std::time::SystemTime::now(),
            std::time::Duration::from_nanos(1),
        );
        for (answers, at, said) in [
            ("q-none", later, Said::NoQuestion),
            ("", later, Said::NoQuestion),
            ("d-1", later, Said::NoQuestion),
            ("a-1", later, Said::NoQuestion),
            (&*ask, later, Said::NoQuestion),
            ("q-1", raised - instant, Said::TypedBefore(raised)),
        ] {
            let refused = pass_on_at(&of(&backend, "a"), "l-1", at, Some(answers));
            assert_eq!(refused, said, "{answers:?}");
        }
        assert_eq!(log(&backend).unwrap().len(), before.len(), "nothing landed");
        for (line, at) in [("l-1", raised), ("l-2", raised + instant)] {
            let said = pass_on_at(&of(&backend, "a"), line, at, Some("q-1"));
            let landed = log(&backend).unwrap().pop().unwrap();
            let id = rigger_domain::run::graph_node_id(&landed).unwrap();
            assert_eq!(said, Said::Sent(id, landed.position), "{line}");
        }
    }

    /// A LINE OF THE OWNER'S IS PASSED ON ONCE (spec 227), known by its host's id for it: asked for again, by
    /// the clone that did or another, it is not sent and the first message is named; and so where another
    /// sends it between any two reads of this one's. The same words typed again are another line.
    #[test]
    fn a_line_of_the_owners_is_passed_on_once_however_two_sends_interleave() {
        let pass_on = |store: &dyn EventStore, line: &str| {
            pass_on_at(store, line, std::time::SystemTime::UNIX_EPOCH, None)
        };
        let sent = |store: &dyn EventStore| -> Vec<String> {
            let sent = messages(&of(store, "a")).unwrap().into_iter();
            sent.map(|message| message.id).collect()
        };
        let alone = memory();
        records(&alone, "b");
        let counted = ReadCountingStore::new(&alone);
        let Said::Sent(first, _) = pass_on(&of(&counted, "a"), "l-1") else {
            panic!("the first is sent");
        };
        let reads = counted.reads().len();
        for name in ["a", "b"] {
            let again = pass_on(&of(&alone, name), "l-1");
            assert_eq!(again, Said::Already(first.clone()), "{name}");
        }
        assert_eq!(sent(&alone), std::slice::from_ref(&first));
        let Said::Sent(second, _) = pass_on(&of(&alone, "a"), "l-2") else {
            panic!("another line is sent");
        };
        assert_eq!(sent(&alone), [first, second]);

        for at in 0..reads {
            let backend = memory();
            records(&backend, "b");
            let counted = ReadCountingStore::new(&backend);
            let (tell, told) = std::sync::mpsc::channel();
            counted.after_call(at, move |inner| {
                tell.send(pass_on(&of(inner, "b"), "l-1")).unwrap();
            });
            let said = pass_on(&of(&counted, "a"), "l-1");
            let Ok(Said::Sent(others, _)) = told.try_recv() else {
                panic!("the other is sent behind read {at}");
            };
            assert_eq!(said, Said::Already(others.clone()), "behind read {at}");
            assert_eq!(sent(&backend), [others], "behind read {at}");
        }
    }

    /// WHEN A LOOK TELLS AND WHAT IT COSTS (specs 222 and 245): one that finds no meeting reads the runs and never
    /// the messages; one that finds files not told of sends one notice of them all, however many pieces of each run
    /// name them, whichever driver looks; a piece that names only those, or one that stops naming a file and names
    /// it again, sends none; one that names another sends that alone, with the count of those told; and a store
    /// that is for no run is not read.
    #[test]
    fn a_look_tells_of_each_file_once_and_reads_no_message_where_none_meet() {
        let backend = memory();
        runs_start(&backend, &["a", "b"]);
        let look = |name: &str| {
            let counted = ReadCountingStore::new(&backend);
            look(&counted, name, &[]);
            let every_message = |read: &&CountedRead| match read {
                CountedRead::Group { group, after, .. } => (&**group, *after) == (GROUP, 0),
                _ => false,
            };
            let read = counted.reads();
            (read.iter().filter(every_message).count(), told(&backend))
        };
        let first = "r-a r-b, 0: w.rs x.rs y.rs".to_string();
        let second = "r-a r-b, 3: z.rs".to_string();
        let third = "r-a r-b, 4: v.rs".to_string();
        let one = || vec![first.clone()];
        let two = || vec![first.clone(), second.clone()];
        piece_starts(&backend, "a", "u1", &["w.rs", "x.rs"]);
        piece_starts(&backend, "a", "u2", &["x.rs", "y.rs", "z.rs", "v.rs"]);
        assert_eq!(look("a"), (0, vec![]), "one run at work alone");
        piece_starts(&backend, "b", "u6", &["q.rs"]);
        assert_eq!(look("b"), (0, vec![]), "a piece that names another file");
        piece_starts(&backend, "b", "u7", &["w.rs", "x.rs", "y.rs"]);
        piece_starts(&backend, "b", "u8", &["x.rs", "y.rs"]);
        // For the files told, then for those told as the notice lands.
        assert_eq!(look("b"), (1 + 1, one()), "several pieces of each");
        for name in ["b", "a"] {
            assert_eq!(look(name), (1, one()), "looked for again, by {name}");
        }
        piece_starts(&backend, "b", "u9", &["x.rs", "w.rs"]);
        assert_eq!(look("a"), (1, one()), "a later piece of the same files");
        piece_starts(&backend, "b", "u10", &["x.rs", "z.rs"]);
        assert_eq!(look("a"), (1 + 1, two()), "a later piece of another file");
        piece_starts(&backend, "b", "u10", &["q.rs"]);
        assert_eq!(look("b"), (1, two()), "a file dropped");
        piece_starts(&backend, "b", "u10", &["z.rs"]);
        assert_eq!(look("b"), (1, two()), "and named again");
        piece_starts(&backend, "b", "u11", &["v.rs", "z.rs"]);
        let all = [two(), vec![third]].concat();
        assert_eq!(look("b"), (1 + 1, all), "one behind two notices");

        let counted = ReadCountingStore::new(&backend);
        tell_of_meetings(&Namespaced::new(&counted, "p"), &[]).unwrap();
        assert_eq!(counted.reads(), []);
    }

    /// A PAIR IS TWO RUNS (spec 245): with three live runs that share files each pair is told for itself, one
    /// notice for each other run a look meets; and the next run of a clone is a pair of its own with each, told
    /// of all it shares, though its clone was told of the same files before.
    #[test]
    fn each_pair_of_runs_is_told_for_itself_and_a_clones_next_run_is_a_new_one() {
        let backend = memory();
        runs_start(&backend, &["a", "b", "c"]);
        for name in ["a", "b", "c"] {
            piece_starts(&backend, name, "u1", &["x.rs", "y.rs"]);
        }
        look(&backend, "a", &[]);
        let of_a = ["r-a r-b, 0: x.rs y.rs", "r-a r-c, 0: x.rs y.rs"];
        assert_eq!(told(&backend), of_a);
        look(&backend, "b", &[]);
        look(&backend, "c", &[]);
        let all = [&of_a[..], &["r-b r-c, 0: x.rs y.rs"]].concat();
        assert_eq!(told(&backend), all);

        let (path, host) = clone("b");
        let next = Stamp::of_clone(&path, &host, None).of_run("r-b2", &[]);
        let next = Namespaced::new(&backend, "p").stamped(Some(next));
        let records = [
            ("RunStarted", json!({"run": "r-b2"})),
            (
                "UnitStarted",
                json!({"id": "u1", "spec_criterion": "it works"}),
            ),
            (
                "BlastRadiusComputed",
                json!({"id": "u1", "precise": ["x.rs", "y.rs"]}),
            ),
        ];
        let records = records.map(|(type_, data)| Event::new(type_, data.to_string().into_bytes()));
        next.append(STREAM, ExpectedRevision::Any, &records)
            .unwrap();
        for _ in 0..2 {
            tell_of_meetings(&next, &[]).unwrap();
        }
        look(&backend, "a", &[]);
        let of_next = ["r-a r-b2, 0: x.rs y.rs", "r-b2 r-c, 0: x.rs y.rs"];
        assert_eq!(told(&backend), [&all[..], &of_next].concat());
    }

    /// A RECORD SHARED WITH A RIGGER FROM BEFORE (spec 245): a file its notice for a pair of pieces names is not
    /// told of again and another is, beside the count of those; and what that one reads a message by, as it
    /// shaped it, holds the new notice as one of rigger's own of both runs, each with the three names it needs.
    #[test]
    fn a_notice_for_a_pair_of_pieces_counts_and_a_rigger_from_before_reads_the_new_one() {
        #[derive(Deserialize, Debug, PartialEq)]
        struct Piece {
            run: String,
            unit: String,
            orchestrator: String,
        }
        #[derive(Deserialize)]
        struct Labelled {
            about: BTreeSet<Label>,
            to: BTreeSet<CloneId>,
            text: String,
        }
        #[derive(Deserialize)]
        struct Sent {
            recorded: BTreeSet<CloneId>,
            named: Option<Vec<(CloneId, String)>>,
            labelled: Option<Labelled>,
            meets: Option<[Piece; 2]>,
            passes: Option<Passed>,
            piece: Option<String>,
        }
        let backend = memory();
        runs_start(&backend, &["a", "b"]);
        let (a, b) = (clone("a"), clone("b"));
        let text = "two live runs meet: the criteria of piece u1 of run r-a (a) and of piece u7 of run r-b (b) \
                    both name x.rs";
        let about = ["file:x.rs", "run:r-a", "run:r-b"];
        let before = json!({
            "id": "message-before",
            "summary": format!("about {} | {text}", about.join(", ")),
            "message": {
                "recorded": [a, b],
                "named": [[a, "a"], [b, "b"]],
                "labelled": {"about": about, "to": [a, b], "text": text},
                "meets": [
                    {"run": "r-a", "unit": "u1", "orchestrator": "a"},
                    {"run": "r-b", "unit": "u7", "orchestrator": "b"},
                ],
            },
        });
        let before = Event::new(TYPE_DECISION_MADE, before.to_string().into_bytes());
        let before = made_by_rigger(before).with_meta(META_GROUP, GROUP);
        let store = driver(&backend, "a");
        store
            .append(STREAM, ExpectedRevision::Any, &[before])
            .unwrap();
        piece_starts(&backend, "a", "u1", &["x.rs", "y.rs"]);
        piece_starts(&backend, "b", "u7", &["x.rs"]);
        for name in ["a", "b"] {
            look(&backend, name, &[]);
            assert_eq!(messages(&store).unwrap().len(), 1, "by {name}");
        }
        piece_starts(&backend, "b", "u8", &["x.rs", "y.rs"]);
        look(&backend, "b", &[]);

        let group = store.read_group(STREAM, GROUP, 0).unwrap();
        let [_, notice] = &group[..] else {
            panic!("one notice more: {group:?}");
        };
        let mut data: serde_json::Value = notice.decode().unwrap();
        let sent: Sent = serde_json::from_value(data["message"].take()).unwrap();
        let met = |run: &str, orchestrator: &str| Piece {
            run: run.to_string(),
            unit: String::new(),
            orchestrator: orchestrator.to_string(),
        };
        assert_eq!(sent.meets, Some([met("r-a", "a"), met("r-b", "b")]));
        assert_eq!(riggers_own(notice), Some("rigger"));
        let both: BTreeSet<CloneId> = [a.clone(), b.clone()].into();
        let named = [(a, "a".to_string()), (b, "b".to_string())];
        assert_eq!(
            (sent.recorded, sent.named),
            (both.clone(), Some(named.into()))
        );
        assert_eq!((sent.passes, sent.piece), (None, None));
        let labelled = sent.labelled.unwrap();
        let about = ["file:y.rs", "run:r-a", "run:r-b"].map(|label| label.parse().unwrap());
        assert_eq!((labelled.about, labelled.to), (about.into(), both));
        let runs = [("r-a", "a"), ("r-b", "b")].map(|(run, orchestrator)| LiveRun {
            run: run.to_string(),
            orchestrator: orchestrator.to_string(),
        });
        let files = ["y.rs".to_string()].into();
        let text = Saying::of(Meeting { runs, files }, 1).text;
        assert_eq!(labelled.text, text);
    }

    /// AN AGENT'S MESSAGE (spec 225) is of the run its session was handed, whichever run its clone started
    /// since, or, handed none, of its clone's newest; it says the piece the agent works on, none for a unit
    /// the run plans in, and is given to its own run's clone beside the others; its run is read once however
    /// often the send is overtaken; and where the record holds no run of its own nothing is sent.
    #[test]
    fn an_agents_message_is_of_the_run_it_was_handed_and_says_its_piece() {
        let backend = memory();
        records(&backend, "b");
        let says = |store: &dyn EventStore, spawn: &str| {
            let about = ["run:r-a".parse().unwrap()].into();
            let saying = Saying {
                text: "hi".to_string(),
                about,
                act: Act::Tells,
            };
            super::say(store, &saying, Some(spawn)).unwrap()
        };
        let newest = || newest(&of(&backend, "b")).unwrap().unwrap();
        let builder = "u1/implementer#0";
        assert_eq!(says(&driver(&backend, "a"), builder), Said::NoRun);
        assert_eq!(says(&of(&backend, "a"), builder), Said::NoRun);
        runs_start(&backend, &["b"]);
        assert_eq!(says(&driver(&backend, "a"), builder), Said::NoRun);
        assert_eq!(messages(&of(&backend, "b")).unwrap(), []);

        runs_start(&backend, &["a"]);
        let planning = serde_json::json!({"units": ["plan", "u1"], "planning": ["plan"]});
        let plans = Event::new("DagRecorded", planning.to_string().into_bytes());
        let planned = driver(&backend, "a").append(STREAM, ExpectedRevision::Any, &[plans]);
        planned.unwrap();
        for unit in ["plan", "u1"] {
            piece_starts(&backend, "a", unit, &["src/x.rs"]);
        }
        let agent = |run: &str, spawn: &str, piece: Option<&str>| Agent {
            run: run.to_string(),
            spawn: spawn.to_string(),
            piece: piece.map(String::from),
        };
        for (spawn, piece) in [(builder, Some("u1")), ("plan/planner#0", None)] {
            let reads_of_a_run = |reads: Vec<CountedRead>| {
                let first = reads[0].clone();
                reads.into_iter().filter(|read| *read == first).count()
            };
            let overtaken = std::sync::atomic::AtomicBool::new(false);
            let counted = ReadCountingStore::new(&backend);
            // The four reads that find the run and read it, then the look for the newest message.
            counted.after_call(4, |inner| {
                records(inner, "b");
                overtaken.store(true, std::sync::atomic::Ordering::SeqCst);
            });
            let Said::Sent(id, _) = says(&driver(&counted, "a"), spawn) else {
                panic!("{spawn}: sent");
            };
            assert!(
                overtaken.load(std::sync::atomic::Ordering::SeqCst),
                "{spawn}"
            );
            assert_eq!(reads_of_a_run(counted.reads()), 1, "{spawn}");
            let sent = newest();
            assert_eq!(
                (sent.id, sent.agent),
                (id, Some(agent("r-a", spawn, piece)))
            );
            assert_eq!(sent.to, [clone("a")].into(), "{spawn}");
        }
        let taken = take(&of(&backend, "a"), &memory(), "r", &clone("a"));
        assert_eq!(texts(taken.unwrap()), ["hi", "hi"], "its own run's clone");

        let later = Event::new("RunStarted", br#"{"run":"r-later"}"#.to_vec())
            .with_meta("run_id", "r-later");
        let started = of(&backend, "a").append(STREAM, ExpectedRevision::Any, &[later]);
        started.unwrap();
        says(&driver(&backend, "a"), builder);
        assert_eq!(newest().agent, Some(agent("r-a", builder, Some("u1"))));
        says(&of(&backend, "a"), builder);
        assert_eq!(newest().agent, Some(agent("r-later", builder, None)));
    }

    /// ONCE, AND FOR WHAT IS NEW: a take answers what was sent to the clone since its last one, in
    /// order, its own messages passed over, and one with nothing new asks the group once, is handed the
    /// last message it read and no other, and marks nothing.
    #[test]
    fn a_take_answers_each_message_once_and_costs_the_new_ones() {
        let (backend, progress) = (memory(), memory());
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let counted = ReadCountingStore::new(&backend);
        let taken = || take(&of(&counted, "b"), &progress, "r", &clone("b"));
        assert_eq!(texts(taken().unwrap()), [""; 0]);
        for (from, text) in [("a", "one"), ("b", "mine"), ("a", "two")] {
            say(&of(&backend, from), text).unwrap();
        }
        assert_eq!(texts(taken().unwrap()), ["one", "two"]);
        assert_eq!(counted.materialized(), 3);
        let marks = || progress.read_stream(GIVEN, 0, Direction::Forward).unwrap();
        assert_eq!(marks().len(), 1);
        assert_eq!(texts(taken().unwrap()), [""; 0]);
        assert_eq!(counted.materialized(), 3 + 1, "the last one read alone");
        assert_eq!(marks().len(), 1);
        let groups = |read: &CountedRead| matches!(read, CountedRead::Group { .. });
        assert!(counted.reads().iter().all(groups), "{:?}", counted.reads());
        say(&of(&backend, "b"), "mine again").unwrap();
        assert_eq!(texts(taken().unwrap()), [""; 0]);
        assert_eq!(marks().len(), 2, "its own is read past once");
    }

    /// Of two takes at once the one whose mark lands second is given only what the first was not.
    #[test]
    fn a_take_another_overtakes_is_given_what_is_left() {
        let (backend, progress) = (memory(), memory());
        records(&backend, "b");
        say(&of(&backend, "a"), "one").unwrap();
        let counted = ReadCountingStore::new(&backend);
        let other = &progress;
        counted.after_call(0, move |inner| {
            let first = take(&of(inner, "b"), other, "r", &clone("b")).unwrap();
            assert_eq!(texts(first), ["one"]);
        });
        let store = of(&counted, "b");
        let second = take(&store, &progress, "r", &clone("b")).unwrap();
        assert_eq!(texts(second), [""; 0]);
    }

    /// A CLONE THAT CHANGES ITS RECORD: positions are one record's own, so on another it is given each
    /// message it was not given before, by its id, wherever that one stands, and once; and so with a
    /// progress store begun afresh that kept what it was given.
    #[test]
    fn a_clone_on_another_record_is_given_only_what_it_was_not_given() {
        let (first, progress, second) = (memory(), memory(), memory());
        records(&first, "b");
        for text in ["one", "two"] {
            say(&of(&first, "a"), text).unwrap();
        }
        let b = clone("b");
        assert_eq!(
            texts(take(&of(&first, "b"), &progress, "r", &b).unwrap()),
            ["one", "two"]
        );
        say(&of(&first, "a"), "three").unwrap();
        let log = of(&first, "a").read_stream(STREAM, 0, Direction::Forward);
        // Every record one place further on: "two" stands where "three" did.
        let copied = [vec![Event::new("Work", b"{}".to_vec())], log.unwrap()].concat();
        let there = Namespaced::new(&second, "p");
        there
            .append(STREAM, ExpectedRevision::NoStream, &copied)
            .unwrap();
        let afresh = memory();
        keep_given(&afresh, given_ids(&progress).unwrap()).unwrap();
        for progress in [&progress, &afresh] {
            let taken = || texts(take(&there, progress, "other", &b).unwrap());
            assert_eq!(taken(), ["three"]);
            assert_eq!(taken(), [""; 0]);
        }
    }

    /// A RECORD PUT BACK: where the record a clone knows by one name is put back to an earlier copy, a
    /// take and a running reader are given each message sent on it since and none again, whether it is
    /// shorter than the clone had read, as long, or longer; and so where the whole one is put back again.
    #[test]
    fn a_record_put_back_gives_what_was_sent_on_it_since_and_nothing_twice() {
        let b = clone("b");
        for since in 0..4 {
            let (whole, earlier, progress) = (memory(), memory(), memory());
            records(&whole, "b");
            say(&of(&whole, "a"), "one").unwrap();
            let log = of(&whole, "a").read_stream(STREAM, 0, Direction::Forward);
            let copy = Namespaced::new(&earlier, "p");
            copy.append(STREAM, ExpectedRevision::NoStream, &log.unwrap())
                .unwrap();
            for text in ["two", "three"] {
                say(&of(&whole, "a"), text).unwrap();
            }
            let mut running = Heard::of(&progress, "r").unwrap();
            let mut look = |record: &Store| {
                let store = of(record, "b");
                let rung = texts(running.hear(&store, &b).unwrap());
                let taken = || texts(take(&store, &progress, "r", &b).unwrap());
                let first = taken();
                assert_eq!(rung, first, "{since} since");
                assert_eq!(taken(), [""; 0], "{since} since, again");
                first
            };
            assert_eq!(look(&whole), ["one", "two", "three"]);

            let said: Vec<String> = (0..since).map(|at| format!("since {at}")).collect();
            for text in &said {
                say(&of(&earlier, "a"), text).unwrap();
            }
            assert_eq!(look(&earlier), said);
            say(&of(&earlier, "a"), "next").unwrap();
            assert_eq!(look(&earlier), ["next"], "{since} since");

            assert_eq!(look(&whole), [""; 0], "{since} since, the whole one");
            say(&of(&whole, "a"), "four").unwrap();
            assert_eq!(look(&whole), ["four"], "{since} since");
        }
    }

    /// A RECORD BEGUN AGAIN: one that holds no message yet is read past nothing, and the messages the
    /// clone was given stay given where the record that held them is put back.
    #[test]
    fn a_record_begun_again_forgets_no_message_given() {
        let (whole, empty, progress) = (memory(), memory(), memory());
        let b = clone("b");
        records(&whole, "b");
        say(&of(&whole, "a"), "one").unwrap();
        for (record, given) in [(&whole, &["one"][..]), (&empty, &[]), (&whole, &[])] {
            let taken = take(&of(record, "b"), &progress, "r", &b).unwrap();
            assert_eq!(texts(taken), given);
        }
    }

    /// A reader keeps its own place: what it heard is not marked given, and it starts from what was.
    #[test]
    fn a_reader_hears_each_message_once_and_marks_nothing() {
        let (backend, progress) = (memory(), memory());
        records(&backend, "b");
        let b = clone("b");
        let store = of(&backend, "b");
        for text in ["one", "two"] {
            say(&of(&backend, "a"), text).unwrap();
            if text == "one" {
                take(&store, &progress, "r", &b).unwrap();
            }
        }
        for _ in 0..2 {
            let mut heard = Heard::of(&progress, "r").unwrap();
            assert_eq!(texts(heard.hear(&store, &b).unwrap()), ["two"]);
            assert_eq!(texts(heard.hear(&store, &b).unwrap()), [""; 0]);
        }
    }
}
