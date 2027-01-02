//! THE HELD RUN'S DRIVER (spec 105): the [`AgentDriver`] decorator that launches nothing while the
//! run is held and carries a session the run cannot use across the hold.
//!
//! The run's hold is a fold of its log ([`ledger::project`]), read here before every launch, so a
//! session already running is left alone and a gate already running finishes: only the next
//! launch waits. A wait ends on the run's `RunReleased`; an adopting driver's decorator
//! ([`HeldDriver::parking_on_an_operator_hold`]) parks the spawn on an operator hold instead, so
//! that driver ends. An error of a hold or wait class, or any error but a store fault while the run is held,
//! waits the same way and launches the same spawn id again, its next ordinal coming from the host's own read of
//! the spawn stream, so the conductor sees no failure and writes no infra mark. The hold is read
//! after the host returns, because the host appends a third-fault hold before it returns its
//! error. An error the host marked interrupted
//! ([`INTERRUPTED_MARKER`](rigger_domain::agent::INTERRUPTED_MARKER)) relaunches on its mark
//! without that read: the host decided the run held once, and a release landing after its read
//! relaunches the interrupted session instead of reaching the conductor.
//!
//! A spawn the API refused (an error of a class whose row rejects,
//! [`Disposition::Rejected`](rigger_domain::agent::Disposition::Rejected), the host closed `fault`)
//! is the conductor's fault, never the API's: the decorator holds the run for the orchestrator on
//! it ([`rigger_domain::run_store::hold_on_a_fault`], naming the spawn and its unit on the fault's first
//! line, the size of the prompt the conductor gave it and the refusal after), for a person when the
//! same refusal recurs after a release, a seat of a meeting refused in a later turn among them, and
//! parks the spawn, recording nothing, so the drive ends with no attempt charged and no lesson, every
//! later spawn of the drive parks on that hold too, and `rigger release` continues the run.
//! A hold it cannot write leaves the refusal to its spawn site.
//!
//! Four errors reach the conductor unchanged, held or not: one carrying a conductor marker, a store
//! fault ([`STORE_FAULT_MARKER`](rigger_domain::agent::STORE_FAULT_MARKER): a store read that
//! failed before the launch, the inner driver's or this decorator's own hold read), one for a spawn
//! the current run's slice has ended, and the next error of a spawn id that has relaunched
//! [`RELAUNCH_BOUND`] times with no non-error outcome between. An unclassed or
//! fault-class error on an unheld run reaches it too, unless the host marked it interrupted, its
//! spawn site deciding what follows.
//!
//! An error it hands the conductor for a spawn the current run parked and has
//! not ended is recorded as that spawn's result, so a restarted run answers the spawn from the
//! log instead of launching it again: any error but a park, an emit refusal or a store fault, and
//! an interrupted one only once its spawn id has no relaunch left. A store fault ended no launched
//! spawn, so it records nothing and a restart relaunches the spawn. It writes no other event but
//! the hold on a refusal: any other hold, a release and a spawn's close each have their author. Its count of relaunches lives in memory
//! over one supervisor's life, so a restarted supervisor starts it again.
//!
//! A conversation ([`AgentDriver::converse`]) is launched the same way, under its first turn's spawn id. Each
//! later turn is given to a session at work, which launches nothing, so whoever holds the conversation waits
//! a hold out before it asks for one ([`AgentDriver::await_release`]), as a launch waits here. An error of the
//! session in a later turn is that turn's: it is recorded as that turn's result, or holds the run on that
//! turn where the API refused it, and reaches whoever holds the conversation, who asks the seat anew. The
//! first turn has ended by then, so nothing is launched again for it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use rigger_domain::agent::{
    failure_class, parked_spawn, store_fault, strip_failure_marker, AgentDriver, AgentFailure,
    AgentResult, Error, Next, Room, SpawnOpts,
};
use serde_json::Value;

use crate::conductor::{is_interrupted, is_parked_or_refused, is_store_fault};
use crate::config::AgentDef;
use crate::eventstore::{Event, EventStore};
use crate::ledger;
use crate::run::{
    read::{read_current_hold, read_current_run},
    STREAM,
};
use crate::spawn;
use crate::spawn_store;

/// How many times one spawn id relaunches with no non-error outcome of that id between: its next
/// error passes through, whatever the error's class and whether or not the run is held.
const RELAUNCH_BOUND: u32 = 2;

/// An [`AgentDriver`] that holds `inner`'s launches back while the run is held and relaunches a
/// session a hold or a wait class ended, up to [`RELAUNCH_BOUND`].
pub struct HeldDriver<'a> {
    inner: &'a dyn AgentDriver,
    store: &'a dyn EventStore,
    pause: &'a (dyn Fn() + Sync),
    /// Each spawn id's relaunches since its last non-error outcome.
    relaunch_counts: Mutex<HashMap<String, u32>>,
    /// Whether an operator hold parks a spawn ([`Self::parking_on_an_operator_hold`]), and
    /// whether a spawn parked, on an operator hold or on the API's refusal; once one has, every
    /// manual hold parks the drive's later spawns.
    parks_on_an_operator_hold: bool,
    parked: AtomicBool,
    /// The fault this decorator last held the run on for a spawn the API refused.
    rejected: Mutex<Option<String>>,
}

/// The turn a session is on: its spawn, and how many characters it was given for it.
#[derive(Clone)]
struct OnTurn {
    id: String,
    given: usize,
}

impl OnTurn {
    /// The turn the spawn `id` begins on `given`.
    fn new(id: &str, given: &str) -> Self {
        OnTurn {
            id: id.to_string(),
            given: given.chars().count(),
        }
    }
}

/// A conversation's room, which keeps the turn its session is on as it gives each.
struct Followed<'r> {
    room: &'r dyn Room,
    on: Mutex<OnTurn>,
}

impl Room for Followed<'_> {
    fn next(&self, working: bool) -> Next {
        let next = self.room.next(working);
        if let Next::Turn { id, message } = &next {
            *self.on.lock().expect("turn lock") = OnTurn::new(id, message);
        }
        next
    }
}

impl<'a> HeldDriver<'a> {
    /// A decorator over `inner`, reading the run from `store` and recording the errors it hands
    /// the conductor there, so `store` is the one every other write of the run goes through. A
    /// resume fallback launches inside `inner`'s spawn, past this gate, so an `inner` with one
    /// reads the run's hold itself ([`AgentDriver`]'s contract). `pause` runs between two reads
    /// of a standing hold.
    pub fn new(
        inner: &'a dyn AgentDriver,
        store: &'a dyn EventStore,
        pause: &'a (dyn Fn() + Sync),
    ) -> Self {
        HeldDriver {
            inner,
            store,
            pause,
            relaunch_counts: Mutex::new(HashMap::new()),
            parks_on_an_operator_hold: false,
            parked: AtomicBool::new(false),
            rejected: Mutex::new(None),
        }
    }

