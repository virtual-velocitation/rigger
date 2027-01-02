//! The console's own fold (spec 93, criterion 4: "ONE FOLD"): the pure,
//! dependency-free reconstruction of "what is happening" from a recorded event
//! stream, shared between `rigger status` (the terminal) and the Mission
//! Control console page (specs 94-98) so both read the SAME projection -
//! never a second parallel fold. This module is `core` (no `store`, no clock,
//! no I/O): [`fold`] takes only the events already read, the configured
//! remediation bound and the path of the project's folder, so it compiles for
//! `wasm32-unknown-unknown` and gives the identical answer wherever it runs (spec 93 Design, "THE PURITY RULE").
//!
//! [`fold`] delegates to the SAME authorities `rigger status` and the
//! dashboard already share for two of its six facts - [`ledger::project`]
//! for unit statuses, [`blocker::from_state`]/[`blocker::lines`] for the
//! current-blocker lines (already the one classifier both surfaces render,
//! spec 19a) - reads the run's open hold (spec 105) from that same projection,
//! and adds the two new ones this criterion introduces: [`dock`] (the
//! needs-you list) and [`statusline`] (the one-line summary). `rigger status` (`cmd_status` in the
//! binary) calls [`fold`] directly and prints its hold's HELD line, the id of the
//! run they are all of ([`RunName`], spec 308), its `statusline` over its table and its dock's
//! needs-you lines, rather than composing its own copy of any of these six facts - the "CLI's
//! use of the core" half of this criterion.

/// The agents of a run (spec 324): the state each one's request is in, and one agent's page. Gated as
/// [`brief`] is, whose rule says which of an agent's records are decisions.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod agents;
/// A run's brief (spec 323): where it stands and what came of it, told from its records and its launch
/// records alone. Gated as
/// the domain's `telling` is, whose rule says which decisions are listed.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod brief;
/// The figures of a run (spec 325): which run it is and how big it is.
pub mod figures;
/// How each gate last ended for each piece of a run (spec 326), the table the Plan draws.
pub mod gates;
/// The code lens's map engine (spec 84, criterion 1: "THE MAP LANDS LABELLED" - districts,
/// semantic zoom, label placement). `core`, like this module itself - see [`map`]'s own doc.
pub mod map;
/// What is next in a run (spec 323): its state, its entries and the one at hand.
pub mod next;
/// The pieces of a run as the Plan draws them (spec 326): each in its place, with the pieces it needs and how
/// it stands.
pub mod plan;
/// Which attempts of a run's units a review rejected.
mod rejects;
/// The Theater's reading of a run (spec 302): its pieces in the stages of a declared workflow.
pub mod theater;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::blocker::{self, Blocker};
use crate::eventstore::{Event, Position};
use crate::ledger::{self, AttentionEntry, RunState, Status};
use crate::questions::{self, Asked, Waiting};
use crate::run;
use crate::spawn;
use crate::spawn::SpawnEvent;

/// One unit's status word, as the console renders it: the projected
/// [`Status`]'s wire string, keyed by unit id. [`RunState::units`] is already
/// a [`BTreeMap`], so this is lexically ordered for a deterministic render -
/// the SAME order `ledger::project` itself produces, never re-sorted.
pub type UnitStatuses = BTreeMap<String, &'static str>;

/// The dock's needs-you list (spec 93 Design, "6.8 The dock, the health strip
/// and the statusline"): every [`AttentionEntry`] CURRENTLY outstanding, read
/// fresh from the log on every call.
///
/// This is deliberately a different computation from the push-side
/// [`ledger::RunState::attention`] crossings: that field fires ONCE, on the
/// transition a single live `conductor::run` call observed (spec 69's "once
/// per threshold crossing", for a driver's narrator) and cannot be
/// reconstructed from a static read of the log alone (`RunState::attention`'s
/// own doc: "NOT folded from the log by `project`"). The dock instead answers
/// "what, right now, still needs a human" - a snapshot an operator can read at
/// any time (a `rigger status` call, a page render, a replay scrub) and see
/// exactly the same list until the condition resolves, never a one-shot
/// notification that vanishes the moment it has been read once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dock {
    pub needs_you: Vec<AttentionEntry>,
}

impl Dock {
    /// The rendered needs-you lines, one per entry, in [`ledger::attention_kind_rank`]
    /// order - the same "subject: prose" shape the current-blocker lines use
    /// ([`AttentionEntry::line`]).
    pub fn lines(&self) -> Vec<String> {
        self.needs_you.iter().map(AttentionEntry::line).collect()
    }

    /// The needs-you list as the console page is sent it, in the order of [`Self::lines`].
    pub fn entries(&self) -> Vec<DockEntry<'_>> {
        (self.needs_you.iter())
            .map(|entry| DockEntry {
                entry,
                subject: entry.subject(),
            })
            .collect()
    }
}

/// One entry of the dock as the console page is sent it: the entry, with the subject its line
/// names ([`AttentionEntry::subject`]).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DockEntry<'a> {
    #[serde(flatten)]
    pub entry: &'a AttentionEntry,
    pub subject: &'a str,
}

/// Derive the dock's needs-you list from a projected [`RunState`] plus the raw
/// `events` (needed only for the run's holds), what each piece handed back for its
/// questions waits on (`waiting`, [`questions::waiting`]) and the open questions a person is to be
/// shown, in the order they were asked (`open`, [`questions::open_for_a_person`]). Four
/// CURRENT-STATE signals, spec 105's hold and a snapshot subset of spec 69's crossing
/// signals - a crossing with no persisting "still true" state of its
/// own (a frontier stall reported only once) stays push-side,
/// not here, and spec 105's `released` stays off the dock too (spec 106's
/// `rigger attention --follow` delivers it):
///
/// - **held** - the run's open hold, when its latest `RunHeld` carries `needs_person` (an
///   operator hold's does): the last hold [`ledger::holds`] walks while it is unreleased, listed
///   as its entry of [`ledger::hold_attention`], naming the hold's latest cause and action. A
///   hold that needs no person shows on `rigger status`'s HELD line and the statusline only, and
///   an `events` slice whose hold events that fold cannot decode lists no held entry.
/// - **escalated** - every unit whose [`Status`] is currently [`Status::Escalated`], or that waits
///   for its questions whatever its status ([`Waiting::waits`]): a unit
///   that a claim holds (spec 202) with its [`Waiting::line`], the questions
///   it waits on and those left, as its detail; any other listed under the spec-defect stop's
///   own kind and reason when it stopped the run on one ([`AttentionEntry::escalation`], spec
///   112 criterion 5).
/// - **reject-recurrence** - a unit [`blocker::awaits_finding_audit`] holds for: currently
///   [`Status::Failed`] (mid-remediation: the status holds from its failure until its next
///   green, whether or not its next attempt is already running) with recorded attempts at or
///   past [`blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD`] AND no in-effect resume grant
///   ([`ledger::Unit::resumed`] is `None`). The dock, the conductor's reject-recurrence
///   attention stamp and `rigger watch`'s reject-recurrence-trend signal read that one
///   constant, so the dock taps an operator at the count the diagnose-churn procedure starts
///   from, never on a failure below it. [`blocker::classify`] lists every failed, unresumed unit as
///   `reject-recurrence`, with no threshold, and a resumed one as `resumed` (the same guard),
///   so a unit on the "needs you" list is always also visible on the current-blocker list as
///   `reject-recurrence` (never a surprise entry with nothing else to point at), and a unit an
///   operator has just resumed reads as "the operator already acted", never as still needing
///   one.
/// - **question** - each question of `open` (spec 231): one that is the owner's (spec 241) with the
///   pieces that wait on it ([`questions::owners_entry`]), and any other on one line
///   ([`questions::one_line`]), but for one an escalated entry above names as still waited for
///   ([`Waiting::left`]), which is listed there alone.
///
/// Deterministically ordered by [`ledger::attention_kind_rank`], lexical by
/// unit within a kind (both `run.units` and the resulting `Vec` walk are
/// `BTreeMap`-ordered) and questions as they were asked, so two folds of the same log agree
/// byte-for-byte.
pub fn dock(
    run: &RunState,
    events: &[Event],
    waiting: &BTreeMap<String, Waiting>,
    open: &[Asked],
) -> Dock {
    let mut needs_you = Vec::new();
    let mut waited_for: BTreeSet<&str> = BTreeSet::new();

    // The open hold is the walk's last hold while unreleased, and its entry the attention fold's
    // last, since that fold lists the same walk's holds in order.
    let spans = ledger::holds(events);
    let open_hold = spans
        .last()
        .filter(|span| span.release.is_none())
        .and_then(|span| span.hold.as_ref());
    if open_hold.is_some_and(|hold| hold.latest.needs_person) {
        needs_you.extend(ledger::hold_attention(&spans).and_then(|mut entries| entries.pop()));
    }

    for u in run.units.values() {
        if u.status == Status::Escalated || Waiting::waits(waiting, &u.id) {
            needs_you.push(match waiting.get(&u.id) {
                Some(waits) => {
                    waited_for.extend(waits.left.iter().map(String::as_str));
                    AttentionEntry::unit_scoped(ledger::ATTENTION_ESCALATED, &u.id, waits.line())
                }
                None => AttentionEntry::escalation(u),
            });
        }
    }

    for (id, u) in &run.units {
        if blocker::awaits_finding_audit(u) {
            needs_you.push(AttentionEntry::reject_recurrence(id, u.attempts));
        }
    }

    for question in open {
        let detail = match question.the_owners_since() {
            Some(_) => questions::owners_entry(question),
            None if waited_for.contains(question.id.as_str()) => continue,
            None => questions::one_line(question),
        };
        needs_you.push(AttentionEntry::run_scoped(
            ledger::ATTENTION_QUESTION,
            detail,
        ));
    }

    needs_you.sort_by_key(|e| ledger::attention_kind_rank(e.kind));
    Dock { needs_you }
}

