//! The Mission Control console's small, dependency-free WebAssembly calling surface (spec
//! 93, criterion 2: "THE MODULE AND ITS ABI"). This crate is the ONE member of the workspace
//! (besides the root `rigger` package itself) - see the root `Cargo.toml`'s own "THE MEMBER
//! CRATE" doc comment for why a bare `cargo build`/`test` at the repository root never
//! recurses into it. It depends on `rigger` with `default-features = false, features =
//! ["core"]` (THE PURE SUBSET, spec 93 criterion 1), so everything this crate calls is
//! already proven `wasm32-unknown-unknown`-clean by that criterion's own audit.
//!
//! [`dispatch`] is the WHOLE op-dispatch contract: a JSON op name plus a JSON input, in;
//! a JSON reply, out; never a panic (an unknown op, malformed input, or an unsatisfiable
//! query all answer with the documented `{"error": ...}` reply instead). It is plain,
//! pointer-free Rust, so it is the primary thing this crate's own tests exercise directly -
//! no `unsafe`, no allocator, no WebAssembly runtime needed to prove the CONTRACT.
//!
//! [`console_alloc`], [`console_free`], and [`console_call`] are the three (and only three -
//! THE MODULE AND ITS ABI's own words) `#[no_mangle] extern "C"` exports THE BUILD (spec 93
//! criterion 3) embeds into the running dash. They are a thin pointer-marshaling shell around
//! [`dispatch`]: real heap pointers in and out (so a page's `console_alloc` call hands back a
//! genuine `wasm32` linear-memory address a page can slice with nothing more than
//! `instance.exports.memory`), and `console_call`'s own `u64` return packs that reply
//! pointer's low 32 bits alongside the reply length - see [`pack`]'s own doc for why only the
//! LENGTH half of that packing is treated as meaningful on a native host.

use std::borrow::Cow;
use std::cell::RefCell;
use std::path::Path;

use rigger_console::console;
use rigger_console::console::figures::{figures, META_DECISION};
use rigger_console::console::next::next;
use rigger_console::console::plan::plan;
use rigger_console::console::theater::{theater, DeclaredStage, META_STAGES};
use rigger_domain::contextgraph::query::{graph_load, graph_query};
use rigger_domain::contextgraph::{Graph, META_ACTOR};
use rigger_domain::eventstore::{Event, META_REPLAY_KEY};
use rigger_domain::ledger::META_CONTRADICTION;
use rigger_domain::progress::{SpawnLaunched, TYPE_SPAWN_LAUNCHED};
use rigger_domain::questions::META_TO_THE_OWNER;
use rigger_domain::run::stamp::{META_CLONE, META_HOST};
use rigger_domain::run::{current_run_id, current_run_start, META_BASE, META_RUN_ID};
use rigger_domain::spawn::META_SPAWN;

/// One page's whole console session: the accumulated event log (owned so `fold_push` can
/// append without a caller resending history every call), the configured remediation bound
/// AS THE CALLER GAVE IT (the bound a failure carrying no stamped bound reads; `0` means
/// "never set" - the exact sentinel `console::fold` ->
/// `blocker::from_state` -> `blocker::effective_max_retries` already resolves to
/// `safety::MAX_RETRIES` internally), the last computed fold (what `view`/`statusline` answer
/// from), and an optional loaded graph (`graph_query`'s subject). `thread_local` per THE
/// MEMBER CRATE's own design note - "a page's module is single-threaded" - so this needs no
/// lock and no `Send`/`Sync` bound.
///
/// This crate resolves nothing itself: `blocker::effective_max_retries` maps `0` to
/// `safety::MAX_RETRIES`, the one home of that fallback, so `max_retries` here is threaded
/// straight through verbatim, never shadowed by a second, independently-maintained copy of that
/// constant.
///
/// No ambient "current position" field lives here (spec 94 c4's own REQUIRED FIX,
/// adj-u94c4-r4-verdict-reject-push-while-scrubbed-desync): an earlier round kept one
/// (`cursor: Option<u64>`) so `palette_commands` could answer state-of-the-cursor-
/// consistent with a prior `fold_at` scrub, but `fold_push`/`fold_reset` legitimately
/// reset it to live on every call (a live push always extends the log to the head), so a
/// caller reading it after any intervening push silently got the live answer instead of
/// the scrub it still visibly displayed - a caller bug that ambient state built in by
/// construction. Every op that must answer at a caller-chosen position (`fold_at`,
/// `palette_commands`) now takes that position as an explicit argument instead, so the
/// reply depends only on what the caller asked for, never on call order relative to a
/// push.
struct ConsoleSession {
    events: Vec<Event>,
    /// The records of questions of other runs the last `fold_reset` was given (spec 202), those made
    /// since the run began included: every fold reads them with `events` ([`ConsoleSession::fold`]), and
    /// nothing else does. One the stream carries afterwards joins `events`, so `scrub_track` ticks for
    /// it too.
    asked_before: Vec<Event>,
    /// The launch records of the current run in the order of their own store, whose positions are apart
    /// from those of `events` (spec 324). What is next, the figures and the Plan alone read them
    /// ([`ConsoleSession::launches_at`]).
    launches: Vec<Event>,
    /// Why the session does not hold the run it was last given: none was yet, or the last
    /// `fold_reset` failed. A view that would say there is no run says this instead.
    unloaded: Option<String>,
    max_retries: u32,
    current: console::ConsoleState,
    graph: Option<Graph>,
    /// The last `map_build`-computed map engine model (spec 84 criterion 1: districts, rank,
    /// world-space layout) - `map_frame` renders a screen-space [`console::map::DrawList`] from
    /// this at whatever zoom it is called with, exactly like `graph`/`graph_query` above.
    map: Option<console::map::MapModel>,
    /// The viewport `(w, h)` the last `map_build` call fixed - the ABI doc's own grouping,
    /// `map_build(w,h)` then `map_frame(cam,sel)`: the viewport is set once at build time, not
    /// resent on every frame (a resize calls `map_build` again). `(0.0, 0.0)` before any
    /// `map_build` call, which `map_frame` never reaches anyway (it errors first - no map).
    map_viewport: (f64, f64),
}

impl ConsoleSession {
    fn new() -> Self {
        ConsoleSession {
            events: Vec::new(),
            asked_before: Vec::new(),
            launches: Vec::new(),
            unloaded: Some("the run is not loaded yet".to_string()),
            max_retries: 0,
            current: fold_beside(&[], &[], 0).unwrap_or_default(),
            graph: None,
            map: None,
            map_viewport: (0.0, 0.0),
        }
    }

    /// [`fold_beside`] the session's `asked_before` of `events`, those of the session up to the position
    /// `until`, at its `max_retries`.
    fn fold(
        &self,
        events: &[Event],
        until: Option<u64>,
    ) -> Result<console::ConsoleState, serde_json::Error> {
        let asked_before = events_up_to(&self.asked_before, until);
        fold_beside(&asked_before, events, self.max_retries)
    }

    /// The launch records that count at the position by which `events` are the session's. At the newest
    /// record of the run every one held does, since a relaunch makes no record of the run; at an earlier
    /// one those recorded no later than the run's last record by then, in the whole seconds the page is
    /// sent. A record of a question the stream carried from another run is none of this one's.
    fn launches_at(&self, events: &[Event]) -> Vec<Event> {
        let run = current_run_id(&self.events);
        let is_the_runs = |event: &&Event| {
            let of = event.meta.get(META_RUN_ID);
            of.is_none() || of == run.as_ref()
        };
        let last_of = |events: &[Event]| {
            let of_the_run = events.iter().filter(is_the_runs);
            let last = of_the_run.max_by_key(|event| event.position);
            last.map(|event| (event.position, event.recorded_at))
        };
        let (newest, last) = (last_of(&self.events), last_of(events));
        let counts = |launch: &&Event| {
            last == newest || last.is_some_and(|(_, at)| launch.recorded_at <= at)
        };
        self.launches.iter().filter(counts).cloned().collect()
    }
}

/// `console::fold` of `events` read beside `asked_before` ([`read_beside`]), with no project's folder:
/// the page is sent each spec's path by its place in it.
fn fold_beside(
    asked_before: &[Event],
    events: &[Event],
    max_retries: u32,
) -> Result<console::ConsoleState, serde_json::Error> {
    console::fold(
        &read_beside(asked_before, events),
        max_retries,
        Path::new(""),
    )
}

/// `events` and `asked_before`, the records of questions of other runs, each once and in its place
/// on the log, so a piece a claim of the run holds for a question asked before it reads as waiting
/// (spec 202), and an answer another run recorded since counts from there on (spec 215).
fn read_beside<'a>(asked_before: &[Event], events: &'a [Event]) -> Cow<'a, [Event]> {
    if asked_before.is_empty() {
        return Cow::Borrowed(events);
    }
    // Stable, so records a caller gave no position keep the order they came in.
    let mut read = [asked_before, events].concat();
    read.sort_by_key(|event| event.position);
    read.dedup_by(|event, last| event.position == last.position && event.position != 0);
    Cow::Owned(read)
}

thread_local! {
    static CONSOLE: RefCell<ConsoleSession> = RefCell::new(ConsoleSession::new());
}

/// The wire shape for one event a page sends into `fold_reset`/`fold_push`: `type_`, `data`
/// and `position`, which `console::fold` (`ledger::project` / `blocker::from_state`) reads,
/// `recorded_at` for `console::scrub_track`'s ticks, `spawn`, the spawn a record was stamped by,
/// which `questions::waiting` reads to tell which piece a claim holds (spec 202), `run`, `clone`
/// and `host`, whose the record is, which tell another run's claim from this run's (spec 215),
/// `replay_key`, by which `ledger::project` knows the verdict of an end-of-run gate (spec 312) and
/// `accounts::is_done_unmerged` the attempt a piece ended unmerged at (spec 323), and which every other
/// gate verdict is sent with too (spec 326), `stages`, the dash's mark of the stages a pin of the run's
/// definition put in force (spec 326), and
/// `actor`, the agent named on it, which `questions::one_line` says asked (spec 231), and
/// `to_the_owner`, by which it says whose a question is (spec 241), `base`, the one a run's start
/// recorded, and `decision`, the dash's mark of a decision of its run, both of which `figures` answers (spec
/// 325), `contradiction`, what a later review took a landing back for, by which `plan` counts that failure
/// among its piece's rejects (spec 326), and `nanos`, a decision's past its `recorded_at`, by which it says since when - never
/// the other store-stamped fields (`id`/`stream`/the rest of `meta`/`valid_from`/`revision`) a
/// `core`-lane caller has no business minting.
/// `ledger::project` also reads `valid_from` and `revision` for a hold, which are unset
/// here, so a page-built hold's `since` and `revision` say nothing, and no page surface reads them.
#[derive(serde::Deserialize)]
struct WireEvent {
    #[serde(rename = "type")]
    type_: String,
    // `RawValue` captures `data`'s raw JSON text span WITHOUT building a `serde_json::Value`
    // tree (BUDGETS, spec 93 criterion 2: 10,000 events under 16ms) - `into_event` below then
    // hands its bytes straight to `Event::new` with zero re-serialization. A `Value` here
    // would cost a full parse AND, to get back to the `Vec<u8>` `Event::data` needs, a full
    // re-serialize on top - doubled work this op's own budget cannot afford.
    #[serde(default)]
    data: Option<Box<serde_json::value::RawValue>>,
    #[serde(default)]
    position: u64,
    // ADDITIVE to `d-u94c2-wire-event-shape` (d-u94c3-wire-event-recorded-at): the wall
    // clock second this event was originally recorded, needed by `console::scrub_track`'s
    // hour ticks: a new `Event` has no time of its own. Optional and defaulted so a caller that omits it - every snapshot
    // recorded before this criterion, and every existing test above - still folds
    // correctly; `scrub_track` degrades to no ticks rather than erroring on its absence.
    #[serde(default)]
    recorded_at: Option<u64>,
    // The nanoseconds past that second, which a decision is sent with: the owner's "I don't know" gives a
    // question back by when he typed it, which may be in the second the question was handed to him.
    #[serde(default)]
    nanos: Option<u32>,
    // The record's `META_SPAWN` stamp, absent on an unstamped one: a claim's piece is the piece
    // of the spawn that made it.
    #[serde(default)]
    spawn: Option<String>,
    // Whose the record is, each absent on a record that does not say.
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    clone: Option<String>,
    #[serde(default)]
    host: Option<String>,
    // The key a gate's verdict, or the attempt a piece ended unmerged at, is known by, absent on
    // every other record.
    #[serde(default)]
    replay_key: Option<String>,
    // The record's `META_ACTOR` stamp, which names its writer before the role of its spawn does.
    #[serde(default)]
    actor: Option<String>,
    // The record's `META_TO_THE_OWNER` mark, on a question raised at a terminal alone.
    #[serde(default)]
    to_the_owner: Option<String>,
    // The record's `META_BASE` stamp, on a run's start alone, absent where that recorded none.
    #[serde(default)]
    base: Option<String>,
    // The record's `META_CONTRADICTION` stamp, on the failure that took a landing back.
    #[serde(default)]
    contradiction: Option<String>,
    // The id of a decision, on the records the dash marks as one ([`META_DECISION`]).
    #[serde(default)]
    decision: Option<String>,
    // The stages in force from a pin of the run's definition, as text, on those records alone
    // ([`META_STAGES`]).
    #[serde(default)]
    stages: Option<String>,
}

impl WireEvent {
    fn into_event(self) -> Event {
        let bytes = self
            .data
            .map(|d| d.get().as_bytes().to_vec())
            .unwrap_or_else(|| b"null".to_vec());
        let mut e = Event::new(self.type_, bytes);
        e.position = self.position;
        if let Some(secs) = self.recorded_at {
            let nanos = self.nanos.unwrap_or_default();
            e.recorded_at =
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::new(secs, nanos);
        }
        for (key, said) in [
            (META_SPAWN, self.spawn),
            (META_RUN_ID, self.run),
            (META_CLONE, self.clone),
            (META_HOST, self.host),
            (META_REPLAY_KEY, self.replay_key),
            (META_ACTOR, self.actor),
            (META_TO_THE_OWNER, self.to_the_owner),
            (META_BASE, self.base),
            (META_CONTRADICTION, self.contradiction),
            (META_DECISION, self.decision),
            (META_STAGES, self.stages),
        ] {
            if let Some(said) = said {
                e = e.with_meta(key, said);
            }
        }
        e
    }
}

/// What the page is sent of a launch record (spec 324): whose launch it is, which, whether the record
/// closes it, and where it stands on the progress store and when it was made.
#[derive(serde::Deserialize)]
struct WireLaunch {
    spawn: String,
    launch: u32,
    closes: bool,
    position: u64,
    recorded_at: u64,
}

impl WireLaunch {
    fn into_event(self) -> Result<Event, serde_json::Error> {
        let record = match self.closes {
            // How the launch ended is not sent.
            true => SpawnLaunched::closed(self.spawn, self.launch, "", "", ""),
            false => SpawnLaunched {
                spawn: self.spawn,
                launch: self.launch,
                ..SpawnLaunched::default()
            },
        };
        let mut event = Event::new(TYPE_SPAWN_LAUNCHED, serde_json::to_vec(&record)?);
        event.position = self.position;
        event.recorded_at =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(self.recorded_at);
        Ok(event)
    }
}

fn error_reply(msg: impl Into<String>) -> Vec<u8> {
    let v = serde_json::json!({ "error": msg.into() });
    serde_json::to_vec(&v).unwrap_or_else(|_| b"{\"error\":\"console-core: internal\"}".to_vec())
}

fn ok_json(v: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&v)
        .unwrap_or_else(|_| error_reply("console-core: reply serialization failed"))
}

/// Five of the facts `console::fold` computes (its units, blockers, dock, statusline and the run
/// they are of, null with none), as the wire shape every `fold_*` op answers with.
/// ONE render authority (this function), so `fold_reset`/`fold_push`/`fold_at` never drift
/// from one another's reply shape.
fn fold_state_reply(state: &console::ConsoleState) -> serde_json::Value {
    serde_json::json!({
        "units": state.units,
        "blockers": state.blockers,
        "dock": state.dock.entries(),
        "statusline": state.statusline,
        "run": state.run,
    })
}

#[derive(serde::Deserialize)]
struct FoldResetInput {
    events: Vec<WireEvent>,
    // The snapshot's records of questions of other runs (spec 202); absent from a page that
    // sends none, which then folds `events` alone.
    #[serde(default)]
    asked_before: Vec<WireEvent>,
    // The run's launch records (spec 324), absent likewise.
    #[serde(default)]
    launches: Vec<WireLaunch>,
    #[serde(default)]
    max_retries: Option<u32>,
}

fn op_fold_reset(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    let loaded = load(session, input).map_err(|why| format!("fold_reset: {why}"));
    session.unloaded = loaded.err();
    match &session.unloaded {
        None => ok_json(fold_state_reply(&session.current)),
        Some(why) => error_reply(why),
    }
}

/// Take the run `input` gives in the place of the one `session` holds, which a failure leaves.
fn load(session: &mut ConsoleSession, input: &[u8]) -> Result<(), String> {
    let parsed: FoldResetInput =
        serde_json::from_slice(input).map_err(|e| format!("malformed input: {e}"))?;
    let events: Vec<Event> = parsed
        .events
        .into_iter()
        .map(WireEvent::into_event)
        .collect();
    let asked_before: Vec<Event> = (parsed.asked_before.into_iter())
        .map(WireEvent::into_event)
        .collect();
    let launches = (parsed.launches.into_iter()).map(WireLaunch::into_event);
    let launches: Vec<Event> = launches
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())?;
    let max_retries = parsed.max_retries.unwrap_or(session.max_retries);
    session.current =
        fold_beside(&asked_before, &events, max_retries).map_err(|e| e.to_string())?;
    session.events = events;
    session.asked_before = asked_before;
    session.launches = launches;
    session.max_retries = max_retries;
    Ok(())
}

fn op_fold_push(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    let ev: WireEvent = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("fold_push: malformed input: {e}")),
    };
    // Idempotent by position (adj-u94c3-verdict-reject-stream-reconnect-duplicate-events):
    // this is the ONE place a page's live event log is mutated, so it is the one place a
    // duplicate delivery must be caught, regardless of which transport path let it through
    // (a browser's native `EventSource` reconnect replaying part of a range it already
    // delivered, a page that calls `fold_push` twice for the same frame, or any future
    // caller). A caller-visible position it has already applied answers the CURRENT fold
    // unchanged - never a second copy appended and never a second `console::fold` re-run -
    // so `session.events` cannot grow unboundedly from a repeated frame and `scrub_track`
    // never renders two marks for one real event.
    if session.events.iter().any(|e| e.position == ev.position) {
        return ok_json(fold_state_reply(&session.current));
    }
    let mut events = session.events.clone();
    events.push(ev.into_event());
    match session.fold(&events, None) {
        Ok(state) => {
            // An agent's id is the same in every run, so another run's launches would count in this one.
            if current_run_id(&events) != current_run_id(&session.events) {
                session.launches.clear();
            }
            session.events = events;
            session.current = state;
            ok_json(fold_state_reply(&session.current))
        }
        Err(e) => error_reply(format!("fold_push: {e}")),
    }
}