    /// This decorator, parking a spawn on an operator hold ([`parked_spawn`]) instead of waiting it
    /// out, as an adopting driver does, so an operator hold ends it; a hold of any other writer is
    /// still waited out.
    pub fn parking_on_an_operator_hold(self) -> Self {
        HeldDriver {
            parks_on_an_operator_hold: true,
            ..self
        }
    }

    /// Whether this decorator parked a spawn, on an operator hold or on the API's refusal, since
    /// the last take, which clears it, so a driver that drives again after the hold's release
    /// parks anew.
    pub fn take_parked(&self) -> bool {
        self.parked.swap(false, Ordering::SeqCst)
    }

    /// The fault this decorator held the run on for a spawn the API refused, since the last take,
    /// which clears it.
    pub fn take_rejected_spawn(&self) -> Option<String> {
        self.rejected.lock().expect("rejected spawn lock").take()
    }

    /// Hold the run on `e`, the API's refusal of `turn` of `unit`, as a fault
    /// of the conductor's ([`rigger_domain::run_store::hold_on_a_fault`]), and park that turn's spawn: the
    /// fault's first line names the spawn and its unit, the line the same refusal recurring after a
    /// release is told apart by, so a turn of a unit's meeting, each a spawn of its own, is named there as
    /// its seat's at its attempt. The next says which turn it is, the size in characters of what it was
    /// given, leaving out the decisions and questions `inner` tells the launch, and the refusal.
    /// `None` when the hold cannot be written, leaving `e` to its spawn site.
    fn park_the_refused(&self, e: &Error, turn: &OnTurn, unit: &str) -> Option<Error> {
        let (spawn, on) = match spawn::turn_of(&turn.id) {
            Some(n) => {
                let (role, attempt) = (spawn::spawn_role(&turn.id), spawn::attempt_of(&turn.id));
                (spawn::spawn_id(unit, role, attempt), format!("turn {n}: "))
            }
            None => (turn.id.clone(), String::new()),
        };
        let fault = format!(
            "the API refused spawn {} of unit {}\n{on}a prompt of {} characters, less the decisions and questions its launch was told: {}",
            spawn,
            unit,
            turn.given,
            strip_failure_marker(e)
        );
        rigger_domain::run_store::hold_on_a_fault(self.store, &fault).ok()?;
        self.parked.store(true, Ordering::SeqCst);
        *self.rejected.lock().expect("rejected spawn lock") = Some(fault);
        Some(parked_spawn(&turn.id))
    }

    /// The current run's slice of the log.
    fn run_slice(&self) -> Result<Vec<Event>, Error> {
        let (slice, _) = read_current_run(self.store, STREAM)?;
        Ok(slice)
    }

    /// Return once the run is not held, for spawn `id`. A failed read of the run ends the wait
    /// with `relaunched`, the error of the spawn this wait relaunches, or with the read's own error
    /// marked a store fault ([`store_fault`]) before a first launch, since a run not proved
    /// unheld launches nothing. A manual hold ends it with `id` parked when this decorator
    /// parks on an operator hold or has parked a spawn already.
    fn wait_out_the_hold(&self, id: &str, mut relaunched: Option<Error>) -> Result<(), Error> {
        loop {
            let hold = read_current_hold(self.store, STREAM).map_err(|read| {
                relaunched
                    .take()
                    .unwrap_or_else(|| store_fault(Error::from(read)))
            })?;
            match hold {
                None => return Ok(()),
                Some(hold)
                    if hold.manual
                        && (self.parks_on_an_operator_hold
                            || self.parked.load(Ordering::SeqCst)) =>
                {
                    self.parked.store(true, Ordering::SeqCst);
                    return Err(parked_spawn(id));
                }
                Some(_) => (self.pause)(),
            }
        }
    }

    /// Whether `e`, the error of spawn `id`, is one this decorator carries across instead of its
    /// spawn site. A store fault is never carried, held or not: no launch ran, and the
    /// conductor's infra retry answers it. A run it cannot read leaves `e` to the conductor, the
    /// spawn's own failure never masked by the read's. An error the host marked interrupted is carried across without
    /// a read of the hold, since the host's own read decided it. Spends nothing: the relaunch it
    /// answers true for is spent by [`Self::try_spend_relaunch`].
    fn carries_across(&self, e: &Error, id: &str) -> bool {
        if is_parked_or_refused(e) || is_store_fault(e) {
            return false;
        }
        let Ok(slice) = self.run_slice() else {
            return false;
        };
        if !matches!(spawn::ended_by(&slice, id), Ok(None)) {
            return false;
        }
        if is_interrupted(e) {
            return true;
        }
        let Ok(run) = ledger::project(&slice) else {
            return false;
        };
        let class_waits = failure_class(e).is_some_and(|class| class.row().waits());
        run.hold.is_some() || class_waits
    }

    /// Spend one of spawn `id`'s relaunches: false, spending nothing, once `id` has used the
    /// [`RELAUNCH_BOUND`] since its last non-error outcome.
    fn try_spend_relaunch(&self, id: &str) -> bool {
        let mut counts = self.relaunch_counts.lock().expect("relaunch count lock");
        if !relaunch_owed(&counts, id) {
            return false;
        }
        *counts.entry(id.to_string()).or_insert(0) += 1;
        true
    }

    /// THE ERROR WRITE (spec 105, RESUME BY SESSION): record `e`, the error this decorator hands
    /// the conductor for spawn `id`, as the spawn's result, so a restarted `rigger run` answers
    /// the spawn from the log with that error instead of launching it again. A park, an emit refusal and a store fault end no launched spawn, so their marked errors
    /// record nothing; neither does
    /// an interrupted error while `id` `is_launched` and has a relaunch owed, where a later turn of a
    /// conversation, which nothing launches, has none, nor a spawn the current run never
    /// parked. The write lands over no result or a liveness fault alone
    /// ([`spawn_store::record_result_unless_ended`]), never beside a result that ended the spawn.
    /// Best-effort: a failed read or write leaves `e` to reach the conductor unchanged.
    fn record_error(&self, e: &Error, id: &str, is_launched: bool) {
        if is_parked_or_refused(e) || is_store_fault(e) {
            return;
        }
        if is_launched
            && is_interrupted(e)
            && relaunch_owed(
                &self.relaunch_counts.lock().expect("relaunch count lock"),
                id,
            )
        {
            return;
        }
        let Ok(slice) = self.run_slice() else {
            return;
        };
        if spawn::is_recorded(&slice, id) {
            let _ = spawn_store::record_result_unless_ended(
                self.store,
                &spawn::SpawnResult::failed(id, e.0.clone()),
            );
        }
    }

