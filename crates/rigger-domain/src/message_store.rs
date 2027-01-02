//! The store half of [`crate::messages`] (spec 216): [`say`] sends a message on the project's
//! record, one with labels to the clones that listen to what it is about as it lands (spec 223), an
//! answer to the clone that asked as well (spec 222), [`tell_of_meetings`] sends rigger's own where two
//! live runs meet, of each file once (spec 245), a line of the owner's is passed on once
//! (spec 227), and once for each question on the record it answers (spec 241), an agent's says the run it
//! is at work in and its piece there (spec 225), and [`take`] answers the messages a reader was not given yet,
//! a page of them where its host shows no more, and enters a receipt of them. What a reader was given is on the project's record, in a group of that
//! reader's own (spec 245): a session's by the id its host names it by, and the clone's own where the host
//! names none ([`Reader`]). Every look for a reader's messages costs its newest receipt, the last message
//! that names and those sent since ([`EventStore::read_group`]), never the record; and a page of
//! them all asked for again and again costs what was recorded since the last asking ([`HeldMessages`],
//! spec 321).

use std::collections::{BTreeMap, HashSet};
use std::time::SystemTime;

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::messages::{
    self, hand_over, is_of_the_conversation, message, note, sent, Act, Agent, Conversation, Handed,
    Message, Named, Saying, GROUP,
};
use crate::questions::is_question;
use crate::run::graph_node_id;
use crate::run::live::{meetings, piece_of};
use crate::run::read::{
    listening_by, read_chosen, read_current_run, read_on, read_records, read_standing_runs,
};
use crate::run::stamp::CloneId;
use crate::telling::{readers_group, receipt, receipt_of, receipts_group, ReadIn, Receipt};

