//! THE OPEN SESSIONS OF A MEETING (specs 232 and 234), and the one loop that hears them: a spec's meeting,
//! which `rigger critique` holds, and a piece's, which its review holds. Each seat asked for a turn has a
//! session that stays open until the meeting ends, where the host can keep one open
//! ([`AgentDriver::converse`]), and takes its later turns there. Who is asked, with what words, and when the
//! meeting is over is each meeting's own to say, from its record ([`Meeting`]); this holds the sessions,
//! gives them their messages, hears each turn that ends, has the meeting take note of each that is lost
//! ([`Meeting::lost`]), and starts a seat again whose session is lost in mid turn ([`hold`]).

use std::collections::HashSet;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::Scope;
use std::time::Duration;

use rigger_domain::agent::{
    strip_failure_marker, AgentDriver, AgentResult, Error, Next, Room, SpawnOpts,
};

use crate::conductor::is_parked;
use crate::config::AgentDef;

/// How long the loop waits for a turn to end before it has the meeting look at its record again
/// ([`Meeting::read_again`]), so what is recorded by nobody in the room, a close of a spec's author among it,
/// reaches a room in which every seat is at work or none is.
const RECORD_POLL: Duration = Duration::from_secs(1);

/// What one kind of meeting is to the loop that holds it ([`hold`]).
pub trait Meeting {
    /// The meeting's record, as one reading gives it.
    type Record;

    /// What the meeting does next as `record` and its `sessions` stand, with the record as last read. A turn
    /// it asks for has its request recorded.
    fn step(
        &mut self,
        record: Self::Record,
        sessions: &[Session],
    ) -> Result<(Self::Record, Step), Error>;

    /// The record read again where a session was `heard` or something else may have changed it since, `None`
    /// where it stands as it was last read.
    fn read_again(&mut self, heard: bool) -> Result<Option<Self::Record>, Error>;

    /// The words `record` holds for the turn `id`, or why it recorded none, `None` when it has no result.
    fn spoken(&self, record: &Self::Record, id: &str) -> Result<String, Option<String>>;

    /// Take note that `seat` said `words` in its turn.
    fn said(&self, seat: &str, words: &str);

    /// `said`, of the turn `id`, as a line of the meeting's log tells it.
    fn line(&self, id: &str, said: &str) -> String;

    /// Write a [`line`](Self::line) on the meeting's log.
    fn log(&self, line: &str);

    /// Take note that the turn `id` was lost, `why` as the meeting's log says it, where the record holds no
    /// result of it. A meeting whose host records that itself takes none.
    fn lost(&self, id: &str, why: &str) -> Result<(), Error> {
        let _ = (id, why);
        Ok(())
    }

    /// Why a session was lost, as the meeting's log says the error `why` its host ended it in: its words,
    /// without the mark of its class.
    fn cause(&self, why: &Error) -> String {
        strip_failure_marker(why)
    }

    /// What ends a meeting one of whose seats was lost twice with no turn between, which `line` says.
    fn lost_twice(&self, line: String) -> Error {
        Error(line)
    }
}

/// What a meeting does next ([`Meeting::step`]).
pub enum Step {
    /// Give each of these turns to its seat.
    Ask(Vec<Asked>),
    /// Wait for a session to be heard, or for the record to grow.
    Hear,
    /// Nothing: the meeting is over.
    Over,
}

/// A turn whose request is recorded and which its seat is to be given.
pub struct Asked {
    pub seat: String,
    /// The id of the turn's spawn.
    pub turn: String,
    pub message: String,
    /// The agent and the options of the session the turn starts, `None` where the seat's open session
    /// takes it.
    pub starts: Option<(AgentDef, SpawnOpts)>,
}

/// One seat's session as a meeting holds it.
pub struct Session {
    pub seat: String,
    /// The options it was started with, its first turn's: what its host's files are kept under and which
    /// model it runs on, whichever turns it takes after.
    pub opts: SpawnOpts,
    /// The spawn of the turn under way in it, none while it is idle or over.
    pub turn: Option<String>,
    /// Whether it is still open.
    pub open: bool,
    /// What its host returned as it ended, none for one that ended in an error.
    pub ended: Option<AgentResult>,
    /// What its host asks ([`Room`]).
    desk: Arc<Desk>,
}