    /// Launch the spawn `opts` names through `inner`, once the run is not held, and again after
    /// each error that carries across, as the module says. `on` is the turn its session is on: the
    /// spawn's own, and past it each later one a conversation has gone on to, whose error ends the launch.
    fn launch(
        &self,
        opts: &SpawnOpts,
        on: &Mutex<OnTurn>,
        inner: impl Fn() -> Result<AgentResult, Error>,
    ) -> Result<AgentResult, Error> {
        let mut relaunched = None;
        loop {
            self.wait_out_the_hold(&opts.id, relaunched.take())?;
            let e = match inner() {
                Ok(result) => {
                    self.relaunch_counts
                        .lock()
                        .expect("relaunch count lock")
                        .remove(&opts.id);
                    return Ok(result);
                }
                Err(e) => e,
            };
            let turn = on.lock().expect("turn lock").clone();
            let is_launched = turn.id == opts.id;
            if is_rejected(&e) {
                if let Some(parked) = self.park_the_refused(&e, &turn, &opts.unit) {
                    return Err(parked);
                }
            } else if is_launched && self.carries_across(&e, &opts.id) {
                if self.try_spend_relaunch(&opts.id) {
                    relaunched = Some(e);
                    continue;
                }
                let e = past_the_bound(&e, &opts.id);
                self.record_error(&e, &opts.id, is_launched);
                return Err(e);
            }
            self.record_error(&e, &turn.id, is_launched);
            return Err(e);
        }
    }
}

/// Whether `e` is the API's refusal of a spawn the host closed `fault`: its class's row rejects. A
/// refusal the host marked interrupted is carried across like any interrupted error.
fn is_rejected(e: &Error) -> bool {
    !is_interrupted(e) && failure_class(e).is_some_and(AgentFailure::is_rejected)
}

/// `e`, an error that would carry across but that spawn `id` has no relaunch left for, with the
/// bound it reached and the constant that holds it after the error's own text. The text goes at
/// the tail, so the markers at the head still classify the error.
fn past_the_bound(e: &Error, id: &str) -> Error {
    Error(format!(
        "{}; spawn {id} has relaunched {RELAUNCH_BOUND} times with no outcome between, its bound \
         (RELAUNCH_BOUND), so this error passes to the run",
        e.0
    ))
}

/// Whether spawn `id` has a relaunch left under [`RELAUNCH_BOUND`] in `counts`.
fn relaunch_owed(counts: &HashMap<String, u32>, id: &str) -> bool {
    counts.get(id).is_none_or(|count| *count < RELAUNCH_BOUND)
}