use crate::eventstore::{
    newest_of_group, Direction, Error, Event, EventStore, ExpectedRevision, Kept, Place, Position,
    Revision, NO_STREAM,
};
use crate::run::STREAM;
use crate::run_store::CloneIsGone;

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
/// ([`raised_at`]), which no later record changes. Of what is said once, that two runs meet in a file or a line
/// of the owner's, only what no message on the record says yet is sent ([`Saying::left_of`]), and nothing where
/// that is all of it: that is asked as it lands, since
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
pub fn say(
    store: &dyn EventStore,
    saying: &Saying,
    spawn: Option<&str>,
    clone_is_gone: CloneIsGone,
) -> Result<Said, Error> {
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
        let said = match saying.act.is_said_once() {
            true => messages(store)?,
            false => Vec::new(),
        };
        let saying = match saying.left_of(&said) {
            Ok(left) => left,
            Err(first) => return Ok(Said::Already(first)),
        };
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
            &store.new_id(),
            &saying,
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

/// TELL THE CLONES OF EACH MEETING (specs 222 and 245) of the run `store` is for with another live run on the
/// record ([`meetings`]): one message of rigger's own for each other run ([`Saying::of`]), of every file the two
/// share that no message told of them yet, none where there is no such file, and naming no file a glob of
/// `list_files` matches. Where that run meets none, only the live runs are read. A store that names nobody is for
/// no run.
pub fn tell_of_meetings(
    store: &dyn EventStore,
    list_files: &[String],
    clone_is_gone: CloneIsGone,
) -> Result<(), Error> {
    let Some(by) = store.whose() else {
        return Ok(());
    };
    let runs = read_standing_runs(store, STREAM, clone_is_gone, |_| true)?;
    let meetings = meetings(&runs, by, list_files, clone_is_gone);
    if meetings.is_empty() {
        return Ok(());
    }
    let said = messages(store)?;
    for meeting in meetings {
        let saying = Saying::of(meeting, 0);
        // `say` asks it again as the notice lands; asked here, a look with nothing new costs this one read.
        if saying.left_of(&said).is_ok() {
            say(store, &saying, None, clone_is_gone)?;
        }
    }
    Ok(())
}

/// Every message on the record, in the order sent.
pub fn messages(store: &dyn EventStore) -> Result<Vec<Message>, Error> {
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
pub fn who_recorded(store: &dyn EventStore) -> Result<Named, Error> {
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

/// The stream of a clone's own progress store on which a rigger from before the receipts (spec 245) marked
/// which messages the clone was given. Nothing writes it any more.
const GIVEN: &str = "messages-given";

/// THE ONE READ OF AN OLD FILE'S MARKS: every message the clone whose progress store is `progress` was
/// marked as given there, by id, on whichever record.
pub fn marked_given(progress: &dyn EventStore) -> Result<Vec<String>, Error> {
    let entries = progress.read_stream(GIVEN, 0, Direction::Forward)?;
    let ids = |entry: &Event| -> Option<Vec<String>> {
        let mut data: serde_json::Value = entry.decode()?;
        serde_json::from_value(data["given"]["ids"].take()).ok()
    };
    Ok(entries.iter().filter_map(ids).flatten().collect())
}

/// What a look asks for the ids an old file marks as given ([`marked_given`]), where the record names no
/// furthest reader of the clone.
pub type Marked<'a> = &'a dyn Fn() -> Result<Vec<String>, Error>;

/// WHO READS THE MESSAGES FOR A CLONE (spec 245): a session, by the id its host names it by, or, where the
/// host names none, as at a bare terminal, the clone itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reader {
    /// `None` where the reader is the clone.
    pub session: Option<String>,
    pub clone: CloneId,
}

impl Reader {
    /// The reader that is `session` looking from `clone`, and `clone` itself for none or an empty id.
    pub fn of(session: Option<String>, clone: CloneId) -> Self {
        let session = session.filter(|id| !id.is_empty());
        Reader { session, clone }
    }

    /// Its clone, by its path and its host.
    fn clone_id(&self) -> (&str, &str) {
        (&self.clone.0, &self.clone.1)
    }

    /// The group its receipts are entered in ([`receipts_group`]).
    pub fn group(&self) -> String {
        receipts_group(self.session.as_deref(), self.clone_id())
    }

    /// How a receipt names it ([`Receipt::session`]).
    fn named(&self) -> &str {
        self.session.as_deref().unwrap_or_default()
    }

    /// The group of the receipts of the reader a receipt of its clone names as `session`.
    fn group_of(&self, session: &str) -> String {
        let session = Some(session).filter(|id| !id.is_empty());
        receipts_group(session, self.clone_id())
    }
}

/// Where the message `event` stands: what a receipt names it by.
fn place(event: &Event) -> Place {
    (event.position, event.id.clone())
}

/// The newest receipt of the group `group` ([`receipt_of`]), with its revision. A record in the group that
/// rigger did not mark its own, as `rigger emit` can put one there, counts for nothing: the group is then
/// read whole for the newest that is a receipt.
fn newest_receipt(
    store: &dyn EventStore,
    group: &str,
) -> Result<Option<(Revision, Receipt)>, Error> {
    let Some(newest) = newest_of_group(store, STREAM, group)? else {
        return Ok(None);
    };
    let read = |entry: &Event| Some((entry.revision, receipt_of(entry)?));
    if let Some(receipt) = read(&newest) {
        return Ok(Some(receipt));
    }
    let entries = store.read_group(STREAM, group, 0)?;
    Ok(entries.iter().rev().find_map(read))
}

/// How far `receipt` says its reader is for `clone`.
fn read_in<'a>(receipt: Option<&'a Receipt>, clone: &CloneId) -> Option<&'a ReadIn> {
    receipt?.read.iter().find(|read| read.clone == *clone)
}

/// The messages of the record past `from`, in the order sent: all of them for none. Where that message no
/// longer stands at its position, as on a record moved onto a server, it is found by its id, and where the
/// record does not hold it the messages are read from their start.
fn past(store: &dyn EventStore, from: Option<&Place>) -> Result<Vec<Event>, Error> {
    let Some((at, id)) = from else {
        return store.read_group(STREAM, GROUP, 0);
    };
    let mut read = store.read_group(STREAM, GROUP, at.saturating_sub(1))?;
    if read.first().map(place).as_ref() == from {
        read.remove(0);
        return Ok(read);
    }
    if *at > 1 {
        read = store.read_group(STREAM, GROUP, 0)?;
    }
    let found = read.iter().position(|sent| sent.id == *id);
    Ok(read.split_off(found.map_or(0, |found| found + 1)))
}

/// The index in `read`, messages in the order sent, of the one `place` names, by its id: `None` where it
/// is none of them.
fn index_in(read: &[Event], place: Option<&Place>) -> Option<usize> {
    let (_, id) = place?;
    read.iter().position(|sent| sent.id == *id)
}

/// WHERE A READER STANDS, as one look reads it from the record.
struct Standing {
    /// The reader's newest receipt, with its revision.
    own: Option<(Revision, Receipt)>,
    /// The message it reads on from, `None` for the record's start.
    from: Option<Place>,
    /// Whether it is a session that has not looked from this clone before, whose first look says so.
    is_new_here: bool,
    /// The clone's furthest reader, where this look read it: by the name a receipt gives it, with how far
    /// it is, and `None` within where the record names none.
    furthest: Option<Option<(String, Option<Place>)>>,
}