/// `launch_push` (spec 324): hold the launch record `input` beside those of the current run, and answer
/// whether it `is_new`. One held already, as a stream opened again sends them from its start, is not held
/// twice: an opening sent again after its close would read as open. No fold reads a launch, so none is made.
fn op_launch_push(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    let parsed = serde_json::from_slice::<WireLaunch>(input).and_then(WireLaunch::into_event);
    let launch = match parsed {
        Ok(launch) => launch,
        Err(e) => return error_reply(format!("launch_push: malformed input: {e}")),
    };
    let is_new = (session.launches.iter()).all(|held| held.position != launch.position);
    if is_new {
        session.launches.push(launch);
    }
    ok_json(serde_json::json!({ "is_new": is_new }))
}

#[derive(serde::Deserialize)]
struct FoldAtInput {
    position: u64,
}

/// Every event in `events` at or before `position`, all of them for none - the ONE truncation
/// [`op_fold_at`] and [`op_palette_commands`] both apply, to the feed and to what other runs recorded
/// of questions ([`ConsoleSession::fold`]), so a scrub position means the identical prefix wherever it
/// is read from.
fn events_up_to(events: &[Event], position: Option<u64>) -> Vec<Event> {
    events
        .iter()
        .filter(|e| position.is_none_or(|position| e.position <= position))
        .cloned()
        .collect()
}

fn op_fold_at(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    let p: FoldAtInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("fold_at: malformed input: {e}")),
    };
    let slice = events_up_to(&session.events, Some(p.position));
    match session.fold(&slice, Some(p.position)) {
        Ok(state) => {
            session.current = state.clone();
            ok_json(fold_state_reply(&state))
        }
        Err(e) => error_reply(format!("fold_at: {e}")),
    }
}

#[derive(serde::Deserialize)]
struct ViewInput {
    name: String,
}

/// `scrub_track()` (spec 94 c3, THE POSITION MODEL): the session's accumulated event log's
/// marks and hour ticks, straight from `console::scrub_track` - not a second, independently
/// derived copy. Takes no input (like `map_legend`) and never errors: an empty/fresh session
/// answers the empty track, since no event log is a legitimate state, not a caller mistake.
fn op_scrub_track(session: &ConsoleSession) -> Vec<u8> {
    let track = console::scrub_track(&session.events);
    ok_json(serde_json::json!({ "marks": track.marks, "ticks": track.ticks }))
}

/// `palette_commands`'s wire input: an explicit position, mirroring [`FoldAtInput`] - never
/// the session's own ambient state. `None` (the field omitted, `null`, or malformed/absent
/// input entirely - see below) means the live head, exactly like a fresh session with no
/// scrub applied.
#[derive(serde::Deserialize, Default)]
struct PaletteCommandsInput {
    #[serde(default)]
    position: Option<u64>,
}

/// `palette_commands` (spec 94 c4, THE PALETTE): takes the SAME explicit position `fold_at`
/// does (REQUIRED FIX, adj-u94c4-r4-verdict-reject-push-while-scrubbed-desync) rather than
/// reading an ambient session cursor - a page's `fold_push`/`fold_reset` between the page's
/// last `fold_at` scrub and this call legitimately (and silently) resets any such ambient
/// state back to live, so an op that trusted it could answer from the live head while the
/// page still visibly displayed a scrub position. An explicit argument makes the reply
/// depend only on what the caller asks for, never on call order relative to a push.
///
/// The agents come from the session's events truncated to that ONE position by
/// [`events_up_to`] - the SAME truncation [`op_fold_at`] applies -, never from whatever the
/// session last folded. [`console::palette_commands`] itself is the one command-list authority
/// (not a second, independently-derived copy).
///
/// Never errors, matching `scrub_track`: malformed/unparseable input degrades to the live
/// head (the same "no explicit position" default `{}` already uses, so passing garbage is
/// never worse than passing nothing).
fn op_palette_commands(session: &ConsoleSession, input: &[u8]) -> Vec<u8> {
    let position = serde_json::from_slice::<PaletteCommandsInput>(input)
        .unwrap_or_default()
        .position;
    let events = events_up_to(&session.events, position);
    let commands = console::palette_commands(&events);
    ok_json(serde_json::json!({ "commands": commands }))
}

/// `view` answers a NAMED facet of the last computed fold (`fold_reset`/`fold_push`/
/// `fold_at`'s own `current`), a generic, extensible accessor so a later spec adds a view NAME
/// without ever changing this op's own shape: `units`, `blockers`, `dock` and `statusline`, which
/// `console::fold` computes. `theater`, `next`, `figures` and `plan` are no facets of that fold: each is read
/// at the position its input names ([`op_of_the_run`]). Every other name (`brief`/`health`) is a
/// documented `{"error": ...}` reply, never a stall or a stub return shaped like real data.
fn op_view(session: &ConsoleSession, input: &[u8]) -> Vec<u8> {
    let v: ViewInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("view: malformed input: {e}")),
    };
    match v.name.as_str() {
        "units" => ok_json(serde_json::json!({ "units": session.current.units })),
        "blockers" => ok_json(serde_json::json!({ "blockers": session.current.blockers })),
        "dock" => ok_json(serde_json::json!({ "dock": session.current.dock.entries() })),
        "statusline" => ok_json(serde_json::json!({ "statusline": session.current.statusline })),
        "theater" => op_of_the_run(session, input, |read, _, max_retries, stages| {
            theater(read, max_retries, stages)
        }),
        "next" => op_of_the_run(session, input, next),
        "figures" => op_of_the_run(session, input, |read, launches, max_retries, _| {
            figures(read, launches, max_retries)
        }),
        "plan" => op_of_the_run(session, input, plan),
        other => error_reply(format!("view: {other:?} is not yet available")),
    }
}

/// The input of a view of the run beside its name: the position it is read at, explicit as
/// [`PaletteCommandsInput`]'s is but never left out, and the stages the project declares, none
/// where they could not be read.
#[derive(serde::Deserialize)]
struct OfTheRunInput {
    position: u64,
    stages: Vec<DeclaredStage>,
}

/// What stands of the run at the position asked of.
#[derive(serde::Serialize)]
#[serde(tag = "run", rename_all = "kebab-case")]
enum OfTheRunReply<T> {
    /// The log holds no run.
    None,
    /// The log holds a run, which had not started by then, whatever run came before it.
    NotStarted,
    Started(T),
}

/// What answers a view of the run: its records, its launch records that count there
/// ([`ConsoleSession::launches_at`]), the configured remediation bound and the stages.
type OfTheRun<T> = fn(&[Event], &[Event], u32, Vec<DeclaredStage>) -> Result<T, serde_json::Error>;

/// `view("theater")` (spec 302), `view("next")` (spec 323), `view("plan")` (spec 326) and `view("figures")`
/// (spec 325), which no stage changes: what `read` answers of the run at the position asked of, handed the
/// stages asked with, in which it reads a run that has none on record, or an error saying why the session
/// holds none to read.
fn op_of_the_run<T: serde::Serialize>(
    session: &ConsoleSession,
    input: &[u8],
    read: OfTheRun<T>,
) -> Vec<u8> {
    let asked: OfTheRunInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("view: malformed input: {e}")),
    };
    if let Some(why) = &session.unloaded {
        return error_reply(why);
    }
    let reply = match current_run_start(&session.events) {
        None => OfTheRunReply::None,
        Some(start) if asked.position < start.position => OfTheRunReply::NotStarted,
        Some(_) => {
            let events = events_up_to(&session.events, Some(asked.position));
            let asked_before = events_up_to(&session.asked_before, Some(asked.position));
            let records = read_beside(&asked_before, &events);
            let launches = session.launches_at(&events);
            match read(&records, &launches, session.max_retries, asked.stages) {
                Ok(answer) => OfTheRunReply::Started(answer),
                Err(e) => return error_reply(format!("view: {e}")),
            }
        }
    };
    serde_json::to_value(reply).map_or_else(|e| error_reply(format!("view: {e}")), ok_json)
}

#[derive(serde::Deserialize)]
struct GraphQueryInput {
    kind: String,
    #[serde(default)]
    params: serde_json::Value,
}

fn op_graph_load(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    match graph_load(input) {
        Ok(g) => {
            let nodes = g.nodes.len();
            let edges = g.edges.len();
            session.graph = Some(g);
            // A reload invalidates any map `map_build` computed from the PRIOR graph (adv-u84c1-
            // map-stale-after-graph-reload): the page re-fetches the graph payload per index stamp
            // while the session persists (docs/architecture-addendum-mission-control.md's own "THE
            // GRAPH PAYLOAD" note - this is the documented normal flow, not an edge case), so
            // `map_frame` must never silently keep answering the pre-reload model. Clearing both
            // here forces the same "call map_build first" error `map_frame` already gives a session
            // that never built one - never a second staleness check duplicated at the read site.
            session.map = None;
            session.map_viewport = (0.0, 0.0);
            ok_json(serde_json::json!({ "ok": true, "nodes": nodes, "edges": edges }))
        }
        Err(e) => error_reply(format!("graph_load: {e}")),
    }
}

/// The eight `map_*` kinds spec 84 criterion 2 adds to `graph_query` (the Explore rail's own
/// four candidate lists, search, and the three camera RESETS - `fit_whole_map`/`fit_district`/
/// `fit_entity`, the last added round 2 to close the rail/search fly-to-entity gap): routed here
/// rather than to the library's own `contextgraph::query::graph_query` (which knows nothing of a
/// built map, only a `Graph`), because `graph_query` is this crate's ONE extensible multi-kind
/// query op - THE MODULE AND ITS ABI's own twelve-op budget has no room for eight more named
/// ops, and `graph_query` already exists precisely to carry a `kind` + arbitrary `params`
/// payload. Every kind here needs `session.map` (`map_build` fills it); `map_argued_about`
/// additionally reads `session.graph` directly, always `Some` whenever `session.map` is
/// (`map_build` itself requires a loaded graph, and a reload clears both together - see
/// `op_graph_load`'s own doc).
const MAP_QUERY_KINDS: &[&str] = &[
    "map_landmarks",
    "map_bridges",
    "map_argued_about",
    "map_changing",
    "map_search",
    "map_fit_whole",
    "map_fit_district",
    "map_fit_entity",
];

/// A rail chip's own reasonable working set when a caller omits `limit` entirely - unlike
/// [`MapBuildInput`]/[`MapFrameInput`]'s numeric fields (where a `0.0` degenerate viewport/zoom
/// is a harmless no-op a real caller never actually sends), an OMITTED `limit` is a plausible
/// real mistake and a silent `0` would make every rail chip look permanently empty - a caller
/// that truly wants zero candidates can still ask for `"limit":0` explicitly.
fn default_rail_limit() -> usize {
    8
}

/// Shared `limit` shape for `map_landmarks`/`map_bridges`/`map_argued_about` (Design, EXPLORE
/// RAIL).
#[derive(serde::Deserialize)]
struct RailLimitParams {
    #[serde(default = "default_rail_limit")]
    limit: usize,
}

impl Default for RailLimitParams {
    fn default() -> Self {
        RailLimitParams {
            limit: default_rail_limit(),
        }
    }
}

/// `map_changing`'s own extra field: the entity ids the CALLER already knows the live run is
/// touching right now (Design, EXPLORE RAIL: "Changing right now (the live run's blast radius)"),
/// since this crate has no run-lifecycle state of its own to derive it from (see
/// [`console::map::changing_right_now`]'s own doc for why that fn takes the same set as a plain
/// parameter rather than reaching into a run's event log itself). An omitted `touched` is the
/// documented EMPTY-STATE (no run live), not a parsing error.
#[derive(serde::Deserialize)]
struct ChangingParams {
    #[serde(default = "default_rail_limit")]
    limit: usize,
    #[serde(default)]
    touched: Vec<String>,
}

impl Default for ChangingParams {
    fn default() -> Self {
        ChangingParams {
            limit: default_rail_limit(),
            touched: Vec::new(),
        }
    }
}

/// `map_search`'s own params (Design, EXPLORE RAIL: "a search box (prefix and substring, kind
/// and degree beside each hit)"). An omitted `query` is the empty string, which
/// [`console::map::search`] itself already answers with no hits - never a parsing error.
#[derive(serde::Deserialize)]
struct SearchParams {
    #[serde(default)]
    query: String,
    #[serde(default = "default_rail_limit")]
    limit: usize,
}

impl Default for SearchParams {
    fn default() -> Self {
        SearchParams {
            query: String::new(),
            limit: default_rail_limit(),
        }
    }
}

/// `map_fit_district`'s own param: the district `purpose` (from a prior `map_hit`'s own
/// `Hit::District`, or one of `map_frame`'s own district pills) to fit the camera to. An empty/
/// omitted `purpose` simply matches no real district - [`console::map::fit_district`]'s own
/// documented `None` contract, answered as an error reply here rather than a crash.
#[derive(serde::Deserialize, Default)]
struct FitDistrictParams {
    #[serde(default)]
    purpose: String,
}

/// `map_fit_entity`'s own param (round 2): the entity `id` - a rail chip's or search hit's own
/// `id` field, echoed straight back - to fly the camera to. An empty/omitted `id` simply matches
/// no real entity - [`console::map::fit_entity`]'s own documented `None` contract, answered as
/// an error reply here rather than a crash, the SAME discipline [`FitDistrictParams`] already
/// keeps for its own `purpose` field.
#[derive(serde::Deserialize, Default)]
struct FitEntityParams {
    #[serde(default)]
    id: String,
}

fn op_map_query(session: &ConsoleSession, kind: &str, params: &serde_json::Value) -> Vec<u8> {
    let Some(model) = session.map.as_ref() else {
        return error_reply(format!(
            "graph_query: {kind}: no map built - call map_build first"
        ));
    };
    match kind {
        "map_landmarks" => {
            let p: RailLimitParams = serde_json::from_value(params.clone()).unwrap_or_default();
            ok_json(serde_json::json!({ "candidates": console::map::landmarks(model, p.limit) }))
        }
        "map_bridges" => {
            let p: RailLimitParams = serde_json::from_value(params.clone()).unwrap_or_default();
            ok_json(serde_json::json!({
                "candidates": console::map::bridges_between_districts(model, p.limit)
            }))
        }
        "map_argued_about" => {
            let p: RailLimitParams = serde_json::from_value(params.clone()).unwrap_or_default();
            let Some(graph) = session.graph.as_ref() else {
                return error_reply(
                    "graph_query: map_argued_about: no graph loaded - call graph_load first",
                );
            };
            ok_json(serde_json::json!({
                "candidates": console::map::argued_about_in_review(model, graph, p.limit)
            }))
        }
        "map_changing" => {
            let p: ChangingParams = serde_json::from_value(params.clone()).unwrap_or_default();
            let touched: std::collections::BTreeSet<String> = p.touched.into_iter().collect();
            ok_json(serde_json::json!({
                "candidates": console::map::changing_right_now(model, &touched, p.limit)
            }))
        }
        "map_search" => {
            let p: SearchParams = serde_json::from_value(params.clone()).unwrap_or_default();
            ok_json(serde_json::json!({ "hits": console::map::search(model, &p.query, p.limit) }))
        }
        "map_fit_whole" => {
            let cam = console::map::fit_whole_map(model);
            ok_json(serde_json::json!({ "cx": cam.cx, "cy": cam.cy, "zoom": cam.zoom }))
        }
        "map_fit_district" => {
            let p: FitDistrictParams = serde_json::from_value(params.clone()).unwrap_or_default();
            let (w, h) = session.map_viewport;
            match console::map::fit_district(model, w, h, &p.purpose) {
                Some(cam) => {
                    ok_json(serde_json::json!({ "cx": cam.cx, "cy": cam.cy, "zoom": cam.zoom }))
                }
                None => error_reply(format!(
                    "graph_query: map_fit_district: unknown district {:?}",
                    p.purpose
                )),
            }
        }
        "map_fit_entity" => {
            let p: FitEntityParams = serde_json::from_value(params.clone()).unwrap_or_default();
            let (w, h) = session.map_viewport;
            match console::map::fit_entity(model, w, h, &p.id) {
                Some(cam) => {
                    ok_json(serde_json::json!({ "cx": cam.cx, "cy": cam.cy, "zoom": cam.zoom }))
                }
                None => error_reply(format!(
                    "graph_query: map_fit_entity: unknown entity {:?}",
                    p.id
                )),
            }
        }
        other => error_reply(format!("graph_query: unreachable map kind {other:?}")),
    }
}

/// `graph_query`'s `map_legend` kind (spec 84 criterion 3): answered here, BEFORE either the
/// [`MAP_QUERY_KINDS`] "no map built" check or the "no graph loaded" check below, because
/// [`console::map::legend`] is static content - the SAME rows for every session, needing neither
/// a loaded graph nor a built map. Every other `map_*` kind genuinely reads `session.map`, so it
/// stays inside [`MAP_QUERY_KINDS`]/[`op_map_query`]; `map_legend` does not, so it is not one of
/// them - a caller can fetch the legend the instant a page loads, before it ever sees real data.
const LEGEND_QUERY_KIND: &str = "map_legend";

fn op_graph_query(session: &ConsoleSession, input: &[u8]) -> Vec<u8> {
    let q: GraphQueryInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("graph_query: malformed input: {e}")),
    };
    if q.kind == LEGEND_QUERY_KIND {
        return ok_json(serde_json::json!({ "entries": console::map::legend() }));
    }
    if MAP_QUERY_KINDS.contains(&q.kind.as_str()) {
        return op_map_query(session, &q.kind, &q.params);
    }
    let Some(graph) = session.graph.as_ref() else {
        return error_reply("graph_query: no graph loaded - call graph_load first");
    };
    let params_bytes = serde_json::to_vec(&q.params).unwrap_or_default();
    match graph_query(graph, &q.kind, &params_bytes) {
        Ok(v) => ok_json(v),
        Err(e) => error_reply(format!("graph_query: {e}")),
    }
}

/// The `map_build(w,h)` wire input (spec 84 criterion 1): the viewport `map_frame` renders into
/// until the next `map_build` call. Both default to `0.0` on a malformed/omitted field rather
/// than erroring the op - a degenerate viewport yields a degenerate (not a crashing) frame.
#[derive(serde::Deserialize, Default)]
struct MapBuildInput {
    #[serde(default)]
    w: f64,
    #[serde(default)]
    h: f64,
}