/// The one-line statusline (spec 93 Design, "6.8"): `rigger status` prints
/// this over its table, under the HELD line of a held run, and a later
/// criterion's `rigger status --line` prints exactly this text for an editor
/// status bar - one authority for both. `focus` is the first unit, in the run's
/// own lexical order, that has NOT reached a terminal state (mirrors the
/// theater's own leftmost lane); `-` when every unit is terminal or the run
/// holds none. The health word is the facts a pure fold over the log can
/// actually see - the deeper five-signal health strip (heartbeats, frontier,
/// churn, dash, store) needs LIVE process state (liveness ages, a stream
/// connection, a store probe) no static event slice carries, and is specs
/// 94-98's page-side job:
/// - `"needs-you"` - the dock lists an entry other than `held`.
/// - `"held"` - no such entry, and the run is held (spec 105), whether or not
///   its hold's own `held` entry stands on the dock.
/// - `"working"` - clean of needs-you and unheld, but a unit is still mid-flight
///   (a current-blocker line exists) or, while no spec defect stopped the run, a unit
///   its recorded DAG owes has not started yet.
/// - `"done"` - [`RunState::done`]: every unit it owes and started integrated, and
///   every deferred gate passed since the last landing.
/// - `"healthy"` - no units yet, or nothing to report either way.
///
/// The counts are [`RunState::unit_tally`]: landed of every unit the run owes or
/// started.
pub fn statusline(run: &RunState, blockers: &[Blocker], dock: &Dock) -> String {
    let (landed, total) = run.unit_tally();
    let focus = run
        .units
        .values()
        .find(|u| !matches!(u.status, Status::Integrated | Status::Escalated))
        .map(|u| u.id.as_str())
        .unwrap_or("-");
    let health = if dock
        .needs_you
        .iter()
        .any(|entry| entry.kind != ledger::ATTENTION_HELD)
    {
        "needs-you"
    } else if run.hold.is_some() {
        "held"
    } else if !blockers.is_empty() || (!run.spec_defect && run.owes_an_unstarted_unit()) {
        "working"
    } else if run.done() {
        "done"
    } else {
        "healthy"
    };
    format!("{focus} . {landed}/{total} units . {health}")
}

/// The run a fold is of, as `rigger status` and the console page's header name it (spec 308).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RunName {
    /// Its id as `rigger status` prints it ([`ledger::short_run_id`]).
    pub id: String,
    /// The spec it was started from as its start among the events folded says it, empty where it
    /// says none.
    pub spec: String,
}

/// The whole console fold (spec 93, criterion 4): unit statuses, the
/// current-blocker lines, the dock, the statusline, the run's open hold and
/// the run's name - what `rigger status` prints of it - from one call over one projected
/// [`RunState`]. Pure over a run-stream read, the configured remediation bound and the path of the
/// project's folder - no clock, no store, no process.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsoleState {
    pub units: UnitStatuses,
    pub blockers: Vec<String>,
    pub dock: Dock,
    pub statusline: String,
    /// The run's open hold (spec 105), [`RunState::hold`] of the same projection: `rigger
    /// status` prints its HELD line from it.
    pub hold: Option<ledger::Hold>,
    /// The run all of these are of, `None` where none has started.
    pub run: Option<RunName>,
}

/// What every reading here of a run starts from: its events, their projection, what each piece that
/// waits for its questions waits on, or went on with, and what each unfinished piece is at.
struct RunRead<'a> {
    events: Cow<'a, [Event]>,
    run: RunState,
    waiting: BTreeMap<String, Waiting>,
    blockers: Vec<Blocker>,
}

impl<'a> RunRead<'a> {
    /// The current run of `read`, a run-stream read: its records alone, with what waits folded over the
    /// whole of it, since a question may have been asked before the run started.
    fn current(read: &'a [Event], configured_max_retries: u32) -> Result<Self, serde_json::Error> {
        let waiting = questions::waiting(read);
        Self::of(run::current_run(read), waiting, configured_max_retries)
    }

    /// The run whose records are `events`, already cut to it, with what waits in it as `waiting` tells
    /// ([`questions::waiting`]).
    fn of(
        events: Cow<'a, [Event]>,
        waiting: BTreeMap<String, Waiting>,
        configured_max_retries: u32,
    ) -> Result<Self, serde_json::Error> {
        let run = ledger::project(&events)?;
        let blockers = blocker::from_state(&run, configured_max_retries, &waiting);
        Ok(RunRead {
            events,
            run,
            waiting,
            blockers,
        })
    }
}

/// The commit of the work `landing` landed as the console shows it: the first 7 characters of
/// [`ledger::UnitIntegrated::branch_commit`], empty where there is none.
fn short_commit(landing: &ledger::UnitIntegrated) -> String {
    landing.branch_commit().chars().take(7).collect()
}

/// Fold a recorded run stream into the [`ConsoleState`] both `rigger status`
/// and the console page render (spec 93 Design, "ONE FOLD" - "so the terminal
/// and the page are one authority"). `read` is a run-stream read: the units, the
/// dock's holds and the statusline fold its current run ([`run::current_run`]), and
/// what a piece waiting for its questions waits on, or went on with
/// ([`questions::waiting`]), folds the whole of it, since a question may have been asked before the run started
/// (`rigger status` passes `read_run_with_questions`'s read; the page, its run's feed and the records
/// of questions of other runs, each in its place on the log). The run is projected and what waits is folded
/// once each, for the blockers ([`blocker::from_state`]) and the dock alike. The open questions a person is
/// to be shown ([`questions::open_for_a_person`]) fold over that whole read too, and `root`, the
/// project's folder, tells which are about the run's spec however a path is written: the page, which does not
/// know that folder, gives "" and is sent the paths by their place in it.
pub fn fold(
    read: &[Event],
    configured_max_retries: u32,
    root: &Path,
) -> Result<ConsoleState, serde_json::Error> {
    let RunRead {
        events,
        run,
        waiting,
        blockers,
    } = RunRead::current(read, configured_max_retries)?;
    let open = questions::open_for_a_person(read, root);
    let dock = dock(&run, &events, &waiting, &open);
    let statusline = statusline(&run, &blockers, &dock);
    let units = run
        .units
        .iter()
        .map(|(id, u)| (id.clone(), u.status.as_str()))
        .collect();
    let name = run::current_run_id(&events).map(|id| RunName {
        id: ledger::short_run_id(&id),
        spec: run::current_run_spec_path(&events),
    });
    Ok(ConsoleState {
        units,
        blockers: blocker::lines(&blockers),
        dock,
        statusline,
        hold: run.hold,
        run: name,
    })
}

/// The conventional unit id this codebase's own injected DAG-critique / plan-critique
/// gate carries (mirrors `conductor::critique_gate_name`'s ROLE-based recognition,
/// which `console` cannot reach - `conductor` is not a `core` module, only its own
/// hardcoded default stage name is stable across this codebase's runs). A workflow
/// that names its own critique gate differently is out of scope for the `"plan"` mark:
/// its round simply reads as an ordinary per-unit `"verdict"` mark instead, never a
/// crash or a misattributed mark.
const PLAN_CRITIQUE_UNIT: &str = "plan-critique";