impl Standing {
    /// Where `reader` stands on `store`. A session that has looked from its clone reads on from where its
    /// own newest receipt says. One new to the clone, and the clone itself at each look, start where the
    /// clone's furthest reader stands, and, where the record names none, after the newest message
    /// `marked` names as given, which is asked only then.
    fn of(store: &dyn EventStore, reader: &Reader, marked: Marked) -> Result<Self, Error> {
        let own = newest_receipt(store, &reader.group())?;
        let receipt = own.as_ref().map(|(_, receipt)| receipt);
        let here = read_in(receipt, &reader.clone);
        if let (Some(_), Some(here)) = (&reader.session, here) {
            return Ok(Standing {
                from: here.at.clone(),
                is_new_here: false,
                furthest: None,
                own,
            });
        }
        let is_new_here = reader.session.is_some();
        let furthest = furthest(store, reader, receipt)?;
        let from = match &furthest {
            Some((_, at)) => at.clone(),
            None => newest_marked(store, marked()?)?,
        };
        Ok(Standing {
            own,
            from,
            is_new_here,
            furthest: Some(furthest),
        })
    }

    /// The revision the first append of this look is pinned behind: that of the reader's newest receipt.
    fn pinned(&self) -> Revision {
        self.own.as_ref().map_or(NO_STREAM, |(at, _)| *at)
    }

    /// How far the reader's newest receipt says it is, for each clone it has looked from.
    fn read(&self) -> &[ReadIn] {
        self.own.as_ref().map_or(&[], |(_, receipt)| &receipt.read)
    }
}

/// The furthest reader of the messages for `reader`'s clone, by the name a receipt gives it, with how far
/// it is: the one the newest entry of the clone's group names ([`readers_group`]), read from that reader's
/// own newest receipt, which is `own` where it names `reader` itself. `None` where the record names none.
fn furthest(
    store: &dyn EventStore,
    reader: &Reader,
    own: Option<&Receipt>,
) -> Result<Option<(String, Option<Place>)>, Error> {
    let Some((_, named)) = newest_receipt(store, &readers_group(reader.clone_id()))? else {
        return Ok(None);
    };
    let theirs = match named.session == reader.named() {
        true => own.cloned(),
        false => newest_receipt(store, &reader.group_of(&named.session))?.map(|(_, theirs)| theirs),
    };
    let at = read_in(theirs.as_ref(), &reader.clone).and_then(|read| read.at.clone());
    Ok(Some((named.session, at)))
}

/// Where the newest message of the record stands that is one of `marked`, ids an old file names as given:
/// `None` where they name none of the record's.
fn newest_marked(store: &dyn EventStore, marked: Vec<String>) -> Result<Option<Place>, Error> {
    if marked.is_empty() {
        return Ok(None);
    }
    let sent = store.read_group(STREAM, GROUP, 0)?;
    let is_marked = |sent: &&Event| graph_node_id(sent).is_some_and(|id| marked.contains(&id));
    Ok(sent.iter().rfind(is_marked).map(place))
}

/// Which of `read`, the messages past where `reader` stands, it is still to be given: each that is for its
/// clone ([`Message::is_for`]) and that it was not given in another clone it looked from, `places` saying
/// how far it is in each: a message for that clone too, past where it started there and no further than
/// where it is.
fn unread(read: &[Event], reader: &Reader, places: &[ReadIn]) -> Vec<(Position, Message)> {
    let elsewhere: Vec<(&CloneId, Option<usize>, usize)> = (places.iter())
        .filter(|there| there.clone != reader.clone)
        .filter_map(|there| {
            let at = index_in(read, there.at.as_ref())?;
            Some((&there.clone, index_in(read, there.started.as_ref()), at))
        })
        .collect();
    let given_elsewhere = |at: usize, sent: &Message| {
        elsewhere.iter().any(|(clone, started, upto)| {
            sent.is_for(clone) && started.is_none_or(|started| started < at) && at <= *upto
        })
    };
    (read.iter().enumerate())
        .filter_map(|(at, event)| Some((at, event.position, message(event)?)))
        .filter(|(at, _, sent)| sent.is_for(&reader.clone) && !given_elsewhere(*at, sent))
        .map(|(_, position, sent)| (position, sent))
        .collect()
}