/// Build the map engine's model (spec 84 criterion 1) from whatever `graph_load` last loaded, and
/// fix the viewport every subsequent `map_frame` call renders into. Errors when no graph is
/// loaded yet - the same "call the loader first" contract `graph_query` already keeps.
fn op_map_build(session: &mut ConsoleSession, input: &[u8]) -> Vec<u8> {
    let p: MapBuildInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("map_build: malformed input: {e}")),
    };
    let Some(graph) = session.graph.as_ref() else {
        return error_reply("map_build: no graph loaded - call graph_load first");
    };
    let model = console::map::build(graph);
    let districts = model.districts.len();
    let entities = model.entities.len();
    session.map_viewport = (p.w, p.h);
    session.map = Some(model);
    ok_json(serde_json::json!({ "ok": true, "districts": districts, "entities": entities }))
}

/// The `map_frame(cam,sel)` wire input, now WHOLE (spec 84 criterion 2 extends criterion 1's
/// zoom-only `cam` with the pan `cx`/`cy`, plus the `sel` half): `zoom`/`cx`/`cy` together are
/// [`console::map::Camera`] (`zoom <= 0.0` is the full-extent camera and ignores `cx`/`cy` - see
/// that type's own doc), and `sel` is the selected entity id (absent/`null` = no selection). All
/// four default on a malformed/omitted field rather than erroring the op - a degenerate camera
/// yields a degenerate (not a crashing) frame, the same discipline [`MapBuildInput`] already
/// keeps for its own numeric fields.
#[derive(serde::Deserialize, Default)]
struct MapFrameInput {
    #[serde(default)]
    zoom: f64,
    #[serde(default)]
    cx: f64,
    #[serde(default)]
    cy: f64,
    #[serde(default)]
    sel: Option<String>,
}

/// Render one frame of the last `map_build`-computed model at the given camera/selection, using
/// the viewport that build call fixed. Errors when no map has been built yet.
fn op_map_frame(session: &ConsoleSession, input: &[u8]) -> Vec<u8> {
    let p: MapFrameInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("map_frame: malformed input: {e}")),
    };
    let Some(model) = session.map.as_ref() else {
        return error_reply("map_frame: no map built - call map_build first");
    };
    let (w, h) = session.map_viewport;
    let camera = console::map::Camera {
        cx: p.cx,
        cy: p.cy,
        zoom: p.zoom,
    };
    let draw = console::map::frame(model, w, h, &camera, p.sel.as_deref());
    match serde_json::to_value(&draw) {
        Ok(v) => ok_json(v),
        Err(e) => error_reply(format!("map_frame: reply serialization failed: {e}")),
    }
}

/// The `map_hit(cam,sel,x,y)` wire input: the SAME camera/selection shape [`MapFrameInput`]
/// takes, plus the SCREEN-space click point being tested.
#[derive(serde::Deserialize, Default)]
struct MapHitInput {
    #[serde(default)]
    zoom: f64,
    #[serde(default)]
    cx: f64,
    #[serde(default)]
    cy: f64,
    #[serde(default)]
    sel: Option<String>,
    #[serde(default)]
    x: f64,
    #[serde(default)]
    y: f64,
}

/// Hit-test a click against the last `map_build`-computed model, at the given camera/selection -
/// spec 84 criterion 2's own engine ([`console::map::hit`], which reuses `frame`'s own projection
/// so this can never drift from what a page actually draws). Errors when no map has been built
/// yet, the SAME contract `map_frame` already keeps. The reply is tagged (`"hit": "entity"` with
/// an `id`, `"hit": "district"` with a `purpose`, or `"hit": "none"`) so a page never has to infer
/// which shape it got.
fn op_map_hit(session: &ConsoleSession, input: &[u8]) -> Vec<u8> {
    let p: MapHitInput = match serde_json::from_slice(input) {
        Ok(v) => v,
        Err(e) => return error_reply(format!("map_hit: malformed input: {e}")),
    };
    let Some(model) = session.map.as_ref() else {
        return error_reply("map_hit: no map built - call map_build first");
    };
    let (w, h) = session.map_viewport;
    let camera = console::map::Camera {
        cx: p.cx,
        cy: p.cy,
        zoom: p.zoom,
    };
    match console::map::hit(model, w, h, &camera, p.sel.as_deref(), p.x, p.y) {
        Some(console::map::Hit::Entity(id)) => {
            ok_json(serde_json::json!({ "hit": "entity", "id": id }))
        }
        Some(console::map::Hit::District(purpose)) => {
            ok_json(serde_json::json!({ "hit": "district", "purpose": purpose }))
        }
        None => ok_json(serde_json::json!({ "hit": "none" })),
    }
}

/// Answer one op call: `op` names one of the twelve ops THE MEMBER CRATE's design lists, or `launch_push` (spec 324);
/// `input` is that op's raw JSON argument bytes. Never panics - every failure path (an
/// unknown op, malformed JSON, a graph query with no graph loaded yet) is a JSON `{"error":
/// ...}` reply instead, the ABI's own documented contract.
///
/// `map_build`/`map_frame` are spec 84 criterion 1's own engine (districts, rank, label
/// placement - see [`console::map`]'s own doc); `map_frame`'s pan/selection half and `map_hit`
/// (hit-testing) are criterion 2's, per the plan-critique record `u84-plan-dag-c1-c2-c3-c4`: "c2
/// ... adds map_hit on top of c1's entity model" - real data now, not the stubs spec 93/c1 left
/// them as. Criterion 2 also adds five `map_*` `kind`s to `graph_query` (the Explore rail's four
/// candidate lists plus search - see [`MAP_QUERY_KINDS`]'s own doc for why they ride `graph_query`
/// rather than a new op). `scrub_track` (spec 94 criterion 3, THE POSITION MODEL) answers real
/// marks/ticks now, straight from [`console::scrub_track`] - not the spec-93 stub any more.
/// `palette_commands` (spec 94 criterion 4, THE PALETTE) likewise answers real entries now,
/// straight from [`console::palette_commands`] - not the spec-93 stub any more.
fn dispatch(session: &mut ConsoleSession, op: &str, input: &[u8]) -> Vec<u8> {
    match op {
        "fold_reset" => op_fold_reset(session, input),
        "fold_push" => op_fold_push(session, input),
        "launch_push" => op_launch_push(session, input),
        "fold_at" => op_fold_at(session, input),
        "view" => op_view(session, input),
        "graph_load" => op_graph_load(session, input),
        "graph_query" => op_graph_query(session, input),
        "map_build" => op_map_build(session, input),
        "map_frame" => op_map_frame(session, input),
        "map_hit" => op_map_hit(session, input),
        "scrub_track" => op_scrub_track(session),
        "statusline" => ok_json(serde_json::json!({ "statusline": session.current.statusline })),
        "palette_commands" => op_palette_commands(session, input),
        other => error_reply(format!("unknown op: {other}")),
    }
}

/// Allocate `len` bytes on the heap and hand back a real, stable pointer (never moved or
/// reclaimed until a matching [`console_free`]). On `wasm32-unknown-unknown` this pointer IS
/// a genuine linear-memory address (Rust's own allocator manages the module's one memory
/// region there, capped by the wasm spec itself at 4 GiB, so it always fits the `u32` a page
/// reads back) - the standard "no binding generator" wasm ABI shape: a page calls this to
/// reserve space, writes its request bytes at the returned address via
/// `instance.exports.memory.buffer`, then calls [`console_call`] with that same address.
#[no_mangle]
pub extern "C" fn console_alloc(len: usize) -> *mut u8 {
    let mut buf: Vec<u8> = vec![0u8; len];
    let ptr = buf.as_mut_ptr();
    std::mem::forget(buf);
    ptr
}

/// Release a region [`console_alloc`] returned. `ptr`/`len` must be EXACTLY a pair this
/// module's own `console_alloc` produced and has not already freed - the same contract every
/// alloc/free-pair-based ABI without a binding generator carries; a null `ptr` is a no-op
/// (never a defect: `console_call` never hands back a null reply pointer, but a page freeing
/// defensively should never crash on one).
///
/// # Safety
///
/// `ptr`/`len` must be exactly a pair [`console_alloc`] returned that has not already been
/// freed - the caller contract above, restated as the function's own safety requirement
/// (`unsafe` here is a Rust-side caller-discipline marker only; it changes nothing about the
/// exported C/wasm symbol a page or the wasm runtime calls).
#[no_mangle]
pub unsafe extern "C" fn console_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() {
        return;
    }
    // SAFETY: per the documented contract above, `ptr`/`len` name exactly one live
    // allocation this module's own `console_alloc` produced with this same `len` - the
    // identical shape (`len`-capacity, `len`-length `Vec<u8>`) `console_alloc` built it as,
    // so reconstructing and dropping it here is exactly undoing that allocation.
    unsafe {
        drop(Vec::from_raw_parts(ptr, len, len));
    }
}

/// The pointer-marshaling core BOTH [`console_call`] (the exported, packed-`u64`-returning
/// ABI function) and this crate's own native tests share: read `op`/`input` as byte slices
/// (the caller's contract - see [`console_call`]'s own doc), run [`dispatch`], write the JSON
/// reply into a fresh [`console_alloc`]'d buffer, and hand back the REAL (untruncated)
/// pointer and length - never packed, so a same-crate native test can dereference it directly
/// without the native pointer-width loss [`pack`]'s own doc explains. One authority so
/// `console_call` is a thin, easily-eyeballed wrapper, never a second copy of this logic.
fn call_inner(op: &[u8], input: &[u8]) -> (*mut u8, usize) {
    let op_str = std::str::from_utf8(op).unwrap_or("");
    let reply = CONSOLE.with(|c| dispatch(&mut c.borrow_mut(), op_str, input));
    let ptr = console_alloc(reply.len());
    if !reply.is_empty() {
        // SAFETY: `ptr` was just allocated by `console_alloc(reply.len())` above, so it is a
        // live, exactly-`reply.len()`-byte, non-overlapping destination for `reply`'s own
        // bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(reply.as_ptr(), ptr, reply.len());
        }
    }
    (ptr, reply.len())
}

/// Pack a reply pointer and length into `console_call`'s single `u64` return (a WebAssembly
/// function can return only one scalar, so packing two is the standard workaround a binding
/// generator would otherwise automate). The length half (the low 32 bits) is ALWAYS
/// meaningful - a JSON reply is never anywhere near 4 GiB. The pointer half (the high 32
/// bits) is meaningful ONLY on `wasm32-unknown-unknown`, where a real pointer is inherently
/// `<= u32::MAX` (the target's whole address space is capped there); on a native host a real
/// heap pointer routinely exceeds `u32::MAX` (empirically verified on this repository's own
/// host: freshly allocated pointers land past `0x5xxx_xxxx_xxxx`, roughly the 47th bit, well
/// outside a `u32`), so truncating it here is EXPECTED lossy plumbing, not a bug - this
/// crate's own native tests never reconstruct a pointer from this packed value; they use
/// [`call_inner`]'s untruncated return instead (see its own doc).
fn pack(ptr: *mut u8, len: usize) -> u64 {
    ((ptr as usize as u32 as u64) << 32) | (len as u32 as u64)
}

/// The exported op-call ABI (spec 93 criterion 2's `console_call`): `op_ptr`/`op_len` name
/// the op's name bytes, `in_ptr`/`in_len` its JSON argument bytes - both byte ranges the
/// caller owns and keeps alive for the duration of this call, the standard borrow-for-the-
/// call FFI shape. Returns the JSON reply's pointer and length packed via [`pack`] (see its
/// own doc for the packing's native-vs-wasm32 asymmetry). The reply itself is a fresh
/// [`console_alloc`]'d buffer the caller is responsible for releasing with [`console_free`]
/// once it has read it.
///
/// # Safety
///
/// `op_ptr`/`op_len` and `in_ptr`/`in_len` must each be either `(dangling_or_null, 0)` or a
/// live, readable byte range the caller owns for the duration of this call - the caller
/// contract above, restated as the function's own safety requirement.
#[no_mangle]
pub unsafe extern "C" fn console_call(
    op_ptr: *const u8,
    op_len: usize,
    in_ptr: *const u8,
    in_len: usize,
) -> u64 {
    // SAFETY: per the doc above, `op_ptr`/`op_len` and `in_ptr`/`in_len` are caller-owned,
    // live byte ranges for the duration of this call; an empty range never dereferences its
    // (possibly dangling/null) pointer at all.
    let op = if op_len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(op_ptr, op_len) }
    };
    let input = if in_len == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(in_ptr, in_len) }
    };
    let (ptr, len) = call_inner(op, input);
    pack(ptr, len)
}

#[cfg(test)]
mod dispatch_tests {
    use super::*;

    fn call(session: &mut ConsoleSession, op: &str, input: &str) -> serde_json::Value {
        let bytes = dispatch(session, op, input.as_bytes());
        serde_json::from_slice(&bytes).expect("every dispatch reply must be valid JSON")
    }

    /// An unknown op name is the documented `{"error": ...}` reply, never a panic.
    #[test]
    fn unknown_op_answers_with_an_error_reply() {
        let mut s = ConsoleSession::new();
        let v = call(&mut s, "not-a-real-op", "{}");
        assert!(v.get("error").is_some(), "{v:?}");
    }

    /// Malformed JSON input to a real op is an error reply, never a panic - proven across
    /// every op that actually parses its input (the map/scrub/palette stubs ignore their
    /// input entirely, so they are not part of this claim).
    #[test]
    fn malformed_input_answers_with_an_error_reply_for_every_parsing_op() {
        let mut s = ConsoleSession::new();
        for op in [
            "fold_reset",
            "fold_push",
            "launch_push",
            "fold_at",
            "view",
            "graph_load",
            "graph_query",
        ] {
            let v = call(&mut s, op, "not json");
            assert!(
                v.get("error").is_some(),
                "op {op:?} did not error on malformed input: {v:?}"
            );
        }
    }