impl Session {
    /// End the session: its host is told so when it next asks, and it is given nothing more.
    fn end(&mut self) {
        self.open = false;
        self.desk.with(|state| state.over = true);
    }
}

/// The seats at work among `sessions`.
pub fn speaking(sessions: &[Session]) -> Vec<String> {
    let at_work = sessions.iter().filter(|session| session.turn.is_some());
    at_work.map(|session| session.seat.clone()).collect()
}

/// What the meeting hears from a session, which the spawn it was started as names.
enum Heard {
    /// The turn under way in it has ended, its result recorded.
    Turn(String),
    /// It is over, with what its host returned, or the panic its host ended in.
    Over {
        spawn: String,
        ended: std::thread::Result<Result<AgentResult, Error>>,
        /// Whether the meeting ended it ([`Desk::is_ended_by_the_meeting`]).
        by_the_meeting: bool,
    },
}

/// Why a meeting could not go on ([`converse`]).
enum Stopped<R> {
    /// A loss ended it, with this error: the record as last read, and what had been heard beside that loss
    /// and not taken in.
    ByALoss {
        why: Error,
        record: R,
        unheard: Vec<Heard>,
    },
    /// Anything else did.
    Otherwise(Error),
}

impl<R> From<Error> for Stopped<R> {
    fn from(why: Error) -> Self {
        Stopped::Otherwise(why)
    }
}

/// The sessions of a meeting under way: however its conversation ends, a panic too, each is ended with
/// it, so no session's thread waits on a meeting that is over.
struct Seated<'a>(&'a mut Vec<Session>);

impl Drop for Seated<'_> {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(Session::end);
    }
}

/// What a seat's session is given, as its host asks ([`Room`]): the meeting's side of one open session.
struct Desk {
    /// The spawn the session was started as.
    spawn: String,
    state: Mutex<DeskState>,
    /// Where the meeting hears that a turn has ended.
    heard: Mutex<Sender<Heard>>,
}

struct DeskState {
    /// Whether a turn is under way: from the session's start, and from each message given.
    speaking: bool,
    /// The next turn's spawn and message, until the host takes them.
    given: Option<(String, String)>,
    /// Whether the meeting has ended the session.
    over: bool,
    /// Whether the host was told so as it last asked, `None` where it never asked.
    told: Option<bool>,
}

impl Desk {
    /// The desk of the session `spawn`, its first turn under way.
    fn new(spawn: &str, heard: &Sender<Heard>) -> Self {
        Desk {
            spawn: spawn.to_string(),
            state: Mutex::new(DeskState {
                speaking: true,
                given: None,
                over: false,
                told: None,
            }),
            heard: Mutex::new(heard.clone()),
        }
    }

    /// Change the desk's state. A lock another thread panicked under still holds that state.
    fn with<T>(&self, change: impl FnOnce(&mut DeskState) -> T) -> T {
        let mut state = self.state.lock().unwrap_or_else(|held| held.into_inner());
        change(&mut state)
    }

    /// Whether the session, its host done with it, was ended by the meeting and not by itself. A host that
    /// asked its room and was never told of the end had a session that ended by itself, however long after
    /// that end it says so; one that never asks is taken at the moment it says so.
    fn is_ended_by_the_meeting(&self) -> bool {
        self.with(|state| state.told.unwrap_or(state.over))
    }

    /// Tell the meeting.
    fn tell(&self, heard: Heard) {
        let heard_at = self.heard.lock().unwrap_or_else(|held| held.into_inner());
        let _ = heard_at.send(heard);
    }
}

impl Room for Desk {
    /// The first asking of an idle session after a turn says that turn has ended, which the meeting
    /// hears; then the message the meeting gave, if it gave one. A session at work is given nothing.
    /// Either is ended once the meeting is over.
    fn next(&self, working: bool) -> Next {
        let (ended, next) = self.with(|state| {
            state.told = Some(state.over);
            if state.over {
                return (false, Next::End);
            }
            if working {
                return (false, Next::Wait);
            }
            let ended = std::mem::take(&mut state.speaking);
            let next = match state.given.take() {
                Some((id, message)) => {
                    state.speaking = true;
                    Next::Turn { id, message }
                }
                None => Next::Wait,
            };
            (ended, next)
        });
        if ended {
            self.tell(Heard::Turn(self.spawn.clone()));
        }
        next
    }
}