/// WHAT A READER WAS NOT GIVEN YET, ENTERED AS GIVEN (spec 245): the messages for `reader`'s clone on
/// `store` that it was not handed, oldest first, a page of `page` units or, with none, all of them
/// ([`hand_over`]), with a receipt of those in its own group on the record
/// ([`receipt`]), which also says how far it now is for each clone it has looked from: ahead of the first
/// message left unread.
///
/// A look reads the reader's newest receipt and the messages past the place that names ([`Standing`]), so
/// one that hands over nothing costs those and appends nothing, but for a session's first look from a clone,
/// whose receipt of no message says where it starts there. A hand-over that takes the reader past the
/// clone's furthest also enters, in the same append, that reader as the furthest ([`readers_group`]),
/// unless it is the one named there.
///
/// The append is pinned, so of looks made at once for one reader one is handed a message: a look overtaken
/// reads again and is given a page of what is then unread.
pub fn take(
    store: &dyn EventStore,
    reader: &Reader,
    marked: Marked,
    page: Option<usize>,
) -> Result<Handed<Message>, Error> {
    let mut pinned = None;
    loop {
        let stands = Standing::of(store, reader, marked)?;
        let read = past(store, stands.from.as_ref())?;
        let (positions, sent): (Vec<_>, Vec<_>) =
            unread(&read, reader, stands.read()).into_iter().unzip();
        let handed = hand_over(&sent, messages::words, page);
        if handed.given.is_empty() && !stands.is_new_here {
            return Ok(handed);
        }
        // Everything for the clone ahead of the first message left unread is given by now, here or elsewhere.
        let left = positions.get(handed.given.len());
        let passed = left.map_or(read.len(), |left| {
            read.partition_point(|sent| sent.position < *left)
        });
        let at = match handed.given.is_empty() {
            true => stands.from.clone(),
            false => read[..passed].last().map(place),
        };
        let given: Vec<(String, Position)> = (handed.given.iter().zip(&positions))
            .map(|(sent, position)| (sent.id.clone(), *position))
            .collect();
        let entered = entries(store, reader, &stands, &read, &given, at)?;
        // shortcut: the first append is pinned behind the reader's own newest receipt, so a hand-over is sent
        // back once by whatever landed since; pin the record's head once a store answers it by itself
        let expected = ExpectedRevision::after(pinned.unwrap_or(stands.pinned()));
        match enter(store, expected, &entered, "what a reader was given") {
            Ok(()) => return Ok(handed),
            Err(Error::Conflict { actual, .. }) => pinned = Some(actual),
            Err(e) => return Err(e),
        }
    }
}

/// THE ONE APPEND OF RECEIPTS: `entered`, the entries that say `what`, on the project's stream of `store`
/// at `expected`, each of them or an error.
fn enter(
    store: &dyn EventStore,
    expected: ExpectedRevision,
    entered: &[Event],
    what: &str,
) -> Result<(), Error> {
    let appended = store.append(STREAM, expected, entered)?;
    match appended.written() == entered.len() {
        true => Ok(()),
        false => Err(Error::Backend(format!(
            "reported writing nothing for {what}"
        ))),
    }
}

/// What a look of `reader` enters: its receipt of `given`, each message by its id and position, which says it is at `at` for its clone, having
/// started there where `stands` says, and as far as before for every other clone; and, where that takes it
/// past the clone's furthest reader, which is read now unless the look read it already, the entry that
/// names it as the furthest. `read` holds the messages past where it stood.
fn entries(
    store: &dyn EventStore,
    reader: &Reader,
    stands: &Standing,
    read: &[Event],
    given: &[(String, Position)],
    at: Option<Place>,
) -> Result<Vec<Event>, Error> {
    let own_index = index_in(read, at.as_ref());
    let mut places = stands.read().to_vec();
    match places.iter_mut().find(|here| here.clone == reader.clone) {
        Some(here) => here.at = at,
        None => places.push(ReadIn {
            clone: reader.clone.clone(),
            started: stands.from.clone(),
            at,
        }),
    }
    let mut entered = vec![receipt(
        &store.new_id(),
        &reader.group(),
        reader.named(),
        given,
        places.clone(),
    )];
    if !given.is_empty() {
        let own = stands.own.as_ref().map(|(_, receipt)| receipt);
        let furthest = match &stands.furthest {
            Some(furthest) => furthest.clone(),
            None => furthest(store, reader, own)?,
        };
        // It is past a reader whose place is ahead of its own, or is none of those read, which then
        // stands no further than this look started.
        let passes = |(named, at): &(String, Option<Place>)| {
            named != reader.named()
                && index_in(read, at.as_ref()).is_none_or(|theirs| Some(theirs) < own_index)
        };
        if furthest.as_ref().is_none_or(passes) {
            let group = readers_group(reader.clone_id());
            entered.push(receipt(
                &store.new_id(),
                &group,
                reader.named(),
                &[],
                places,
            ));
        }
    }
    Ok(entered)
}