impl AgentDriver for HeldDriver<'_> {
    fn spawn(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        emit: &dyn Fn(&str, Value) -> Result<(), Error>,
    ) -> Result<AgentResult, Error> {
        let on = Mutex::new(OnTurn::new(&opts.id, prompt));
        self.launch(opts, &on, || self.inner.spawn(agent, prompt, opts, emit))
    }

    fn converse(
        &self,
        agent: &AgentDef,
        prompt: &str,
        opts: &SpawnOpts,
        room: &dyn Room,
    ) -> Result<AgentResult, Error> {
        let on = Mutex::new(OnTurn::new(&opts.id, prompt));
        let room = Followed { room, on };
        self.launch(opts, &room.on, || {
            self.inner.converse(agent, prompt, opts, &room)
        })
    }

    fn await_release(&self, id: &str) -> Result<(), Error> {
        self.wait_out_the_hold(id, None)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    use rigger_domain::agent::{
        launch_interrupted, no_result_error, parked_spawn, store_fault, strip_failure_marker,
        AgentDriver, AgentFailure, AgentResult, Error, Next, Room, SpawnOpts, API_UNSTABLE,
        EMIT_REFUSED_MARKER,
    };
    use serde_json::Value;

    use super::HeldDriver;
    use crate::config::AgentDef;
    use crate::eventstore::sqlite::Store;
    use crate::eventstore::{Direction, Event, EventStore, ExpectedRevision, Position};
    use crate::run::{HOLD_BY_HOST, HOLD_BY_OPERATOR, STREAM, TYPE_RUN_HELD};
    use crate::run_store;
    use crate::spawn::{SpawnEvent, SpawnRequest, SpawnResult, TYPE_SPAWN_RESULT};
    use crate::test_support::{
        agent, conductor_fault_hold, ev, held_event, holds_in, implementer_opts, no_emit,
        placed_positions, released_event, run_started, spawn_result_rows, OneMoreTurn,
        ReadsFailWhenArmed,
    };

    /// The spawn each row launches, and a second spawn id for the rows the bound keeps apart.
    const ID: &str = "solo/implementer#0";
    const SIBLING: &str = "other/implementer#0";
    /// The later turn a conversation's room gives its session.
    const LATER: &str = "solo/implementer#0~turn2";
    /// What a launch that ends well answers.
    const OUTPUT: &str = "the worker's output";
    /// What the store says when its reads are broken: [`ReadsFailWhenArmed`]'s backend error.
    const READ_FAILED: &str = "event store: the run read failed";
    /// A `RunHeld` body the fold refuses, and what the hold read says of it.
    const MALFORMED_HOLD: &str = r#"{"by":1}"#;
    const MALFORMED_HOLD_SAID: &str = "event store: fold the run's hold: \
        invalid type: integer `1`, expected a string at line 1 column 7";

    /// A category of each disposition.
    const FAULT: AgentFailure = AgentFailure::MaxOutputTokens;
    const WAIT: AgentFailure = AgentFailure::RateLimit;
    const HOLD: AgentFailure = AgentFailure::BillingError;
    const REJECTED: AgentFailure = AgentFailure::InvalidRequest;

    /// The error a session ending on `class` returns.
    fn classed(class: AgentFailure) -> Error {
        no_result_error(class, "the session ended on its class".into())
    }

    /// An error carrying no class, as the host's wall-clock stop returns.
    fn unclassed() -> Error {
        Error("the session stopped".into())
    }

    /// `e` as it passes once spawn [`ID`] has spent its relaunches: the bound and the constant
    /// that holds it follow the error.
    fn spent(e: Error) -> Error {
        Error(format!(
            "{}; spawn {ID} has relaunched 2 times with no outcome between, its bound \
             (RELAUNCH_BOUND), so this error passes to the run",
            e.0
        ))
    }

    /// The error the emit guard's refusal returns.
    fn refused() -> Error {
        Error(format!("{EMIT_REFUSED_MARKER}the guard refused the record"))
    }

    /// The error the host returns for a launch it closed `interrupted` on a FAULT class, a run it
    /// read held deciding that close.
    fn interrupted() -> Error {
        launch_interrupted(FAULT, "the session was interrupted".into())
    }

    /// The error of a store read failing before a launch: the read's own error, marked a store
    /// fault.
    fn faulted(read: &str) -> Error {
        store_fault(Error(read.to_string()))
    }

    /// The hold the host appends on the third failed close, before it returns its error.
    fn third_fault_hold() -> Event {
        held_event(API_UNSTABLE, HOLD_BY_HOST)
    }

    /// The real result that ended spawn [`ID`].
    fn ended() -> Event {
        SpawnResult::ok(ID, OUTPUT).to_event().unwrap()
    }

    /// The request that parked spawn [`ID`] in the run.
    fn requested() -> Event {
        requested_as(ID)
    }

    /// The request that parked spawn `id` in the run.
    fn requested_as(id: &str) -> Event {
        SpawnRequest {
            id: id.to_string(),
            ..SpawnRequest::default()
        }
        .to_event()
        .unwrap()
    }

    /// The fault the decorator holds the run on when the API refuses spawn [`ID`] of unit `solo`
    /// with `e`, the four characters of the prompt [`check`] hands it named.
    fn refusal(e: &Error) -> String {
        refusal_of(ID, 4, e)
    }

    /// [`refusal`] of the spawn `id`, given `size` characters.
    fn refusal_of(id: &str, size: usize, e: &Error) -> String {
        refusal_to(id, "", size, e)
    }

    /// The fault of a refusal of `seat`'s spawn or, where `turn` names one, of that turn of its.
    fn refusal_to(seat: &str, turn: &str, size: usize, e: &Error) -> String {
        format!(
            "the API refused spawn {seat} of unit solo\n{turn}a prompt of {size} characters, less the decisions and questions its launch was told: {}",
            strip_failure_marker(e)
        )
    }

    /// The result row ([`spawn_result_rows`]) of spawn [`ID`] ending on `e`.
    fn ended_on(e: Error) -> (String, String, String, bool) {
        ended_as(ID, e)
    }

    /// The result row of spawn `id` ending on `e`.
    fn ended_as(id: &str, e: Error) -> (String, String, String, bool) {
        (id.to_string(), String::new(), e.0, false)
    }

    /// One scripted launch: the run-stream events the host appends before it returns, then what
    /// it returns.
    struct Launch {
        appends: Vec<Event>,
        outcome: Result<&'static str, Error>,
        breaks_reads: bool,
    }

    impl Launch {
        /// This launch appends `event` too, ahead of what it returns.
        fn appending(mut self, event: Event) -> Self {
            self.appends.push(event);
            self
        }

        /// The store's reads fail from this launch on.
        fn breaking_reads(mut self) -> Self {
            self.breaks_reads = true;
            self
        }
    }

    /// A launch that ends well.
    fn done() -> Launch {
        Launch {
            appends: Vec::new(),
            outcome: Ok(OUTPUT),
            breaks_reads: false,
        }
    }

    /// A launch that returns `e` and appends nothing.
    fn fails(e: Error) -> Launch {
        Launch {
            outcome: Err(e),
            ..done()
        }
    }

    /// A launch that appends the third-fault hold, then returns `e`.
    fn held_then_fails(e: Error) -> Launch {
        fails(e).appending(third_fault_hold())
    }

    /// A host double playing one scripted launch per spawn. It appends a launch's events before
    /// it returns, as the real host appends its hold before its error, adding where they landed
    /// to `authored`, and panics on a launch past the script, so a relaunch no row expects fails
    /// that row.
    struct Scripted<'a> {
        store: &'a Store,
        armed: &'a AtomicBool,
        script: Mutex<VecDeque<Launch>>,
        launched: Mutex<Vec<String>>,
        authored: &'a Mutex<Vec<Position>>,
    }

    impl Scripted<'_> {
        /// Play `launch`.
        fn play(&self, launch: Launch) -> Result<AgentResult, Error> {
            let appended = self
                .store
                .append(STREAM, ExpectedRevision::Any, &launch.appends)
                .unwrap();
            self.authored
                .lock()
                .unwrap()
                .extend(placed_positions(&appended));
            if launch.breaks_reads {
                self.armed.store(true, Ordering::SeqCst);
            }
            launch.outcome.map(|output| AgentResult {
                output: output.to_string(),
                ..Default::default()
            })
        }
    }

    impl AgentDriver for Scripted<'_> {
        fn spawn(
            &self,
            _agent: &AgentDef,
            _prompt: &str,
            opts: &SpawnOpts,
            _emit: &dyn Fn(&str, Value) -> Result<(), Error>,
        ) -> Result<AgentResult, Error> {
            self.launched.lock().unwrap().push(opts.id.clone());
            let launch = self.script.lock().unwrap().pop_front();
            self.play(launch.unwrap_or_else(|| panic!("{} launched past the script", opts.id)))
        }

        /// One scripted launch, as [`Self::spawn`] plays it, and where it ends well each later turn the
        /// room gives, its id set down after the launch's: what the script holds next is how that turn
        /// goes, and with nothing left in it the turn ends well.
        fn converse(
            &self,
            agent: &AgentDef,
            prompt: &str,
            opts: &SpawnOpts,
            room: &dyn Room,
        ) -> Result<AgentResult, Error> {
            let mut ended = self.spawn(agent, prompt, opts, &no_emit)?;
            while let Next::Turn { id, .. } = room.next(false) {
                self.launched.lock().unwrap().push(id);
                let turn = self.script.lock().unwrap().pop_front();
                ended = turn.map_or(Ok(ended), |turn| self.play(turn))?;
            }
            Ok(ended)
        }
    }

    /// What a row's pause does, standing in for the world moving while the decorator sleeps.
    #[derive(Clone, Copy, Default)]
    enum AtPause {
        /// The hold is released once the row has polled it [`Row::polls`] times.
        #[default]
        Release,
        /// The store's reads start failing.
        BreakReads,
    }

    /// One scenario: a run stream, a scripted host, the spawn calls made in order, and every
    /// launch and pause they must add up to.
    struct Row {
        name: &'static str,
        seeded: Vec<Event>,
        at_pause: AtPause,
        polls: usize,
        reads_fail: bool,
        script: Vec<Launch>,
        /// Each spawn call in order, with the id it asks for and what it must return.
        calls: Vec<(&'static str, Result<&'static str, Error>)>,
        /// Whether each call holds a conversation, its room giving the later turn [`LATER`], where any
        /// other is a spawn.
        converses: bool,
        /// The id of every launch the host saw, in order.
        launched: Vec<&'static str>,
        /// How many launches had happened at each pause, so a pause before the first launch
        /// reads 0 and a wait after the first error reads 1.
        paused_at: Vec<usize>,
        /// Each result the decorator recorded, in order ([`spawn_result_rows`]): a result on
        /// the stream that neither the row's seed nor a launch of its script appended.
        results: Vec<(String, String, String, bool)>,
        /// Whether the decorator parks on an operator hold
        /// ([`HeldDriver::parking_on_an_operator_hold`]), and whether it must say it parked.
        parks: bool,
        parked: bool,
        /// The fault the decorator must hold the run on for a spawn the API refused, and say it
        /// held it on.
        rejected: Option<String>,
    }

    impl Default for Row {
        fn default() -> Self {
            Row {
                name: "",
                seeded: Vec::new(),
                at_pause: AtPause::default(),
                polls: 1,
                reads_fail: false,
                script: Vec::new(),
                calls: Vec::new(),
                converses: false,
                launched: Vec::new(),
                paused_at: Vec::new(),
                results: Vec::new(),
                parks: false,
                parked: false,
                rejected: None,
            }
        }
    }

    /// One spawn of [`ID`] that must return `wants`.
    fn one_call(
        wants: Result<&'static str, Error>,
    ) -> Vec<(&'static str, Result<&'static str, Error>)> {
        vec![(ID, wants)]
    }

    /// Run `rows` through the real decorator over a real store and assert each exactly: every
    /// spawn's output or error byte for byte, the ordered launches, the launches standing at
    /// each pause, whether it parked, the fault it held the run on, and the results and holds the
    /// decorator recorded. Each spawn is of unit `solo` and of the prompt `task`.
    fn check(rows: Vec<Row>) {
        for row in rows {
            let name = row.name;
            let store = Store::open(":memory:").unwrap();
            run_store::ensure_started(&store, &["c".to_string()]).unwrap();
            let seeded = store
                .append(STREAM, ExpectedRevision::Any, &row.seeded)
                .unwrap();
            let authored = Mutex::new(placed_positions(&seeded));
            let armed = AtomicBool::new(row.reads_fail);
            let reads = ReadsFailWhenArmed {
                inner: &store,
                armed: &armed,
            };
            let host = Scripted {
                store: &store,
                armed: &armed,
                script: Mutex::new(row.script.into()),
                launched: Mutex::new(Vec::new()),
                authored: &authored,
            };
            let release = || {
                store
                    .append(
                        STREAM,
                        ExpectedRevision::Any,
                        &[released_event(HOLD_BY_OPERATOR, 0)],
                    )
                    .unwrap();
            };
            let paused_at = Mutex::new(Vec::new());
            let pause = || {
                let mut paused = paused_at.lock().unwrap();
                paused.push(host.launched.lock().unwrap().len());
                match row.at_pause {
                    AtPause::Release if paused.len() % row.polls == 0 => release(),
                    AtPause::Release => {}
                    AtPause::BreakReads => armed.store(true, Ordering::SeqCst),
                }
            };
            let held = HeldDriver::new(&host, &reads, &pause);
            let held = if row.parks {
                held.parking_on_an_operator_hold()
            } else {
                held
            };
            for (call, (id, wants)) in row.calls.into_iter().enumerate() {
                let agent = agent("implementer");
                let opts = SpawnOpts {
                    unit: "solo".to_string(),
                    ..implementer_opts(id)
                };
                let answer = if row.converses {
                    held.converse(&agent, "task", &opts, &OneMoreTurn::new(LATER, "go on"))
                } else {
                    held.spawn(&agent, "task", &opts, &no_emit)
                };
                let answer = answer.map(|result| result.output).map_err(|e| e.0);
                assert_eq!(
                    answer,
                    wants.map(str::to_string).map_err(|e| e.0),
                    "{name}: call {call}"
                );
            }
            assert_eq!(
                *host.launched.lock().unwrap(),
                row.launched,
                "{name}: launches"
            );
            assert_eq!(*paused_at.lock().unwrap(), row.paused_at, "{name}: pauses");
            assert_eq!(
                (held.take_parked(), held.take_parked()),
                (row.parked, false),
                "{name}: whether it parked, and that the take cleared it"
            );
            assert_eq!(
                (held.take_rejected_spawn(), held.take_rejected_spawn()),
                (row.rejected.clone(), None),
                "{name}: the fault it held the run on, and that the take cleared it"
            );
            let authored = authored.into_inner().unwrap();
            let recorded: Vec<Event> = store
                .read_stream(STREAM, 0, Direction::Forward)
                .unwrap()
                .into_iter()
                .filter(|e| !authored.contains(&e.position))
                .collect();
            assert_eq!(
                spawn_result_rows(&recorded),
                row.results,
                "{name}: the results the decorator recorded"
            );
            assert_eq!(
                holds_in(&recorded),
                Vec::from_iter(row.rejected.as_deref().map(conductor_fault_hold)),
                "{name}: the holds the decorator recorded"
            );
        }
    }

    /// A SPAWN THE API REFUSES IS THE CONDUCTOR'S FAULT: an error of the `invalid_request` class
    /// the host closed `fault` holds the run for the orchestrator, naming the spawn, its unit and
    /// its prompt's size, and parks the spawn with nothing recorded, so the run's drive ends with no
    /// attempt charged and `rigger release` continues it; a later spawn of the drive parks on that
    /// hold too, a driver that does not park on an operator hold included. A refusal the host
    /// closed `interrupted` on a held run is carried across like any interrupted error, and a
    /// hold the decorator cannot write leaves the refusal to its spawn site.
    #[test]
    fn a_spawn_the_api_refuses_parks_and_holds_the_run_for_the_orchestrator() {
        let refused_close = || classed(REJECTED);
        check(vec![
            Row {
                name: "a refused spawn parks and holds the run",
                seeded: vec![requested()],
                script: vec![fails(refused_close())],
                calls: one_call(Err(parked_spawn(ID))),
                launched: vec![ID],
                parked: true,
                rejected: Some(refusal(&refused_close())),
                ..Row::default()
            },
            Row {
                name: "a parking driver's refused spawn parks and holds the run",
                seeded: vec![requested()],
                parks: true,
                script: vec![fails(refused_close())],
                calls: one_call(Err(parked_spawn(ID))),
                launched: vec![ID],
                parked: true,
                rejected: Some(refusal(&refused_close())),
                ..Row::default()
            },
            Row {
                name: "a later spawn of the drive parks on the refusal's hold",
                script: vec![fails(refused_close())],
                calls: vec![
                    (ID, Err(parked_spawn(ID))),
                    (SIBLING, Err(parked_spawn(SIBLING))),
                ],
                launched: vec![ID],
                parked: true,
                rejected: Some(refusal(&refused_close())),
                ..Row::default()
            },
            Row {
                name: "a refused spawn the host closed interrupted is carried across",
                script: vec![
                    held_then_fails(launch_interrupted(REJECTED, "refused".into())),
                    done(),
                ],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a hold the decorator cannot write passes the refusal",
                script: vec![fails(refused_close()).breaking_reads()],
                calls: one_call(Err(refused_close())),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }

    /// A CONVERSATION IS HELD BACK AND RELAUNCHED AS A SPAWN IS (spec 234), and its room reaches the host,
    /// which is given its later turns there: a hold is waited out before its session starts, and a session
    /// lost in its first turn starts again on the same id. One lost past that turn, whose result ended
    /// that id, is its room's to ask anew, so its error is handed on, whatever its class and whether or not
    /// the run is held, and is the result of the turn it was lost in, where it was in one. A later turn the
    /// API refuses holds the run on that turn and parks it.
    #[test]
    fn a_conversation_is_held_back_and_relaunched_and_its_room_reaches_the_host() {
        let conversation = || Row {
            seeded: vec![requested()],
            converses: true,
            ..Row::default()
        };
        // The first turn on record, and the later one lost as `turn` plays it, in the error `e`.
        let lost_later = |name, turn, e: Error| Row {
            name,
            seeded: vec![requested(), requested_as(LATER)],
            script: vec![done().appending(ended()), turn],
            calls: one_call(Err(Error(e.0.clone()))),
            launched: vec![ID, LATER],
            results: vec![ended_as(LATER, e)],
            ..conversation()
        };
        check(vec![
            Row {
                name: "a hold is waited out before the session starts",
                seeded: vec![requested(), third_fault_hold()],
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, LATER],
                paused_at: vec![0],
                ..conversation()
            },
            Row {
                name: "a session lost in its first turn starts again",
                script: vec![held_then_fails(interrupted()), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID, LATER],
                paused_at: vec![1],
                ..conversation()
            },
            Row {
                name: "a session lost past its first turn is its room's to ask anew",
                script: vec![fails(interrupted()).appending(ended())],
                calls: one_call(Err(interrupted())),
                launched: vec![ID],
                ..conversation()
            },
            lost_later("a later turn lost", fails(unclassed()), unclassed()),
            lost_later(
                "a later turn lost to a class that waits",
                fails(classed(WAIT)),
                classed(WAIT),
            ),
            lost_later(
                "a later turn interrupted on a held run",
                held_then_fails(interrupted()),
                interrupted(),
            ),
            Row {
                name: "a later turn the API refuses",
                seeded: vec![requested(), requested_as(LATER)],
                script: vec![done().appending(ended()), fails(classed(REJECTED))],
                calls: one_call(Err(parked_spawn(LATER))),
                launched: vec![ID, LATER],
                parked: true,
                rejected: Some(refusal_to(ID, "turn 2: ", 5, &classed(REJECTED))),
                ..conversation()
            },
        ]);
    }

    /// A REFUSAL THAT RECURS IN A MEETING REACHES A PERSON (spec 105): a seat refused in one turn and,
    /// released, in its next, which is another spawn, is refused by the same fault, as a spawn refused
    /// twice under its one id is. Another seat's refusal, or the seat's at a later attempt, is a fault of
    /// its own.
    #[test]
    fn a_seat_refused_again_in_its_next_turn_is_held_for_a_person() {
        let turn = |role, attempt, turn| crate::spawn::spawn_turn_id("solo", role, attempt, turn);
        let arch = || turn("lens:arch", 0, 1);
        let rows = [
            ("its next turn", arch(), turn("lens:arch", 0, 2), true),
            ("one id twice", ID.to_string(), ID.to_string(), true),
            ("another seat", arch(), turn("lens:sdet", 0, 1), false),
            ("a later attempt", arch(), turn("lens:arch", 1, 1), false),
        ];
        for (name, first, second, is_a_persons) in rows {
            let store = Store::open(":memory:").unwrap();
            run_store::ensure_started(&store, &["c".to_string()]).unwrap();
            let host = Scripted {
                store: &store,
                armed: &AtomicBool::new(false),
                script: Mutex::new((0..2).map(|_| fails(classed(REJECTED))).collect()),
                launched: Mutex::new(Vec::new()),
                authored: &Mutex::default(),
            };
            let pause = || panic!("{name}: no hold stands");
            for id in [&first, &second] {
                let held = HeldDriver::new(&host, &store, &pause);
                let opts = SpawnOpts {
                    unit: "solo".to_string(),
                    ..implementer_opts(id)
                };
                let refused = held.spawn(&agent("implementer"), "task", &opts, &no_emit);
                assert_eq!(refused.unwrap_err().0, parked_spawn(id).0, "{name}");
                let now = std::time::SystemTime::now();
                run_store::release_hold(&store, HOLD_BY_OPERATOR, now).unwrap();
            }
            let log = store.read_stream(STREAM, 0, Direction::Forward).unwrap();
            let needs_a_person = holds_in(&log).into_iter().map(|hold| hold.needs_person);
            let needs_a_person: Vec<bool> = needs_a_person.collect();
            assert_eq!(needs_a_person, [false, is_a_persons], "{name}");
        }
    }

    /// AN OPERATOR HOLD IS THE STOP OF AN ADOPTING DRIVER: a decorator parking on an operator hold
    /// parks the spawn at once, an operator hold beside an outage hold included, launching and
    /// recording nothing and saying it parked; an outage hold alone still waits and launches on its
    /// release, and a decorator that does not park waits out an operator hold too.
    #[test]
    fn a_parking_driver_parks_on_an_operator_hold_and_waits_out_an_outage_hold() {
        let operator_hold = || held_event("the operator holds the run", HOLD_BY_OPERATOR);
        check(vec![
            Row {
                name: "an operator hold parks the spawn",
                seeded: vec![operator_hold()],
                parks: true,
                calls: one_call(Err(parked_spawn(ID))),
                parked: true,
                ..Row::default()
            },
            Row {
                name: "an operator hold beside an outage hold parks the spawn",
                seeded: vec![third_fault_hold(), operator_hold()],
                parks: true,
                calls: one_call(Err(parked_spawn(ID))),
                parked: true,
                ..Row::default()
            },
            Row {
                name: "an outage hold waits and launches on its release",
                seeded: vec![third_fault_hold()],
                parks: true,
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                paused_at: vec![0],
                ..Row::default()
            },
            Row {
                name: "an operator hold landing on a relaunched error parks the relaunch",
                parks: true,
                script: vec![fails(classed(HOLD)).appending(operator_hold())],
                calls: one_call(Err(parked_spawn(ID))),
                launched: vec![ID],
                parked: true,
                ..Row::default()
            },
            Row {
                name: "a driver that does not park waits out an operator hold",
                seeded: vec![operator_hold()],
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                paused_at: vec![0],
                ..Row::default()
            },
        ]);
    }

    /// HELD MEANS NO LAUNCH: a hold standing at a launch keeps the host unlaunched through every
    /// poll, and only an open hold of this run does.
    #[test]
    fn a_held_run_launches_nothing_until_its_release() {
        check(vec![
            Row {
                name: "an unheld run launches at once",
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a standing hold stands through every poll with nothing launched",
                seeded: vec![third_fault_hold()],
                polls: 3,
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                paused_at: vec![0, 0, 0],
                ..Row::default()
            },
            Row {
                name: "a released hold waits for nothing",
                seeded: vec![third_fault_hold(), released_event(HOLD_BY_OPERATOR, 0)],
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a hold of an earlier run waits for nothing",
                seeded: vec![third_fault_hold(), run_started("r2", &["c"])],
                script: vec![done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }

    /// THE DISPOSITION: an error relaunches the same id when its class holds or waits, or when
    /// the run is held whatever its class or none, the read following the host's return; any
    /// other error passes to its spawn site's path.
    #[test]
    fn an_error_relaunches_as_its_class_and_the_hold_say() {
        check(vec![
            Row {
                name: "a FAULT-class error returned with the third-fault hold waits and relaunches",
                script: vec![held_then_fails(classed(FAULT)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "an unclassed error while held waits and relaunches",
                script: vec![held_then_fails(unclassed()), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a HOLD-class error while held waits and relaunches",
                script: vec![held_then_fails(classed(HOLD)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a HOLD-class error on an unheld run relaunches at once",
                script: vec![fails(classed(HOLD)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                ..Row::default()
            },
            Row {
                name: "a WAIT-class error on an unheld run relaunches at once",
                script: vec![fails(classed(WAIT)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                ..Row::default()
            },
            Row {
                name: "an unclassed error on an unheld run passes",
                script: vec![fails(unclassed())],
                calls: one_call(Err(unclassed())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a FAULT-class error on an unheld run passes",
                script: vec![fails(classed(FAULT))],
                calls: one_call(Err(classed(FAULT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a hold released before the error leaves the run unheld",
                seeded: vec![third_fault_hold(), released_event(HOLD_BY_OPERATOR, 0)],
                script: vec![fails(classed(FAULT))],
                calls: one_call(Err(classed(FAULT))),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }

    /// THE HOST'S DECISION TRAVELS WITH ITS ERROR: an error the host marked interrupted relaunches
    /// on its mark with no read of the hold, so a release landing between the host's held read and
    /// this decision relaunches the spawn with nothing recorded; a spawn its run has ended and a
    /// failed read still pass it, and the bound passes the next one, recording it.
    #[test]
    fn an_error_the_host_marked_interrupted_relaunches_on_its_mark_alone() {
        check(vec![
            Row {
                name: "a release landing behind the host's held read relaunches, recording nothing",
                seeded: vec![requested()],
                script: vec![
                    held_then_fails(interrupted()).appending(released_event(HOLD_BY_OPERATOR, 0)),
                    done(),
                ],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                ..Row::default()
            },
            Row {
                name: "the bound passes the third and records it",
                seeded: vec![requested()],
                script: vec![
                    fails(interrupted()),
                    fails(interrupted()),
                    fails(interrupted()),
                ],
                calls: one_call(Err(spent(interrupted()))),
                launched: vec![ID, ID, ID],
                results: vec![ended_on(spent(interrupted()))],
                ..Row::default()
            },
            Row {
                name: "a spawn its run has ended passes",
                seeded: vec![requested()],
                script: vec![fails(interrupted()).appending(ended())],
                calls: one_call(Err(interrupted())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a store failing after the error passes it",
                seeded: vec![requested()],
                script: vec![fails(interrupted()).breaking_reads()],
                calls: one_call(Err(interrupted())),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }

    /// THE PASS-THROUGHS: a conductor marker, a store fault and a spawn the current run's slice has
    /// ended pass unchanged, held or not, ahead of the class, and none spends the bound.
    #[test]
    fn a_marked_error_or_an_ended_spawn_passes_held_or_not() {
        check(vec![
            Row {
                name: "a park while held passes",
                script: vec![held_then_fails(parked_spawn(ID))],
                calls: one_call(Err(parked_spawn(ID))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "an emit refusal while held passes",
                script: vec![held_then_fails(refused())],
                calls: one_call(Err(refused())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a store fault while held passes",
                script: vec![held_then_fails(faulted(READ_FAILED))],
                calls: one_call(Err(faulted(READ_FAILED))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a marker wrapped in context passes",
                script: vec![held_then_fails(Error(format!("stage: {}", refused().0)))],
                calls: one_call(Err(Error(format!("stage: {}", refused().0)))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a marker beats a WAIT class on an unheld run",
                script: vec![fails(no_result_error(
                    AgentFailure::RateLimit,
                    parked_spawn(ID).0,
                ))],
                calls: one_call(Err(no_result_error(
                    AgentFailure::RateLimit,
                    parked_spawn(ID).0,
                ))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a spawn its run has ended passes while held",
                script: vec![held_then_fails(classed(FAULT)).appending(ended())],
                calls: one_call(Err(classed(FAULT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a spawn its run has ended beats a WAIT class on an unheld run",
                script: vec![fails(classed(WAIT)).appending(ended())],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "another spawn's result ends nothing of this one",
                seeded: vec![SpawnResult::ok(SIBLING, OUTPUT).to_event().unwrap()],
                script: vec![held_then_fails(classed(FAULT)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a liveness fault ends nothing, so the wait still relaunches",
                script: vec![
                    held_then_fails(classed(FAULT)).appending(
                        SpawnResult::liveness_fault(ID, "silent", "stale")
                            .to_event()
                            .unwrap(),
                    ),
                    done(),
                ],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a result of an earlier run ends nothing of the current slice",
                seeded: vec![ended(), run_started("r2", &["c"])],
                script: vec![held_then_fails(classed(FAULT)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                paused_at: vec![1],
                ..Row::default()
            },
        ]);
    }

    /// THE BOUND: two relaunches of a spawn id with no non-error outcome between, whatever the
    /// errors' classes, counted per id; the next error and each later one pass, held or not,
    /// until a non-error outcome of that id clears the count.
    #[test]
    fn a_spawn_id_relaunches_twice_and_the_next_error_passes() {
        check(vec![
            Row {
                name: "the second relaunch is allowed and its success returns",
                script: vec![
                    held_then_fails(classed(FAULT)),
                    held_then_fails(classed(FAULT)),
                    done(),
                ],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID, ID],
                paused_at: vec![1, 2],
                ..Row::default()
            },
            Row {
                name: "the third error passes while held",
                script: vec![
                    held_then_fails(classed(FAULT)),
                    held_then_fails(classed(FAULT)),
                    held_then_fails(classed(FAULT)),
                ],
                calls: one_call(Err(spent(classed(FAULT)))),
                launched: vec![ID, ID, ID],
                paused_at: vec![1, 2],
                ..Row::default()
            },
            Row {
                name: "the third error passes unheld",
                script: vec![
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                ],
                calls: one_call(Err(spent(classed(WAIT)))),
                launched: vec![ID, ID, ID],
                ..Row::default()
            },
            Row {
                name: "the classes of the errors between do not matter",
                script: vec![
                    fails(classed(WAIT)),
                    held_then_fails(unclassed()),
                    fails(classed(HOLD)),
                ],
                calls: one_call(Err(spent(classed(HOLD)))),
                launched: vec![ID, ID, ID],
                paused_at: vec![2],
                ..Row::default()
            },
            Row {
                name: "a later error of a spent id passes while held, after the wait before it",
                script: vec![
                    held_then_fails(classed(FAULT)),
                    held_then_fails(classed(FAULT)),
                    held_then_fails(classed(FAULT)),
                    held_then_fails(unclassed()),
                ],
                calls: vec![
                    (ID, Err(spent(classed(FAULT)))),
                    (ID, Err(spent(unclassed()))),
                ],
                launched: vec![ID, ID, ID, ID],
                paused_at: vec![1, 2, 3],
                ..Row::default()
            },
            Row {
                name: "a non-error outcome of a spent id clears its count",
                script: vec![
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    done(),
                    fails(classed(WAIT)),
                    done(),
                ],
                calls: vec![
                    (ID, Err(spent(classed(WAIT)))),
                    (ID, Ok(OUTPUT)),
                    (ID, Ok(OUTPUT)),
                ],
                launched: vec![ID, ID, ID, ID, ID, ID],
                ..Row::default()
            },
            Row {
                name: "a non-error outcome clears a count short of the bound",
                script: vec![
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    done(),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    done(),
                ],
                calls: vec![(ID, Ok(OUTPUT)), (ID, Ok(OUTPUT))],
                launched: vec![ID, ID, ID, ID, ID, ID],
                ..Row::default()
            },
            Row {
                name: "each id counts alone",
                script: vec![
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    done(),
                ],
                calls: vec![(ID, Err(spent(classed(WAIT)))), (SIBLING, Ok(OUTPUT))],
                launched: vec![ID, ID, ID, SIBLING, SIBLING],
                ..Row::default()
            },
            Row {
                name: "a pass-through spends nothing and clears nothing",
                script: vec![
                    fails(unclassed()),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(parked_spawn(ID)),
                    fails(classed(WAIT)),
                ],
                calls: vec![
                    (ID, Err(unclassed())),
                    (ID, Err(parked_spawn(ID))),
                    (ID, Err(spent(classed(WAIT)))),
                ],
                launched: vec![ID, ID, ID, ID, ID],
                ..Row::default()
            },
        ]);
    }

    /// A FAILED READ: a run not proved unheld launches nothing and answers the read's error marked a
    /// store fault, never a hang; a read
    /// failing while the decorator decides on a spawn's error, or in the wait after it relaunched
    /// that spawn, hands that error back, not its own.
    #[test]
    fn a_failed_read_launches_nothing_and_never_masks_the_spawn_error() {
        check(vec![
            Row {
                name: "a store failing before the launch",
                reads_fail: true,
                calls: one_call(Err(faulted(READ_FAILED))),
                ..Row::default()
            },
            Row {
                name: "a store failing during the wait",
                seeded: vec![third_fault_hold()],
                at_pause: AtPause::BreakReads,
                calls: one_call(Err(faulted(READ_FAILED))),
                paused_at: vec![0],
                ..Row::default()
            },
            Row {
                name:
                    "a store failing during the wait after a relaunch hands back the spawn's error",
                script: vec![held_then_fails(classed(FAULT))],
                at_pause: AtPause::BreakReads,
                calls: one_call(Err(classed(FAULT))),
                launched: vec![ID],
                paused_at: vec![1],
                ..Row::default()
            },
            Row {
                name: "a hold the fold refuses before the launch",
                seeded: vec![ev(TYPE_RUN_HELD, MALFORMED_HOLD)],
                calls: one_call(Err(faulted(MALFORMED_HOLD_SAID))),
                ..Row::default()
            },
            Row {
                name: "a store failing after the spawn's error",
                script: vec![fails(classed(WAIT)).breaking_reads()],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a result the read refuses after the spawn's error",
                script: vec![fails(classed(WAIT)).appending(ev(TYPE_SPAWN_RESULT, "["))],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a hold the fold refuses after the spawn's error",
                script: vec![fails(classed(WAIT)).appending(ev(TYPE_RUN_HELD, MALFORMED_HOLD))],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }

    /// THE ERROR WRITE (spec 105, RESUME BY SESSION): on `rigger run`, an error the decorator
    /// hands the conductor is recorded as the result of a spawn its run parked and has not ended,
    /// the bound's pass-through included and a liveness fault no bar, so a restart answers the
    /// spawn from the log. A marked error, a store fault, a relaunched one, a spawn this run never
    /// parked, one its run has ended and a run the decorator
    /// cannot read each record nothing, and the error returns unchanged.
    #[test]
    fn an_error_passing_on_rigger_run_is_recorded_for_a_parked_spawn_its_run_has_not_ended() {
        check(vec![
            Row {
                name: "an unclassed error of a parked spawn is recorded",
                seeded: vec![requested()],
                script: vec![fails(unclassed())],
                calls: one_call(Err(unclassed())),
                launched: vec![ID],
                results: vec![ended_on(unclassed())],
                ..Row::default()
            },
            Row {
                name: "the bound's pass-through records the error that passed, none relaunched",
                seeded: vec![requested()],
                script: vec![
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                    fails(classed(WAIT)),
                ],
                calls: one_call(Err(spent(classed(WAIT)))),
                launched: vec![ID, ID, ID],
                results: vec![ended_on(spent(classed(WAIT)))],
                ..Row::default()
            },
            Row {
                name: "an error over a liveness fault is recorded",
                seeded: vec![requested()],
                script: vec![fails(unclassed()).appending(
                    SpawnResult::liveness_fault(ID, "silent", "stale")
                        .to_event()
                        .unwrap(),
                )],
                calls: one_call(Err(unclassed())),
                launched: vec![ID],
                results: vec![ended_on(unclassed())],
                ..Row::default()
            },
            Row {
                name: "a relaunched error records nothing",
                seeded: vec![requested()],
                script: vec![fails(classed(WAIT)), done()],
                calls: one_call(Ok(OUTPUT)),
                launched: vec![ID, ID],
                ..Row::default()
            },
            Row {
                name: "a park records nothing",
                seeded: vec![requested()],
                script: vec![fails(parked_spawn(ID))],
                calls: one_call(Err(parked_spawn(ID))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "an emit refusal records nothing",
                seeded: vec![requested()],
                script: vec![fails(refused())],
                calls: one_call(Err(refused())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a store fault of a parked spawn records nothing",
                seeded: vec![requested()],
                script: vec![fails(faulted(READ_FAILED))],
                calls: one_call(Err(faulted(READ_FAILED))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a spawn its run never parked records nothing",
                script: vec![fails(unclassed())],
                calls: one_call(Err(unclassed())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a request of an earlier run records nothing",
                seeded: vec![requested(), run_started("r2", &["c"])],
                script: vec![fails(unclassed())],
                calls: one_call(Err(unclassed())),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a spawn its run has ended records nothing more",
                seeded: vec![requested()],
                script: vec![fails(classed(WAIT)).appending(ended())],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
            Row {
                name: "a run read failing after the error records nothing",
                seeded: vec![requested()],
                script: vec![fails(classed(WAIT)).breaking_reads()],
                calls: one_call(Err(classed(WAIT))),
                launched: vec![ID],
                ..Row::default()
            },
        ]);
    }
}