/// HOLD `meeting` from `record` on, through `sessions`, the host, until it is over ([`Step::Over`]) or
/// cannot go on. Every session is then ended, one still at work with no turn recorded, and this returns
/// once each is over, having heard the rest where a loss ended the meeting ([`hear_the_rest`]). Returns the
/// record as last read, or why the meeting could not go on, and beside either every session it held, for its
/// files to be cleared or its end to be recorded: none is cleared sooner, since an open session uses its
/// files between its turns.
pub fn hold<M: Meeting>(
    meeting: &mut M,
    sessions: &dyn AgentDriver,
    record: M::Record,
) -> (Result<M::Record, Error>, Vec<Session>) {
    let (heard, hearing) = channel();
    let mut held: Vec<Session> = Vec::new();
    let met = std::thread::scope(|scope| {
        let host = Host {
            scope,
            sessions,
            heard: &heard,
        };
        let seated = Seated(&mut held);
        converse(meeting, &host, &hearing, record, seated.0)
    });
    let met = met.map_err(|stopped| match stopped {
        Stopped::ByALoss {
            why,
            record,
            mut unheard,
        } => {
            unheard.extend(hearing.try_iter());
            hear_the_rest(meeting, why, record, unheard, &mut held)
        }
        Stopped::Otherwise(why) => why,
    });
    for heard in hearing.try_iter() {
        if let Heard::Over {
            spawn,
            ended: Ok(Ok(result)),
            ..
        } = heard
        {
            let of_it = held.iter_mut().find(|session| session.opts.id == spawn);
            of_it
                .into_iter()
                .for_each(|s| s.ended = Some(result.clone()));
        }
    }
    (met, held)
}

/// Hear the `unheard` of a meeting a loss ended with `why`, every session of it over: each session that had
/// failed by itself before that end is a loss too, by the one rule [`hear`] has, over the record read again.
/// A second loss of a seat's ends nothing more, and a park or a panic is passed over, as one past any
/// meeting's end is. Returns what the meeting ends with: `why`, or where the meeting cannot take note of a
/// loss that error, once its log has said what it takes the place of. A record that cannot be read is said
/// there too, and nothing more is heard.
fn hear_the_rest<M: Meeting>(
    meeting: &mut M,
    mut why: Error,
    record: M::Record,
    unheard: Vec<Heard>,
    held: &mut [Session],
) -> Error {
    let record = match meeting.read_again(true) {
        Ok(read) => read.unwrap_or(record),
        Err(unread) => {
            meeting.log(&unread.0);
            return why;
        }
    };
    for heard in unheard {
        if matches!(heard, Heard::Over { ended: Err(_), .. }) {
            continue;
        }
        match hear(meeting, heard, &record, held, &mut HashSet::new()) {
            Err(unwritten) if !is_parked(&unwritten) => {
                meeting.log(&why.0);
                why = unwritten;
            }
            _ => {}
        }
    }
    why
}

/// What a meeting's sessions are started on: the scope their threads live in, the host that holds them,
/// and where the meeting hears from them.
struct Host<'scope, 'env> {
    scope: &'scope Scope<'scope, 'env>,
    sessions: &'scope dyn AgentDriver,
    heard: &'scope Sender<Heard>,
}