/// One mark on the scrubber's track (spec 94 c3 Design, "6.9 The scrubber, replay and
/// the palette": "its marks are verdicts (red reject, green approve), integrations
/// (accent, taller) and the plan approval, each with a tooltip"). `kind` is
/// `"verdict"` (a per-unit review round's adjudicator disposition), `"integration"`
/// (a unit landed), or `"plan"` (the SAME adjudicator-disposition shape as
/// `"verdict"`, but for [`PLAN_CRITIQUE_UNIT`] - the plan-critique's own round, kept
/// as its own kind so a page renders it with the plan-review colour rather than an
/// ordinary unit's).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScrubMark {
    pub position: Position,
    pub kind: &'static str,
    pub color: &'static str,
    pub tall: bool,
    pub tooltip: String,
}

/// One wall-clock hour boundary the run's recorded events crossed (Design, "6.9": "its
/// ticks are wall-clock hours"), pinned to the position of the first event AT OR AFTER
/// that boundary - never the boundary's own (unrecorded) position, so dragging to a
/// tick always lands on a position the fold can actually render.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ScrubTick {
    pub position: Position,
    pub label: String,
}

/// The scrubber's whole track for a recorded stream (spec 94 c3: `scrub_track`): the
/// marks and the hour ticks, both already position-ordered - a page renders this list
/// directly, with no fold or sort of its own.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ScrubTrack {
    pub marks: Vec<ScrubMark>,
    pub ticks: Vec<ScrubTick>,
}

/// One adjudicator `SpawnResult`'s mark, or `None` for every other event: not a
/// `SpawnResult`, not an adjudicator (`SpawnResult::is_adjudicator`'s own self-gate -
/// only an adjudicator disposes, mirroring `SpawnResult::adjudication`), or a verdict
/// line whose literal this codebase's vocabulary does not recognize - never a guessed
/// colour for an unrecognized token.
fn verdict_mark(e: &Event) -> Option<ScrubMark> {
    if e.type_ != spawn::TYPE_SPAWN_RESULT {
        return None;
    }
    let res = spawn::SpawnResult::from_event(e).ok()?;
    if !res.is_adjudicator() {
        return None;
    }
    let verdict = res.adjudication()?.verdict?;
    let unit = spawn::unit_of(&res.id).unwrap_or("").to_string();
    let color = match verdict.as_str() {
        "approve" => "green",
        "reject" => "red",
        _ => return None,
    };
    if unit == PLAN_CRITIQUE_UNIT {
        Some(ScrubMark {
            position: e.position,
            kind: "plan",
            color: "review",
            tall: false,
            tooltip: format!("plan critique: {verdict}"),
        })
    } else {
        Some(ScrubMark {
            position: e.position,
            kind: "verdict",
            color,
            tall: false,
            tooltip: format!("{unit}: {verdict}"),
        })
    }
}

/// A `UnitIntegrated` event's mark, or `None` for every other event / a malformed one
/// (never fabricating an id for a body that carries none).
fn integration_mark(e: &Event) -> Option<ScrubMark> {
    if e.type_ != ledger::TYPE_UNIT_INTEGRATED {
        return None;
    }
    let id = serde_json::from_slice::<serde_json::Value>(&e.data)
        .ok()?
        .get("id")?
        .as_str()?
        .to_string();
    Some(ScrubMark {
        position: e.position,
        kind: "integration",
        color: "accent",
        tall: true,
        tooltip: format!("{id}: integrated"),
    })
}

/// A [`std::time::SystemTime`] as Unix seconds, `0` on a pre-epoch time (never produced by a
/// real store, but never trusted blindly) - the ONE degrade-not-panic clock conversion both
/// this module and `dash` convert [`Event::recorded_at`] through, living here because
/// `console` is the `core` module `dash` can depend on, never the reverse.
pub fn unix_seconds(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Wall-clock hour ticks: one per HOUR BOUNDARY the run's events cross, pinned to the
/// position of the first event at/after that boundary. Walks `events` in POSITION
/// order regardless of input order (pure, no dependence on caller discipline). An
/// event whose `recorded_at` converts to `0` (an event no store has
/// recorded and whose caller set no time) contributes no boundary crossing, so a wasm-decoded stream carrying no wire
/// timestamp degrades to no ticks rather than a wall of spurious ones piled at the
/// epoch. The very first REAL timestamp seen only seeds the baseline hour - it never
/// ticks itself, since it crosses nothing yet.
fn hour_ticks(events: &[Event]) -> Vec<ScrubTick> {
    const HOUR_SECS: u64 = 3600;
    const HOURS_PER_DAY: u64 = 24;
    let mut ordered: Vec<&Event> = events.iter().collect();
    ordered.sort_by_key(|e| e.position);
    let mut ticks = Vec::new();
    let mut last_hour: Option<u64> = None;
    for e in ordered {
        let secs = unix_seconds(e.recorded_at);
        if secs == 0 {
            continue;
        }
        let hour = secs / HOUR_SECS;
        if last_hour.is_some_and(|prev| hour > prev) {
            let hour_of_day = (hour % HOURS_PER_DAY) as u32;
            ticks.push(ScrubTick {
                position: e.position,
                label: format!("{hour_of_day:02}:00"),
            });
        }
        last_hour = Some(hour);
    }
    ticks
}

/// The scrubber's whole track for a recorded stream (spec 94 c3: `scrub_track`):
/// verdict/integration/plan marks plus the wall-clock hour ticks, both position-
/// ordered. Pure over `events` - no clock, no store, no process (`core`'s own purity
/// rule): every time it needs is already on [`Event::recorded_at`], never read fresh.
pub fn scrub_track(events: &[Event]) -> ScrubTrack {
    let mut marks: Vec<ScrubMark> = events
        .iter()
        .filter_map(|e| verdict_mark(e).or_else(|| integration_mark(e)))
        .collect();
    marks.sort_by_key(|m| m.position);
    ScrubTrack {
        marks,
        ticks: hour_ticks(events),
    }
}

/// One entry of the command palette (spec 94 c4, THE PALETTE): a target the page's own
/// routing already understands. `kind` names which of the four sections
/// [`palette_commands`] fills (`"view"`, `"agent"`, `"live"`,
/// `"replay"`); `id` is the exact token the page routes on (a `data-view` slug
/// or a spawn id) - never a second id scheme the page must translate; `label` is
/// the rendered text a person filters against as they type.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct PaletteCommand {
    pub kind: &'static str,
    pub id: String,
    pub label: String,
}

/// The eight views the tab bar renders, left to right (Design §1's own row; §6.9: "the
/// digits 0-7 switch views") - the SAME `data-view` slugs `crates/rigger-servers/src/console.html`'s tab
/// markup already carries, so a palette pick needs no second slug table kept in step by
/// hand.
pub const VIEWS: [(&str, &str); 8] = [
    ("fleet", "Fleet"),
    ("theater", "Theater"),
    ("agents", "Agents"),
    ("room", "Conference room"),
    ("messages", "Messages"),
    ("map", "Knowledge"),
    ("plan", "Plan"),
    ("brief", "Briefing"),
];

