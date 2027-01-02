//! The store half of [`rigger_domain::messages`] (spec 216): [`say`] sends a message on the project's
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

use rigger_domain::contextgraph::TYPE_DECISION_MADE;
use rigger_domain::messages::{
    self, hand_over, is_of_the_conversation, message, note, sent, Act, Agent, Conversation, Handed,
    Message, Named, Saying, GROUP,
};
use rigger_domain::questions::is_question;
use rigger_domain::run::graph_node_id;
use rigger_domain::run::live::{meetings, piece_of};
use rigger_domain::run::read::{
    listening_by, read_chosen, read_current_run, read_on, read_records, read_standing_runs,
};
use rigger_domain::run::stamp::CloneId;
use rigger_domain::telling::{readers_group, receipt, receipt_of, receipts_group, ReadIn, Receipt};
use rigger_os::host::clone_is_gone;

use crate::eventstore::{
    newest_of_group, Direction, Error, Event, EventStore, ExpectedRevision, Kept, Place, Position,
    Revision, NO_STREAM,
};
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
pub fn tell_of_meetings(store: &dyn EventStore, list_files: &[String]) -> Result<(), Error> {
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
            say(store, &saying, None)?;
        }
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
    fn group(&self) -> String {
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
            entered.push(receipt(&group, reader.named(), &[], places));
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
    let entered = [&itself.group(), &furthest].map(|group| receipt(group, "", &[], places.clone()));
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::eventstore::namespace::Namespaced;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::META_GROUP;
    use crate::listening_store::{listen, stop};
    use crate::progress::TYPE_AGENT_PROGRESS;
    use crate::test_support::{
        a_question, answering, append_decisions, raising, CountedRead, ReadCountingStore,
    };
    use rigger_domain::labels::{Kind, Label, Listens};
    use rigger_domain::messages::{words, Passed, Sought, Spoken, Standing};
    use rigger_domain::prompt_surface::{fill, UNREAD_LEFT, UNREAD_TOO_LONG};
    use rigger_domain::run::live::{LiveRun, Meeting};
    use rigger_domain::run::stamp::{
        clone_of, made_by_rigger, owned, riggers_own, Stamp, META_ORCHESTRATOR, META_RIGGERS_OWN,
    };
    use rigger_domain::telling;
    use serde::Deserialize;
    use serde_json::json;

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
        let taken = handed(&backend, &terminal("a"));
        assert_eq!(taken, ["hi", "hi"], "its own run's clone");

        let later = Event::new("RunStarted", br#"{"run":"r-later"}"#.to_vec())
            .with_meta("run_id", "r-later");
        let started = of(&backend, "a").append(STREAM, ExpectedRevision::Any, &[later]);
        started.unwrap();
        says(&driver(&backend, "a"), builder);
        assert_eq!(newest().agent, Some(agent("r-a", builder, Some("u1"))));
        says(&of(&backend, "a"), builder);
        assert_eq!(newest().agent, Some(agent("r-later", builder, None)));
    }

    /// The session `id` of the clone `name`, as its host names it.
    fn session(name: &str, id: &str) -> Reader {
        Reader::of(Some(id.to_string()), clone(name))
    }

    /// A terminal of the clone `name`, whose host names no session.
    fn terminal(name: &str) -> Reader {
        Reader::of(None, clone(name))
    }

    /// An old file of a clone's that names no message as given.
    fn unmarked() -> Result<Vec<String>, Error> {
        Ok(Vec::new())
    }

    /// The words of the messages `reader` is handed on `store`, through its own clone's store.
    fn handed(store: &dyn EventStore, reader: &Reader) -> Vec<String> {
        let (path, _) = &reader.clone;
        let name = path.rsplit('/').next().unwrap();
        texts(page_of(&of(store, name), reader, None).given)
    }

    /// What one look hands `reader` on `store`, a page of `page` units long.
    fn page_of(store: &dyn EventStore, reader: &Reader, page: Option<usize>) -> Handed<Message> {
        take(store, reader, &unmarked, page).unwrap()
    }

    /// How long `text` is as a host measures a page.
    fn units(text: &str) -> usize {
        text.encode_utf16().count()
    }

    /// A text that opens with `word` and takes a line longer than the words that count what stays unread.
    fn at_length(word: &str) -> String {
        format!("{word} {}", "x".repeat(300))
    }

    /// The word each of `messages` opens with.
    fn openings(messages: &[Message]) -> Vec<&str> {
        let words = messages.iter().map(|sent| sent.text.split(' ').next());
        words.map(Option::unwrap_or_default).collect()
    }

    /// What a look says first where `count` stay unread behind `words`.
    fn with_unread(count: usize, words: &str) -> String {
        fill(UNREAD_LEFT, &[("count", &count.to_string())]) + "\n\n" + words
    }

    /// Every record of the project on `store`.
    fn log(store: &dyn EventStore) -> Vec<Event> {
        let log = Namespaced::new(store, "p").read_stream(STREAM, 0, Direction::Forward);
        log.unwrap()
    }

    /// The records of the group `group` on `store`, oldest first.
    fn in_group(store: &dyn EventStore, group: &str) -> Vec<Event> {
        let group = Namespaced::new(store, "p").read_group(STREAM, group, 0);
        group.unwrap()
    }

    /// The receipts of `reader` on `store`, oldest first.
    fn receipts(store: &dyn EventStore, reader: &Reader) -> Vec<telling::Receipt> {
        let group = in_group(store, &reader.group());
        group.iter().filter_map(telling::receipt_of).collect()
    }

    /// Where the message of the words `text` stands on `store`.
    fn place_of(store: &dyn EventStore, text: &str) -> Place {
        let said = |event: &&Event| message(event).is_some_and(|said| said.text == text);
        let found = in_group(store, GROUP);
        let found = found.iter().find(said).unwrap();
        (found.position, found.id.clone())
    }

    /// ONCE, AND FOR WHAT IS NEW (spec 245): a session's first look says on the record where it starts, and
    /// each later one answers what was sent to its clone since, in order, its clone's own messages passed
    /// over. What it was handed is a receipt in its own group, which names it, each message and how far it
    /// is. A look reads groups alone, never the log.
    #[test]
    fn a_take_answers_each_message_once_and_enters_a_receipt_of_what_it_handed() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let reader = session("b", "s-1");
        let counted = ReadCountingStore::new(&backend);
        assert_eq!(handed(&counted, &reader), [""; 0]);
        let at_the_start = telling::ReadIn {
            clone: clone("b"),
            started: None,
            at: None,
        };
        let first = telling::Receipt {
            session: "s-1".to_string(),
            read: vec![at_the_start],
        };
        assert_eq!(receipts(&backend, &reader), std::slice::from_ref(&first));
        assert_eq!(handed(&counted, &reader), [""; 0]);
        assert_eq!(
            receipts(&backend, &reader),
            std::slice::from_ref(&first),
            "once"
        );

        for (from, text) in [("a", "one"), ("b", "mine"), ("a", "two")] {
            say(&of(&backend, from), text).unwrap();
        }
        assert_eq!(handed(&counted, &reader), ["one", "two"]);
        let past_two = telling::ReadIn {
            clone: clone("b"),
            started: None,
            at: Some(place_of(&backend, "two")),
        };
        let second = telling::Receipt {
            session: "s-1".to_string(),
            read: vec![past_two],
        };
        assert_eq!(receipts(&backend, &reader), [first, second]);
        let entry = in_group(&backend, &reader.group()).pop().unwrap();
        assert_eq!(
            clone_of(&entry).map(owned),
            Some(clone("b")),
            "its clone's stamp"
        );
        let told: serde_json::Value = entry.decode().unwrap();
        let named: Vec<_> = told["told"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|record| record["position"].as_u64().unwrap())
            .collect();
        let places = ["one", "two"].map(|text| place_of(&backend, text).0);
        assert_eq!(named, places, "each message handed over");
        assert_eq!(handed(&counted, &reader), [""; 0]);
        let groups = |read: &CountedRead| {
            matches!(
                read,
                CountedRead::Group { .. } | CountedRead::LatestInGroup { .. }
            )
        };
        assert!(counted.reads().iter().all(groups), "{:?}", counted.reads());
    }

    /// TWO SESSIONS OF ONE CLONE (spec 245): one that has made a look and was given nothing is given the
    /// message the other was handed since, and each is given it once.
    #[test]
    fn two_sessions_of_a_clone_are_each_given_a_message_once() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let [first, second] = ["s-1", "s-2"].map(|id| session("b", id));
        assert_eq!(handed(&backend, &first), [""; 0], "its first look");
        say(&of(&backend, "a"), "one").unwrap();
        assert_eq!(handed(&backend, &second), ["one"]);
        assert_eq!(handed(&backend, &first), ["one"]);
        for reader in [&first, &second] {
            assert_eq!(handed(&backend, reader), [""; 0], "{reader:?}, again");
        }
    }

    /// A SESSION ENDS WITH MESSAGES UNREAD (spec 245): the session that starts in its clone next is given
    /// those and none before them, and one after that nothing.
    #[test]
    fn a_new_session_is_given_what_the_one_before_left_unread_and_none_before_it() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        say(&of(&backend, "a"), "one").unwrap();
        assert_eq!(handed(&backend, &session("b", "ended")), ["one"]);
        for text in ["two", "three"] {
            say(&of(&backend, "a"), text).unwrap();
        }
        assert_eq!(handed(&backend, &session("b", "next")), ["two", "three"]);
        assert_eq!(handed(&backend, &session("b", "last")), [""; 0]);
    }

    /// A TERMINAL, WHOSE HOST NAMES NO SESSION (spec 245), is given nothing a session of its clone was,
    /// also where one session was handed up to the tenth message and then another up to the fifth: it
    /// starts where the clone's furthest reader stands, not the last. A session that starts after it is
    /// given nothing it was.
    #[test]
    fn a_terminal_is_given_nothing_a_session_was_and_a_new_session_nothing_it_was() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        for said in 1..=10 {
            say(&of(&backend, "a"), &format!("message {said}")).unwrap();
        }
        let further = session("b", "further");
        assert_eq!(handed(&backend, &further).len(), 10);
        // Another session's receipt of a hand-over that ends at the fifth, which passes nobody.
        let nearer = session("b", "nearer");
        let up_to_the_fifth = telling::ReadIn {
            clone: clone("b"),
            started: None,
            at: Some(place_of(&backend, "message 5")),
        };
        let receipt = telling::receipt(&nearer.group(), "nearer", &[], vec![up_to_the_fifth]);
        let entered = of(&backend, "b").append(STREAM, ExpectedRevision::Any, &[receipt]);
        entered.unwrap();
        assert_eq!(handed(&backend, &terminal("b")), [""; 0]);

        say(&of(&backend, "a"), "message 11").unwrap();
        assert_eq!(handed(&backend, &terminal("b")), ["message 11"]);
        assert_eq!(handed(&backend, &terminal("b")), [""; 0], "once");
        assert_eq!(handed(&backend, &session("b", "new")), [""; 0]);
        let unread: Vec<String> = (6..=11).map(|said| format!("message {said}")).collect();
        assert_eq!(handed(&backend, &nearer), unread, "its own stay unread");
        assert_eq!(handed(&backend, &further), ["message 11"]);
    }

    /// A SESSION THAT LOOKS FROM TWO CLONES (spec 245): given one message for the clone B alone and a later
    /// one for every clone, a session handed the later one in the clone A that then looks from B is given
    /// the first and not the later one again; a session that starts in B after it is given neither; and
    /// what is said next comes to it once, in whichever clone it looks from first.
    #[test]
    fn a_session_in_a_second_clone_is_given_what_it_was_not_given_in_the_first() {
        let backend = memory();
        for name in ["a", "b", "c"] {
            records(&backend, name);
        }
        let to_b = BTreeSet::from(["to:b".parse().unwrap()]);
        say_about(&of(&backend, "c"), "for b", to_b).unwrap();
        say(&of(&backend, "c"), "for all").unwrap();
        let (in_a, in_b) = (session("a", "s"), session("b", "s"));
        assert_eq!(handed(&backend, &in_a), ["for all"]);
        assert_eq!(handed(&backend, &in_b), ["for b"]);
        assert_eq!(handed(&backend, &session("b", "new")), [""; 0]);
        assert_eq!(handed(&backend, &in_a), [""; 0]);

        say(&of(&backend, "c"), "later").unwrap();
        assert_eq!(handed(&backend, &in_b), ["later"]);
        assert_eq!(handed(&backend, &in_a), [""; 0], "given in the other");
        let places = receipts(&backend, &in_a).pop().unwrap().read;
        let clones: Vec<_> = places.into_iter().map(|read| read.clone).collect();
        assert_eq!(clones, ["a", "b"].map(clone), "one receipt says both");
    }

    /// WHERE IT STARTED IN THE OTHER CLONE BOUNDS WHAT IT WAS GIVEN THERE (spec 245): a session new to a clone
    /// starts there behind the message that clone's furthest reader is at, so it was not given that one
    /// there and is handed it in the clone it came from, while what came after it there it is not handed
    /// again.
    #[test]
    fn a_session_is_handed_what_the_other_clone_held_before_it_started_there() {
        let backend = memory();
        for name in ["a", "b", "c"] {
            records(&backend, name);
        }
        let (in_a, in_b) = (session("a", "s"), session("b", "s"));
        assert_eq!(handed(&backend, &in_a), [""; 0]);
        say(&of(&backend, "c"), "one").unwrap();
        assert_eq!(handed(&backend, &session("b", "t")), ["one"]);
        say(&of(&backend, "c"), "two").unwrap();
        assert_eq!(handed(&backend, &in_b), ["two"], "it starts behind one");
        assert_eq!(handed(&backend, &in_a), ["one"], "given in neither");
        assert_eq!(handed(&backend, &in_a), [""; 0], "once");
    }

    /// A CLONE WHOSE ONLY RECORD IS A RECEIPT (spec 245) has not recorded: a message with no label sent
    /// after it is not sent to that clone.
    #[test]
    fn a_clone_whose_only_record_is_a_receipt_is_sent_no_message() {
        let backend = memory();
        records(&backend, "b");
        let looks = session("c", "s");
        assert_eq!(handed(&backend, &looks), [""; 0]);
        assert_eq!(receipts(&backend, &looks).len(), 1);
        say(&of(&backend, "a"), "hi").unwrap();
        assert_eq!(recorded(&backend), ["/work/b"]);
        assert_eq!(handed(&backend, &looks), [""; 0]);
        assert_eq!(handed(&backend, &session("b", "s")), ["hi"]);
    }

    /// RECEIPTS AFTER THE NEWEST MESSAGE (spec 245): a send finds that message all the same, reads each
    /// receipt since as a record that names no clone, and lands behind them.
    #[test]
    fn a_send_finds_the_newest_message_with_receipts_after_it() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        say(&of(&backend, "a"), "first").unwrap();
        assert_eq!(handed(&backend, &session("b", "s")), ["first"]);
        assert_eq!(handed(&backend, &session("c", "s")), [""; 0]);
        let since = log(&backend).len() - 3;
        let counted = ReadCountingStore::new(&backend);
        let second = say(&of(&counted, "a"), "second").unwrap();
        assert_eq!(
            counted.materialized(),
            1 + 1 + since,
            "the message, and from it on"
        );
        let newest = newest(&of(&backend, "a")).unwrap().unwrap();
        assert_eq!(newest.id, second);
        assert_eq!(recorded(&backend), ["/work/a", "/work/b"]);
        assert_eq!(handed(&backend, &session("b", "s")), ["second"]);
    }

    /// The entry of an old file's marks that names `ids` as given, as a rigger from before the receipts
    /// wrote it.
    fn old_mark(ids: &[&str]) -> Event {
        let given = json!({"record": "r", "last": [7, "an-event"], "ids": ids});
        let data = json!({"id": "rigger say", "activity": "gave a session", "given": given});
        Event::new(TYPE_AGENT_PROGRESS, data.to_string().into_bytes())
    }

    /// THE ONE READ OF AN OLD FILE'S MARKS: every message its entries name, whatever else the file holds.
    #[test]
    fn an_old_files_marks_name_each_message_it_says_was_given() {
        let progress = memory();
        assert_eq!(marked_given(&progress).unwrap(), [""; 0]);
        let entries = [old_mark(&["m-1", "m-2"]), old_mark(&[]), old_mark(&["m-3"])];
        progress
            .append("messages-given", ExpectedRevision::Any, &entries)
            .unwrap();
        let other = Event::new(
            TYPE_AGENT_PROGRESS,
            br#"{"id":"u","activity":"a"}"#.to_vec(),
        );
        progress
            .append("messages-given", ExpectedRevision::Any, &[other])
            .unwrap();
        assert_eq!(marked_given(&progress).unwrap(), ["m-1", "m-2", "m-3"]);
    }

    /// THE UPGRADE (spec 245): where the record names no furthest reader of a clone, a session's first look
    /// starts after the newest message the clone's old file names as given, so it is given what the marks do
    /// not name and nothing else; marks that name no message of the record start it at the record's start;
    /// and once the record names a furthest reader the file is not read.
    #[test]
    fn a_clone_whose_old_file_holds_marks_is_given_what_they_do_not_name() {
        let backend = memory();
        records(&backend, "b");
        let ids: Vec<String> = ["one", "two", "three", "four"]
            .into_iter()
            .map(|text| say(&of(&backend, "a"), text).unwrap())
            .collect();
        let look = |id: &str, marks: &dyn Fn() -> Result<Vec<String>, Error>| {
            texts(
                take(&of(&backend, "b"), &session("b", id), marks, None)
                    .unwrap()
                    .given,
            )
        };
        // Named out of order, with one that is another record's.
        let marks = || {
            Ok(vec![
                ids[1].clone(),
                "message-elsewhere".into(),
                ids[0].clone(),
            ])
        };
        assert_eq!(look("no-hand-over", &|| Ok(ids.clone())), [""; 0]);
        assert_eq!(look("s-1", &marks), ["three", "four"]);
        let unread = || -> Result<Vec<String>, Error> { panic!("a furthest reader is named") };
        assert_eq!(look("s-2", &unread), [""; 0]);
        assert_eq!(look("s-1", &unread), [""; 0]);

        let other = memory();
        records(&other, "b");
        say(&of(&other, "a"), "one").unwrap();
        let elsewhere = || Ok(vec!["message-elsewhere".to_string()]);
        let given = take(&of(&other, "b"), &terminal("b"), &elsewhere, None).unwrap();
        assert_eq!(texts(given.given), ["one"]);
    }

    /// A MOVE BEGINS THE OLD FILE AFRESH (spec 245), so it first enters, as the clone's own, where the marks
    /// say the clone stands: a session that first looks after it is given what the marks do not name. Where
    /// the record names a furthest reader of the clone, or the marks name no message of it, nothing is
    /// entered.
    #[test]
    fn a_start_entered_behind_an_old_files_marks_is_where_the_next_session_starts() {
        let backend = memory();
        records(&backend, "b");
        let ids: Vec<String> = ["one", "two", "three"]
            .into_iter()
            .map(|text| say(&of(&backend, "a"), text).unwrap())
            .collect();
        let entries = || log(&backend).len();
        let before = entries();
        let enter = |marked: Vec<String>| {
            start_behind_marks(&of(&backend, "b"), &clone("b"), marked).unwrap();
        };
        enter(vec!["message-elsewhere".to_string()]);
        enter(Vec::new());
        assert_eq!(entries(), before, "no message of this record is named");
        enter(ids[..2].to_vec());
        assert_eq!(
            entries(),
            before + 2,
            "its receipt, and that it is furthest"
        );
        enter(ids.clone());
        assert_eq!(entries(), before + 2, "a furthest reader is named");
        assert_eq!(handed(&backend, &session("b", "s")), ["three"]);
        assert_eq!(handed(&backend, &terminal("b")), [""; 0]);
    }

    /// WHAT A LOOK COSTS (spec 245): one with nothing unread appends nothing and reads its reader's newest
    /// receipt and the last message that one names, as many events with a thousand receipts of its own on
    /// the record as with one.
    #[test]
    fn a_look_with_nothing_unread_appends_nothing_and_costs_the_same_among_a_thousand_receipts() {
        let cost = |own: usize| {
            let backend = memory();
            for name in ["a", "b"] {
                records(&backend, name);
            }
            let reader = session("b", "s");
            assert_eq!(handed(&backend, &reader), [""; 0], "its first look");
            for said in 0..own {
                say(&of(&backend, "a"), "hi").unwrap();
                assert_eq!(handed(&backend, &reader), ["hi"], "message {said}");
            }
            // Its first look's, then one for each hand-over.
            assert_eq!(receipts(&backend, &reader).len(), 1 + own);
            let before = log(&backend).len();
            let counted = ReadCountingStore::new(&backend);
            assert_eq!(handed(&counted, &reader), [""; 0]);
            assert_eq!(log(&backend).len(), before, "{own}: nothing is appended");
            let read = |read: &CountedRead| match read {
                CountedRead::LatestInGroup { group, .. } => (group.clone(), 0),
                CountedRead::Group {
                    group,
                    materialized,
                    ..
                } => (group.clone(), *materialized),
                other => panic!("{own}: {other:?}"),
            };
            counted.reads().iter().map(read).collect::<Vec<_>>()
        };
        let own = session("b", "s").group();
        let reads = vec![(own.clone(), 0), (own, 1), (GROUP.to_string(), 1)];
        assert_eq!(cost(1), reads);
        assert_eq!(cost(1000), reads);
    }

    /// TWO CALLS OF ONE READER AT ONCE: wherever the other's whole look lands between two reads of this
    /// one's, the message is handed to one of them, and one receipt names it.
    #[test]
    fn of_two_looks_of_one_reader_at_once_one_is_handed_a_message() {
        let unread = || {
            let backend = memory();
            records(&backend, "b");
            say(&of(&backend, "a"), "one").unwrap();
            backend
        };
        let reader = session("b", "s");
        let alone = unread();
        let counted = ReadCountingStore::new(&alone);
        assert_eq!(handed(&counted, &reader), ["one"]);
        for at in 0..counted.reads().len() {
            let backend = unread();
            let counted = ReadCountingStore::new(&backend);
            let (tell, told) = std::sync::mpsc::channel();
            let other = reader.clone();
            counted.after_call(at, move |inner| {
                tell.send(handed(inner, &other)).unwrap();
            });
            let mut both = handed(&counted, &reader);
            both.extend(told.try_recv().expect("the other looked"));
            assert_eq!(both, ["one"], "behind read {at}");
            let naming: Vec<_> = receipts(&backend, &reader)
                .into_iter()
                .filter(|receipt| receipt.read[0].at.is_some())
                .collect();
            assert_eq!(naming.len(), 1, "behind read {at}");
        }
    }

    /// A PAGE OF WHAT IS UNREAD (spec 245): all of it where it comes to the page exactly, with no count; at one
    /// unit more the oldest that fit, behind how many stay unread, and those alone are entered as given; then
    /// the rest, one sent since in its turn, and then nothing. With no page all of it comes at once.
    #[test]
    fn a_look_hands_over_a_page_and_the_next_looks_the_rest_in_order() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let store = of(&backend, "b");
        for (from, text) in [
            ("a", "one"),
            ("a", "two"),
            ("b", "mine"),
            ("a", "three"),
            ("a", "four"),
        ] {
            say(&of(&backend, from), &at_length(text)).unwrap();
        }
        let at_once = page_of(&store, &session("b", "no page"), None);
        let all = at_once.given;
        assert_eq!(at_once.words, words(&all));
        assert_eq!(openings(&all), ["one", "two", "three", "four"]);
        // The furthest of the clone is past them all, and a session at work in it read none yet.
        let start = || telling::ReadIn {
            clone: clone("b"),
            started: None,
            at: None,
        };
        for id in ["exact", "one over", "by two"] {
            let receipt = telling::receipt(&session("b", id).group(), id, &[], vec![start()]);
            let entered = store.append(STREAM, ExpectedRevision::Any, &[receipt]);
            entered.unwrap();
        }
        let page = units(&at_once.words);
        let exact = page_of(&store, &session("b", "exact"), Some(page));
        assert_eq!((exact.given, exact.words), (all.clone(), words(&all)));

        let reader = session("b", "one over");
        let first = page_of(&store, &reader, Some(page - 1));
        assert_eq!(first.words, with_unread(1, &words(&all[..3])));
        assert_eq!(first.given, all[..3]);
        let entry = in_group(&backend, &reader.group()).pop().unwrap();
        let told: serde_json::Value = entry.decode().unwrap();
        let given = all[..3].iter().zip(["one", "two", "three"]);
        let given = given
            .map(|(sent, text)| json!({"id": sent.id, "position": place_of(&backend, &at_length(text)).0}));
        assert_eq!(
            told["told"]["records"],
            given.collect::<serde_json::Value>()
        );
        say(&of(&backend, "a"), &at_length("five")).unwrap();
        let second = page_of(&store, &reader, Some(page - 1));
        assert_eq!(second.words, words(&second.given));
        assert_eq!(openings(&second.given), ["four", "five"]);
        let third = page_of(&store, &reader, Some(page - 1));
        assert_eq!((third.given, third.words), (vec![], String::new()));

        // A page of two, its reader's place then past its own clone's message that stood behind them.
        let reader = session("b", "by two");
        let of_two = units(&with_unread(3, &words(&all[..2])));
        let first = page_of(&store, &reader, Some(of_two));
        assert_eq!(first.words, with_unread(3, &words(&all[..2])));
        let stands = receipts(&backend, &reader).pop().unwrap().read;
        let at = Some(place_of(&backend, &at_length("mine")));
        assert_eq!(stands, [telling::ReadIn { at, ..start() }]);
        let rest = page_of(&store, &reader, None).given;
        assert_eq!(openings(&rest), ["three", "four", "five"]);
    }

    /// WHO IS THE CLONE'S FURTHEST READER AFTER A PAGE (spec 245): one handed a page is where the page ends, so a
    /// terminal, and a session new to the clone, go on from there; and where another reader is past that, or
    /// at it, from where that one is.
    #[test]
    fn a_page_takes_its_reader_as_far_as_it_hands_over_and_no_further() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let store = of(&backend, "b");
        for text in ["one", "two", "three"] {
            say(&of(&backend, "a"), &at_length(text)).unwrap();
        }
        let sent = messages(&store).unwrap();
        let look = |reader: Reader, page: Option<usize>| {
            let given = page_of(&store, &reader, page).given;
            openings(&given).join(" ")
        };
        let of_one = Some(units(&with_unread(1, &words(&sent[..1]))));
        assert_eq!(look(session("b", "s"), of_one), "one");
        assert_eq!(look(session("b", "t"), of_one), "two", "behind the first");
        assert_eq!(look(session("b", "s"), of_one), "two", "its own");
        let furthest = in_group(&backend, &readers_group(("/work/b", "host")));
        let furthest = furthest.iter().filter_map(telling::receipt_of);
        let named: Vec<String> = furthest.map(|reader| reader.session).collect();
        assert_eq!(named, ["s", "t"], "s is level with t, and passes nobody");
        assert_eq!(look(terminal("b"), None), "three");
        assert_eq!(look(session("b", "new"), None), "");
        assert_eq!(look(session("b", "s"), None), "three");
    }

    /// A READER HANDED A PAGE BEHIND THE CLONE'S FURTHEST (spec 245) is not named the furthest: a terminal, and a
    /// session new to the clone, are given nothing that the one ahead of it was.
    #[test]
    fn a_page_that_ends_behind_the_furthest_reader_names_nobody_else() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let (store, reader) = (of(&backend, "b"), session("b", "s"));
        assert_eq!(handed(&backend, &reader), [""; 0], "its first look");
        for text in ["one", "two", "three"] {
            say(&of(&backend, "a"), &at_length(text)).unwrap();
        }
        assert_eq!(handed(&backend, &session("b", "ahead")).len(), 3);
        let first = &messages(&store).unwrap()[..1];
        let page = Some(units(&with_unread(2, &words(first))));
        assert_eq!(openings(&page_of(&store, &reader, page).given), ["one"]);
        for new in [terminal("b"), session("b", "new")] {
            assert_eq!(handed(&backend, &new), [""; 0], "{new:?}");
        }
    }

    /// A MESSAGE LONGER THAN A PAGE (spec 245) is not handed over, nor is one behind it: those before it come, and
    /// then each look says how many stay unread and that the next is too long, hands over nothing and enters
    /// nothing, but for where a session new to the clone starts. With no page they all come, and then nothing.
    #[test]
    fn a_message_longer_than_a_page_waits_with_those_behind_it_for_a_look_with_none() {
        let backend = memory();
        for name in ["a", "b"] {
            records(&backend, name);
        }
        let (store, sender) = (of(&backend, "b"), of(&backend, "a"));
        say(&sender, "before").unwrap();
        let passed = Passed {
            line: "l-1".to_string(),
            at: SystemTime::UNIX_EPOCH,
            answers: None,
        };
        let long = "y\n".repeat(5_000);
        say_to(&sender, &long, BTreeSet::new(), Act::Passes(passed)).unwrap();
        say(&sender, "behind").unwrap();
        let (reader, page) = (session("b", "s"), Some(10_000));
        let too_long = fill(UNREAD_TOO_LONG, &[("count", "2")]);
        let first = page_of(&store, &reader, page);
        assert_eq!(first.words, with_unread(2, &words(&first.given)));
        assert_eq!(texts(first.given), ["before"]);
        let entered = log(&backend).len();
        for look in 0..2 {
            let waits = page_of(&store, &reader, page);
            assert_eq!((waits.given, &waits.words), (vec![], &too_long), "{look}");
        }
        assert_eq!(log(&backend).len(), entered, "nothing is entered");
        let new = session("b", "new");
        let waits = page_of(&store, &new, page);
        assert_eq!((waits.given, &waits.words), (vec![], &too_long));
        assert_eq!(receipts(&backend, &new).len(), 1, "where it starts");

        for reader in [&reader, &new] {
            let rest = page_of(&store, reader, None);
            assert_eq!(rest.words, words(&rest.given));
            assert_eq!(texts(rest.given), [&*long, "behind"]);
            let nothing = page_of(&store, reader, page);
            assert_eq!((nothing.given, nothing.words), (vec![], String::new()));
        }
    }

    /// TWO CALLS AT ONCE WITH MORE THAN A PAGE UNREAD (spec 245): wherever the other's whole look lands between
    /// two reads of this one's, one is handed the first page and the other the next, no message is in both, and
    /// the look after them is handed what neither was.
    #[test]
    fn of_two_looks_at_once_each_is_handed_a_page_of_its_own() {
        let unread = || {
            let backend = memory();
            records(&backend, "b");
            for text in ["one", "two", "three"] {
                say(&of(&backend, "a"), &at_length(text)).unwrap();
            }
            backend
        };
        let reader = session("b", "s");
        let sent = |backend: &dyn EventStore| messages(&of(backend, "b")).unwrap();
        let alone = unread();
        let page = Some(units(&with_unread(1, &words(&sent(&alone)[..1]))));
        let counted = ReadCountingStore::new(&alone);
        page_of(&of(&counted, "b"), &reader, page);
        for at in 0..counted.reads().len() {
            let backend = unread();
            let counted = ReadCountingStore::new(&backend);
            let (tell, told) = std::sync::mpsc::channel();
            let other = reader.clone();
            counted.after_call(at, move |inner| {
                tell.send(page_of(&of(inner, "b"), &other, page).words)
                    .unwrap();
            });
            let this = page_of(&of(&counted, "b"), &reader, page).words;
            let other = told.try_recv().expect("the other looked");
            let sent = sent(&backend);
            let first = with_unread(2, &words(&sent[..1]));
            let next = with_unread(1, &words(&sent[1..2]));
            let both = [this, other];
            assert!(
                both == [first.clone(), next.clone()] || both == [next, first],
                "behind read {at}: {both:?}"
            );
            let rest = page_of(&of(&backend, "b"), &reader, page);
            assert_eq!(openings(&rest.given), ["three"], "behind read {at}");
        }
    }

    /// A RECORD THAT MOVED: where a reader's place no longer stands at its position, as on a record copied
    /// onto a server, it is found there by its message, and the reader is given what was sent after it and
    /// nothing twice.
    #[test]
    fn a_reader_whose_place_moved_is_found_by_its_message_and_given_nothing_twice() {
        let (first, second) = (memory(), memory());
        records(&first, "b");
        for text in ["one", "two"] {
            say(&of(&first, "a"), text).unwrap();
        }
        let reader = session("b", "s");
        assert_eq!(handed(&first, &reader), ["one", "two"]);
        say(&of(&first, "a"), "three").unwrap();
        // Every record one place further on: "two" stands where "three" did.
        let copied = [vec![Event::new("Work", b"{}".to_vec())], log(&first)].concat();
        let there = Namespaced::new(&second, "p");
        there
            .append(STREAM, ExpectedRevision::NoStream, &copied)
            .unwrap();
        assert_eq!(handed(&second, &reader), ["three"]);
        assert_eq!(handed(&second, &reader), [""; 0]);
        assert_eq!(handed(&second, &terminal("b")), [""; 0]);
    }

    /// ONE SENT BY `rigger emit` COUNTS FOR NOTHING (spec 245): a record of a receipt's shape, in a reader's
    /// group or the clone's, that rigger did not mark as its own leaves the reader where its true receipts
    /// say, before one of them and after.
    #[test]
    fn a_record_rigger_did_not_mark_its_own_is_no_receipt() {
        let backend = memory();
        records(&backend, "b");
        say(&of(&backend, "a"), "one").unwrap();
        let reader = session("b", "s");
        let emitted = |group: &str, at: Option<Place>| {
            let read = telling::ReadIn {
                clone: clone("b"),
                started: None,
                at,
            };
            let mut emitted = telling::receipt(group, "s", &[], vec![read]);
            emitted.meta.remove(META_RIGGERS_OWN);
            let landed = of(&backend, "b").append(STREAM, ExpectedRevision::Any, &[emitted]);
            landed.unwrap();
        };
        let past_one = Some(place_of(&backend, "one"));
        emitted(&reader.group(), past_one.clone());
        emitted(&telling::readers_group(("/work/b", "host")), past_one);
        assert_eq!(receipts(&backend, &reader), []);
        assert_eq!(handed(&backend, &reader), ["one"]);
        emitted(&reader.group(), None);
        emitted(&telling::readers_group(("/work/b", "host")), None);
        assert_eq!(handed(&backend, &reader), [""; 0]);
        assert_eq!(handed(&backend, &terminal("b")), [""; 0]);
    }

    /// THE BELL'S READER marks nothing: it starts where its reader stands, its session's own receipts or,
    /// for a session new to the clone and for a terminal, the clone's furthest reader's, hears each message
    /// sent since once, and leaves out what its reader was handed by the time it looks.
    #[test]
    fn a_reader_that_marks_nothing_starts_where_its_reader_stands_and_hears_each_message_once() {
        let backend = memory();
        records(&backend, "b");
        say(&of(&backend, "a"), "one").unwrap();
        let reader = session("b", "s");
        assert_eq!(handed(&backend, &reader), ["one"]);
        say(&of(&backend, "a"), "two").unwrap();
        let store = of(&backend, "b");
        let before = log(&backend).len();
        for reader in [reader.clone(), session("b", "new"), terminal("b")] {
            let mut heard = Heard::of(&store, &reader, &unmarked).unwrap();
            let hear = |heard: &mut Heard| texts(heard.hear(&store, &reader).unwrap());
            assert_eq!(hear(&mut heard), ["two"], "{reader:?}");
            assert_eq!(hear(&mut heard), [""; 0], "{reader:?}, again");
        }
        assert_eq!(log(&backend).len(), before, "nothing is marked");

        let mut heard = Heard::of(&store, &reader, &unmarked).unwrap();
        let ungiven = |heard: &mut Heard| {
            let heard = heard.hear_ungiven(&store, &reader, &unmarked);
            texts(heard.unwrap())
        };
        assert_eq!(handed(&backend, &reader), ["two"]);
        say(&of(&backend, "a"), "three").unwrap();
        assert_eq!(ungiven(&mut heard), ["three"], "two was handed over");
        say(&of(&backend, "a"), "four").unwrap();
        assert_eq!(handed(&backend, &reader), ["three", "four"]);
        assert_eq!(ungiven(&mut heard), [""; 0], "four was handed over");
    }

    /// WHAT A READER WAS HANDED IS LEFT OUT also where the last message its look read was none for its
    /// clone, as its clone's own is: its place stands on that one, which the bell's reader never hears.
    #[test]
    fn a_reader_that_marks_nothing_leaves_out_what_was_handed_behind_a_message_of_its_own_clone() {
        let backend = memory();
        records(&backend, "b");
        let (reader, store) = (session("b", "s"), of(&backend, "b"));
        let mut heard = Heard::of(&store, &reader, &unmarked).unwrap();
        say(&of(&backend, "a"), "one").unwrap();
        say(&of(&backend, "b"), "mine").unwrap();
        assert_eq!(handed(&backend, &reader), ["one"]);
        say(&of(&backend, "a"), "two").unwrap();
        let ungiven = heard.hear_ungiven(&store, &reader, &unmarked);
        assert_eq!(texts(ungiven.unwrap()), ["two"]);
    }

    /// A READER THAT MARKS NOTHING PASSES OVER WHAT ITS SESSION WAS GIVEN IN ANOTHER CLONE (spec 245), by the
    /// rule a look has: one open before the hand-over there leaves that message out of what is ungiven, one
    /// that begins after it hears nothing of it, and both hear the next, which a look then hands over.
    #[test]
    fn a_reader_that_marks_nothing_passes_over_what_its_session_was_given_in_another_clone() {
        let backend = memory();
        for name in ["a", "b", "c"] {
            records(&backend, name);
        }
        let (in_a, in_b) = (session("a", "s"), session("b", "s"));
        for reader in [&in_a, &in_b] {
            assert_eq!(handed(&backend, reader), [""; 0]);
        }
        let store = of(&backend, "b");
        let mut open = Heard::of(&store, &in_b, &unmarked).unwrap();
        let ungiven = |heard: &mut Heard| {
            let heard = heard.hear_ungiven(&store, &in_b, &unmarked);
            texts(heard.unwrap())
        };
        say(&of(&backend, "c"), "one").unwrap();
        assert_eq!(handed(&backend, &in_a), ["one"]);
        assert_eq!(ungiven(&mut open), [""; 0], "handed in the other clone");
        let mut begun = Heard::of(&store, &in_b, &unmarked).unwrap();
        let hear = |heard: &mut Heard| texts(heard.hear(&store, &in_b).unwrap());
        assert_eq!(hear(&mut begun), [""; 0], "one that begins after");

        say(&of(&backend, "c"), "two").unwrap();
        assert_eq!(ungiven(&mut open), ["two"]);
        assert_eq!(hear(&mut begun), ["two"]);
        assert_eq!(handed(&backend, &in_b), ["two"], "as a look hands it");
    }
}