impl Host<'_, '_> {
    /// Give `asked`'s seat the message of its turn: to its open session, which answers there, or to a new
    /// session started on it, a thread of its own holding the conversation with the host. A session of
    /// the seat's that is still open then is ended: the turn takes one that was given nothing. A seat
    /// whose earlier session in this meeting has ended or was lost is started again so, and the
    /// meeting's log says it.
    fn give<M: Meeting>(&self, meeting: &M, seated: &mut Vec<Session>, asked: Asked) {
        let Asked {
            seat,
            turn,
            message,
            starts,
        } = asked;
        // A seat's open session is its last, since a new one ends it.
        let last = seated.iter_mut().rfind(|session| session.seat == seat);
        let Some((agent, opts)) = starts else {
            if let Some(session) = last.filter(|session| session.open) {
                session.turn = Some(turn.clone());
                let given = Some((turn, message));
                session.desk.with(|state| state.given = given);
            }
            return;
        };
        match last {
            Some(session) if session.open => session.end(),
            Some(_) => {
                let said = format!("{seat}'s session has ended, so a new one is handed the record");
                meeting.log(&meeting.line(&turn, &said));
            }
            None => {}
        }
        let desk = Arc::new(Desk::new(&turn, self.heard));
        let (sessions, at_desk, started) = (self.sessions, Arc::clone(&desk), opts.clone());
        self.scope.spawn(move || {
            // A panic is raised again on the meeting's own thread ([`hear`]), which would else wait
            // on a turn nothing will report.
            let ended = catch_unwind(AssertUnwindSafe(|| {
                sessions.converse(&agent, &message, &started, &*at_desk)
            }));
            at_desk.tell(Heard::Over {
                spawn: at_desk.spawn.clone(),
                ended,
                by_the_meeting: at_desk.is_ended_by_the_meeting(),
            });
        });
        seated.push(Session {
            seat,
            opts,
            turn: Some(turn),
            open: true,
            ended: None,
            desk,
        });
    }
}

/// The conversation of one meeting. Each pass asks the meeting what it does next; gives every turn it
/// asks for; and then hears: a turn that ended, a session that is over, or, [`RECORD_POLL`] on, nothing.
/// Once its host parked a session ([`is_parked`]) nothing more is asked for, since no session of the run
/// starts until it is let go on: each turn under way is heard to its end, and the meeting ends with that
/// park. A loss that ends the meeting leaves what was heard beside it to [`hear_the_rest`].
fn converse<M: Meeting>(
    meeting: &mut M,
    host: &Host,
    hearing: &Receiver<Heard>,
    mut record: M::Record,
    seated: &mut Vec<Session>,
) -> Result<M::Record, Stopped<M::Record>> {
    // The seats whose last turn under way was lost, with none recorded since.
    let mut lost = HashSet::new();
    let mut parked: Option<Error> = None;
    loop {
        if speaking(seated).is_empty() {
            if let Some(why) = parked {
                return Err(why.into());
            }
        }
        let step = match &parked {
            Some(_) => Step::Hear,
            None => {
                let (read, step) = meeting.step(record, seated)?;
                record = read;
                step
            }
        };
        match step {
            Step::Ask(asked) => {
                for turn in asked {
                    host.give(meeting, seated, turn);
                }
                continue;
            }
            Step::Over => {
                // A turn the record holds, whose session has not yet said it ended, is a turn taken.
                let turns = seated.iter().filter_map(|s| Some((s, s.turn.as_ref()?)));
                for (session, turn) in turns {
                    if let Ok(words) = meeting.spoken(&record, turn) {
                        meeting.said(&session.seat, &words);
                    }
                }
                return Ok(record);
            }
            Step::Hear => {}
        }
        let mut heard: Vec<Heard> = hearing.recv_timeout(RECORD_POLL).into_iter().collect();
        heard.extend(hearing.try_iter());
        if let Some(read) = meeting.read_again(!heard.is_empty())? {
            record = read;
        }
        let mut heard = heard.into_iter();
        while let Some(first) = heard.next() {
            if let Err(why) = hear(meeting, first, &record, seated, &mut lost) {
                if !is_parked(&why) {
                    return Err(Stopped::ByALoss {
                        why,
                        record,
                        unheard: heard.collect(),
                    });
                }
                parked.get_or_insert(why);
            }
        }
    }
}