/// The command palette's whole entry list for a recorded stream (spec 94 c4:
/// `palette_commands`): the eight views,
/// every agent (one per distinct, well-formed spawn id a [`spawn::TYPE_SPAWN_REQUESTED`]
/// event names), jump to live, and replay from the start (both left for the page to
/// execute with its OWN cursor/replay functions - this module invents no second copy of
/// those). Pure over `events` - no clock, no store, no process (`core`'s own
/// purity rule) - and, like [`scrub_track`], NEVER FAILS: the agent section folds through
/// [`spawn::recorded_lenient`] - not a second, inlined copy of its filter-parse loop -
/// which skips (never propagates) any `TYPE_SPAWN_REQUESTED` body that doesn't
/// deserialize, the SAME degrade-not-fail pattern `scrub_track`'s own `filter_map` and
/// `dash.rs::console_snapshot_json`'s `if let Ok(...)` already use for this identical
/// older-run scenario - CONSTRAINTS WALK: "An older run lacking a field - the fold
/// renders the blank, never fails." [`spawn::recorded`] stays the right tool for its
/// OTHER callers (the replay driver's park-or-replay decision), where a malformed spawn is a genuine invariant violation; [`spawn::recorded_lenient`]
/// is the sibling this read-only display caller needs instead, so one malformed or
/// older-run spawn entry loses only its own agent row, never the views/live/
/// replay entries that don't depend on it at all.
///
/// CURSOR CONTRACT: this function trusts its caller to have scoped `events` to the position
/// it asks about. `crates/rigger-console-wasm`'s `op_palette_commands` is the one caller; it takes an
/// explicit `position` argument (spec 94 c4's own REQUIRED
/// FIX, adj-u94c4-r4-verdict-reject-push-while-scrubbed-desync - an earlier round scoped
/// through an AMBIENT session cursor instead, which a `fold_push`/`fold_reset`
/// legitimately (and silently) reset to live between a caller's scrub and its later read),
/// so the agents listed are those of "the state of the run after N events" (spec 94 Goal).
pub fn palette_commands(events: &[Event]) -> Vec<PaletteCommand> {
    let mut commands: Vec<PaletteCommand> = VIEWS
        .iter()
        .map(|(id, label)| PaletteCommand {
            kind: "view",
            id: (*id).to_string(),
            label: (*label).to_string(),
        })
        .collect();

    for id in spawn::recorded_lenient(events).into_keys() {
        commands.push(PaletteCommand {
            kind: "agent",
            id: id.clone(),
            label: format!("Agent: {id}"),
        });
    }

    commands.push(PaletteCommand {
        kind: "live",
        id: "live".to_string(),
        label: "Jump to live".to_string(),
    });
    commands.push(PaletteCommand {
        kind: "replay",
        id: "replay".to_string(),
        label: "Replay from start".to_string(),
    });

    commands
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ev;

    /// An adjudicator `SpawnResult` event for `id`, its verdict line `output`, at `position`.
    fn adjudicator_result(id: &str, output: &str, position: Position) -> Event {
        let mut e = spawn::SpawnResult::ok(id, output).to_event().unwrap();
        e.position = position;
        e
    }

    /// ONE FOLD, unit statuses: `console::fold`'s `units` map is exactly
    /// `ledger::project`'s own status word per unit - not a second,
    /// independently-derived copy - proven non-vacuous by covering every
    /// status the projection can produce.
    #[test]
    fn fold_units_agree_with_ledger_project() {
        let events = vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-pending"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-green"}"#),
            ev(
                ledger::TYPE_UNIT_STATUS,
                r#"{"id":"u-green","status":"green"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-done"}"#),
            ev(
                ledger::TYPE_UNIT_INTEGRATED,
                r#"{"id":"u-done","commit":"abc"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
        ];
        let run = ledger::project(&events).unwrap();
        let state = folded(&events);
        let want: UnitStatuses = run
            .units
            .iter()
            .map(|(id, u)| (id.clone(), u.status.as_str()))
            .collect();
        assert_eq!(
            state.units, want,
            "console::fold's unit statuses must be ledger::project's own, byte-identical"
        );
        assert_eq!(state.units.get("u-done"), Some(&"integrated"));
        assert_eq!(state.units.get("u-esc"), Some(&"escalated"));
    }

    /// ONE FOLD, blockers: `console::fold`'s `blockers` are exactly
    /// `blocker::from_state`'s own lines - the SAME shared classifier
    /// `rigger status` and the dashboard already render (spec 19a), routed
    /// through the fold rather than duplicated.
    #[test]
    fn fold_blockers_agree_with_blocker_from_state() {
        let events = vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-build"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-fail","attempts":2,"cause":"reject"}"#,
            ),
        ];
        let run = ledger::project(&events).unwrap();
        let want = blocker::lines(&blocker::from_state(&run, 3, &questions::waiting(&events)));
        let state = folded(&events);
        assert_eq!(state.blockers, want);
        assert!(!want.is_empty(), "fixture must actually exercise a blocker");
    }

    /// The dock of `events` lists exactly one needs-you entry, of `kind` for `unit` (`""` for a
    /// run-scoped one); the dock is returned for any further assertion.
    fn docked_one(events: &[Event], kind: &str, unit: &str) -> Dock {
        let run = ledger::project(events).unwrap();
        let d = dock(&run, events, &questions::waiting(events), &[]);
        assert_eq!(d.needs_you.len(), 1, "{:?}", d.needs_you);
        assert_eq!(d.needs_you[0].kind, kind);
        assert_eq!(d.needs_you[0].unit, unit);
        d
    }

    crate::test_cases! {
        /// The dock lists a currently-escalated unit, and nothing else, for an otherwise clean
        /// run - mutation-discriminating: dropping the escalated arm empties this list.
        dock_lists_a_currently_escalated_unit: assert_eq!(
            docked_one(
                &[
                    ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
                    ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
                ],
                ledger::ATTENTION_ESCALATED,
                "u-esc",
            )
            .lines(),
            vec!["u-esc: escalated after exhausting remediation"]
        );
        /// A gate stopped on a spec defect (spec 112, criterion 5) is listed under its own kind,
        /// its escalation's reason the detail, never as an exhausted-remediation escalation.
        dock_lists_a_gate_stopped_on_a_spec_defect_under_its_own_kind: assert_eq!(
            docked_one(
                &[
                    ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"plan-critique"}"#),
                    ev(
                        ledger::TYPE_UNIT_ESCALATED,
                        r#"{"id":"plan-critique","reason":"amend the spec and relaunch: x"}"#,
                    ),
                ],
                ledger::ATTENTION_SPEC_DEFECT,
                "plan-critique",
            )
            .lines(),
            vec!["plan-critique: amend the spec and relaunch: x"]
        );
        /// A unit handed back while a claim holds it (spec 202) is listed with the questions it
        /// waits on and those left, never as an exhausted-remediation escalation.
        dock_lists_a_piece_handed_back_for_its_question_with_those_left: assert_eq!(
            docked_one(&handed_back_on_a_claim(&[]), ledger::ATTENTION_ESCALATED, "u")
                .lines(),
            vec![format!("u: {}", crate::test_support::waiting_on("q-1"))]
        );
        /// So is one resumed by hand before the claim, whose status is then no escalation.
        dock_lists_a_piece_resumed_and_then_claimed_with_the_questions_left: assert_eq!(
            docked_one(&resumed_then_claimed(), ledger::ATTENTION_ESCALATED, "u").lines(),
            vec![format!("u: {}", crate::test_support::waiting_on("q-1"))]
        );
    }

    /// A run whose unit `u` is handed back while its builder's claim on the question `q-1`
    /// holds it, the question asked before the run started, after `before`, events of a run
    /// before it.
    fn handed_back_on_a_claim(before: &[Event]) -> Vec<Event> {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::test_support::{a_harm, a_question, claiming, ev_value, raising};
        let decided = |data| ev_value(TYPE_DECISION_MADE, data);
        let mut events = before.to_vec();
        events.extend([
            decided(raising("q-1", "wait?", &a_question())),
            ev(run::TYPE_RUN_STARTED, r#"{"run":"r2"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            decided(claiming("c-1", "q-1", a_harm()))
                .with_meta(spawn::META_SPAWN, "u/implementer#0"),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
        ]);
        crate::test_support::positioned(events)
    }

    /// [`handed_back_on_a_claim`]'s unit `u`, handed back first, resumed by hand and claimed since.
    fn resumed_then_claimed() -> Vec<Event> {
        let mut events = handed_back_on_a_claim(&[]);
        let claim = events.remove(3);
        events.extend([
            ev(ledger::TYPE_UNIT_RESUMED, r#"{"unit":"u","by":"operator"}"#),
            claim,
        ]);
        crate::test_support::positioned(events)
    }

    /// ONE FOLD over a run-stream read (spec 202): the units and the dock fold the current run
    /// alone, so an earlier run's escalated unit is neither a unit nor a needs-you entry, while
    /// what a piece waits on folds the whole read, the question asked before the run included;
    /// the blocker line and the dock both read the piece as waiting for its question.
    #[test]
    fn fold_reads_a_waiting_piece_from_the_whole_read_and_the_units_from_its_current_run() {
        let earlier = [
            ev(run::TYPE_RUN_STARTED, r#"{"run":"r1"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"old"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"old"}"#),
        ];
        let state = folded(&handed_back_on_a_claim(&earlier));
        let waits = format!("u: {}", crate::test_support::waiting_on("q-1"));
        assert_eq!(
            state.units,
            UnitStatuses::from([("u".to_string(), "escalated")])
        );
        assert_eq!(state.blockers, [&*waits]);
        assert_eq!(state.dock.lines(), [&*waits]);
    }

    /// THE OPEN QUESTIONS ARE ON THE ONE LIST (spec 231): each about the run's spec, in the order they
    /// were asked, on one line, after what is said of a hold and of a unit, and less each that a piece
    /// listed as handed back still waits on. Any of them makes the status line's last word `needs-you`,
    /// over a hold and in a run that is done.
    #[test]
    fn fold_lists_each_open_question_about_the_runs_spec_that_no_listed_piece_waits_on() {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::test_support::{
            a_harm, answering, asking_about, claiming, ev_value, on_piece, positioned, waiting_on,
            what_an_answer_does,
        };
        let decided = |data| {
            let mut decided = ev_value(TYPE_DECISION_MADE, data);
            decided.recorded_at = std::time::UNIX_EPOCH;
            decided
        };
        let ask = |id: &str| decided(asking_about(id, "specs/x.md"));
        let claim = |on: &str| decided(claiming("c-1", on, on_piece(a_harm(), "u")));
        let started = || ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#);
        let escalated = ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#);
        let landed = || ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#);
        let held = ev(
            rigger_domain::run::TYPE_RUN_HELD,
            r#"{"cause":"auth","action":"log in","needs_person":true}"#,
        );
        let threshold = blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD;
        let failed = format!(r#"{{"id":"u","attempts":{threshold},"cause":"reject"}}"#);
        let failed = ev(ledger::TYPE_UNIT_FAILED, &failed);
        let recurred = AttentionEntry::reject_recurrence("u", threshold).detail;
        let open = |id: &str| {
            let line = format!(
                "{id} asked by no name given at 1970-01-01T00:00:00Z about specs/x.md: wait? \
                 (quotes: \"holds no work\"; choices: (1) wait, leading to: the piece stops; (2) go \
                 on, leading to: the piece lands; recommends: go on){}",
                rigger_domain::prompt_surface::QUESTION_THE_ORCHESTRATORS
            );
            ("question", "", line)
        };
        let claimed =
            "; c-1 claimed for u by no name given at 1970-01-01T00:00:00Z: it holds u (harm \
                       that cannot be undone: every stored row is dropped)"
                .to_string()
                + &what_an_answer_does("u");
        // (the case, the run's records after its start, what the dock lists, the health word)
        type Listed<'a> = (&'a str, &'a str, String);
        type Row<'a> = (&'a str, Vec<Event>, Vec<Listed<'a>>, &'a str);
        let settled = decided(answering("a-0", "q-0", "wait"));
        let rows: [Row; 7] = [
            (
                "two open, one settled between them",
                vec![ask("q-2"), ask("q-0"), ask("q-1"), settled],
                vec![open("q-2"), open("q-1")],
                "needs-you",
            ),
            (
                "one a listed piece waits on and one it does not",
                vec![started(), ask("q-1"), ask("q-2"), claim("q-1"), escalated],
                vec![("escalated", "u", waiting_on("q-1")), open("q-2")],
                "needs-you",
            ),
            (
                "one claimed by a piece still worked on, which is not listed",
                vec![started(), ask("q-1"), claim("q-1")],
                vec![("question", "", open("q-1").2 + &claimed)],
                "needs-you",
            ),
            (
                "one beside a piece failing again and again",
                vec![ask("q-1"), started(), failed],
                vec![("reject-recurrence", "u", recurred), open("q-1")],
                "needs-you",
            ),
            (
                "one in a held run",
                vec![ask("q-1"), held],
                vec![
                    ("held", "", "held - auth - log in".to_string()),
                    open("q-1"),
                ],
                "needs-you",
            ),
            (
                "one in a run that is done",
                vec![started(), landed(), ask("q-1")],
                vec![open("q-1")],
                "needs-you",
            ),
            (
                "none open in a run that is done",
                vec![started(), landed()],
                vec![],
                "done",
            ),
        ];
        for (case, records, listed, health) in rows {
            let start = ev(run::TYPE_RUN_STARTED, r#"{"run":"r1","spec":"specs/x.md"}"#);
            let state = folded(&positioned([vec![start], records].concat()));
            let got: Vec<Listed> = (state.dock.needs_you.iter())
                .map(|entry| (entry.kind, entry.unit.as_str(), entry.detail.clone()))
                .collect();
            assert_eq!(got, listed, "{case}");
            let (_, word) = state.statusline.rsplit_once(" . ").unwrap();
            assert_eq!(word, health, "{case}: {}", state.statusline);
        }
    }

    /// The [`fold`] of `read`, a project's run-stream read.
    fn folded(read: &[Event]) -> ConsoleState {
        fold(read, 3, Path::new("/repo")).unwrap()
    }

    /// A unit an operator has just resumed (`rigger resume-unit`, spec 88) is
    /// re-parked at `Status::Failed` with `resumed = Some` - the exact state
    /// `blocker::classify`'s own resumed guard already excludes from
    /// `RejectRecurrence`. The dock's reject-recurrence arm must agree: a
    /// just-resumed unit reads "the operator already acted", not "still needs
    /// you".
    #[test]
    fn dock_drops_a_resumed_unit_from_reject_recurrence() {
        let events = vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-resumed"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-resumed","attempts":3,"cause":"reject"}"#,
            ),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-resumed"}"#),
            ev(
                ledger::TYPE_UNIT_RESUMED,
                r#"{"unit":"u-resumed","attempts_granted":2,"by":"operator"}"#,
            ),
        ];
        let run = ledger::project(&events).unwrap();
        assert!(
            run.units["u-resumed"].resumed.is_some(),
            "fixture must actually resume the unit"
        );
        let d = dock(&run, &events, &BTreeMap::new(), &[]);
        assert!(
            d.needs_you.is_empty(),
            "a just-resumed unit must not read as still-needs-you: {:?}",
            d.needs_you
        );
    }

    /// The dock of a run whose one unit, `u-churn`, is failed and unresumed at `attempts`.
    fn dock_of_a_failed_unit(attempts: u32) -> Dock {
        let failed = format!(r#"{{"id":"u-churn","attempts":{attempts},"cause":"reject"}}"#);
        let events = [
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-churn"}"#),
            ev(ledger::TYPE_UNIT_FAILED, &failed),
        ];
        dock(
            &ledger::project(&events).unwrap(),
            &events,
            &BTreeMap::new(),
            &[],
        )
    }

    /// The dock listing `u-churn` alone, as reject-recurrence at `attempts`.
    fn docked_as_recurred(attempts: u32) -> Dock {
        Dock {
            needs_you: vec![AttentionEntry::reject_recurrence("u-churn", attempts)],
        }
    }

    crate::test_cases! {
        /// A failed, unresumed unit below the reject-recurrence diagnose threshold is remediating
        /// on its own, so the dock is silent on it - here at its first failure.
        dock_is_silent_on_a_units_first_failure: assert_eq!(
            dock_of_a_failed_unit(1),
            Dock::default()
        );
        /// The dock is silent at the attempt just under the threshold too - the bound's own edge,
        /// which any lower bound lists.
        dock_is_silent_on_a_failed_unit_just_below_the_diagnose_threshold: assert_eq!(
            dock_of_a_failed_unit(blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD - 1),
            Dock::default()
        );
        /// At the threshold `rigger watch`'s reject-recurrence-trend signal alerts on, the dock
        /// lists the failed, unresumed unit as needing an operator.
        dock_lists_a_failed_unit_at_the_diagnose_threshold: assert_eq!(
            dock_of_a_failed_unit(blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD),
            docked_as_recurred(blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD)
        );
        /// Past the threshold the dock still lists the unit, for as long as it stays failed.
        dock_lists_a_failed_unit_past_the_diagnose_threshold: assert_eq!(
            dock_of_a_failed_unit(blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD + 1),
            docked_as_recurred(blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD + 1)
        );
    }

    /// A unit `u-esc` escalated, then `hold`'s events: the run log the dock's hold rows read.
    fn escalated_then(hold: &[(&str, &str)]) -> Vec<Event> {
        [
            (ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            (ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
        ]
        .iter()
        .chain(hold)
        .map(|(type_, body)| ev(type_, body))
        .collect()
    }

    /// WHAT A PERSON SEES: the dock lists `held` for a hold whose latest `RunHeld` carries
    /// `needs_person`, first ahead of every other kind and naming the open hold's latest cause and
    /// action, never an earlier released hold's, and lists nothing for a hold that needs no person,
    /// a released hold, or a hold whose events the attention fold cannot decode.
    #[test]
    fn dock_lists_held_first_for_a_hold_that_needs_a_person_and_nothing_for_any_other() {
        use rigger_domain::run::{TYPE_RUN_HELD, TYPE_RUN_RELEASED};
        let needs = (
            TYPE_RUN_HELD,
            r#"{"cause":"auth","action":"log in again","needs_person":true,"by":"host"}"#,
        );
        let no_person = (
            TYPE_RUN_HELD,
            r#"{"cause":"api-unstable","action":"wait for the canary","by":"host"}"#,
        );
        let released = (TYPE_RUN_RELEASED, r#"{"by":"operator","held_for_s":60}"#);
        let undecodable_release = (TYPE_RUN_RELEASED, r#"{"held_for_s":"x"}"#);
        let held = (ledger::ATTENTION_HELD, "run: held - auth - log in again");
        let escalated = (
            ledger::ATTENTION_ESCALATED,
            "u-esc: escalated after exhausting remediation",
        );
        let cases = vec![
            (
                "a hold that needs a person is listed first, ahead of an escalation",
                vec![needs],
                vec![held, escalated],
            ),
            (
                "a hold that needs no person lists nothing",
                vec![no_person],
                vec![escalated],
            ),
            (
                "a released hold lists nothing",
                vec![needs, released],
                vec![escalated],
            ),
            (
                "a hold after a released one is listed under its own cause, not the earlier hold's",
                vec![no_person, released, needs],
                vec![held, escalated],
            ),
            (
                "a hold upgraded to need a person is listed under its latest cause",
                vec![no_person, needs],
                vec![held, escalated],
            ),
            (
                "a hold whose latest RunHeld needs no person lists nothing",
                vec![needs, no_person],
                vec![escalated],
            ),
            (
                "a hold whose earlier release does not decode lists nothing",
                vec![needs, undecodable_release, needs],
                vec![escalated],
            ),
        ];
        for (name, hold, want) in cases {
            let events = escalated_then(hold.as_slice());
            let docked = dock(
                &ledger::project(&events).unwrap(),
                &events,
                &BTreeMap::new(),
                &[],
            );
            let got: Vec<(&str, String)> = docked
                .needs_you
                .iter()
                .map(|entry| (entry.kind, entry.line()))
                .collect();
            let want: Vec<(&str, String)> = want
                .into_iter()
                .map(|(kind, line)| (kind, line.to_string()))
                .collect();
            assert_eq!(got, want, "{name}");
        }
    }

    /// A clean run (no units at all) needs nobody: an empty dock, and the
    /// statusline reads `healthy`.
    #[test]
    fn dock_and_statusline_are_clean_on_an_empty_run() {
        let events: Vec<Event> = vec![];
        let run = ledger::project(&events).unwrap();
        let d = dock(&run, &events, &BTreeMap::new(), &[]);
        assert!(d.needs_you.is_empty());
        let blockers = blocker::from_state(&run, 3, &BTreeMap::new());
        assert_eq!(statusline(&run, &blockers, &d), "- . 0/0 units . healthy");
    }

    /// The statusline of `events` (blockers at the recurrence threshold 3), with how many
    /// current blockers it was built over.
    fn statusline_of(events: &[Event]) -> (String, usize) {
        let run = ledger::project(events).unwrap();
        let blockers = blocker::from_state(&run, 3, &BTreeMap::new());
        let d = dock(&run, events, &BTreeMap::new(), &[]);
        (statusline(&run, &blockers, &d), blockers.len())
    }

    crate::test_cases! {
        /// The statusline names the focus unit (the first non-terminal one, in lexical id
        /// order), the landed/total count, and the `working` health word for a unit still
        /// building with no needs-you condition.
        statusline_reports_focus_landed_and_working: assert_eq!(
            statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
                ev(
                    ledger::TYPE_UNIT_INTEGRATED,
                    r#"{"id":"u1","commit":"abc"}"#,
                ),
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u2"}"#),
            ])
            .0,
            "u2 . 1/2 units . working"
        );
        /// The statusline reports `done` once every unit has landed and nothing else needs
        /// attention.
        statusline_reports_done_when_every_unit_landed: assert_eq!(
            statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
                ev(
                    ledger::TYPE_UNIT_INTEGRATED,
                    r#"{"id":"u1","commit":"abc"}"#,
                ),
            ])
            .0,
            "- . 1/1 units . done"
        );
        /// The statusline's health word is `needs-you` whenever the dock is non-empty, even if
        /// that same unit also carries a current-blocker line (an escalated unit is both) -
        /// needs-you takes precedence over working.
        statusline_reports_needs_you_over_working: {
            let (line, blockers) = statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
                ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
            ]);
            assert!(blockers > 0, "an escalated unit is also a blocker");
            assert_eq!(line, "- . 0/1 units . needs-you");
        };
        /// WHAT A PERSON SEES: a held run reads `held` over `working` when no dock entry stands,
        /// its hold needing no person.
        statusline_reads_held_over_working: assert_eq!(
            statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
                ev(rigger_domain::run::TYPE_RUN_HELD, r#"{"cause":"api-unstable"}"#),
            ]),
            ("u1 . 0/1 units . held".to_string(), 1)
        );
        /// A hold's own `held` dock entry is no other entry: a held run whose hold needs a person
        /// still reads `held`.
        statusline_reads_held_when_the_hold_is_the_only_dock_entry: assert_eq!(
            statusline_of(&[ev(
                rigger_domain::run::TYPE_RUN_HELD,
                r#"{"cause":"auth","needs_person":true}"#,
            )])
            .0,
            "- . 0/0 units . held"
        );
        /// A dock entry other than `held` reads `needs-you` over a hold.
        statusline_reads_needs_you_over_held: assert_eq!(
            statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
                ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
                ev(
                    rigger_domain::run::TYPE_RUN_HELD,
                    r#"{"cause":"auth","needs_person":true}"#,
                ),
            ])
            .0,
            "- . 0/1 units . needs-you"
        );
        /// A released hold leaves the run reading as it did before the hold.
        statusline_reads_working_once_the_hold_is_released: assert_eq!(
            statusline_of(&[
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
                ev(rigger_domain::run::TYPE_RUN_HELD, r#"{"cause":"api-unstable"}"#),
                ev(rigger_domain::run::TYPE_RUN_RELEASED, r#"{"held_for_s":5}"#),
            ])
            .0,
            "u1 . 0/1 units . working"
        );
    }

    /// A run is done only when
    /// every unit its latest recorded DAG owes has landed. Between one unit's landing and the
    /// next unit's start the run reads not done, counts landed of owed and offers no release;
    /// a later record replaces the owed set; a slice with no record reads as it always has.
    #[test]
    fn done_and_the_statusline_count_what_the_run_owes() {
        let dag = |units: &str| {
            ev(
                ledger::TYPE_DAG_RECORDED,
                &format!(r#"{{"units":{units}}}"#),
            )
        };
        let started = |id: &str| ev(ledger::TYPE_UNIT_STARTED, &format!(r#"{{"id":"{id}"}}"#));
        let landed = |id: &str| {
            ev(
                ledger::TYPE_UNIT_INTEGRATED,
                &format!(r#"{{"id":"{id}","commit":"abc"}}"#),
            )
        };
        let a_landed_b_owed = vec![dag(r#"["a","b"]"#), started("a"), landed("a")];
        let both_landed = [a_landed_b_owed.clone(), vec![started("b"), landed("b")]].concat();
        let b_dropped_c_owed = [a_landed_b_owed.clone(), vec![dag(r#"["a","c"]"#)]].concat();
        let no_record = vec![started("a"), landed("a")];
        let deferred_failed = [
            both_landed.clone(),
            vec![ev(ledger::TYPE_DEFERRED_GATE_FAILED, r#"{"gate":"itest"}"#)],
        ]
        .concat();
        let coverage_gap = [
            a_landed_b_owed.clone(),
            vec![ev(ledger::TYPE_SPEC_DEFECT, r#"{"criterion":"c"}"#)],
        ]
        .concat();
        // (case, the run slice, done, release-ready, the statusline)
        let rows: [(&str, Vec<Event>, bool, bool, &str); 6] = [
            (
                "a landed, b owed and not started",
                a_landed_b_owed,
                false,
                false,
                "- . 1/2 units . working",
            ),
            (
                "both owed units landed",
                both_landed,
                true,
                true,
                "- . 2/2 units . done",
            ),
            (
                "a later record drops b and owes c",
                b_dropped_c_owed,
                false,
                false,
                "- . 1/2 units . working",
            ),
            (
                "no record: today's reading",
                no_record,
                true,
                true,
                "- . 1/1 units . done",
            ),
            (
                "every unit landed behind a failed deferred gate",
                deferred_failed,
                false,
                false,
                "- . 2/2 units . healthy",
            ),
            (
                "an owed unit unstarted on a coverage-gap stop",
                coverage_gap,
                false,
                false,
                "- . 1/2 units . healthy",
            ),
        ];
        for (case, events, done, release_ready, line) in rows {
            let run = ledger::project(&events).unwrap();
            assert_eq!(run.done(), done, "{case}: done");
            assert_eq!(
                run.release_ready(
                    "rigger-run",
                    "origin/main",
                    || Some(ledger::HandOver::PullRequest),
                    || None
                )
                .is_some(),
                release_ready,
                "{case}: release-ready"
            );
            assert_eq!(folded(&events).statusline, line, "{case}: statusline");
        }
    }

    /// Determinism: folding the same stream twice yields byte-identical
    /// `ConsoleState`s (no `HashMap`, no clock, no randomness in the fold).
    #[test]
    fn fold_is_deterministic() {
        let events = vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-churn"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-churn","attempts":2,"cause":"reject"}"#,
            ),
        ];
        assert_eq!(folded(&events), folded(&events));
    }

    /// SCRUB_TRACK, integration marks (spec 94 c3 Design, "6.9"): a `UnitIntegrated` event
    /// is an "accent, taller" mark naming the landed unit - mutation-discriminating (dropping
    /// the `tall`/`color` literals, or the id, changes this assertion).
    #[test]
    fn scrub_track_marks_an_integration_accent_and_tall() {
        let mut e0 = ev(
            ledger::TYPE_UNIT_INTEGRATED,
            r#"{"id":"u1","commit":"abc"}"#,
        );
        e0.position = 5;
        let track = scrub_track(&[e0]);
        assert_eq!(track.marks.len(), 1, "{:?}", track.marks);
        let m = &track.marks[0];
        assert_eq!(m.position, 5);
        assert_eq!(m.kind, "integration");
        assert_eq!(m.color, "accent");
        assert!(m.tall, "an integration mark is taller than a verdict");
        assert_eq!(m.tooltip, "u1: integrated");
    }

    /// SCRUB_TRACK, verdict marks: a per-unit adjudicator APPROVE is green, a REJECT is red -
    /// the exact "verdicts (red reject, green approve)" wording, read from the SAME
    /// `Adjudication::verdict` a review-quality/finding-expiry consumer already reads (never a
    /// second, re-derived approve/reject classification).
    #[test]
    fn scrub_track_marks_unit_verdicts_red_and_green() {
        let events = vec![
            adjudicator_result(
                "u1/adjudicator#0",
                r#"{"verdict":"reject","cause":"genuine-defect"}"#,
                3,
            ),
            adjudicator_result("u1/adjudicator#1", r#"{"verdict":"approve"}"#, 9),
        ];
        let track = scrub_track(&events);
        assert_eq!(track.marks.len(), 2, "{:?}", track.marks);
        assert_eq!(track.marks[0].position, 3);
        assert_eq!(track.marks[0].kind, "verdict");
        assert_eq!(track.marks[0].color, "red");
        assert!(!track.marks[0].tall);
        assert_eq!(track.marks[0].tooltip, "u1: reject");
        assert_eq!(track.marks[1].position, 9);
        assert_eq!(track.marks[1].kind, "verdict");
        assert_eq!(track.marks[1].color, "green");
        assert_eq!(track.marks[1].tooltip, "u1: approve");
    }

    /// SCRUB_TRACK, the plan approval: an adjudicator result for the `plan-critique` unit is
    /// its OWN mark kind (`"plan"`), distinct from an ordinary per-unit `"verdict"` mark even
    /// though it rides the identical event shape - proven by mixing one of each in one stream.
    #[test]
    fn scrub_track_marks_the_plan_critique_approval_distinctly() {
        let events = vec![
            adjudicator_result("plan-critique/adjudicator#0", r#"{"verdict":"approve"}"#, 1),
            adjudicator_result("u1/adjudicator#0", r#"{"verdict":"approve"}"#, 4),
        ];
        let track = scrub_track(&events);
        assert_eq!(track.marks.len(), 2, "{:?}", track.marks);
        assert_eq!(track.marks[0].kind, "plan");
        assert_eq!(track.marks[0].tooltip, "plan critique: approve");
        assert_eq!(track.marks[1].kind, "verdict");
    }

    /// SCRUB_TRACK never marks a non-adjudicator result even when its output is
    /// verdict-shaped (a lens echoing the vocabulary) - only an adjudicator disposes,
    /// mirroring `SpawnResult::adjudication`'s own self-gate.
    #[test]
    fn scrub_track_ignores_a_non_adjudicator_result() {
        let events = vec![adjudicator_result(
            "u1/sdet#0",
            r#"{"verdict":"approve"}"#,
            2,
        )];
        let track = scrub_track(&events);
        assert!(track.marks.is_empty(), "{:?}", track.marks);
    }

    /// SCRUB_TRACK, the old-contract sentinel: an adjudicator result whose verdict line
    /// carries `upheld`/`discarded` but NO `verdict` key at all (`Adjudication::verdict`'s
    /// own doc comment: "an old-contract line naming only upheld/discarded" - a run recorded
    /// before this criterion existed) parses to `Some(Adjudication)` with `verdict: None`,
    /// not `None` outright - a DIFFERENT sentinel than `scrub_track_ignores_a_non_adjudicator_result`
    /// (non-adjudicator) or the "no verdict line at all" case `adjudication()`'s own test
    /// covers. `verdict_mark` must degrade to no mark here too, never a guessed colour for
    /// the CONSTRAINTS WALK's "an older run lacking a field - the fold renders the blank,
    /// never fails" - mutation-discriminating against a permissive default match arm (e.g.
    /// `_ => "gray"` in place of `_ => return None`), which this test would catch but an
    /// empty-string-verdict probe could not (an empty string already falls through the
    /// existing match's `_` arm harmlessly either way).
    #[test]
    fn scrub_track_marks_nothing_for_an_old_contract_line_with_no_verdict_key() {
        let events = vec![adjudicator_result(
            "u1/adjudicator#0",
            r#"{"upheld":["f1"],"discarded":[]}"#,
            6,
        )];
        // Confirm the test's own premise against the real parser, not just the mark logic:
        // this line DOES parse to Some(Adjudication) with verdict: None (the exact shape
        // verdict_mark's `?` chain must degrade on), never the "no verdict line" None case.
        let res = spawn::SpawnResult::from_event(&events[0]).expect("parses as a SpawnResult");
        let adj = res
            .adjudication()
            .expect("upheld/discarded alone still parses as a verdict-shaped line");
        assert_eq!(adj.verdict, None, "test setup: {adj:?}");

        let track = scrub_track(&events);
        assert!(
            track.marks.is_empty(),
            "an old-contract line with no verdict key must yield no mark, never a guessed \
             colour: {:?}",
            track.marks
        );
    }

    /// Events at positions 1.. recorded `secs` past the epoch (one per entry of `recorded`)
    /// yield exactly the hour ticks `(position, label)` of `expected` (`why`).
    fn assert_hour_ticks(recorded: &[u64], expected: &[(Position, &str)], why: &str) {
        use std::time::{Duration, SystemTime};
        let events: Vec<Event> = recorded
            .iter()
            .enumerate()
            .map(|(i, secs)| {
                let mut e = ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#);
                e.position = i as Position + 1;
                e.recorded_at = SystemTime::UNIX_EPOCH + Duration::from_secs(*secs);
                e
            })
            .collect();
        let track = scrub_track(&events);
        let expected: Vec<ScrubTick> = expected
            .iter()
            .map(|(position, label)| ScrubTick {
                position: *position,
                label: label.to_string(),
            })
            .collect();
        assert_eq!(track.ticks, expected, "{why}: {:?}", track.ticks);
    }

    crate::test_cases! {
        /// SCRUB_TRACK, hour ticks: consecutive events whose `recorded_at` crosses an hour
        /// boundary produce one tick per crossing, pinned to the position of the first event AT
        /// OR AFTER that boundary, labelled by the UTC hour - never a tick at the very first
        /// event (which only seeds the baseline, crossing nothing yet).
        scrub_track_ticks_one_per_hour_boundary_crossed: assert_hour_ticks(
            &[
                0,        // 00:00 - baseline, no tick
                30 * 60,  // 00:30 - same hour, no tick
                70 * 60,  // 01:10 - crosses into hour 1: tick at position 3
                3 * 3600, // 03:00 - crosses straight through hour 2 into hour 3
            ],
            &[(3, "01:00"), (4, "03:00")],
            "one tick per hour boundary crossed",
        );
        /// SCRUB_TRACK, hour ticks, the `>` vs `>=` boundary: once a REAL (non-epoch-sentinel)
        /// timestamp has seeded `last_hour`, a SECOND event still within that SAME hour must
        /// tick NEVER - only a STRICTLY greater hour crosses a boundary. The prior case's own
        /// same-hour event (`30 * 60` at position 2) cannot pin this: it is the run's very FIRST
        /// real timestamp, so `last_hour` is still `None` entering that check and the
        /// `is_some_and` short-circuits to `false` regardless of `>` vs `>=` - it exercises only
        /// the epoch-sentinel `continue` above, never this comparison. Here the baseline event
        /// carries a genuine non-zero timestamp, so the second, same-hour event actually reaches
        /// the `>`/`>=` comparison with `last_hour` already `Some(_)`.
        hour_ticks_never_double_ticks_a_second_event_within_the_seeded_hour: assert_hour_ticks(
            &[
                60,   // 00:01 - the first REAL timestamp: seeds hour 0, no tick
                1800, // 00:30 - still hour 0: no tick (pins `>`, not `>=`)
                3660, // 01:01 - crosses into hour 1: tick at position 3
            ],
            &[(3, "01:00")],
            "a same-hour event right after the seeded baseline must never tick",
        );
    }

    /// An event with the sentinel `recorded_at = UNIX_EPOCH` (no store has
    /// recorded it and its caller set no time) contributes no
    /// boundary crossing: a wasm-decoded stream with no wire timestamp degrades to no ticks,
    /// never a wall of spurious ones all piled at the epoch.
    #[test]
    fn scrub_track_ticks_are_silent_on_events_with_no_real_timestamp() {
        let events = vec![ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#)];
        let track = scrub_track(&events);
        assert!(track.ticks.is_empty(), "{:?}", track.ticks);
    }

    /// SCRUB_TRACK's marks are position-ordered regardless of the input slice's own order -
    /// a page renders this list directly, with no sort of its own.
    #[test]
    fn scrub_track_marks_are_position_ordered_regardless_of_input_order() {
        let mut later = ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u2","commit":"d"}"#);
        later.position = 8;
        let mut earlier = ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"c"}"#);
        earlier.position = 2;
        let track = scrub_track(&[later, earlier]);
        assert_eq!(
            track.marks.iter().map(|m| m.position).collect::<Vec<_>>(),
            vec![2, 8]
        );
    }

    /// A `SpawnRequested` event for `unit`/`role`#`attempt` at `position` - built through
    /// [`spawn::SpawnRequest`]'s own `to_event`, never a hand-assembled JSON literal, so
    /// these tests exercise the exact wire shape `spawn::recorded` reads in production.
    fn spawn_requested(unit: &str, role: &str, attempt: u32, position: Position) -> Event {
        let mut e = crate::spawn::test_request(unit, "implement", role, attempt, "do the thing")
            .to_event()
            .unwrap();
        e.position = position;
        e
    }

    /// PALETTE_COMMANDS, views: the eight views, in the tab bar's own left-to-right
    /// order, for even a completely empty session - a palette must still let a person
    /// jump to a view (or live/replay) when no run has been folded yet.
    #[test]
    fn palette_commands_lists_the_eight_views_in_tab_order() {
        let commands = palette_commands(&[]);
        let views: Vec<(&str, &str)> = commands
            .iter()
            .filter(|c| c.kind == "view")
            .map(|c| (c.id.as_str(), c.label.as_str()))
            .collect();
        assert_eq!(views, VIEWS.to_vec(), "{commands:?}");
    }

    /// PALETTE_COMMANDS, whole: a run's piece has no entry of its own, so what stands between the
    /// views and the two moves of the slider is the run's agents and nothing else.
    #[test]
    fn palette_commands_offers_a_piece_nothing_but_its_agents() {
        let events = [
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u90c1"}"#),
            spawn_requested("u90c1", "implementer", 0, 2),
        ];
        let commands = palette_commands(&events);
        let offered: Vec<(&str, &str)> = commands.iter().map(|c| (c.kind, c.id.as_str())).collect();
        let views = VIEWS.map(|(id, _)| ("view", id));
        let rest = [
            ("agent", "u90c1/implementer#0"),
            ("live", "live"),
            ("replay", "replay"),
        ];
        assert_eq!(offered, [&views[..], &rest].concat(), "{commands:?}");
    }

    /// PALETTE_COMMANDS, agents: one entry per DISTINCT spawn id a recorded
    /// `SpawnRequested` names - proven with two units' worth of spawns AND a repeated
    /// round (the same id parked twice, exactly what a retried or a resumed run can
    /// do) to prove this dedups by id itself, sorted, rather than emitting a
    /// row per event.
    #[test]
    fn palette_commands_lists_every_distinct_recorded_agent() {
        let events = vec![
            spawn_requested("u90c1", "implementer", 0, 1),
            spawn_requested("u90c2", "implementer", 0, 2),
            spawn_requested("u90c1", "implementer", 0, 3), // re-parked: same id again
        ];
        let commands = palette_commands(&events);
        let agents: Vec<&str> = commands
            .iter()
            .filter(|c| c.kind == "agent")
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(
            agents,
            vec!["u90c1/implementer#0", "u90c2/implementer#0"],
            "{commands:?}"
        );
        let labels: Vec<&str> = commands
            .iter()
            .filter(|c| c.kind == "agent")
            .map(|c| c.label.as_str())
            .collect();
        assert_eq!(
            labels,
            vec!["Agent: u90c1/implementer#0", "Agent: u90c2/implementer#0"],
            "{commands:?}"
        );
    }

    /// PALETTE_COMMANDS, live and replay: exactly one of each, present even for a
    /// completely empty session, and last in the list (after every view
    /// and agent entry) - the page renders them, it never invents them.
    #[test]
    fn palette_commands_includes_jump_to_live_and_replay_from_start() {
        let commands = palette_commands(&[]);
        let last_two: Vec<(&str, &str)> = commands
            .iter()
            .rev()
            .take(2)
            .rev()
            .map(|c| (c.kind, c.label.as_str()))
            .collect();
        assert_eq!(
            last_two,
            vec![("live", "Jump to live"), ("replay", "Replay from start")],
            "{commands:?}"
        );
    }

    /// PALETTE_COMMANDS degrades, never fails, on a malformed `SpawnRequested` (spec 94's
    /// own CONSTRAINTS WALK: "An older run lacking a field - the fold renders the blank,
    /// never fails") - the bad entry loses only its own agent row; the views/live/replay
    /// sections it doesn't depend on still answer in full.
    #[test]
    fn palette_commands_omits_only_a_malformed_spawn_requested_entry() {
        let bad = Event::new(spawn::TYPE_SPAWN_REQUESTED, b"not json".to_vec());
        let commands = palette_commands(&[bad]);
        assert!(!commands.is_empty(), "{commands:?}");
        assert!(
            commands.iter().any(|c| c.kind == "view" && c.id == "fleet"),
            "{commands:?}"
        );
        assert!(commands.iter().any(|c| c.kind == "live"), "{commands:?}");
        assert!(commands.iter().any(|c| c.kind == "replay"), "{commands:?}");
        assert!(
            !commands.iter().any(|c| c.kind == "agent"),
            "a malformed spawn must never produce an agent row: {commands:?}"
        );
    }

    /// PALETTE_COMMANDS, mixed log: a valid spawn survives alongside a malformed one in
    /// the SAME event log - proving the skip is per-event, not an all-or-nothing guard
    /// over the whole stream.
    #[test]
    fn palette_commands_keeps_a_valid_spawn_alongside_a_malformed_one() {
        let events = vec![
            spawn_requested("u90c1", "implementer", 0, 1),
            Event::new(spawn::TYPE_SPAWN_REQUESTED, b"not json".to_vec()),
        ];
        let commands = palette_commands(&events);
        let agents: Vec<&str> = commands
            .iter()
            .filter(|c| c.kind == "agent")
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(agents, vec!["u90c1/implementer#0"], "{commands:?}");
    }
}