/// ENTER, AS THE CLONE'S OWN, WHERE AN OLD FILE'S MARKS SAY IT STANDS (spec 245), for a move that begins
/// that file afresh: a receipt of `clone` itself that it is past the newest message of `store` that
/// `marked` names, and that it is the clone's furthest reader, so the first session to look starts there.
/// Nothing is entered where the record names a furthest reader of the clone, or `marked` no message of it.
pub fn start_behind_marks(
    store: &dyn EventStore,
    clone: &CloneId,
    marked: Vec<String>,
) -> Result<(), Error> {
    let itself = Reader::of(None, clone.clone());
    let furthest = readers_group(itself.clone_id());
    if newest_receipt(store, &furthest)?.is_some() {
        return Ok(());
    }
    let Some(at) = newest_marked(store, marked)? else {
        return Ok(());
    };
    let places = vec![ReadIn {
        clone: clone.clone(),
        started: Some(at.clone()),
        at: Some(at),
    }];
    let entered = [&itself.group(), &furthest]
        .map(|group| receipt(&store.new_id(), group, "", &[], places.clone()));
    let what = "where a clone's old marks say it stands";
    enter(store, ExpectedRevision::Any, &entered, what)
}

/// A READER THAT MARKS NOTHING, as the bell of a `rigger watch` is: how far it is through the messages of
/// one record, which it keeps itself.
#[derive(Default)]
pub struct Heard {
    /// The last message read, `None` before the first.
    last: Option<Place>,
    /// How far its reader was, for each clone it had looked from, as this one began.
    began: Vec<ReadIn>,
    /// The messages it told of already, on whichever record: a place is one record's own, so where the
    /// clone changed its record their ids alone say so.
    pub told: HashSet<String>,
}

impl Heard {
    /// One that starts where `reader` stands on `store` ([`Standing`]): a session's own receipts, and for
    /// a session new to the clone, and for the clone itself, the clone's furthest reader's. Nothing is
    /// entered, so a session is still handed each message it hears.
    pub fn of(store: &dyn EventStore, reader: &Reader, marked: Marked) -> Result<Self, Error> {
        let stands = Standing::of(store, reader, marked)?;
        Ok(Heard {
            began: stands.read().to_vec(),
            last: stands.from,
            told: HashSet::new(),
        })
    }

    /// THE MESSAGES SENT SINCE that `reader` was not given as this one began, by the rule a look has
    /// ([`unread`]): each for its clone that it was not given in another clone by then. In the order sent,
    /// and this one is past them now.
    pub fn hear(&mut self, store: &dyn EventStore, reader: &Reader) -> Result<Vec<Message>, Error> {
        let read = self.read_on(store)?;
        Ok(self.arrived(&read, reader))
    }

    /// [`Self::hear`], without what `reader` was handed by now, here or in another clone: what a look made
    /// now would not hand it ([`unread`], past where it [stands](Standing)), which is read only where a
    /// message arrived.
    pub fn hear_ungiven(
        &mut self,
        store: &dyn EventStore,
        reader: &Reader,
        marked: Marked,
    ) -> Result<Vec<Message>, Error> {
        let read = self.read_on(store)?;
        let mut arrived = self.arrived(&read, reader);
        // Where it cannot be read each counts as not handed: this look is not made again, and a notice
        // too many loses nothing.
        if let (false, Ok(stands)) = (arrived.is_empty(), Standing::of(store, reader, marked)) {
            let past = index_in(&read, stands.from.as_ref()).map_or(0, |handed| handed + 1);
            let ungiven = unread(&read[past..], reader, stands.read());
            arrived.retain(|sent| ungiven.iter().any(|(_, left)| left.id == sent.id));
        }
        Ok(arrived)
    }

    /// The messages sent since the last one read, in the order sent; it is past them all now.
    fn read_on(&mut self, store: &dyn EventStore) -> Result<Vec<Event>, Error> {
        let read = past(store, self.last.as_ref())?;
        self.last = read.last().map(place).or(self.last.take());
        Ok(read)
    }

    /// Those of the messages `read` that `reader` was not given as this one began ([`unread`]) and that
    /// this one did not tell of, in the order sent.
    fn arrived(&mut self, read: &[Event], reader: &Reader) -> Vec<Message> {
        let sent = unread(read, reader, &self.began).into_iter();
        let sent = sent.map(|(_, sent)| sent);
        sent.filter(|sent| self.told.insert(sent.id.clone()))
            .collect()
    }
}