/// Take what `meeting` `heard` from a session, `record` read since. A turn that ended is the words the
/// record holds for it, never the session's own output. A session that is over with a turn under way took
/// that turn if the record holds its words; it had ended before it was asked if it ended in no error on
/// a later turn of its own, whose request is then left as an ended call leaves one and whose seat is
/// asked anew; and otherwise the turn is lost: the meeting's log says why, and the meeting takes note of it
/// in the same words ([`Meeting::lost`]). A session that lost its turn is over, one that ended it wordless
/// too, so its seat, asked anew while it owes a turn, is started again. `lost` holds the seats whose last
/// turn was lost: a second loss of a seat's with no turn between ends the meeting with it, and a loss the
/// meeting cannot take note of ends it with why, once its log has said that loss. A turn the meeting itself ended is no loss. A session the host parked
/// ([`is_parked`]) took no turn, and that park is the error. A panic a session ended in is raised again here.
fn hear<M: Meeting>(
    meeting: &M,
    heard: Heard,
    record: &M::Record,
    seated: &mut [Session],
    lost: &mut HashSet<String>,
) -> Result<(), Error> {
    let (spawn, over, by_the_meeting) = match heard {
        Heard::Turn(spawn) => (spawn, None, false),
        Heard::Over {
            spawn,
            ended,
            by_the_meeting,
        } => {
            let ended = ended.unwrap_or_else(|panic| resume_unwind(panic));
            (spawn, Some(ended), by_the_meeting)
        }
    };
    let of_it = seated.iter_mut().find(|session| session.opts.id == spawn);
    let Some(session) = of_it else {
        return Ok(());
    };
    let is_over = over.is_some();
    let failed = match over {
        Some(Ok(result)) => {
            session.ended = Some(result);
            None
        }
        Some(Err(why)) => Some(why),
        None => None,
    };
    // One closed with its turn still under way was so as the meeting ended, which may not be why it is over.
    if !session.open && (by_the_meeting || session.turn.is_none()) {
        return Ok(());
    }
    session.open &= !is_over;
    let turn = session.turn.take();
    let failed = match failed {
        Some(why) if is_parked(&why) => return Err(why),
        failed => failed.map(|why| meeting.cause(&why)),
    };
    let Some(turn) = turn else {
        return Ok(());
    };
    let seat = &session.seat;
    let why = match (meeting.spoken(record, &turn), failed) {
        (Ok(words), _) => {
            meeting.said(seat, &words);
            lost.remove(seat);
            return Ok(());
        }
        (Err(None), None) if is_over && turn != session.opts.id => {
            let said = format!("{seat}'s session had ended before it was asked");
            meeting.log(&meeting.line(&turn, &said));
            return Ok(());
        }
        (Err(Some(why)), _) | (Err(None), Some(why)) => why,
        (Err(None), None) => "its session recorded no result".to_string(),
    };
    let said = format!("no turn of {seat} was recorded - {why}");
    let said = meeting.line(&turn, &said);
    let is_second = !lost.insert(seat.clone());
    let noted = meeting.lost(&turn, &why);
    // A second loss is said by the error the meeting ends with, unless another takes its place.
    if !is_second || noted.is_err() {
        meeting.log(&said);
    }
    noted?;
    if is_second {
        return Err(meeting.lost_twice(said));
    }
    session.end();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use rigger_domain::agent::{no_result_error, AgentFailure};
    use std::cell::RefCell;

    use crate::test_support::{agent, test_spawn_host, wait_until_for};

    /// What has happened in a meeting of these tests, which each side of it waits on.
    #[derive(Default)]
    struct Happened(Mutex<HashSet<String>>);

    impl Happened {
        fn note(&self, what: String) {
            self.0.lock().unwrap().insert(what);
        }

        fn await_that(&self, what: &str) {
            let has = || self.0.lock().unwrap().contains(what);
            assert!(wait_until_for(2400, has), "{what}");
        }
    }

    /// When the second seat's session fails by itself.
    #[derive(Clone, Copy, PartialEq)]
    enum Fails {
        /// Ahead of the turn that is the first seat's second loss, both heard at once.
        BesideTheLoss,
        /// Ahead of the meeting's end, its host saying so only past that end, which it was never told of.
        ToldPastTheEnd,
        /// Past the meeting's end, its host having asked its room nothing.
        PastTheEnd,
    }

    /// A host whose sessions of the seat `dead` each fail by themselves, and the first of `other` as `fails`
    /// says; every other session stays at work until its room ends it.
    struct Host<'a> {
        fails: Fails,
        happened: &'a Happened,
    }

    /// The error a host gives for the session `id`, marked with its class.
    fn died(id: &str) -> Error {
        no_result_error(AgentFailure::RateLimit, format!("{id} died"))
    }

    impl AgentDriver for Host<'_> {
        fn spawn(
            &self,
            _: &AgentDef,
            _: &str,
            _: &SpawnOpts,
            _: &dyn Fn(&str, serde_json::Value) -> Result<(), Error>,
        ) -> Result<AgentResult, Error> {
            unreachable!("a meeting converses")
        }

        fn converse(
            &self,
            _: &AgentDef,
            _: &str,
            opts: &SpawnOpts,
            room: &dyn Room,
        ) -> Result<AgentResult, Error> {
            let (id, happened) = (&*opts.id, self.happened);
            match id {
                "dead#0" => {}
                "dead#1" => happened.await_that("other#0 is at work"),
                "other#0" => {
                    if self.fails != Fails::PastTheEnd {
                        assert_eq!(room.next(true), Next::Wait);
                    }
                    happened.note(format!("{id} is at work"));
                    happened.await_that(match self.fails {
                        Fails::BesideTheLoss => "dead#1 fails",
                        // The meeting ends its sessions in order, so this one's end is past too.
                        Fails::ToldPastTheEnd | Fails::PastTheEnd => "working#0 was ended",
                    });
                }
                _ => {
                    while room.next(true) != Next::End {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    happened.note(format!("{id} was ended"));
                    return Err(Error(format!("{id} was ended by its room")));
                }
            }
            happened.note(format!("{id} fails"));
            Err(died(id))
        }
    }

    /// What the record of a meeting does beside keeping each loss.
    #[derive(Clone, Copy, PartialEq)]
    enum Record<'a> {
        Keeps,
        /// It cannot take the loss of this turn.
        Refuses(&'a str),
        /// It cannot be read once the meeting has ended.
        Unread,
        /// It holds words of `other#0` once the meeting has ended.
        HoldsWords,
    }

    /// A meeting that asks each of its seats for a turn whenever it has no session at work, and keeps what it
    /// is told.
    struct Seats<'a> {
        seats: &'a [&'a str],
        fails: Fails,
        happened: &'a Happened,
        record: Record<'a>,
        lost: RefCell<Vec<String>>,
        log: RefCell<Vec<String>>,
    }

    impl Meeting for Seats<'_> {
        /// Whether it was read once the meeting had ended.
        type Record = bool;

        fn step(&mut self, read: bool, sessions: &[Session]) -> Result<(bool, Step), Error> {
            let at_work = speaking(sessions);
            let owing = self
                .seats
                .iter()
                .filter(|s| !at_work.contains(&s.to_string()));
            let asked = owing.map(|seat| {
                let before = sessions.iter().filter(|session| session.seat == *seat);
                let turn = format!("{seat}#{}", before.count());
                let opts = SpawnOpts {
                    id: turn.clone(),
                    ..SpawnOpts::new(test_spawn_host())
                };
                Asked {
                    seat: seat.to_string(),
                    turn,
                    message: String::new(),
                    starts: Some((agent(seat), opts)),
                }
            });
            let asked: Vec<Asked> = asked.collect();
            if !asked.is_empty() {
                return Ok((read, Step::Ask(asked)));
            }
            let is_second = sessions.iter().any(|session| session.opts.id == "dead#1");
            if is_second && self.seats.len() > 1 && self.fails == Fails::BesideTheLoss {
                self.happened.await_that("other#0 fails");
                // Both sessions' threads have a moment to tell the meeting, which then hears them at once.
                std::thread::sleep(Duration::from_millis(100));
            }
            Ok((read, Step::Hear))
        }

        fn read_again(&mut self, _: bool) -> Result<Option<bool>, Error> {
            let has_ended = self.lost.borrow().len() == 2;
            match self.record {
                Record::Unread if has_ended => Err(Error("the record is not read".to_string())),
                _ => Ok(has_ended.then_some(true)),
            }
        }

        fn spoken(&self, read: &bool, id: &str) -> Result<String, Option<String>> {
            let holds = *read && self.record == Record::HoldsWords && id == "other#0";
            holds.then(|| "words".to_string()).ok_or(None)
        }

        fn said(&self, seat: &str, words: &str) {
            self.log(&format!("{seat} said {words}"));
        }

        fn line(&self, id: &str, said: &str) -> String {
            format!("{id}: {said}")
        }

        fn log(&self, line: &str) {
            self.log.borrow_mut().push(line.to_string());
        }

        fn lost(&self, id: &str, why: &str) -> Result<(), Error> {
            if self.record == Record::Refuses(id) {
                return Err(Error(format!("{id} is not recorded")));
            }
            self.lost.borrow_mut().push(format!("{id}: {why}"));
            Ok(())
        }
    }

    /// EVERY SESSION THAT FAILED BY ITSELF IS LOST (spec 238): given a seat lost twice running while a third
    /// is at work, when a second seat's session fails by itself before the meeting ends, whenever its host says
    /// so, then each lost turn is noted once with its own reason, without the mark of its class, that reason
    /// said, and a session the meeting ended, or one that failed past that end, is no loss. A loss that
    /// cannot be recorded ends the meeting with why, every reason said first. A record that cannot be read
    /// again is said, and words it holds by then are a turn.
    #[test]
    fn a_loss_that_ends_the_meeting_leaves_every_session_that_failed_by_itself_lost() {
        let all: &[&str] = &["dead", "other", "working"];
        let first = "dead#0: no turn of dead was recorded - dead#0 died";
        let again = "dead#1: dead's session has ended, so a new one is handed the record";
        let second = "dead#1: no turn of dead was recorded - dead#1 died";
        let other = "other#0: no turn of other was recorded - other#0 died";
        let (d0, d1, o0) = (
            "dead#0: dead#0 died",
            "dead#1: dead#1 died",
            "other#0: other#0 died",
        );
        // (the case, its seats, when the second fails, what its record does, the losses noted, the
        // log, what ends the meeting)
        type Row<'a> = (
            &'a str,
            &'a [&'a str],
            Fails,
            Record<'a>,
            &'a [&'a str],
            &'a [&'a str],
            &'a str,
        );
        let (beside, told_late) = (Fails::BesideTheLoss, Fails::ToldPastTheEnd);
        let all_lost: &[&str] = &[d0, d1, o0];
        let rows: [Row; 9] = [
            (
                "beside the loss",
                all,
                beside,
                Record::Keeps,
                all_lost,
                &[first, again, other],
                second,
            ),
            (
                "told past the end",
                all,
                told_late,
                Record::Keeps,
                all_lost,
                &[first, again, other],
                second,
            ),
            (
                "past the end",
                all,
                Fails::PastTheEnd,
                Record::Keeps,
                &[d0, d1],
                &[first, again],
                second,
            ),
            (
                "one seat",
                &all[..1],
                beside,
                Record::Keeps,
                &[d0, d1],
                &[first, again],
                second,
            ),
            (
                "a record not read past the end",
                all,
                beside,
                Record::Unread,
                &[d0, d1],
                &[first, again, "the record is not read"],
                second,
            ),
            (
                "words on the record by the end",
                all,
                beside,
                Record::HoldsWords,
                &[d0, d1],
                &[first, again, "other said words"],
                second,
            ),
            (
                "the first loss refused",
                &all[..1],
                beside,
                Record::Refuses("dead#0"),
                &[],
                &[first],
                "dead#0 is not recorded",
            ),
            (
                "the second loss refused",
                &all[..1],
                beside,
                Record::Refuses("dead#1"),
                &[d0],
                &[first, again, second],
                "dead#1 is not recorded",
            ),
            (
                "a loss past the second refused",
                all,
                told_late,
                Record::Refuses("other#0"),
                &[d0, d1],
                &[first, again, other, second],
                "other#0 is not recorded",
            ),
        ];
        for (case, seats, fails, record, lost, log, ends) in rows {
            let happened = Happened::default();
            if seats.len() == 1 {
                happened.note("other#0 is at work".to_string());
            }
            let mut meeting = Seats {
                seats,
                fails,
                happened: &happened,
                record,
                lost: RefCell::default(),
                log: RefCell::default(),
            };
            let host = Host {
                fails,
                happened: &happened,
            };
            let (met, sessions) = hold(&mut meeting, &host, false);

            assert_eq!(met.expect_err(case).0, ends, "{case}");
            assert_eq!(*meeting.lost.borrow(), lost, "{case}: noted");
            assert_eq!(*meeting.log.borrow(), log, "{case}: said");
            let open = sessions.iter().filter(|session| session.open);
            assert_eq!(open.count(), 0, "{case}: every session is over");
        }
    }
}