    /// `fold_reset` over a recorded stream answers `console::fold`'s own unit statuses,
    /// blockers, dock and statusline - not a second, independently derived copy.
    #[test]
    fn fold_reset_answers_console_folds_own_facts() {
        let mut s = ConsoleSession::new();
        let input = r#"{"events":[
            {"type":"UnitStarted","data":{"id":"u1"},"position":1},
            {"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":2}
        ]}"#;
        let v = call(&mut s, "fold_reset", input);
        assert_eq!(v["units"]["u1"], "integrated", "{v:?}");
        assert_eq!(v["statusline"], "- . 1/1 units . done", "{v:?}");
        assert_eq!(v["blockers"], serde_json::json!([]), "{v:?}");
    }

    /// The page's fold orders the owner's "I don't know" against a handing over to the nanosecond (spec 241),
    /// as the record does: typed in the second the question was handed to him, it gives it back only where it
    /// was typed no earlier; and a record sent with its second alone is read at that second's start.
    #[test]
    fn the_owners_i_dont_know_is_ordered_within_a_second_as_on_the_record() {
        use serde_json::json;
        let wire = |position: u64, secs: u64, data: serde_json::Value| json!({"type": "DecisionMade", "position": position, "recorded_at": secs, "data": data});
        let is_the_owners = |nanos: Option<u32>, typed: u32| {
            let choices = json!([{"choice": "a", "leads_to": "b"}]);
            let question =
                json!({"spec": "x.md", "quote": "q", "choices": choices, "recommends": "a"});
            let asks = wire(1, 90, json!({"id": "q-1", "question": question}));
            let why = json!({"question": "q-1", "for_the_owner": "only he knows"});
            let mut hands = wire(2, 100, json!({"id": "h-1", "answer": why}));
            hands["nanos"] = json!(nanos);
            let at = json!({"secs_since_epoch": 100, "nanos_since_epoch": typed});
            let unsure = json!({
                "id": "m-1", "answer": {"question": "q-1", "says": "I don't know"},
                "message": {"passes": {"line": "l-1", "at": at}},
            });
            let read = [asks, hands, wire(3, 101, unsure)].map(|sent| {
                let sent: WireEvent = serde_json::from_str(&sent.to_string()).unwrap();
                sent.into_event()
            });
            let asked = rigger_domain::questions::asked(&read);
            asked[0].the_owners_since().is_some()
        };
        for (nanos, typed, is_his) in [(Some(7), 6, true), (Some(7), 7, false), (None, 0, false)] {
            assert_eq!(is_the_owners(nanos, typed), is_his, "{nanos:?} {typed}");
        }
    }

    /// `fold_push` appends ONE event onto whatever `fold_reset` already loaded, and answers
    /// the RECOMPUTED fold over the whole accumulated stream - not just the pushed event.
    #[test]
    fn fold_push_appends_onto_the_existing_stream() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[{"type":"UnitStarted","data":{"id":"u1"},"position":1}]}"#,
        );
        let v = call(
            &mut s,
            "fold_push",
            r#"{"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":2}"#,
        );
        assert_eq!(v["units"]["u1"], "integrated", "{v:?}");
    }

    /// Regression for `adv-u94c3-stream-reconnect-duplicates-events` /
    /// `adj-u94c3-verdict-reject-stream-reconnect-duplicate-events`: an ordinary dropped
    /// connection (laptop sleep, wifi blip, a backgrounded tab) can hand `fold_push` the
    /// SAME wire frame twice - a reconnect that replays part of a range it already
    /// delivered. `fold_push` must be idempotent by position: pushing an already-applied
    /// position a second time answers the fold UNCHANGED, never a second copy of the
    /// event and never a second mark for the same real event. Proven at both levels the
    /// finding named: `session.events` (no unbounded growth) and `scrub_track`'s own marks
    /// (no duplicate mark) - the fold's `units` state alone would not distinguish "pushed
    /// once" from "pushed twice", since folding the same `UnitIntegrated` again lands on
    /// the identical status either way.
    #[test]
    fn fold_push_is_idempotent_for_a_position_already_applied() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[{"type":"UnitStarted","data":{"id":"u1"},"position":1}]}"#,
        );
        let push = r#"{"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":2}"#;
        call(&mut s, "fold_push", push);
        // The SAME frame again - exactly what a reconnect replaying an already-delivered
        // range hands the core, never a value this test invents.
        let v = call(&mut s, "fold_push", push);
        assert_eq!(v["units"]["u1"], "integrated", "{v:?}");
        assert_eq!(
            s.events.len(),
            2,
            "a duplicate position must never grow the session's event log: {:?}",
            s.events
        );

        let marks = call(&mut s, "scrub_track", "{}");
        let marks = marks["marks"].as_array().expect("{marks:?}");
        assert_eq!(
            marks.len(),
            1,
            "a duplicate position must never render a second mark for the same real \
             event: {marks:?}"
        );
    }

    /// A `fold_reset` that never sends `max_retries` (the field omitted entirely, `None`
    /// after parsing), over a failure carrying no stamped bound, resolves through the ONE
    /// remaining authority - `console::fold` ->
    /// `blocker::from_state` -> `blocker::effective_max_retries` mapping the unset `0` this
    /// crate threads through to `safety::MAX_RETRIES` - never a second, locally-minted
    /// fallback constant. Proven by a `Failed` unit's rendered blocker line naming the SAME
    /// bound `safety::MAX_RETRIES` carries today (3), so a drift in that one authority is
    /// exactly what would break this test, never a copy rigger-console-wasm keeps in step by hand.
    #[test]
    fn fold_reset_without_max_retries_uses_blockers_own_default_authority() {
        let mut s = ConsoleSession::new();
        let input = r#"{"events":[
            {"type":"UnitStarted","data":{"id":"u1"},"position":1},
            {"type":"UnitFailed","data":{"id":"u1","attempts":1,"cause":"reject"},"position":2}
        ]}"#;
        let v = call(&mut s, "fold_reset", input);
        assert_eq!(
            v["blockers"],
            serde_json::json!(["u1: reject-recurrence #1/3 (reject)"]),
            "{v:?}"
        );
    }

    /// `FoldResetInput.max_retries`'s `Some(n)` override branch, previously untested
    /// (sdet-u93c2-max-retries-override-untested): a caller-supplied bound is honored end to
    /// end through `console::fold`/`blocker::classify` for a failure carrying no stamped bound,
    /// not silently replaced by whatever
    /// `blocker::effective_max_retries` would otherwise pick - proven with a value (7) that
    /// differs from `safety::MAX_RETRIES` (3), so the two paths cannot be confused.
    #[test]
    fn fold_reset_honors_an_explicit_max_retries_override() {
        let mut s = ConsoleSession::new();
        let input = r#"{"events":[
            {"type":"UnitStarted","data":{"id":"u1"},"position":1},
            {"type":"UnitFailed","data":{"id":"u1","attempts":1,"cause":"reject"},"position":2}
        ],"max_retries":7}"#;
        let v = call(&mut s, "fold_reset", input);
        assert_eq!(
            v["blockers"],
            serde_json::json!(["u1: reject-recurrence #1/7 (reject)"]),
            "{v:?}"
        );
    }

    /// `fold_at` answers the fold as of an EARLIER position without discarding the session's
    /// full history: a later `view` call still sees the position it scrubbed to (this op
    /// updates `current`), but the underlying event log is untouched.
    #[test]
    fn fold_at_answers_a_historical_position() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitStarted","data":{"id":"u1"},"position":1},
                {"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":2}
            ]}"#,
        );
        let at_1 = call(&mut s, "fold_at", r#"{"position":1}"#);
        assert_eq!(at_1["units"]["u1"], "grounding", "{at_1:?}");
        assert_eq!(
            s.events.len(),
            2,
            "fold_at must not truncate the stored log"
        );
    }

    /// `view` answers a single named facet of the last computed fold.
    #[test]
    fn view_answers_a_single_named_facet() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[{"type":"UnitStarted","data":{"id":"u1"},"position":1}]}"#,
        );
        let v = call(&mut s, "view", r#"{"name":"statusline"}"#);
        assert_eq!(v["statusline"], "u1 . 0/1 units . working", "{v:?}");
    }

    /// A `view` name naming a not-yet-built view model (specs 94-98's own) is an error
    /// reply, never a stub shaped like real data.
    #[test]
    fn view_of_an_unbuilt_view_model_answers_with_an_error_reply() {
        let mut s = ConsoleSession::new();
        let v = call(&mut s, "view", r#"{"name":"health"}"#);
        let why = "view: \"health\" is not yet available";
        assert_eq!(v, serde_json::json!({ "error": why }));
    }

    /// A run of one planned piece `u` beside its planning, as the page is given it: started at 5,
    /// planned at 6, `u` under way at 8 and landed at 9.
    const A_RUN: &str = r#"{"events":[
        {"type":"RunStarted","data":{"run":"r1"},"position":5},
        {"type":"DagRecorded","data":{"units":["plan","u"],"planning":["plan"]},"position":6},
        {"type":"UnitStarted","data":{"id":"plan"},"position":7},
        {"type":"UnitStarted","data":{"id":"u"},"position":8},
        {"type":"UnitIntegrated","data":{"id":"u"},"position":9}
    ]}"#;

    /// The view `name` of `s` at `position`, in a workflow of two stages.
    fn view_at(s: &mut ConsoleSession, name: &str, position: u64) -> serde_json::Value {
        let stages = r#"[{"name":"implement","needs":["plan"],"fans_out":true},
            {"name":"plan","needs":[],"fans_out":false}]"#;
        view_passed(s, name, position, stages)
    }

    /// The view `name` of `s` at `position`, passed the stages `stages`.
    fn view_passed(
        s: &mut ConsoleSession,
        name: &str,
        position: u64,
        stages: &str,
    ) -> serde_json::Value {
        let input = format!(r#"{{"name":"{name}","position":{position},"stages":{stages}}}"#);
        call(s, "view", &input)
    }

    /// [`view_at`] of the Theater.
    fn theater_at(s: &mut ConsoleSession, position: u64) -> serde_json::Value {
        view_at(s, "theater", position)
    }

    /// THE THEATER FOLLOWS THE POSITION IT IS ASKED AT (spec 302), each of its stages in order with
    /// its pieces: before the run set out it says so, and a record pushed or a scrub made since
    /// changes nothing of an earlier moment.
    #[test]
    fn the_theater_is_drawn_at_the_position_it_is_asked_at() {
        let mut s = ConsoleSession::new();
        call(&mut s, "fold_reset", A_RUN);
        let not_started = || serde_json::json!(["not started", null]);
        let building = || serde_json::json!(["building (attempt 1)", 1]);
        let landed = || serde_json::json!(["integrated", 1]);
        let drawn = |plan: Option<serde_json::Value>, u: Option<serde_json::Value>| {
            let pieces = |id: &str, stands: Option<serde_json::Value>| -> Vec<serde_json::Value> {
                let piece = |stands: serde_json::Value| serde_json::json!({"id": id, "state": stands[0], "attempt": stands[1]});
                stands.map(piece).into_iter().collect()
            };
            serde_json::json!({"run": "started", "workflow": "not-recorded", "unplaced": [], "stages": [
                {"name": "plan", "needs": [], "fans_out": false, "gates": [], "pieces": pieces("plan", plan)},
                {"name": "implement", "needs": ["plan"], "fans_out": true, "gates": [], "pieces": pieces("u", u)},
            ]})
        };
        // (the position, what is drawn there)
        let cases = [
            (0, serde_json::json!({"run": "not-started"})),
            (4, serde_json::json!({"run": "not-started"})),
            (5, drawn(None, None)),
            (6, drawn(Some(not_started()), Some(not_started()))),
            (7, drawn(Some(building()), Some(not_started()))),
            (8, drawn(Some(building()), Some(building()))),
            (9, drawn(Some(building()), Some(landed()))),
            (99, drawn(Some(building()), Some(landed()))),
        ];
        let later = r#"{"type":"UnitIntegrated","data":{"id":"plan"},"position":100}"#;
        for (op, input) in [("fold_at", r#"{"position":6}"#), ("fold_push", later)] {
            call(&mut s, op, input);
            for (position, want) in &cases {
                assert_eq!(
                    &theater_at(&mut s, *position),
                    want,
                    "{position}, after {op}"
                );
            }
        }
        let now = theater_at(&mut s, 100);
        assert_eq!(now, drawn(Some(landed()), Some(landed())), "{now}");

        // A run that starts while the page is open is the current one: at a moment before its start
        // it had not started, as the page loaded again says, and the earlier run is not drawn.
        let next = r#"{"type":"RunStarted","data":{"run":"r2"},"position":101}"#;
        call(&mut s, "fold_push", next);
        let not_started = serde_json::json!({"run": "not-started"});
        for (position, want) in [
            (9, &not_started),
            (100, &not_started),
            (101, &drawn(None, None)),
        ] {
            assert_eq!(&theater_at(&mut s, position), want, "{position}, r2 begun");
        }
    }

    /// WHAT IS NEXT FOLLOWS THE POSITION IT IS ASKED AT (spec 323), in the stages it is asked with, none
    /// being on record: before the run set out it says so, and a record pushed or a scrub made since changes
    /// nothing of an earlier moment.
    #[test]
    fn what_is_next_is_answered_at_the_position_it_is_asked_at() {
        let mut s = ConsoleSession::new();
        call(&mut s, "fold_reset", A_RUN);
        let not_started = serde_json::json!({"run": "not-started"});
        let started =
            |states: serde_json::Value, entries: serde_json::Value, at_hand: Option<u32>| {
                serde_json::json!({"run": "started", "workflow": "not-recorded", "states": states,
                "entries": entries, "at_hand": at_hand, "standing": []})
            };
        let nothing_yet = started(serde_json::json!([]), serde_json::json!([]), None);
        let ready = |unit: &str| {
            let entry = serde_json::json!({"kind": "ready-to-build", "unit": unit});
            started(serde_json::json!([]), serde_json::json!([entry]), Some(0))
        };
        let later = r#"{"type":"UnitIntegrated","data":{"id":"plan"},"position":100}"#;
        for (op, input) in [("fold_at", r#"{"position":6}"#), ("fold_push", later)] {
            call(&mut s, op, input);
            for (position, want) in [
                (4, &not_started),
                (5, &nothing_yet),
                (6, &ready("plan")),
                (99, &ready("plan")),
            ] {
                let answer = view_at(&mut s, "next", position);
                assert_eq!(&answer, want, "{position}, after {op}");
            }
        }
        let done = started(
            serde_json::json!([{"state": "done"}]),
            serde_json::json!([]),
            None,
        );
        assert_eq!(view_at(&mut s, "next", 100), done, "the plan landed too");
    }

    /// THE PIECES ARE THOSE OF THE POSITION THEY ARE ASKED AT (spec 326), in the stages they are asked with,
    /// none being on record: before the run set out it says so, then that no plan is recorded, then the
    /// pieces of the plan that stands by then, each as it stood, with their longest chain still to land,
    /// still being made until its planning landed, when what is next of one that has not started is said
    /// too; and a scrub made or a record pushed since changes nothing of an earlier moment.
    #[test]
    fn the_plan_is_answered_at_the_position_it_is_asked_at() {
        use serde_json::json;
        let mut s = ConsoleSession::new();
        call(&mut s, "fold_reset", A_RUN);
        type Json = serde_json::Value;
        let started = |is_recorded: bool, is_being_made: bool, pieces: Json, chain: Json| {
            let of_pieces = pieces.as_array().unwrap().iter();
            let rows: Vec<_> = of_pieces
                .map(|piece| json!({"piece": piece["id"], "cells": []}))
                .collect();
            json!({"run": "started", "workflow": "not-recorded", "is_recorded": is_recorded,
                "is_being_made": is_being_made, "pieces": pieces, "chain": chain,
                "gates": {"columns": [], "rows": rows}})
        };
        let u = |state: &str| {
            json!({"id": "u", "needs": [], "column": 0, "row": 0, "state": state, "tag": state,
                "before_start": null, "rejects": 0, "commit": null})
        };
        let not_started = json!({"run": "not-started"});
        let unplanned = started(false, false, json!([]), Json::Null);
        let of = |id| json!({"is": "of", "pieces": [id]});
        let first = started(true, true, json!([u("not started")]), of("u"));
        let all_landed = json!({"is": "all-landed"});
        let u_landed = started(true, true, json!([u("integrated")]), all_landed);
        let replanned = r#"{"type":"DagRecorded","position":100,
            "data":{"units":["plan","u","v"],"planning":["plan"],"needs":{"v":["u"],"u":["plan"]}}}"#;
        for (op, input) in [("fold_at", r#"{"position":6}"#), ("fold_push", replanned)] {
            call(&mut s, op, input);
            for (position, want) in [
                (4, &not_started),
                (5, &unplanned),
                (6, &first),
                (99, &u_landed),
            ] {
                let answer = view_at(&mut s, "plan", position);
                assert_eq!(&answer, want, "{position}, after {op}");
            }
        }
        let v = |before_start: serde_json::Value| {
            json!({"id": "v", "needs": ["u"], "column": 1, "row": 0, "state": "not started",
                "tag": "not started", "before_start": before_start, "rejects": 0, "commit": null})
        };
        let landed = r#"{"type":"UnitIntegrated","data":{"id":"plan"},"position":101}"#;
        call(&mut s, "fold_push", landed);
        let ready = json!({"kind": "ready-to-build", "unit": "v"});
        for (position, is_being_made, next_of_v) in [(100, true, json!(null)), (101, false, ready)]
        {
            let pieces = json!([u("integrated"), v(next_of_v)]);
            let want = started(true, is_being_made, pieces, of("v"));
            assert_eq!(view_at(&mut s, "plan", position), want, "{position}");
        }
    }

    /// A wire event's `contradiction`, the stamp of the failure that took a landing back, reaches the event
    /// the core folds (spec 326): that failure counts among the rejects of its piece in the Plan, and the
    /// same one without the stamp, which no review on record made, does not.
    #[test]
    fn a_landing_a_review_took_back_counts_as_a_reject_in_the_plan() {
        for (stamp, rejects) in [(r#","contradiction":"the list is empty""#, 1), ("", 0)] {
            let mut s = ConsoleSession::new();
            call(&mut s, "fold_reset", A_RUN);
            let taken_back = format!(
                r#"{{"type":"UnitFailed","position":10{stamp},
                    "data":{{"id":"u","attempts":1,"attempt":0,"cause":"reject","max_retries":3}}}}"#
            );
            call(&mut s, "fold_push", &taken_back);
            let u = view_at(&mut s, "plan", 10)["pieces"][0].clone();
            let stands = serde_json::json!([u["tag"], u["rejects"]]);
            let want = serde_json::json!(["reject-recurrence", rejects]);
            assert_eq!(stands, want, "{stamp:?}: {u}");
        }
    }

    /// EVERY VIEW READS THE RUN IN ONE WORKFLOW (spec 326): where the run recorded one whose closing stage
    /// has another name than that of the stages passed, the Theater, what is next and the Plan each tell
    /// that stage apart from the pieces; and from a pin on that holds none, each reads the stages passed, by
    /// which it is one of the pieces. Each says which of the two it read.
    #[test]
    fn the_three_views_agree_on_what_is_a_piece() {
        use serde_json::json;
        let stages = |closing: &str| {
            json!([
                {"name": closing, "needs": ["implement"], "fans_out": false, "gates": []},
                {"name": "implement", "needs": ["plan"], "fans_out": true, "gates": []},
                {"name": "plan", "needs": [], "fans_out": false, "gates": []},
            ])
            .to_string()
        };
        let mut start = sent(1, 1, "RunStarted", json!({"run": "r1"}));
        start["stages"] = json!(stages("wrap-up"));
        let planned = json!({"units": ["plan", "u", "wrap-up"], "planning": ["plan"],
            "needs": {"u": ["plan"], "wrap-up": ["u"]}});
        let mut holds_none = sent(4, 4, "DecisionMade", json!({"id": "d-1"}));
        holds_none["stages"] = json!("null");
        let events = json!([
            start,
            sent(2, 2, "DagRecorded", planned),
            sent(3, 3, "UnitIntegrated", json!({"id": "plan"})),
            holds_none,
        ]);
        let mut s = ConsoleSession::new();
        let loaded = call(&mut s, "fold_reset", &json!({"events": events}).to_string());
        assert_eq!(loaded.get("error"), None);

        let ids = |pieces: &serde_json::Value| -> Vec<serde_json::Value> {
            let pieces = pieces.as_array().expect("a list of pieces").iter();
            pieces.map(|piece| piece["id"].clone()).collect()
        };
        let u_is_ready = json!({"kind": "ready-to-build", "unit": "u"});
        // (the position, which workflow, the Theater's stages with their pieces, what is next, the Plan's pieces)
        let rows = [
            (
                3,
                "recorded",
                json!([
                    ["plan", ["plan"]],
                    ["implement", ["u"]],
                    ["wrap-up", ["wrap-up"]]
                ]),
                json!([u_is_ready, {"kind": "once-every-piece-lands", "unit": "wrap-up",
                    "pieces": {"landed": 0, "planned": 1}}]),
                json!(["u"]),
            ),
            (
                4,
                "not-recorded",
                json!([
                    ["plan", ["plan"]],
                    ["implement", ["u", "wrap-up"]],
                    ["checkin", []]
                ]),
                json!([u_is_ready, {"kind": "waits", "unit": "wrap-up", "needs": ["u"]}]),
                json!(["u", "wrap-up"]),
            ),
        ];
        for (position, workflow, in_stages, entries, pieces) in rows {
            let [theater, next, plan] = ["theater", "next", "plan"]
                .map(|name| view_passed(&mut s, name, position, &stages("checkin")));
            for view in [&theater, &next, &plan] {
                assert_eq!(view["workflow"], workflow, "{position}: {view}");
            }
            let drawn: Vec<serde_json::Value> = (theater["stages"].as_array().unwrap().iter())
                .map(|stage| json!([stage["name"], ids(&stage["pieces"])]))
                .collect();
            assert_eq!(json!(drawn), in_stages, "{position}: the Theater");
            assert_eq!(theater["unplaced"], json!([]), "{position}: the Theater");
            assert_eq!(next["entries"], entries, "{position}: what is next");
            assert_eq!(json!(ids(&plan["pieces"])), pieces, "{position}: the Plan");
        }
    }

    /// THE FIGURES ARE THOSE OF THE POSITION THEY ARE ASKED AT (spec 325), with the base the run's start is
    /// sent with, an agent launched again after a silence stop among those at work from that launch on, and
    /// its decisions those the records are sent marked as, and with when the run had last moved by then and
    /// when its newest record was made.
    #[test]
    fn the_figures_are_answered_at_the_position_they_are_asked_at() {
        use serde_json::json;
        let mut s = ConsoleSession::new();
        let mut events = stopped("r1", 1, [10, 50, 70]);
        events[0]["base"] = json!("main");
        events[0]["data"]["spec"] = json!("specs/325-the-frame.md");
        events.push(sent(5, 90, "ReviewFinding", json!({"id": "f-1"})));
        for (position, at, id) in [(6, 95, "d-1"), (7, 99, "d-2")] {
            let mut decided = sent(position, at, "DecisionMade", json!({"id": id}));
            decided["decision"] = json!(id);
            events.push(decided);
        }
        events.push(sent(8, 100, "DecisionMade", json!({"id": "account-u"})));
        let launches = [launch(1, 80, 1, false)];
        let given = json!({"events": events, "launches": launches});
        call(&mut s, "fold_reset", &given.to_string());
        let figures = |spawns: u32, at_work: &[&str], findings: u32, ended: u32| {
            json!({"run": "started", "spec": "specs/325-the-frame.md", "name": "325-the-frame",
                "number": "325", "base": "main", "spawns": spawns, "at_work": at_work, "findings": findings,
                "decisions": 0, "latest": null,
                "awaiting_audit": 0, "done": false,
                "tokens": {"sum": 0, "reported": 0, "results": ended}})
        };
        let decided = |decisions: u32, id: &str, at: u64| {
            let mut answer = figures(1, &[AGENT], 1, 1);
            answer["decisions"] = json!(decisions);
            answer["latest"] = json!({"id": id, "at": at});
            answer
        };
        for (position, want) in [
            (0, json!({"run": "not-started"})),
            (1, figures(0, &[], 0, 0)),
            (3, figures(1, &[AGENT], 0, 0)),
            (4, figures(1, &[], 0, 1)),
            (5, figures(1, &[AGENT], 1, 1)),
            (6, decided(1, "d-1", 95)),
            (8, decided(2, "d-2", 99)),
        ] {
            let mut answer = view_at(&mut s, "figures", position);
            for apart in ["moved", "newest"] {
                answer.as_object_mut().unwrap().remove(apart);
            }
            assert_eq!(answer, want, "{position}");
        }
        for (position, moved, newest) in [(1, 10, 10), (3, 50, 50), (4, 70, 70), (5, 70, 90)] {
            let answer = view_at(&mut s, "figures", position);
            let times = [&answer["moved"], &answer["newest"]];
            assert_eq!(times, [&json!(moved), &json!(newest)], "{position}");
        }
    }

    /// The agent every launch here is of, and what it works on.
    const AGENT: &str = "u/implementer#0";

    /// A record of the run as the page is given it, made in the second `at`.
    fn sent(position: u64, at: u64, type_: &str, data: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"type": type_, "data": data, "position": position, "recorded_at": at})
    }

    /// The run `run` from `position` on, each record in the second given: [`AGENT`] asked for, then
    /// stopped for silence.
    fn stopped(
        run: &str,
        position: u64,
        [start, asked, fault]: [u64; 3],
    ) -> Vec<serde_json::Value> {
        use rigger_domain::spawn::{SpawnEvent, SpawnRequest, SpawnResult};
        let request = SpawnRequest {
            id: AGENT.to_string(),
            unit: "u".to_string(),
            ..SpawnRequest::default()
        };
        let silent = SpawnResult::liveness_fault(AGENT, "silent", "infra");
        let [request, silent] = [request.to_event(), silent.to_event()]
            .map(|made| made.unwrap().decode::<serde_json::Value>().unwrap());
        vec![
            sent(
                position,
                start,
                "RunStarted",
                serde_json::json!({"run": run}),
            ),
            sent(
                position + 1,
                start,
                "UnitStarted",
                serde_json::json!({"id": "u"}),
            ),
            sent(position + 2, asked, "SpawnRequested", request),
            sent(position + 3, fault, "SpawnResult", silent),
        ]
    }

    /// The launch record at `position` among those of [`AGENT`] as the page is given it, made in the
    /// second `at`: of its launch `launch`, which it opens or `closes`.
    fn launch(position: u64, at: u64, launch: u32, closes: bool) -> serde_json::Value {
        serde_json::json!({"spawn": AGENT, "launch": launch, "closes": closes, "position": position,
            "recorded_at": at})
    }

    /// Whether what is next at `position` holds an agent at work.
    fn is_at_work(s: &mut ConsoleSession, position: u64) -> bool {
        let answer = view_at(s, "next", position);
        let entries = answer["entries"]
            .as_array()
            .unwrap_or_else(|| panic!("what is next is answered: {answer}"));
        entries.iter().any(|entry| entry["kind"] == "at-work")
    }

    /// AN AGENT LAUNCHED AGAIN IS NEXT WHERE ITS LAUNCH COUNTS (spec 324): given a run whose agent was
    /// stopped for silence, when a launch opens it again, then what is next holds it at the newest record
    /// of the run, whenever that launch was recorded, and at an earlier one that was recorded no earlier
    /// than the launch, to the second; once the launch closes the newest holds nobody, and a record that
    /// comes after makes that position an earlier one, which holds who was at work by then. A launch record
    /// sent again is not new and changes nothing.
    #[test]
    fn what_is_next_counts_a_launch_recorded_by_the_position_it_is_asked_at() {
        let mut s = ConsoleSession::new();
        let began = |position, at, unit: &str| {
            sent(position, at, "UnitStarted", serde_json::json!({"id": unit}))
        };
        let mut events = stopped("r1", 1, [10, 50, 70]);
        events.extend([began(5, 89, "v"), began(6, 90, "w"), began(7, 100, "x")]);
        let launches = [
            launch(1, 51, 0, false),
            launch(2, 71, 0, true),
            launch(4, 90, 1, false),
        ];
        let given = serde_json::json!({"events": events, "launches": launches}).to_string();
        call(&mut s, "fold_reset", &given);

        // (the launch record that comes and whether it is new, who is at work at each position after it)
        type Row = (Option<(serde_json::Value, bool)>, &'static [(u64, bool)]);
        let rows: [Row; 6] = [
            (
                None,
                &[
                    (3, true),
                    (4, false),
                    (5, false),
                    (6, true),
                    (7, true),
                    (99, true),
                ],
            ),
            (
                Some((launch(4, 90, 1, false), false)),
                &[(5, false), (6, true), (7, true)],
            ),
            (
                Some((launch(6, 101, 1, true), true)),
                &[(5, false), (6, true), (7, false), (99, false)],
            ),
            // The opening sent again after its close opens nothing.
            (Some((launch(4, 90, 1, false), false)), &[(7, false)]),
            (
                Some((launch(7, 102, 2, false), true)),
                &[(6, true), (7, true)],
            ),
            (
                Some((launch(8, 103, 2, true), true)),
                &[(5, false), (6, true), (7, false)],
            ),
        ];
        for (at, (comes, at_work)) in rows.into_iter().enumerate() {
            if let Some((sent, is_new)) = comes {
                let answer = call(&mut s, "launch_push", &sent.to_string());
                assert_eq!(answer, serde_json::json!({ "is_new": is_new }), "row {at}");
            }
            for (position, want) in at_work {
                assert_eq!(is_at_work(&mut s, *position), *want, "row {at}, {position}");
            }
        }
        call(&mut s, "fold_push", &began(8, 110, "y").to_string());
        for (position, want) in [(5, false), (6, true), (7, true), (8, false)] {
            assert_eq!(
                is_at_work(&mut s, position),
                want,
                "a later record, {position}"
            );
        }
    }

    /// THE NEWEST RECORD IS THE RUN'S OWN: another run's record of a question, which comes to the open page
    /// after it, makes the run's newest no earlier one, so a launch made between the two still counts there.
    #[test]
    fn another_runs_record_makes_the_newest_of_this_run_no_earlier_one() {
        let mut s = ConsoleSession::new();
        let given = serde_json::json!({"events": stopped("r1", 1, [10, 50, 70]),
            "launches": [launch(1, 90, 1, false)]});
        call(&mut s, "fold_reset", &given.to_string());
        let said = serde_json::json!({"id": "d", "summary": "said elsewhere"});
        for (run, want) in [("r-other", true), ("r1", false)] {
            let position = s.events.len() as u64 + 1;
            let mut record = sent(position, 80 + position, "DecisionMade", said.clone());
            record["run"] = serde_json::json!(run);
            call(&mut s, "fold_push", &record.to_string());
            assert_eq!(is_at_work(&mut s, 4), want, "a record of {run} came");
            assert!(is_at_work(&mut s, position), "at the record of {run}");
        }
    }

    /// THE LAUNCHES ARE THE CURRENT RUN'S: an agent's id is the same in every run, so a launch of the run
    /// before is none of the run that starts while the page is open, and one of the run stays its own where
    /// that run is started again.
    #[test]
    fn the_launches_held_are_those_of_the_run_that_is_current() {
        for (run, want) in [("r1", true), ("r2", false)] {
            let mut s = ConsoleSession::new();
            let given = serde_json::json!({"events": stopped("r1", 1, [10, 50, 70]),
                "launches": [launch(1, 90, 1, false)]});
            call(&mut s, "fold_reset", &given.to_string());
            assert!(is_at_work(&mut s, 4), "premise: it is at work");
            for event in stopped(run, 5, [80, 81, 82]) {
                call(&mut s, "fold_push", &event.to_string());
            }
            assert_eq!(is_at_work(&mut s, 8), want, "{run} started");
        }
    }

    /// WHAT NEEDS A PERSON NOW comes with each new record though the slider is stepped back (spec
    /// 302): `fold_push` answers the dock at the head, whatever `fold_at` answered last, and a record
    /// held already is answered with the moment that was asked for.
    #[test]
    fn a_push_answers_what_needs_a_person_at_the_head_after_a_scrub() {
        let mut s = ConsoleSession::new();
        let nothing = serde_json::json!([]);
        let given_up = serde_json::json!([{"kind": "escalated", "unit": "v", "subject": "v",
            "detail": "escalated after exhausting remediation"}]);
        let escalated = r#"{"type":"UnitEscalated","data":{"id":"v"},"position":10}"#;
        let back = r#"{"position":6}"#;
        // (the operation, its input, the dock it answers with)
        for (op, input, dock) in [
            ("fold_reset", A_RUN, &nothing),
            ("fold_at", back, &nothing),
            ("fold_push", escalated, &given_up),
            ("fold_at", back, &nothing),
            ("fold_push", escalated, &nothing),
            ("fold_at", r#"{"position":10}"#, &given_up),
        ] {
            assert_eq!(&call(&mut s, op, input)["dock"], dock, "{op} {input}");
        }
        assert_eq!(call(&mut s, "view", r#"{"name":"dock"}"#)["dock"], given_up);
    }

    /// WHERE NO RUN IS DRAWN (specs 302, 323, 325 and 326) the Theater, what is next, the figures and the Plan say which: none on a log that holds none, and,
    /// before a log is loaded or once one could not be, an error with why, never that there is no
    /// run.
    #[test]
    fn a_view_of_the_run_tells_no_run_from_a_run_that_is_not_loaded() {
        let undecoded = r#"{"events":[{"type":"DagRecorded","data":null,"position":1}]}"#;
        let undecodable =
            "fold_reset: invalid type: null, expected struct DagRecorded at line 1 column 4";
        let malformed = "fold_reset: malformed input: expected ident at line 1 column 2";
        let decision = r#"{"events":[{"type":"DecisionMade","data":{"id":"d-1"},"position":1}]}"#;
        let none = serde_json::json!({"run": "none"});
        // (what the session was reset to, in order, what the Theater then answers at position 1)
        let cases: [(&[&str], serde_json::Value); 6] = [
            (
                &[],
                serde_json::json!({"error": "the run is not loaded yet"}),
            ),
            (&[r#"{"events":[]}"#], none.clone()),
            (&[decision], none.clone()),
            (&[undecoded], serde_json::json!({"error": undecodable})),
            (&[A_RUN, "not"], serde_json::json!({"error": malformed})),
            (&[undecoded, r#"{"events":[]}"#], none),
        ];
        for (resets, want) in cases {
            let mut s = ConsoleSession::new();
            for reset in resets {
                call(&mut s, "fold_reset", reset);
            }
            for name in ["theater", "next", "figures", "plan"] {
                assert_eq!(view_at(&mut s, name, 1), want, "{name}, {resets:?}");
            }
        }
    }

    /// The Theater, what is next, the figures or the Plan, asked without the position it is to be read at is refused, never
    /// answered live.
    #[test]
    fn a_view_of_the_run_is_never_answered_at_a_position_it_was_not_given() {
        let mut s = ConsoleSession::new();
        call(&mut s, "fold_reset", A_RUN);
        for name in ["theater", "next", "figures", "plan"] {
            let v = call(
                &mut s,
                "view",
                &format!(r#"{{"name":"{name}","stages":[]}}"#),
            );
            let why = v["error"].as_str().unwrap_or_default();
            let asked = "view: malformed input: missing field `position`";
            assert!(why.starts_with(asked), "{v:?}");
        }
    }

    /// `statusline` is a direct shortcut to the SAME field `view("statusline")` answers -
    /// proven identical, never a second derivation.
    #[test]
    fn statusline_op_matches_view_statusline() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[{"type":"UnitStarted","data":{"id":"u1"},"position":1}]}"#,
        );
        let direct = call(&mut s, "statusline", "{}");
        let via_view = call(&mut s, "view", r#"{"name":"statusline"}"#);
        assert_eq!(
            direct["statusline"], via_view["statusline"],
            "{direct:?} {via_view:?}"
        );
    }

    /// `map_hit` before any `map_build` is the SAME "call map_build first" error reply
    /// `map_frame` already answers - never a panic on a `None` map.
    #[test]
    fn map_hit_before_map_build_answers_an_error_reply() {
        let mut s = ConsoleSession::new();
        let v = call(&mut s, "map_hit", "{}");
        assert!(v.get("error").is_some(), "{v:?}");
    }

    /// A `graph_load`ed + `map_build`-built session with one district, two entities, one CALLS
    /// edge between them (worktree.rs::spawn_worktree -> worktree.rs::remove_worktree) - the
    /// shared fixture every `map_hit`/`graph_query` `map_*`-kind test below builds on, so each
    /// test's own assertions stay about the OP's wiring, not about re-deriving a fixture graph.
    fn built_map_session() -> ConsoleSession {
        use rigger_domain::contextgraph::{
            Edge, Graph, Node, KIND_CODE_ENTITY, REL_CALLS, REL_IN_COMMUNITY, TIER_EXTRACTED,
        };
        use rigger_domain::eventstore::Position;
        let code = |id: &str, name: &str| Node {
            id: id.to_string(),
            kind: KIND_CODE_ENTITY.to_string(),
            attrs: [
                ("name".to_string(), name.to_string()),
                ("kind".to_string(), "function".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let membership = |id: &str| Edge {
            from: id.to_string(),
            to: "community/1/0".to_string(),
            rel: REL_IN_COMMUNITY.into(),
            valid_from: 0,
            valid_to: None,
            source: Position::default(),
            tier: TIER_EXTRACTED.into(),
        };
        let g = Graph {
            nodes: vec![
                code("src/worktree.rs::spawn_worktree", "spawn_worktree"),
                code("src/worktree.rs::remove_worktree", "remove_worktree"),
            ],
            edges: vec![
                membership("src/worktree.rs::spawn_worktree"),
                membership("src/worktree.rs::remove_worktree"),
                Edge {
                    from: "src/worktree.rs::spawn_worktree".to_string(),
                    to: "src/worktree.rs::remove_worktree".to_string(),
                    rel: REL_CALLS.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: Position::default(),
                    tier: TIER_EXTRACTED.into(),
                },
            ],
        };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());
        call(&mut s, "map_build", r#"{"w":800,"h":600}"#);
        s
    }

    /// `map_hit` at the exact screen position `map_frame` itself just placed an entity's dot
    /// answers that SAME entity - proven by comparing against `console::map::hit`'s own direct
    /// answer for the identical camera/point, never a hardcoded id.
    #[test]
    fn map_hit_answers_the_entity_the_click_landed_on() {
        let mut s = built_map_session();
        let frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        let entity = &frame["entities"][0];
        let x = entity["x"].as_f64().unwrap();
        let y = entity["y"].as_f64().unwrap();
        let v = call(
            &mut s,
            "map_hit",
            &format!(r#"{{"zoom":0,"x":{x},"y":{y}}}"#),
        );
        assert_eq!(v["hit"], "entity", "{v:?}");
        assert_eq!(v["id"], entity["id"].clone(), "{v:?}");
    }

    /// A click nowhere near anything answers `{"hit": "none"}`, never an error and never a
    /// fabricated id.
    #[test]
    fn map_hit_of_empty_space_answers_hit_none() {
        let mut s = built_map_session();
        let v = call(&mut s, "map_hit", r#"{"zoom":0,"x":-1.0e9,"y":-1.0e9}"#);
        assert_eq!(v["hit"], "none", "{v:?}");
    }

    /// A malformed `map_hit` input is an error reply, never a panic - the SAME per-parsing-op
    /// discipline the other real ops already keep.
    #[test]
    fn map_hit_answers_an_error_reply_on_malformed_input() {
        let mut s = ConsoleSession::new();
        let v = call(&mut s, "map_hit", "not json");
        assert!(v.get("error").is_some(), "{v:?}");
    }

    /// Every `map_*` `graph_query` kind before `map_build` is the same "call map_build first"
    /// error reply - proven once across all eight, mirroring
    /// `malformed_input_answers_with_an_error_reply_for_every_parsing_op`'s own uniform-property
    /// pattern.
    #[test]
    fn graph_query_map_kinds_before_map_build_answer_with_an_error_reply() {
        for kind in [
            "map_landmarks",
            "map_bridges",
            "map_argued_about",
            "map_changing",
            "map_search",
            "map_fit_whole",
            "map_fit_district",
            "map_fit_entity",
        ] {
            let mut s = ConsoleSession::new();
            let v = call(
                &mut s,
                "graph_query",
                &format!(r#"{{"kind":"{kind}","params":{{}}}}"#),
            );
            assert!(v.get("error").is_some(), "kind {kind:?}: {v:?}");
        }
    }

    /// `graph_query`'s `map_landmarks` kind answers the SAME candidates `console::map::landmarks`
    /// itself returns for the identical model - proven via the real session/dispatch path, not
    /// just the library call.
    #[test]
    fn graph_query_map_landmarks_matches_the_librarys_own_result() {
        let mut s = built_map_session();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_landmarks","params":{"limit":5}}"#,
        );
        let candidates = v["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 2, "{v:?}");
        let direct = console::map::landmarks(s.map.as_ref().unwrap(), 5);
        assert_eq!(candidates[0]["id"], direct[0].id, "{v:?}");
    }

    /// `graph_query`'s `map_bridges` kind: the fixture's two entities are in the SAME (only)
    /// district, so neither has a cross-district edge - the candidate list must be empty, not
    /// merely non-erroring.
    #[test]
    fn graph_query_map_bridges_is_empty_when_nothing_crosses_a_district() {
        let mut s = built_map_session();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_bridges","params":{}}"#,
        );
        assert_eq!(v["candidates"], serde_json::json!([]), "{v:?}");
    }

    /// `graph_query`'s `map_changing` kind: empty `touched` answers an empty list (Design's own
    /// EMPTY-STATE); a `touched` naming one of the fixture's own entities answers exactly that
    /// one.
    #[test]
    fn graph_query_map_changing_filters_to_the_callers_own_touched_list() {
        let mut s = built_map_session();
        let empty = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_changing","params":{}}"#,
        );
        assert_eq!(empty["candidates"], serde_json::json!([]), "{empty:?}");

        let filled = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_changing","params":{"touched":["src/worktree.rs::spawn_worktree"]}}"#,
        );
        let candidates = filled["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 1, "{filled:?}");
        assert_eq!(
            candidates[0]["id"], "src/worktree.rs::spawn_worktree",
            "{filled:?}"
        );
    }

    /// `graph_query`'s `map_argued_about` kind reads live `KIND_FINDING`/`REL_ABOUT` edges
    /// straight off `session.graph` (never a second copy) - proven by loading a graph that
    /// carries a finding pinned to one of the fixture's own entities.
    #[test]
    fn graph_query_map_argued_about_reads_pinned_findings_from_the_loaded_graph() {
        use rigger_domain::contextgraph::{
            Edge, Graph, Node, KIND_CODE_ENTITY, KIND_FINDING, REL_ABOUT, REL_IN_COMMUNITY,
            TIER_EXTRACTED,
        };
        use rigger_domain::eventstore::Position;
        let code = |id: &str, name: &str| Node {
            id: id.to_string(),
            kind: KIND_CODE_ENTITY.to_string(),
            attrs: [
                ("name".to_string(), name.to_string()),
                ("kind".to_string(), "function".to_string()),
            ]
            .into_iter()
            .collect(),
        };
        let g = Graph {
            nodes: vec![
                code("src/worktree.rs::spawn_worktree", "spawn_worktree"),
                Node {
                    id: "f1".to_string(),
                    kind: KIND_FINDING.to_string(),
                    attrs: Default::default(),
                },
            ],
            edges: vec![
                Edge {
                    from: "src/worktree.rs::spawn_worktree".to_string(),
                    to: "community/1/0".to_string(),
                    rel: REL_IN_COMMUNITY.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: Position::default(),
                    tier: TIER_EXTRACTED.into(),
                },
                Edge {
                    from: "f1".to_string(),
                    to: "src/worktree.rs::spawn_worktree".to_string(),
                    rel: REL_ABOUT.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: Position::default(),
                    tier: TIER_EXTRACTED.into(),
                },
            ],
        };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());
        call(&mut s, "map_build", r#"{"w":800,"h":600}"#);

        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_argued_about","params":{}}"#,
        );
        let candidates = v["candidates"].as_array().unwrap();
        assert_eq!(candidates.len(), 1, "{v:?}");
        assert_eq!(
            candidates[0]["id"], "src/worktree.rs::spawn_worktree",
            "{v:?}"
        );
    }

    /// `graph_query`'s `map_search` kind answers hits matching the fixture's own entity name,
    /// carrying kind and degree - and an empty query answers no hits.
    #[test]
    fn graph_query_map_search_matches_by_name() {
        let mut s = built_map_session();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_search","params":{"query":"spawn"}}"#,
        );
        let hits = v["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1, "{v:?}");
        assert_eq!(hits[0]["id"], "src/worktree.rs::spawn_worktree", "{v:?}");

        let empty = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_search","params":{"query":""}}"#,
        );
        assert_eq!(empty["hits"], serde_json::json!([]), "{empty:?}");
    }

    /// `graph_query`'s `map_fit_whole` kind answers the SAME camera
    /// `console::map::fit_whole_map` itself returns for the built model - the full-extent
    /// sentinel (`zoom: 0`) centred on the model's own bounds.
    #[test]
    fn graph_query_map_fit_whole_matches_the_librarys_own_result() {
        let mut s = built_map_session();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_fit_whole","params":{}}"#,
        );
        let direct = console::map::fit_whole_map(s.map.as_ref().unwrap());
        assert_eq!(v["cx"].as_f64(), Some(direct.cx), "{v:?}");
        assert_eq!(v["cy"].as_f64(), Some(direct.cy), "{v:?}");
        assert_eq!(v["zoom"].as_f64(), Some(direct.zoom), "{v:?}");
    }

    /// `graph_query`'s `map_fit_district` kind answers the SAME camera
    /// `console::map::fit_district` itself returns for the fixture's own (only) district, using
    /// the session's own `map_build`-fixed viewport - and an unknown purpose is an error reply,
    /// never a panic.
    #[test]
    fn graph_query_map_fit_district_matches_the_librarys_own_result() {
        let mut s = built_map_session();
        let purpose = s.map.as_ref().unwrap().districts[0].purpose.clone();
        let v = call(
            &mut s,
            "graph_query",
            &format!(r#"{{"kind":"map_fit_district","params":{{"purpose":"{purpose}"}}}}"#),
        );
        let direct =
            console::map::fit_district(s.map.as_ref().unwrap(), 800.0, 600.0, &purpose).unwrap();
        assert_eq!(v["cx"].as_f64(), Some(direct.cx), "{v:?}");
        assert_eq!(v["cy"].as_f64(), Some(direct.cy), "{v:?}");
        assert_eq!(v["zoom"].as_f64(), Some(direct.zoom), "{v:?}");

        let unknown = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_fit_district","params":{"purpose":"no-such-district"}}"#,
        );
        assert!(unknown.get("error").is_some(), "{unknown:?}");
    }

    /// `graph_query`'s `map_fit_entity` kind (round 2) answers the SAME camera
    /// `console::map::fit_entity` itself returns for the fixture's own entity, using the
    /// session's own `map_build`-fixed viewport - and an unknown id is an error reply, never a
    /// panic, mirroring `map_fit_district`'s own success/error shape exactly.
    #[test]
    fn graph_query_map_fit_entity_matches_the_librarys_own_result() {
        let mut s = built_map_session();
        let id = s.map.as_ref().unwrap().entities[0].id.clone();
        let v = call(
            &mut s,
            "graph_query",
            &format!(r#"{{"kind":"map_fit_entity","params":{{"id":"{id}"}}}}"#),
        );
        let direct = console::map::fit_entity(s.map.as_ref().unwrap(), 800.0, 600.0, &id).unwrap();
        assert_eq!(v["cx"].as_f64(), Some(direct.cx), "{v:?}");
        assert_eq!(v["cy"].as_f64(), Some(direct.cy), "{v:?}");
        assert_eq!(v["zoom"].as_f64(), Some(direct.zoom), "{v:?}");

        let unknown = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_fit_entity","params":{"id":"no-such-entity"}}"#,
        );
        assert!(unknown.get("error").is_some(), "{unknown:?}");
    }

    /// `graph_query`'s `map_legend` kind (spec 84 criterion 3) answers the SAME rows
    /// `console::map::legend` itself returns, on a completely FRESH session - no `graph_load`,
    /// no `map_build` - proving the legend needs neither, unlike every other `map_*` kind above.
    #[test]
    fn graph_query_map_legend_matches_the_librarys_own_result_on_a_fresh_session() {
        let mut s = ConsoleSession::new();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"map_legend","params":{}}"#,
        );
        let entries = v["entries"].as_array().expect("{v:?}");
        let direct = console::map::legend();
        assert_eq!(entries.len(), direct.len(), "{v:?}");
        for (wired, row) in entries.iter().zip(direct.iter()) {
            assert_eq!(wired["id"], row.id, "{v:?}");
            assert_eq!(wired["treatment"], row.treatment, "{v:?}");
        }
    }

    /// `map_build`/`map_frame` before any `graph_load` are error replies, never a panic on a
    /// `None` graph/map - the same "call the loader first" contract `graph_query` already keeps.
    #[test]
    fn map_build_and_map_frame_before_graph_load_answer_with_an_error_reply() {
        let mut s = ConsoleSession::new();
        let build = call(&mut s, "map_build", r#"{"w":800,"h":600}"#);
        assert!(build.get("error").is_some(), "{build:?}");
        let frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(frame.get("error").is_some(), "{frame:?}");
    }

    /// A `graph_load`ed graph with a live community membership, then `map_build`, answers real
    /// district/entity counts - not the spec-93 stub. `map_frame` with no prior `map_build` still
    /// errors even once a graph is loaded (the two calls are independently gated).
    #[test]
    fn map_build_answers_real_district_and_entity_counts_from_the_loaded_graph() {
        use rigger_domain::contextgraph::{
            Edge, Graph, Node, KIND_CODE_ENTITY, REL_IN_COMMUNITY, TIER_EXTRACTED,
        };
        use rigger_domain::eventstore::Position;
        let g = Graph {
            nodes: vec![Node {
                id: "src/worktree.rs::spawn_worktree".to_string(),
                kind: KIND_CODE_ENTITY.to_string(),
                attrs: [
                    ("name".to_string(), "spawn_worktree".to_string()),
                    ("kind".to_string(), "function".to_string()),
                ]
                .into_iter()
                .collect(),
            }],
            edges: vec![Edge {
                from: "src/worktree.rs::spawn_worktree".to_string(),
                to: "community/1/0".to_string(),
                rel: REL_IN_COMMUNITY.into(),
                valid_from: 0,
                valid_to: None,
                source: Position::default(),
                tier: TIER_EXTRACTED.into(),
            }],
        };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());

        let frame_before_build = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(
            frame_before_build.get("error").is_some(),
            "map_frame must still error before its OWN map_build call: {frame_before_build:?}"
        );

        let build = call(&mut s, "map_build", r#"{"w":800,"h":600}"#);
        assert_eq!(build["ok"], true, "{build:?}");
        assert_eq!(build["districts"], 1, "{build:?}");
        assert_eq!(build["entities"], 1, "{build:?}");

        let frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(frame.get("error").is_none(), "{frame:?}");
        assert_eq!(frame["districts"].as_array().unwrap().len(), 1, "{frame:?}");
        let entities = frame["entities"].as_array().unwrap();
        assert_eq!(entities.len(), 1, "{frame:?}");
        assert_eq!(entities[0]["name"], "spawn_worktree", "{frame:?}");
    }

    /// A same-session `graph_load` reload invalidates the PRIOR `map_build`: `map_frame` must go
    /// back to the "no map built" error until the caller calls `map_build` again against the new
    /// graph (adv-u84c1-map-stale-after-graph-reload) - the page re-fetches the graph payload per
    /// index stamp while the session persists (docs/architecture-addendum-mission-control.md's
    /// own "THE GRAPH PAYLOAD" note), so silently answering the pre-reload model would be wrong,
    /// not merely stale-looking. A fresh `map_build` after the reload still answers real counts
    /// from the NEW graph, proving the session's viewport also reset rather than merely erroring.
    #[test]
    fn map_frame_errors_again_after_a_graph_reload_until_map_build_runs_again() {
        use rigger_domain::contextgraph::{
            Edge, Graph, Node, KIND_CODE_ENTITY, REL_IN_COMMUNITY, TIER_EXTRACTED,
        };
        use rigger_domain::eventstore::Position;
        let one_entity_graph = |fn_name: &str| {
            let g = Graph {
                nodes: vec![Node {
                    id: format!("src/worktree.rs::{fn_name}"),
                    kind: KIND_CODE_ENTITY.to_string(),
                    attrs: [
                        ("name".to_string(), fn_name.to_string()),
                        ("kind".to_string(), "function".to_string()),
                    ]
                    .into_iter()
                    .collect(),
                }],
                edges: vec![Edge {
                    from: format!("src/worktree.rs::{fn_name}"),
                    to: "community/1/0".to_string(),
                    rel: REL_IN_COMMUNITY.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: Position::default(),
                    tier: TIER_EXTRACTED.into(),
                }],
            };
            serde_json::to_vec(&g).unwrap()
        };
        let mut s = ConsoleSession::new();

        let first = one_entity_graph("spawn_worktree");
        call(&mut s, "graph_load", std::str::from_utf8(&first).unwrap());
        let build = call(&mut s, "map_build", r#"{"w":800,"h":600}"#);
        assert_eq!(build["ok"], true, "{build:?}");
        let frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(frame.get("error").is_none(), "{frame:?}");

        // Reload, same session - no map_build in between.
        let second = one_entity_graph("reap_terminate");
        let reload = call(&mut s, "graph_load", std::str::from_utf8(&second).unwrap());
        assert_eq!(reload["ok"], true, "{reload:?}");

        let stale_frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(
            stale_frame.get("error").is_some(),
            "map_frame must error after a reload with no map_build yet, never silently answer \
             the pre-reload model: {stale_frame:?}"
        );

        let rebuild = call(&mut s, "map_build", r#"{"w":800,"h":600}"#);
        assert_eq!(rebuild["ok"], true, "{rebuild:?}");
        let fresh_frame = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        assert!(fresh_frame.get("error").is_none(), "{fresh_frame:?}");
        let entities = fresh_frame["entities"].as_array().unwrap();
        assert_eq!(entities.len(), 1, "{fresh_frame:?}");
        assert_eq!(entities[0]["name"], "reap_terminate", "{fresh_frame:?}");
    }

    /// `map_frame` at a higher zoom answers a strictly larger entities array than the full-extent
    /// (zoom 0) frame of the SAME built model - proving the ABI wiring carries the map engine's
    /// own monotonic-zoom property (pinned directly against the model in `console::map`'s own
    /// tests) through the wire, not just in the pure function.
    #[test]
    fn map_frame_zooming_in_answers_more_entities_through_the_wire() {
        use rigger_domain::contextgraph::{
            Edge, Graph, Node, KIND_CODE_ENTITY, REL_IN_COMMUNITY, TIER_EXTRACTED,
        };
        use rigger_domain::eventstore::Position;
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for d in 0..6 {
            for m in 0..14 {
                let id = format!("src/worktree.rs::f_{d}_{m}");
                nodes.push(Node {
                    id: id.clone(),
                    kind: KIND_CODE_ENTITY.to_string(),
                    attrs: [
                        ("name".to_string(), format!("f_{d}_{m}")),
                        ("kind".to_string(), "function".to_string()),
                    ]
                    .into_iter()
                    .collect(),
                });
                edges.push(Edge {
                    from: id,
                    to: format!("community/1/{d}"),
                    rel: REL_IN_COMMUNITY.into(),
                    valid_from: 0,
                    valid_to: None,
                    source: Position::default(),
                    tier: TIER_EXTRACTED.into(),
                });
            }
        }
        let g = Graph { nodes, edges };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());
        call(&mut s, "map_build", r#"{"w":1200,"h":800}"#);

        let out = call(&mut s, "map_frame", r#"{"zoom":0}"#);
        let in_ = call(&mut s, "map_frame", r#"{"zoom":6}"#);
        let out_n = out["entities"].as_array().unwrap().len();
        let in_n = in_["entities"].as_array().unwrap().len();
        assert!(
            in_n > out_n,
            "zooming in through the wire must strictly increase the entities array: {out_n} vs {in_n}"
        );
    }

    /// A malformed `map_build`/`map_frame` input is an error reply, never a panic - the SAME
    /// per-parsing-op discipline `malformed_input_answers_with_an_error_reply_for_every_parsing_op`
    /// already proves for the other six parsing ops.
    #[test]
    fn map_build_and_map_frame_answer_with_an_error_reply_on_malformed_input() {
        let mut s = ConsoleSession::new();
        let build = call(&mut s, "map_build", "not json");
        assert!(build.get("error").is_some(), "{build:?}");
        let frame = call(&mut s, "map_frame", "not json");
        assert!(frame.get("error").is_some(), "{frame:?}");
    }

    /// `palette_commands` (spec 94 c4, THE PALETTE) answers the SAME entry list
    /// `console::palette_commands` itself returns for the session's accumulated event
    /// log - not a second, independently-derived copy - proven with a real recorded agent. Malformed input degrades to the
    /// live head (like an omitted `position`), never an `{"error": ...}` reply - see
    /// `PaletteCommandsInput`'s own doc.
    #[test]
    fn palette_commands_answers_console_palette_commands_own_entries() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitStarted","data":{"id":"u1"},"position":1},
                {"type":"SpawnRequested","data":{"id":"u1/implementer#0","unit":"u1","stage":"implement","prompt":"do it"},"position":2}
            ]}"#,
        );
        let v = call(&mut s, "palette_commands", "not json");
        let commands = v["commands"].as_array().expect("{v:?}");
        assert!(
            commands
                .iter()
                .any(|c| c["kind"] == "view" && c["id"] == "fleet"),
            "{commands:?}"
        );
        assert!(
            commands
                .iter()
                .any(|c| c["kind"] == "agent" && c["id"] == "u1/implementer#0"),
            "{commands:?}"
        );
        assert!(commands.iter().any(|c| c["kind"] == "live"), "{commands:?}");
        assert!(
            commands.iter().any(|c| c["kind"] == "replay"),
            "{commands:?}"
        );
    }

    /// `palette_commands` degrades on a malformed `SpawnRequested` in the session's own
    /// accumulated log - CONSTRAINTS WALK: "An older run lacking a field - the fold
    /// renders the blank, never fails" - so the reply stays a real, non-empty
    /// `{"commands": [...]}` with the eight views/live/replay entries intact and only the
    /// bad spawn's own agent row missing, never an `{"error": ...}` reply.
    #[test]
    fn palette_commands_omits_only_a_malformed_recorded_spawns_agent_row() {
        let mut s = ConsoleSession::new();
        s.events.push(rigger_domain::eventstore::Event::new(
            "SpawnRequested",
            b"not json".to_vec(),
        ));
        let v = call(&mut s, "palette_commands", "{}");
        assert!(v.get("error").is_none(), "{v:?}");
        let commands = v["commands"].as_array().expect("{v:?}");
        assert!(
            commands
                .iter()
                .any(|c| c["kind"] == "view" && c["id"] == "fleet"),
            "{commands:?}"
        );
        assert!(commands.iter().any(|c| c["kind"] == "live"), "{commands:?}");
        assert!(
            commands.iter().any(|c| c["kind"] == "replay"),
            "{commands:?}"
        );
        assert!(
            !commands.iter().any(|c| c["kind"] == "agent"),
            "a malformed spawn must never produce an agent row: {commands:?}"
        );
    }

    /// `palette_commands` given an explicit `position` lists the agents recorded by that position
    /// and no later one: `u2`'s spawn is recorded AFTER the requested position, so a correct reply omits it (spec 94
    /// Goal: "one page whose every view is the state of the run after N events"). The explicit
    /// `position` argument alone decides it, with no preceding `fold_at` call at all - see
    /// `palette_commands_answers_the_scrubbed_window_even_after_a_live_push_races_it`
    /// below for the race an ambient cursor could not survive.
    #[test]
    fn palette_commands_scopes_the_agents_to_its_explicit_position() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitStarted","data":{"id":"u1"},"position":1},
                {"type":"SpawnRequested","data":{"id":"u1/implementer#0","unit":"u1","stage":"implement","prompt":"do it"},"position":2},
                {"type":"UnitStarted","data":{"id":"u2"},"position":3},
                {"type":"SpawnRequested","data":{"id":"u2/implementer#0","unit":"u2","stage":"implement","prompt":"do it"},"position":4}
            ]}"#,
        );

        // Ask for right after u1's own spawn, before u2 ever appears - no `fold_at` call at
        // all, just the explicit `position` argument.
        let v = call(&mut s, "palette_commands", r#"{"position":2}"#);
        let commands = v["commands"].as_array().expect("{v:?}");
        let agents: std::collections::BTreeSet<&str> = commands
            .iter()
            .filter(|c| c["kind"] == "agent")
            .map(|c| c["id"].as_str().expect("id"))
            .collect();
        assert_eq!(
            agents,
            std::collections::BTreeSet::from(["u1/implementer#0"]),
            "the agents must be those of the requested position, not of the full unscoped log: \
             {commands:?}"
        );

        // Asking for position 4 restores u2's spawn.
        let v = call(&mut s, "palette_commands", r#"{"position":4}"#);
        let commands = v["commands"].as_array().expect("{v:?}");
        assert!(
            commands
                .iter()
                .any(|c| c["kind"] == "agent" && c["id"] == "u2/implementer#0"),
            "{commands:?}"
        );
    }

    /// THE REQUIRED FIX's own proof (adj-u94c4-r4-verdict-reject-push-while-scrubbed-desync):
    /// (a) fold to a scrub position, (b) push a new event with NO intervening `fold_at`
    /// call, (c) assert `palette_commands` still answers the SCRUBBED window, not the live
    /// one, when called with that SAME explicit `position` - through the real dispatch ABI,
    /// mirroring `palette_commands_scopes_the_agents_to_its_explicit_position`
    /// above for the static case. Under the round-4 design this failed: `fold_push`
    /// unconditionally reset the ambient `session.cursor` to live, so a caller (like
    /// `openPalette`, which queries `palette_commands` with no `fold_at` of its own) that
    /// read it after this push silently got u2 - beyond the scrub position the page still
    /// visibly displayed. An explicit `position` argument cannot be raced this way: nothing
    /// but the argument itself decides the answer.
    #[test]
    fn palette_commands_answers_the_scrubbed_window_even_after_a_live_push_races_it() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitStarted","data":{"id":"u1"},"position":1},
                {"type":"SpawnRequested","data":{"id":"u1/implementer#0","unit":"u1","stage":"implement","prompt":"do it"},"position":2}
            ]}"#,
        );

        // (a) Scrub back to right after u1's own spawn.
        call(&mut s, "fold_at", r#"{"position":2}"#);

        // (b) A live event streams in - u2 and its own spawn - with NO intervening
        // `fold_at` call (exactly what `connectStream`'s push handler does while the page
        // is scrubbed: it calls `fold_push` unconditionally, then skips `render()`/
        // `fold_at` because `STATE.live` is false).
        call(
            &mut s,
            "fold_push",
            r#"{"type":"UnitStarted","data":{"id":"u2"},"position":3}"#,
        );
        call(
            &mut s,
            "fold_push",
            r#"{"type":"SpawnRequested","data":{"id":"u2/implementer#0","unit":"u2","stage":"implement","prompt":"do it"},"position":4}"#,
        );

        // (c) Ask `palette_commands` for the SAME position 2 the page still displays - it
        // must still exclude u2's spawn, not silently answer live.
        let v = call(&mut s, "palette_commands", r#"{"position":2}"#);
        let commands = v["commands"].as_array().expect("{v:?}");
        assert!(
            !commands
                .iter()
                .any(|c| c["kind"] == "agent" && c["id"] == "u2/implementer#0"),
            "an intervening live push must never leak a post-cursor agent into a \
             fixed-position palette_commands reply: {commands:?}"
        );
        assert!(
            commands
                .iter()
                .any(|c| c["kind"] == "agent" && c["id"] == "u1/implementer#0"),
            "the scrubbed window itself must still answer correctly: {commands:?}"
        );

        // The live head (no position argument) DOES see u2 - proving the push really
        // landed and this is a genuine scrub-vs-live distinction, not an inert push.
        let live = call(&mut s, "palette_commands", "{}");
        let live_commands = live["commands"].as_array().expect("{live:?}");
        assert!(
            live_commands
                .iter()
                .any(|c| c["kind"] == "agent" && c["id"] == "u2/implementer#0"),
            "the live head must see the pushed event: {live_commands:?}"
        );
    }

    /// `scrub_track` (spec 94 c3) answers the SAME marks/ticks `console::scrub_track`
    /// itself returns for the session's accumulated event log - not a second,
    /// independently-derived copy - proven with a real `UnitIntegrated` mark. Malformed
    /// input is accepted (`scrub_track` takes none): the op ignores its `input` entirely,
    /// like the map/legend ops that need no argument.
    #[test]
    fn scrub_track_answers_console_scrub_tracks_own_marks() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":1}
            ]}"#,
        );
        let v = call(&mut s, "scrub_track", "{}");
        let marks = v["marks"].as_array().expect("{v:?}");
        assert_eq!(marks.len(), 1, "{v:?}");
        assert_eq!(marks[0]["kind"], "integration", "{v:?}");
        assert_eq!(marks[0]["color"], "accent", "{v:?}");
        assert_eq!(marks[0]["tall"], true, "{v:?}");
        assert_eq!(marks[0]["position"], 1, "{v:?}");
        assert_eq!(v["ticks"], serde_json::json!([]), "{v:?}");
    }

    /// `fold_reset`'s wire events carry an OPTIONAL `recorded_at` (unix seconds) - additive
    /// to `d-u94c2-wire-event-shape`'s `{"type":..,"data":..,"position":..}` (never
    /// required: a caller that omits it, exactly like every snapshot recorded before this
    /// criterion, still folds and answers `scrub_track` with no ticks, never an error) - and
    /// `scrub_track`'s hour ticks read it straight through, proving the wire value actually
    /// reaches `Event::recorded_at`, not just a field this crate parses and discards.
    #[test]
    fn fold_reset_recorded_at_feeds_scrub_tracks_hour_ticks() {
        let mut s = ConsoleSession::new();
        call(
            &mut s,
            "fold_reset",
            r#"{"events":[
                {"type":"UnitStarted","data":{"id":"u1"},"position":1,"recorded_at":100},
                {"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":2,"recorded_at":4000}
            ]}"#,
        );
        let v = call(&mut s, "scrub_track", "{}");
        let ticks = v["ticks"].as_array().expect("{v:?}");
        assert_eq!(ticks.len(), 1, "{v:?}");
        assert_eq!(ticks[0]["position"], 2, "{v:?}");
    }

    /// `fold_reset`'s wire events carry an OPTIONAL `replay_key` (spec 312), by which the fold knows
    /// the verdict of a gate that waits for the run's end: a run that defers one reads done on the
    /// page once that verdict passed, and not by a verdict that says no key, nor by one of a piece,
    /// whose key or lack of one changes nothing.
    #[test]
    fn the_page_reads_a_run_done_once_its_end_of_run_gate_passed() {
        let run = r#"{"type":"DagRecorded","data":{"units":["u"],"deferred":["late"]},"position":1},
            {"type":"UnitStarted","data":{"id":"u"},"position":2},
            {"type":"UnitIntegrated","data":{"id":"u","commit":"abc"},"position":3}"#;
        let pass = |key: &str| {
            format!(
                r#",{{"type":"GateVerdict","data":{{"gate":"late","pass":true}},"position":4{key}}}"#
            )
        };
        // A piece's own verdict, one on the merged tree, a skip and one of a piece named `deferred`,
        // none of which is the run's end, each with its key or with none (spec 326).
        let of_pieces = |pass: bool, keyed: bool| {
            let keys = [
                "u/gate:late#0",
                "u/postmerge-gate:late#0",
                "u/gate-skip:late#0",
                "deferred/gate:late#0",
            ];
            let verdict = |(at, key): (usize, &str)| {
                let key = format!(r#","replay_key":"{key}""#);
                let key = if keyed { key } else { String::new() };
                format!(
                    r#",{{"type":"GateVerdict","data":{{"gate":"late","pass":{pass}}},"position":{}{key}}}"#,
                    5 + at
                )
            };
            keys.into_iter()
                .enumerate()
                .map(verdict)
                .collect::<String>()
        };
        let passed = pass(r#","replay_key":"deferred/gate:late""#);
        for (case, verdict, statusline) in [
            ("not run", String::new(), "- . 1/1 units . healthy"),
            ("no key", pass(""), "- . 1/1 units . healthy"),
            ("passed", passed.clone(), "- . 1/1 units . done"),
            (
                "pieces' passes",
                of_pieces(true, false),
                "- . 1/1 units . healthy",
            ),
            (
                "pieces' passes with their keys",
                of_pieces(true, true),
                "- . 1/1 units . healthy",
            ),
            (
                "pieces' fails after the pass",
                passed.clone() + &of_pieces(false, false),
                "- . 1/1 units . done",
            ),
            (
                "pieces' fails after the pass, with their keys",
                passed + &of_pieces(false, true),
                "- . 1/1 units . done",
            ),
        ] {
            let mut s = ConsoleSession::new();
            let v = call(
                &mut s,
                "fold_reset",
                &format!(r#"{{"events":[{run}{verdict}]}}"#),
            );
            assert_eq!(v["statusline"], statusline, "{case}: {v}");
        }
    }

    /// A wire event's `stages`, which a record that pins the run's definition is sent with, and a
    /// verdict's `replay_key` both reach the event the core folds (spec 326): a pin that holds no
    /// stages on record is told apart from a record that pins nothing, which has no such key.
    #[test]
    fn the_stages_in_force_and_a_verdicts_key_reach_the_event_the_core_folds() {
        let stages = r#"[{"name":"build","needs":[],"fans_out":true,"gates":["style","build"]}]"#;
        for (case, type_, said, key) in [
            ("a pin", "RunStarted", Some(stages), None),
            ("a pin that holds none", "DecisionMade", Some("null"), None),
            ("no pin", "DecisionMade", None, None),
            ("a verdict", "GateVerdict", None, Some("u/gate:style#0")),
        ] {
            let mut sent = serde_json::json!({ "type": type_ });
            for (name, value) in [(META_STAGES, said), ("replay_key", key)] {
                if let Some(value) = value {
                    sent[name] = serde_json::json!(value);
                }
            }
            let sent: WireEvent = serde_json::from_str(&sent.to_string()).unwrap();
            let read = sent.into_event();
            let read = [META_STAGES, META_REPLAY_KEY].map(|name| read.meta.get(name).cloned());
            assert_eq!(
                read,
                [said, key].map(|value| value.map(str::to_string)),
                "{case}"
            );
        }
    }

    /// `fold_reset`'s wire events carry an OPTIONAL `spawn`, the record's spawn stamp, and its
    /// input an OPTIONAL `asked_before`, the records of questions from before the run (spec 202):
    /// a builder's claim stamped by its spawn holds that spawn's piece, so a piece handed back
    /// while the claim holds it reads on the page as handed back for its question, asked in the
    /// feed or before the run, through every later push and scrub; the same claim unstamped holds
    /// no piece, nor does one on a question the page is given nowhere, and the piece reads as
    /// escalated.
    #[test]
    fn the_page_reads_a_piece_a_stamped_claim_holds_as_handed_back_for_its_question() {
        let question = r#"{"type":"DecisionMade","position":1,"data":{"id":"q-1","summary":"wait?",
            "question":{"spec":"specs/x.md","quote":"holds no work","recommends":"go on",
            "choices":[{"choice":"wait","leads_to":"the piece stops"},
                       {"choice":"go on","leads_to":"the piece lands"}]}}}"#;
        let run = r#"{"type":"RunStarted","data":{"run":"r1"},"position":2},
            {"type":"UnitStarted","data":{"id":"u"},"position":3}"#;
        let escalated = r#"{"type":"UnitEscalated","data":{"id":"u"},"position":5}"#;
        let later = r#"{"type":"DecisionMade","data":{"id":"d-1","summary":"go on"},"position":6}"#;
        let stamped = r#","spawn":"u/implementer#0""#;
        let waits = "handed back for question q-1 (left: q-1); any answer sends it back to be \
                     worked on once every question that holds it has one, and dropping it means \
                     changing the spec and starting a new run";
        let (waiting, escalated_plainly) = (
            (format!("u: {waits}"), waits),
            (
                "u: escalated (awaiting a human)".to_string(),
                "escalated after exhausting remediation",
            ),
        );
        // (the case, the feed's head, what is asked before the run, the claim's stamp, how the
        // piece reads: its blocker line and its dock detail)
        for (case, head, before, stamp, (blocker, detail)) in [
            ("asked in the feed", question, "", stamped, waiting.clone()),
            (
                "the claim unstamped",
                question,
                "",
                "",
                escalated_plainly.clone(),
            ),
            ("asked before the run", "", question, stamped, waiting),
            ("given nowhere", "", "", stamped, escalated_plainly),
        ] {
            let claim = format!(
                r#"{{"type":"DecisionMade","position":4{stamp},"data":{{"id":"c-1","claim":
                {{"question":"q-1","ground":"harm","harm":"every stored row is dropped"}}}}}}"#
            );
            let feed = [head, run, claim.as_str(), escalated].join(",");
            let feed = feed.trim_start_matches(',');
            let input = format!(r#"{{"events":[{feed}],"asked_before":[{before}]}}"#);
            let mut s = ConsoleSession::new();
            let want = (
                serde_json::json!([blocker]),
                serde_json::json!([{"kind": "escalated", "unit": "u", "subject": "u", "detail": detail}]),
            );
            for (op, v) in [
                ("fold_reset", call(&mut s, "fold_reset", &input)),
                ("fold_push", call(&mut s, "fold_push", later)),
                ("fold_at", call(&mut s, "fold_at", r#"{"position":5}"#)),
            ] {
                let got = (v["blockers"].clone(), v["dock"].clone());
                assert_eq!(got, want, "{case}, {op}: {v}");
            }
            let theater = call(
                &mut s,
                "view",
                r#"{"name":"theater","position":5,"stages":[]}"#,
            );
            let state = theater["unplaced"][0]["state"].as_str();
            let line = want.0[0].as_str().and_then(|line| line.strip_prefix("u: "));
            assert_eq!(state, line, "{case}, the Theater: {theater}");
        }
    }

    /// A PAGE FOLDS WHAT OTHER RUNS RECORDED OF QUESTIONS IN ITS PLACE ON THE LOG (spec 215): given a
    /// builder's claim that holds `u` for a question asked in the run, and what another clone's run, its
    /// `u` and that one's builder of one name with this run's, recorded since, given with the snapshot or
    /// pushed as it lands, then its answer answers the question from its own position on and not at one
    /// before it, however often it is given, and its claim holds nothing of this run.
    #[test]
    fn the_page_reads_another_runs_answer_from_its_place_on_and_its_claim_as_that_runs() {
        let of_a = r#""run":"r1","clone":"/work/a","host":"host""#;
        let of_b = r#""run":"r2","clone":"/work/b","host":"host""#;
        let claim = |id: &str, position: u64, of: &str| {
            format!(
                r#"{{"type":"DecisionMade","position":{position},"spawn":"u/implementer#0",{of},
                "data":{{"id":"{id}","claim":{{"question":"q-1","ground":"harm","harm":"rows go"}}}}}}"#
            )
        };
        let question = format!(
            r#"{{"type":"DecisionMade","position":3,{of_a},"data":{{"id":"q-1","summary":"wait?",
            "question":{{"spec":"specs/x.md","quote":"holds no work","recommends":"go on",
            "choices":[{{"choice":"wait","leads_to":"the piece stops"}},
                       {{"choice":"go on","leads_to":"the piece lands"}}]}}}}}}"#
        );
        let started =
            format!(r#"{{"type":"RunStarted","data":{{"run":"r1"}},"position":1,{of_a}}}"#);
        let unit = r#"{"type":"UnitStarted","data":{"id":"u"},"position":2}"#;
        let escalated = r#"{"type":"UnitEscalated","data":{"id":"u"},"position":6}"#;
        let answer = format!(
            r#"{{"type":"DecisionMade","position":7,{of_b},
            "data":{{"id":"a-1","answer":{{"question":"q-1","says":"go on"}}}}}}"#
        );
        let waits = "u: handed back for question q-1 (left: q-1); any answer sends it back to be \
                     worked on once every question that holds it has one, and dropping it means \
                     changing the spec and starting a new run";
        let answered =
            "u: handed back for question q-1 (left: none), answered by no name given (q-1)";
        let plainly = "u: escalated (awaiting a human)";
        let (ours, theirs) = (claim("c-a", 4, of_a), claim("c-b", 5, of_b));
        // (the case, the claims of the run, what the snapshot gives of other runs, what is pushed, how
        // the piece reads at the head and at the position before the last)
        let rows = [
            (
                "answered in the snapshot",
                &*ours,
                &*answer,
                "",
                answered,
                waits,
            ),
            ("answered since", &*ours, "", &*answer, answered, waits),
            (
                "answered in both",
                &*ours,
                &*answer,
                &*answer,
                answered,
                waits,
            ),
            (
                "claimed by the other alone",
                "",
                &*theirs,
                "",
                plainly,
                plainly,
            ),
        ];
        for (case, claims, given, pushed, head, before) in rows {
            let feed = [&*started, unit, &*question, claims, escalated];
            let feed: Vec<&str> = feed.into_iter().filter(|event| !event.is_empty()).collect();
            let input = format!(
                r#"{{"events":[{}],"asked_before":[{given}]}}"#,
                feed.join(",")
            );
            let mut s = ConsoleSession::new();
            let mut v = call(&mut s, "fold_reset", &input);
            if !pushed.is_empty() {
                v = call(&mut s, "fold_push", pushed);
            }
            assert_eq!(v["blockers"], serde_json::json!([head]), "{case}: {v}");
            for (at, reads) in [(7, head), (6, before)] {
                let v = call(&mut s, "fold_at", &format!(r#"{{"position":{at}}}"#));
                assert_eq!(
                    v["blockers"],
                    serde_json::json!([reads]),
                    "{case}, at {at}: {v}"
                );
            }
        }
    }

    /// `scrub_track` on a completely fresh session (no `fold_reset` yet) answers an empty
    /// track, never an error - mirroring `map_legend`'s "needs nothing loaded" shape rather
    /// than the map ops' "call the loader first" error contract, since an empty event log
    /// is a legitimate (if boring) state, not a caller mistake.
    #[test]
    fn scrub_track_on_a_fresh_session_answers_an_empty_track() {
        let mut s = ConsoleSession::new();
        let v = call(&mut s, "scrub_track", "{}");
        assert_eq!(v, serde_json::json!({"marks": [], "ticks": []}), "{v:?}");
    }

    /// `fold_at` answers the fold as of position N for EVERY N the session's log spans
    /// (spec 94 c3's own "for every N" wording) - not just one hand-picked position -
    /// proven by scrubbing every position from 0 through the head and comparing each
    /// answer against an independent `console::fold` over the same prefix.
    #[test]
    fn fold_at_answers_every_position_from_zero_through_the_head() {
        let mut s = ConsoleSession::new();
        let events_json = r#"{"events":[
            {"type":"UnitStarted","data":{"id":"u1"},"position":2},
            {"type":"UnitStarted","data":{"id":"u2"},"position":5},
            {"type":"UnitIntegrated","data":{"id":"u1","commit":"abc"},"position":7},
            {"type":"UnitEscalated","data":{"id":"u2"},"position":9}
        ]}"#;
        call(&mut s, "fold_reset", events_json);
        let full_events: Vec<rigger_domain::eventstore::Event> = vec![
            rigger_domain::eventstore::Event::new("UnitStarted", br#"{"id":"u1"}"#.to_vec()),
            rigger_domain::eventstore::Event::new("UnitStarted", br#"{"id":"u2"}"#.to_vec()),
            rigger_domain::eventstore::Event::new(
                "UnitIntegrated",
                br#"{"id":"u1","commit":"abc"}"#.to_vec(),
            ),
            rigger_domain::eventstore::Event::new("UnitEscalated", br#"{"id":"u2"}"#.to_vec()),
        ];
        let positions = [2u64, 5, 7, 9];
        let mut with_positions: Vec<rigger_domain::eventstore::Event> = full_events;
        for (e, p) in with_positions.iter_mut().zip(positions.iter()) {
            e.position = *p;
        }
        for n in 0..=10u64 {
            let want_events: Vec<&rigger_domain::eventstore::Event> =
                with_positions.iter().filter(|e| e.position <= n).collect();
            let want_events: Vec<rigger_domain::eventstore::Event> =
                want_events.into_iter().cloned().collect();
            let want = console::fold(&want_events, 0, Path::new("")).unwrap();
            let got = call(&mut s, "fold_at", &format!(r#"{{"position":{n}}}"#));
            assert_eq!(
                got["units"],
                serde_json::to_value(&want.units).unwrap(),
                "fold_at({n}) units mismatch: {got:?}"
            );
            assert_eq!(
                got["statusline"], want.statusline,
                "fold_at({n}) statusline mismatch: {got:?}"
            );
        }
    }

    /// EVERY FOLD NAMES THE RUN ITS STATUS LINE DESCRIBES (spec 308): the id as `rigger status`
    /// prints it and the spec as recorded, empty where the start records none, and no run at a
    /// moment before the first start. One that starts while the page is open is named from its
    /// start on, and the earlier one still at a moment before it.
    #[test]
    fn every_fold_names_the_run_its_status_line_describes() {
        let first = serde_json::json!({"id": "45426cd5-5ff", "spec": "specs/308-a.md"});
        let second = serde_json::json!({"id": "r2", "spec": ""});
        let none = serde_json::Value::Null;
        let given = r#"{"events":[
            {"type":"RunStarted","data":{"run":"45426cd5-5ff1-4d37-aa19-ad48090f84a5","spec":"specs/308-a.md"},"position":5},
            {"type":"UnitStarted","data":{"id":"u"},"position":6}
        ]}"#;
        let next = r#"{"type":"RunStarted","data":{"run":"r2"},"position":9}"#;
        let (of_first, of_none) = ("u . 0/1 units . working", "- . 0/0 units . healthy");
        let mut s = ConsoleSession::new();
        // (the operation, what it is given, the run it names, its status line)
        for (op, input, run, line) in [
            ("fold_reset", r#"{"events":[]}"#, &none, of_none),
            ("fold_reset", given, &first, of_first),
            ("fold_push", next, &second, of_none),
            ("fold_push", next, &second, of_none),
            ("fold_at", r#"{"position":4}"#, &none, of_none),
            ("fold_at", r#"{"position":5}"#, &first, of_none),
            ("fold_at", r#"{"position":8}"#, &first, of_first),
            ("fold_at", r#"{"position":9}"#, &second, of_none),
        ] {
            let v = call(&mut s, op, input);
            assert_eq!(v.get("run"), Some(run), "{op} {input}: {v}");
            assert_eq!(v["statusline"], line, "{op} {input}: {v}");
        }
    }

    /// `graph_query` before any `graph_load` is an error reply, never a panic on a `None`
    /// graph.
    #[test]
    fn graph_query_before_graph_load_answers_with_an_error_reply() {
        let mut s = ConsoleSession::new();
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"search","params":{"query":"x"}}"#,
        );
        assert!(v.get("error").is_some(), "{v:?}");
    }

    /// `graph_load` then `graph_query` answers the SAME result the library's own
    /// `contextgraph::query::graph_query` returns for the same graph and kind - proven via
    /// the `search` kind (no fixture-graph seed needed beyond a couple of nodes).
    #[test]
    fn graph_load_then_graph_query_answers_the_librarys_own_result() {
        use rigger_domain::contextgraph::{Graph, Node, KIND_FILE};
        let g = Graph {
            nodes: vec![Node {
                id: "src/a.rs".to_string(),
                kind: KIND_FILE.to_string(),
                attrs: Default::default(),
            }],
            edges: Vec::new(),
        };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        let loaded = call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());
        assert_eq!(loaded["nodes"], 1, "{loaded:?}");
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"search","params":{"query":"src/a.rs"}}"#,
        );
        let direct = graph_query(&g, "search", br#"{"query":"src/a.rs"}"#).unwrap();
        assert_eq!(v, direct, "{v:?} != {direct:?}");
    }

    /// `graph_query` for an unknown kind is an error reply, never a panic.
    #[test]
    fn graph_query_unknown_kind_answers_with_an_error_reply() {
        use rigger_domain::contextgraph::Graph;
        let g = Graph {
            nodes: Vec::new(),
            edges: Vec::new(),
        };
        let payload = serde_json::to_vec(&g).unwrap();
        let mut s = ConsoleSession::new();
        call(&mut s, "graph_load", std::str::from_utf8(&payload).unwrap());
        let v = call(
            &mut s,
            "graph_query",
            r#"{"kind":"no-such-kind","params":{}}"#,
        );
        assert!(v.get("error").is_some(), "{v:?}");
    }
}

/// THE MODULE AND ITS ABI: the exported `console_alloc`/`console_free`/`console_call` three,
/// exercised through their real, `#[no_mangle] extern "C"` signatures - real pointers in and
/// out, no shortcuts through `dispatch` directly - proving the pointer-marshaling shell
/// itself, not just the pure logic it wraps.
#[cfg(test)]
mod abi_tests {
    use super::*;

    unsafe fn write_bytes(ptr: *mut u8, bytes: &[u8]) {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
    }

    /// `console_alloc` hands back a writable, readable buffer of exactly the requested
    /// length; `console_free` releases it without crashing.
    #[test]
    fn console_alloc_round_trips_written_bytes_and_console_free_releases_it() {
        let bytes = b"hello console";
        let ptr = console_alloc(bytes.len());
        assert!(!ptr.is_null());
        unsafe {
            write_bytes(ptr, bytes);
            let read = std::slice::from_raw_parts(ptr, bytes.len());
            assert_eq!(read, bytes);
            console_free(ptr, bytes.len());
        }
    }

    /// `console_alloc(0)` is a valid, non-null, zero-length allocation - a page's own
    /// dispatch of an op with no JSON body (`"{}"` still has bytes, but this proves the
    /// degenerate case never panics).
    #[test]
    fn console_alloc_of_zero_length_does_not_panic() {
        let ptr = console_alloc(0);
        unsafe {
            console_free(ptr, 0);
        }
    }

    /// `console_free` on a null pointer is a documented no-op, never a crash.
    #[test]
    fn console_free_of_a_null_pointer_is_a_no_op() {
        unsafe {
            console_free(std::ptr::null_mut(), 0);
        }
    }

    /// `call_inner` (the pointer-marshaling core `console_call` wraps) answers the SAME JSON
    /// `dispatch` itself would, read back through its own untruncated pointer - the ABI
    /// shell adds no behavior of its own.
    #[test]
    fn call_inner_matches_dispatch_through_real_pointers() {
        let op = b"statusline";
        let input = b"{}";
        let (ptr, len) = call_inner(op, input);
        let reply: serde_json::Value = unsafe {
            let v = serde_json::from_slice(std::slice::from_raw_parts(ptr, len)).unwrap();
            console_free(ptr, len);
            v
        };
        let mut s = ConsoleSession::new();
        let direct: serde_json::Value =
            serde_json::from_slice(&dispatch(&mut s, "statusline", input)).unwrap();
        assert_eq!(reply, direct, "{reply:?} != {direct:?}");
    }

    /// The EXPORTED `console_call` (real pointers in, `u64`-packed reply out) is exercised
    /// through its literal signature end to end: allocate op/input buffers via
    /// `console_alloc`, write the bytes a page would, call `console_call`, and check the
    /// packed reply's length half - the one half [`pack`]'s own doc says is meaningful on
    /// every host, native included. Full CONTENT round-tripping through the packed pointer
    /// is proven instead by `call_inner_matches_dispatch_through_real_pointers` above (see
    /// [`pack`]'s doc for why a native pointer cannot itself survive this packing).
    #[test]
    fn exported_console_call_answers_a_correctly_lengthed_packed_reply() {
        let op = b"unknown-op-for-this-test";
        let input = b"{}";
        let op_ptr = console_alloc(op.len());
        let in_ptr = console_alloc(input.len());
        unsafe {
            write_bytes(op_ptr, op);
            write_bytes(in_ptr, input);
        }

        let packed = unsafe {
            console_call(
                op_ptr as *const u8,
                op.len(),
                in_ptr as *const u8,
                input.len(),
            )
        };
        let len = (packed & 0xFFFF_FFFF) as usize;

        let mut s = ConsoleSession::new();
        let want = dispatch(&mut s, std::str::from_utf8(op).unwrap(), input);
        assert_eq!(
            len,
            want.len(),
            "packed length half must match dispatch's own reply length"
        );
        assert!(len > 0, "an error reply is never empty");

        unsafe {
            console_free(op_ptr, op.len());
            console_free(in_ptr, input.len());
        }
    }

    /// `console_call` with empty op/input ranges never dereferences a dangling pointer - the
    /// empty-slice short circuit in both `console_call` and `call_inner`'s callers.
    #[test]
    fn console_call_with_empty_ranges_does_not_crash() {
        let packed = unsafe { console_call(std::ptr::null(), 0, std::ptr::null(), 0) };
        let len = (packed & 0xFFFF_FFFF) as usize;
        assert!(
            len > 0,
            "an empty op name must still answer an unknown-op error reply"
        );
    }
}

/// BUDGETS (spec 93 criterion 2's own, per `d-spec93-design-owns-query-relocation-and-fold-
/// budget`): "a fold of 10,000 console events completes in under 16ms natively in release
/// mode... asserted by its natively compiled ABI tests driving `fold_reset`/`fold_push`" - a
/// PER-FOLD bound (singular: "a fold"), proven here two ways at the SAME 10,000-event scale:
/// `fold_reset` driven once as the bulk load path a page uses on first opening a run, and
/// `fold_push` driven across a RUN of consecutive calls once the session already holds
/// (and keeps holding, past 10,000) that many events - the hot-incremental-path use pattern
/// its own doc names, proving every individual call, not just one lucky one, stays under
/// budget. Neither test sums many independent calls' wall-clock against this single-fold
/// budget: summing N per-fold costs to bound a whole SESSION's lifetime total is a different,
/// uncosted question this text never asks (a page that has been open for hours accumulates
/// wall-clock across thousands of pushes no matter how fast any one of them is - that is a
/// session-lifetime property, not this fold's own per-call latency).
#[cfg(test)]
mod budget_tests {
    use super::*;

    /// A REPRESENTATIVE 10,000-event console stream (BUDGETS' own "10,000 console events"),
    /// not a synthetic worst case: a real rigger run's log is dominated by non-lifecycle
    /// events (`DecisionMade`, findings, progress - the bulk of what agents actually emit,
    /// this very unit's own session included) over a MODEST number of units, never one
    /// distinct unit per event. `console::fold`'s projection (`ledger::project`)
    /// skips a non-lifecycle type with a single string-compare miss (see `ledger.rs`'s own
    /// `apply` match) -
    /// so this fixture's `DecisionMade` majority exercises exactly that cheap path, while its
    /// 40-unit lifecycle minority exercises the real projection work, matching this repo's
    /// own observed run-log shape rather than an artificial all-lifecycle stream no real run
    /// ever produces.
    const UNITS: u64 = 40;
    const EVENTS_PER_UNIT: u64 = 10_000 / UNITS;

    /// The ONE authority for what event `i` in the representative fixture looks like - shared
    /// by the bulk `fold_reset` builder below and the `fold_push` budget test, so pushing
    /// event `i` one at a time and bulk-loading events `0..=i` always mean the identical
    /// stream, never two independently-maintained copies of the same generation rule.
    fn nth_event_fixture(i: u64) -> (&'static str, String) {
        let unit = i / EVENTS_PER_UNIT;
        let offset = i % EVENTS_PER_UNIT;
        if offset == 0 {
            ("UnitStarted", format!(r#"{{"id":"u{unit}"}}"#))
        } else if offset == EVENTS_PER_UNIT / 2 && unit.is_multiple_of(5) {
            (
                "UnitFailed",
                format!(r#"{{"id":"u{unit}","attempts":1,"cause":"reject"}}"#),
            )
        } else if offset == EVENTS_PER_UNIT - 1 && !unit.is_multiple_of(9) {
            (
                "UnitIntegrated",
                format!(r#"{{"id":"u{unit}","commit":"c{i:08x}"}}"#),
            )
        } else {
            (
                "DecisionMade",
                format!(
                    r#"{{"id":"d-u{unit}-{offset}","summary":"a representative decision body of roughly the length a real implementer or reviewer records, naming what changed and why, for unit u{unit} at step {offset}","governs":["src/example.rs"],"supersedes":""}}"#
                ),
            )
        }
    }

    /// A `fold_reset` body over the first `n` events of the representative fixture.
    fn events_reset_input(n: u64) -> String {
        let mut events = String::from(r#"{"events":["#);
        for i in 0..n {
            if i > 0 {
                events.push(',');
            }
            let (type_, data) = nth_event_fixture(i);
            events.push_str(&format!(
                r#"{{"type":"{type_}","data":{data},"position":{i}}}"#
            ));
        }
        events.push_str("]}");
        events
    }

    fn ten_thousand_events_reset_input() -> String {
        events_reset_input(UNITS * EVENTS_PER_UNIT)
    }

    /// Correctness (every profile): `fold_reset` over the 10,000-event fixture answers
    /// without error and folds every one of its `UNITS` distinct units, with every unit whose
    /// number is not a multiple of 9 integrated (matching the fixture's own generation rule).
    #[test]
    fn fold_reset_of_ten_thousand_events_answers_correctly() {
        let input = ten_thousand_events_reset_input();
        let mut s = ConsoleSession::new();
        let bytes = dispatch(&mut s, "fold_reset", input.as_bytes());
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("error").is_none(), "{v:?}");
        let units = v["units"].as_object().unwrap();
        assert_eq!(units.len(), UNITS as usize, "{units:?}");
        assert_eq!(units["u1"], "integrated", "{units:?}");
        assert_eq!(
            units["u9"], "grounding",
            "unit 9 must NOT be integrated: {units:?}"
        );
    }

    /// THE BUDGET ITSELF: under 16ms, release mode only (`cfg(not(debug_assertions))` is
    /// rustc's own release-mode signal - a debug build's unoptimized fold is legitimately
    /// much slower and asserting the bound there would be a flaky, meaningless test, exactly
    /// why the spec's own wording scopes the bound to "natively in release mode").
    #[test]
    #[cfg(not(debug_assertions))]
    fn fold_reset_of_ten_thousand_events_completes_under_16ms_in_release_mode() {
        let input = ten_thousand_events_reset_input();
        let mut s = ConsoleSession::new();
        let start = std::time::Instant::now();
        let bytes = dispatch(&mut s, "fold_reset", input.as_bytes());
        let elapsed = start.elapsed();
        let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert!(v.get("error").is_none(), "{v:?}");
        assert!(
            elapsed.as_millis() < 16,
            "fold_reset of 10,000 events took {elapsed:?}, over the 16ms budget"
        );
    }

    /// THE BUDGET ITSELF, `fold_push`'s own half: bulk-loads a session to just under the
    /// 10,000-event mark via `fold_reset` (untimed - that path is proven above), then times a
    /// RUN of consecutive `fold_push` calls that carries the session past 10,000, one at a
    /// time - `fold_push`'s own documented hot-incremental-path use pattern, at the scale
    /// BUDGETS names. Every one of the `TAIL` pushes, not just the first, must individually
    /// stay under 16ms - `op_fold_push`'s accumulate-and-refold design (clone the whole
    /// history, re-run `console::fold`) costs essentially what a `fold_reset` of the same
    /// size costs, so this is the SAME per-fold budget
    /// `fold_reset_of_ten_thousand_events_completes_under_16ms_in_release_mode` proves,
    /// driven through `fold_push`'s own call path (the real clone-and-refold cost) instead of
    /// `fold_reset`'s. This is a per-call bound, not a session-lifetime sum - see this
    /// module's own doc for why summing `TAIL` independent calls against a single-fold budget
    /// would be a different, uncosted question.
    #[test]
    #[cfg(not(debug_assertions))]
    fn fold_push_at_ten_thousand_events_completes_under_16ms_per_call_in_release_mode() {
        const TAIL: u64 = 100;
        let total = UNITS * EVENTS_PER_UNIT;
        let head = total - TAIL;

        let mut s = ConsoleSession::new();
        let reset_bytes = dispatch(&mut s, "fold_reset", events_reset_input(head).as_bytes());
        let reset_v: serde_json::Value = serde_json::from_slice(&reset_bytes).unwrap();
        assert!(reset_v.get("error").is_none(), "{reset_v:?}");

        for i in head..total {
            let (type_, data) = nth_event_fixture(i);
            let push_input = format!(r#"{{"type":"{type_}","data":{data},"position":{i}}}"#);
            let start = std::time::Instant::now();
            let bytes = dispatch(&mut s, "fold_push", push_input.as_bytes());
            let elapsed = start.elapsed();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(v.get("error").is_none(), "{v:?}");
            assert!(
                elapsed.as_millis() < 16,
                "fold_push at {} events took {elapsed:?}, over the 16ms budget",
                i + 1
            );
        }
    }
}
