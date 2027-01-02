//! Live agent-progress telemetry (spec 14, Gap 27): a SEPARATE, non-replayed event store
//! that records what an agent is doing BETWEEN milestones.
//!
//! The event store the conductor drives records only milestones - `DecisionMade`,
//! `SpawnResult`, `GateVerdict` - so an agent can work for many minutes (grounding,
//! reading, editing, running gates) with the run stream showing a blackout. This store
//! closes that blind spot WITHOUT touching the replay-authoritative log: it lives in its
//! own file (`.rigger/progress.db`, a sibling of `.rigger/graph.db`), so NO run-stream fold -
//! the ledger, the spawn frontier, [`crate::metrics::project`], the conductor, the context
//! graph - can ever read it, and the run stream, its projections, and replay are
//! byte-identical whether or not any progress was ever emitted. Agents WRITE it via `rigger
//! progress <id> "<activity>"`, and the host and the supervisor record what they see on it
//! ([`SpawnLaunched`], [`StopFailure`], [`ApiRetry`], [`SupervisorBeat`]). rigger READS it live -
//! unit 2's consolidator folds it into the per-agent view, [`crate::metrics::grep_fallbacks`]
//! counts this store's `grep-fallback:` lines for the dash, and the host classes a failed session
//! from its [`StopFailure`] records, counts a run's failed launches from its closes
//! ([`failed_closes_since`]), times a session's silence from its [`ApiRetry`] and
//! [`SupervisorBeat`] records, and a supervisor's start closes every launch it holds open
//! ([`open_launches`]) - never in a run-stream fold, so the isolation that keeps replay
//! byte-identical is preserved. A launch's records carry a revision of the run stream, the one
//! order a progress record takes against a run-stream event: a close the one its writer last read,
//! and an open record the one the launch was told the run's questions up to, by which a session at
//! work is told of what the operator records after it ([`at_work`]).
//!
//! Beside the view of the run's agents stand the reads of the RUN's own records that say who is at
//! work in it: its open requests ([`open_requests`], spec 324), which a launch record can open again,
//! its requests at work ([`requests_at_work`], spec 322), whether it is stopped on a spec defect
//! ([`is_stopped_on_a_spec_defect`]), the units paused until an agent is asked
//! for again ([`paused`]), and the record that last showed the run move ([`last_sign`], spec 322).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::contextgraph::TYPE_GATE_VERDICT;
use crate::eventstore::{self, Direction, Error, Event, EventStore, Revision};
use crate::ledger::{
    self, RunState, TYPE_SPEC_DEFECT, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::run::{META_RUN_ID, TYPE_RUN_STARTED};
use crate::spawn::{
    self, SpawnEvent, SpawnRequest, SpawnResult, WaveItem, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};

/// The stream the progress store's events live on WITHIN its own db file. Its file already
/// isolates it from the run stream; the dedicated stream name keeps the store
/// self-describing (and lets a consolidator read exactly the progress events).
pub const STREAM: &str = "progress";

/// The stream ONE run's progress lives on within the progress store (spec 101): `progress/<run
/// id>`, or [`STREAM`] itself for a report made before any run started. A stream per run is the
/// run boundary in this store, so a reader folds its run's progress by reading that stream from
/// its start - exactly the run's reports, never another run's.
pub fn stream_of(run_id: &str) -> String {
    if run_id.is_empty() {
        STREAM.to_string()
    } else {
        format!("{STREAM}/{run_id}")
    }
}

/// Run `run_id`'s progress reports out of the progress `store`, oldest first: its own stream
/// ([`stream_of`]) read from the start, so the read costs exactly the run's reports - the one
/// read `rigger status`, the dash and the `rigger_activity` tool fold.
pub fn read_run(store: &dyn EventStore, run_id: &str) -> Result<Vec<Event>, Error> {
    store.read_stream(&stream_of(run_id), 0, Direction::Forward)
}

/// A progress-store record that appends as one event of its own [`EVENT_TYPE`](Self::EVENT_TYPE),
/// stamped with the run it belongs to - the ONE shape every record this store holds is built
/// with ([`AgentProgress`], [`SpawnLaunched`], [`StopFailure`], [`ApiRetry`],
/// [`SupervisorBeat`]).
pub trait RunStamped: Serialize {
    /// The event type this record serializes as.
    const EVENT_TYPE: &'static str;

    /// Build the appendable event, stamped with the run it belongs to (via [`META_RUN_ID`],
    /// the same key the conductor stamps on run events) so unit 2's consolidator can scope
    /// progress to the current run. An empty `run_id` (no run started yet) carries no stamp.
    /// `pub(crate)`: the impure write path ([`crate::progress_store`]) is the only caller
    /// outside this module.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the *_store sibling under core-only
    fn to_stamped_event(&self, run_id: &str) -> Result<Event, serde_json::Error> {
        let ev = Event::new(Self::EVENT_TYPE, serde_json::to_vec(self)?);
        Ok(if run_id.is_empty() {
            ev
        } else {
            ev.with_meta(META_RUN_ID, run_id)
        })
    }
}

/// The event type an [`AgentProgress`] serializes as. It is deliberately NOT in the run
/// store, so nothing that folds the run stream can observe it - the isolation is the file
/// boundary, not a fold that skips this type.
pub const TYPE_AGENT_PROGRESS: &str = "AgentProgress";

/// The prefix an agent stamps on a progress line when it fell back to grep over the PROJECT'S
/// SOURCES because the graph could not answer (spec 58): `rigger progress <id> 'grep-fallback:
/// <what the graph did not answer>'`. Every such line is a graph-coverage gap recorded IN the
/// event log; [`crate::metrics::grep_fallbacks`] counts them per run so the fallback rate is
/// visible run-over-run. It is the single source of truth for what a fallback line looks like,
/// shared by the writer (the `working-discipline` built-in's lookup instruction) and the reader
/// (the metric).
pub const GREP_FALLBACK_PREFIX: &str = "grep-fallback:";

/// The prefix of the line the host records when a session starts, naming the helper servers the
/// session connected to. It is the run's record of them, never what the agent is doing:
/// [`consolidate`] passes over every line that begins with it. Shared by that reader and the
/// writer (the host's `system/init` arm).
pub const MCP_SERVERS_PREFIX: &str = "mcp servers:";

/// What [`consolidate`] says an agent is doing while no line says otherwise.
pub const STARTING: &str = "nothing reported yet";

/// One fine-grained progress report: the spawn it belongs to and a short human line of what
/// that agent just did (a grep, a build, a commit, a decision). The event's recorded
/// position and `recorded_at` order a spawn's reports and give each an age, so no explicit
/// sequence field is carried - the store's append ordering subsumes it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentProgress {
    /// The deterministic spawn id this report is about (e.g. `s12-unit4/implementer#0`).
    pub id: String,
    /// A short, human, one-line description of the agent's latest step.
    pub activity: String,
    /// The run stream's revision a hold-probe line probed (the revision of the hold's latest
    /// `RunHeld`, [`crate::hold_probe::OwedProbe::line`]), `None` on every other line.
    /// [`crate::hold_probe::owed_probe`] counts a hold's probes by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Revision>,
}

impl AgentProgress {
    /// Whether this progress line reports a grep fallback over the project's sources - its
    /// [`activity`](AgentProgress::activity) begins with [`GREP_FALLBACK_PREFIX`] (a single
    /// leading run of whitespace tolerated). This is the ONE definition of a fallback line;
    /// [`crate::metrics::grep_fallbacks`] counts the lines this returns `true` for.
    pub fn is_grep_fallback(&self) -> bool {
        self.activity.trim_start().starts_with(GREP_FALLBACK_PREFIX)
    }
}

impl RunStamped for AgentProgress {
    const EVENT_TYPE: &'static str = TYPE_AGENT_PROGRESS;
}

/// The [`AgentProgress`] events among `progress_events`, in their order: the one reader of the
/// agents' progress lines on a progress-store slice, which also carries [`SpawnLaunched`],
/// [`StopFailure`], [`ApiRetry`] and [`SupervisorBeat`] records. It leaves a line's body
/// undecoded, so a reader that renders a malformed body rather than dropping it keeps the line.
pub fn agent_progress_events(progress_events: &[Event]) -> impl Iterator<Item = &Event> {
    progress_events
        .iter()
        .filter(|e| e.type_ == TYPE_AGENT_PROGRESS)
}

/// Each [`AgentProgress`] line [`agent_progress_events`] reads, beside its event, in their
/// order: a body that does not decode names no line.
pub fn decoded_progress(
    progress_events: &[Event],
) -> impl Iterator<Item = (&Event, AgentProgress)> {
    agent_progress_events(progress_events)
        .filter_map(|e| Some((e, serde_json::from_slice(&e.data).ok()?)))
}

/// The event type a [`SpawnLaunched`] record serializes as (spec 104 criterion 1: THE
/// LAUNCH IS TYPED). Recorded to the progress store - never the run stream, same file
/// boundary as [`TYPE_AGENT_PROGRESS`] - the moment the host starts a child agent process,
/// so a fresh process can always tell whether a spawn's latest launch ever actually
/// started, from the log alone.
pub const TYPE_SPAWN_LAUNCHED: &str = "SpawnLaunched";

/// One host-issued launch of a spawn's agent process
/// (`docs/architecture-addendum-claude-code-integration.md` §4.1). The host mints
/// [`session_id`](Self::session_id) and records this BEFORE starting the child - "before
/// the child starts" is the caller's ordering to keep, not something this pure type can
/// enforce itself. The SAME type serves both halves of the record (spec 104 criteria
/// 5/6): an OPEN write carries `started` with `ended`/`class` both `None`; a CLOSING write
/// ([`SpawnLaunched::closed`]) is a SEPARATE appended event (the progress store is
/// append-only) for the same `spawn`/`launch`, with `ended`/`class` set - the LATEST record
/// per (`spawn`, `launch`) key is the one that says whether the launch is still open.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpawnLaunched {
    /// The deterministic spawn id this launch belongs to (e.g. `u/implementer#0`).
    pub spawn: String,
    /// The 0-based ordinal of this launch within the spawn's current attempt: 0 for the
    /// first launch, and the ordinal after the highest recorded for the spawn for every later
    /// one, whatever brought it: a relaunch after an API-side fault, the resume fallback or a
    /// restart. Distinct from the spawn id's own `#<attempt>` remediation counter.
    pub launch: u32,
    /// The session id the host minted for this launch (`--session-id`/`--resume`).
    pub session_id: String,
    /// The session this launch CONTINUES (`claude -p --resume <session_id>`), or `None`
    /// for a fresh launch: a later attempt or review round of a role continues the session
    /// its earlier spawn on the same unit recorded (`SpawnOpts::resumed_from`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resumed_from: Option<String>,
    /// Unix seconds the host started this launch. Caller-supplied: this type never reads
    /// the clock itself, so it stays usable from a pure/core call site.
    pub started: u64,
    /// How this launch ENDED, or `None` while still open (spec 104 criteria 5/6; the
    /// architecture addendum §4.1's own "at exit it closes the record with `ended:
    /// completed | interrupted | fault | stopped` and the class"): one of
    /// [`ENDED_COMPLETED`] (a first non-error `result` landed), [`ENDED_INTERRUPTED`] (the
    /// host ended a `--resume` launch that yielded no `system/init` and fell back to a fresh
    /// one, or a host with a hold sink closed in place of a `fault` an ending whose class holds
    /// or waits, or any ending on a held run, or a supervisor's start found the launch still
    /// open), [`ENDED_FAULT`] (any other session that left no usable `result`), or
    /// [`ENDED_STOPPED`] (THE STOP's silence expiry). A plain string so the record reads
    /// whatever a later writer's ending says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<String>,
    /// The failure class this launch ended under, criterion 5's `AgentFailure` category: a
    /// `fault` close's and that of an `interrupted` close written in a `fault`'s place, which keeps
    /// why the launch ended. `None` for `completed`, `stopped`, the resume fallback's `interrupted`
    /// and the start-up reconciliation's, which carry no class.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
    /// On a close, the run stream's revision the host last read when it wrote it, `None` when
    /// written before spec 105, when the host holds no sink to read it from and when that read
    /// failed. [`failed_closes_since`] orders a close against a `RunReleased` by it, an unstamped
    /// close by the last stamp before it. On an open record, the revision the launch was told the
    /// run's questions up to ([`SpawnOpts::told_up_to`](crate::agent::SpawnOpts::told_up_to), spec
    /// 211), or in a run of none that of the newest decision then (spec 225), `None` when written
    /// before those specs and for a spawn of no run: [`at_work`] orders what is recorded against the
    /// session by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<Revision>,
    /// The directory the host launched the session in, empty on a close, on an open record
    /// written before spec 105 and for a launch with no unit tree. Its one reader is a
    /// supervisor start's reconciliation (`reconcile_open_launches` in `src/cli/run.rs`), which,
    /// for a launch [`open_launches`] finds open, reaps what is still rooted under it only when it
    /// lies strictly under the project's scratch root.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub dir: String,
    /// The model the host launched the session on, its `--model`. Empty on a close, on an open
    /// record written before this field and for a launch on the host's default model.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The fallback models the host launched the session with, its `--fallback-model`. Empty on
    /// a close, on an open record written before this field and for a launch without one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub fallback_model: String,
    /// The effort the host launched the session at, its `--effort`. Empty on a close, on an open
    /// record written before this field and for a launch at the host's default effort.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub effort: String,
    /// Who chose the models and effort this launch was given (`AgentDef::chosen_by`). Empty on a
    /// close and on an open record written before this field.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub chosen_by: String,
}

impl RunStamped for SpawnLaunched {
    const EVENT_TYPE: &'static str = TYPE_SPAWN_LAUNCHED;
}

impl SpawnLaunched {
    /// Build the CLOSING record for an already-open launch (spec 104 criteria 5/6): the
    /// progress store is append-only (spec 93), so closing is a SEPARATE event, never a
    /// mutation of the open record - this is the one place that shape is assembled, so
    /// FAILURE CLASS, STOP, THE RESUME FALLBACK and the supervisor reconciliation share it
    /// rather than each building a divergent literal. `session_id` identifies WHICH launch is
    /// closing; `started`/`resumed_from` are left at their defaults because only the LATEST
    /// record's [`is_open`](Self::is_open) decides open-vs-closed - the
    /// original open record (already durable) is what carries those, the
    /// [`dir`](Self::dir), the models and effort the launch was given and their
    /// [`chosen_by`](Self::chosen_by) included. An empty `class`
    /// stores as `None` (see [`class`](Self::class) for the closes that carry none). The
    /// [`revision`](Self::revision) stays `None`: the host stamps its own closes, and a
    /// supervisor's reconciliation close orders against nothing.
    pub fn closed(
        spawn: impl Into<String>,
        launch: u32,
        session_id: impl Into<String>,
        ended: &str,
        class: &str,
    ) -> SpawnLaunched {
        SpawnLaunched {
            spawn: spawn.into(),
            launch,
            session_id: session_id.into(),
            resumed_from: None,
            started: 0,
            ended: Some(ended.to_string()),
            class: if class.is_empty() {
                None
            } else {
                Some(class.to_string())
            },
            revision: None,
            dir: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            effort: String::new(),
            chosen_by: String::new(),
        }
    }

    /// Whether this record leaves its launch open: it carries no [`ended`](Self::ended). The one
    /// spelling of an open record, which [`open_launches`], [`latest_stop_failure_class`] and
    /// [`failed_closes_since`] read.
    pub fn is_open(&self) -> bool {
        self.ended.is_none()
    }
}

/// The `ended` of a launch whose first `result` was not an error.
pub const ENDED_COMPLETED: &str = "completed";

/// The `ended` of a resume that fell back, of an ending a hold answers and of a launch a
/// supervisor's start found open: no launch failed.
pub const ENDED_INTERRUPTED: &str = "interrupted";

/// The `ended` of a launch that left no usable `result`.
pub const ENDED_FAULT: &str = "fault";

/// The `ended` of a launch THE STOP ended.
pub const ENDED_STOPPED: &str = "stopped";

/// How many consecutive failed closes hold a run `api-unstable`.
pub const API_UNSTABLE_CLOSES: usize = 3;

/// Whether a close stamped `close` lies after the `RunReleased` at revision `release`, the one
/// order a progress record takes against a release. PURE. A close stamped at the release's own
/// revision follows it, since its writer read it, and an unstamped close follows no stamped
/// release.
pub fn closed_after_release(close: Option<Revision>, release: Option<Revision>) -> bool {
    close >= release
}

/// The count of [`ENDED_FAULT`] and [`ENDED_STOPPED`] closes across the run's `progress_events`
/// (one run's progress stream, in stream order) since the later of the last
/// [`ENDED_COMPLETED`] close and the last `RunReleased`, whose revision is `released`. PURE.
///
/// Closes order by [`SpawnLaunched::revision`]: no run-stream event lands during an outage, so
/// closes share a stamp, and a tie falls to progress-stream order. A close counts when it lies
/// after `released` ([`closed_after_release`]). An unstamped close takes the stamp of the last
/// stamped close before it in progress-stream order, since it was written after that one, so a
/// `completed` close whose writer's head read failed still ends the count where it stands; with no
/// stamped close before it, a close written before spec 105 among them, it orders before every
/// stamped one and counts as it stands. An
/// [`ENDED_INTERRUPTED`] close neither counts nor resets: the resume fallback, a hold or a
/// supervisor start's reconciliation wrote it, and no launch failed. Nor does a close whose class
/// `rejected` names, a class whose row says the API refused the request as the conductor built it:
/// the request failed, not the API.
pub fn failed_closes_since(
    progress_events: &[Event],
    released: Option<Revision>,
    rejected: impl Fn(&str) -> bool,
) -> usize {
    let mut stamp = None;
    let mut closes: Vec<SpawnLaunched> = decoded_launches(progress_events)
        .map(|(_, launch)| launch)
        .filter(|launch| !launch.is_open())
        .map(|mut close| {
            close.revision = close.revision.or(stamp);
            stamp = close.revision;
            close
        })
        .collect();
    closes.sort_by_key(|close| close.revision);
    closes
        .iter()
        .rev()
        .take_while(|close| {
            close.ended.as_deref() != Some(ENDED_COMPLETED)
                && closed_after_release(close.revision, released)
        })
        .filter(|close| {
            matches!(close.ended.as_deref(), Some(ENDED_FAULT | ENDED_STOPPED))
                && !close.class.as_deref().is_some_and(&rejected)
        })
        .count()
}

/// Every launch `progress_events` leave open, each with the event of the record that left it so,
/// which says whose the launch is, ordered by run, spawn and launch. PURE. The latest record of each (run, spawn,
/// launch) decides: a launch is open while its latest record carries no `ended`. A supervisor's
/// start reads it over the whole progress store, every run's stream at once, to close each launch
/// no live process still answers for.
pub fn open_launches(progress_events: &[Event]) -> Vec<(&Event, SpawnLaunched)> {
    let mut latest = BTreeMap::new();
    for (event, record) in decoded_launches(progress_events) {
        let run = event.meta.get(META_RUN_ID).cloned().unwrap_or_default();
        latest.insert((run, record.spawn.clone(), record.launch), (event, record));
    }
    latest
        .into_values()
        .filter(|(_, record)| record.is_open())
        .collect()
}

/// The [`SpawnLaunched`] records of `spawn` among `progress_events`, one run's records (spec 105,
/// RESUME BY SESSION), in stream order, the opening and closing records of every launch alike. A
/// record that does not decode names nothing. PURE: `progress_store::launch_records` reads the
/// run's records and folds them here.
pub fn launch_records_of(progress_events: &[Event], spawn: &str) -> Vec<SpawnLaunched> {
    decoded_launches(progress_events)
        .map(|(_, record)| record)
        .filter(|record| record.spawn == spawn)
        .collect()
}

/// The records of the latest launch among `records`, one spawn's records in one run in stream
/// order ([`launch_records_of`]): those of the highest ordinal they hold, its open record first
/// unless it was lost, or none when they hold none. Opening and closing records both count, so a
/// launch whose open record was lost still names its ordinal. PURE.
pub fn latest_launch_of(records: &[SpawnLaunched]) -> Vec<SpawnLaunched> {
    let latest = records.iter().map(|record| record.launch).max();
    records
        .iter()
        .filter(|record| Some(record.launch) == latest)
        .cloned()
        .collect()
}

/// `launched`, a launch's open record, then the open record of each launch whose session it continues,
/// newest first, along the chain of sessions `records` hold. A record names only the session it
/// continued, so a third relaunch reads back through two; a launch runs as the session its open
/// record names, or as the one its close names when its `system/init` named another. The walk takes
/// at most one step a record, so a cycle among them ends it. PURE.
pub fn chain_of<'a>(
    launched: &'a SpawnLaunched,
    records: &'a [SpawnLaunched],
) -> impl Iterator<Item = &'a SpawnLaunched> {
    let continued = |record: &&SpawnLaunched| {
        let session = (record.resumed_from.as_deref()).filter(|session| !session.is_empty())?;
        let ran = (records.iter()).find(|earlier| earlier.session_id == session)?;
        records.iter().find(|earlier| {
            earlier.is_open() && (&earlier.spawn, earlier.launch) == (&ran.spawn, ran.launch)
        })
    };
    std::iter::successors(Some(launched), continued).take(records.len() + 1)
}

/// The session at work for a spawn (spec 211), with those it continues, and where it began on the run's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AtWork {
    /// The session, as its launch's open record names it.
    pub session: String,
    /// That session and each it continues, whose words it holds.
    pub sessions: Vec<String>,
    /// The spawn each of [`sessions`](Self::sessions) was launched for, whose records are its own (spec 225).
    pub spawns: Vec<String>,
    /// The run stream's revision its launch was told the questions up to.
    pub launched_at: Revision,
    /// The revision the first of [`sessions`](Self::sessions) began at: no later than
    /// [`launched_at`](Self::launched_at).
    pub began_at: Revision,
}

/// THE SESSION AT WORK for `spawn` among `progress_events`, one run's records: that of its latest
/// launch while it is open, with the sessions that one continues, whichever spawn ran them
/// ([`chain_of`]). `None` when the spawn has no open launch, and when that launch's record does not
/// say what it was told up to ([`SpawnLaunched::revision`]). PURE.
pub fn at_work(progress_events: &[Event], spawn: &str) -> Option<AtWork> {
    let records: Vec<SpawnLaunched> = decoded_launches(progress_events)
        .map(|(_, record)| record)
        .collect();
    let latest = latest_launch_of(&launch_records_of(progress_events, spawn));
    let launched = latest.first()?;
    if !latest.iter().all(SpawnLaunched::is_open) {
        return None;
    }
    let launched_at = launched.revision?;
    let chain: Vec<&SpawnLaunched> = chain_of(launched, &records).collect();
    Some(AtWork {
        session: launched.session_id.clone(),
        sessions: chain.iter().map(|r| r.session_id.clone()).collect(),
        spawns: chain.iter().map(|r| r.spawn.clone()).collect(),
        launched_at,
        began_at: (chain.iter().filter_map(|r| r.revision)).fold(launched_at, Revision::min),
    })
}

/// The ordinal of the launch after `latest`, the last record of one spawn's latest launch in one
/// run ([`latest_launch_of`]): its ordinal plus one, or 0 when the run holds no launch of the
/// spawn. PURE: `progress_store::next_launch` and the headless host's first launch number a
/// launch here.
pub fn next_launch_after(latest: Option<&SpawnLaunched>) -> u32 {
    latest.map_or(0, |latest| latest.launch + 1)
}

/// Each [`SpawnLaunched`] record among `progress_events`, beside its event, in their order: a
/// record that does not decode names no launch.
pub fn decoded_launches(
    progress_events: &[Event],
) -> impl Iterator<Item = (&Event, SpawnLaunched)> {
    progress_events
        .iter()
        .filter_map(|e| Some((e, decode_launch(e)?)))
}

/// The [`SpawnLaunched`] record `e` carries; `None` for another type or a body that does not
/// decode.
fn decode_launch(e: &Event) -> Option<SpawnLaunched> {
    (e.type_ == TYPE_SPAWN_LAUNCHED)
        .then(|| serde_json::from_slice(&e.data).ok())
        .flatten()
}

/// The event type a [`StopFailure`] record serializes as (spec 104 criterion 5: A FAILURE
/// HAS A CLASS). Recorded to the progress store - never the run stream, same file boundary
/// as [`TYPE_SPAWN_LAUNCHED`] - by `rigger hook stop-failure --spawn <id> --class <category>`,
/// the per-spawn settings' `StopFailure` hook family (Design's THE HOOKS: "criterion 5's,
/// command, record and injection both"). Claude Code invokes that command the moment a turn
/// ends on one of [`crate::conductor::AgentFailure`]'s categories, so the class
/// survives even when the stream's own last line never arrives.
pub const TYPE_STOP_FAILURE: &str = "StopFailure";

/// One `StopFailure` hook firing: the spawn it ended and the error category Claude Code
/// reported for it. Keyed by [`spawn`](Self::spawn) ALONE - the hook command's own argv
/// (`--spawn <id> --class <category>`) carries no launch ordinal - so
/// [`latest_stop_failure_class`] scopes it to its launch by where it sits in the stream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopFailure {
    /// The deterministic spawn id this firing belongs to (e.g. `u/implementer#0`).
    pub spawn: String,
    /// Claude Code's own error-category string (e.g. `authentication_failed`), exactly as
    /// carried on the hook's installed `--class` argument - never re-derived or normalized
    /// here, so a category this crate's [`crate::conductor::AgentFailure`] does
    /// not yet recognize still records faithfully rather than being coerced at write time.
    pub class: String,
}

impl RunStamped for StopFailure {
    const EVENT_TYPE: &'static str = TYPE_STOP_FAILURE;
}

/// The latest `StopFailure` class recorded for `spawn_id` since that spawn's last launch opened -
/// "latest wins", the store's own append order breaking any tie, exactly like
/// [`AgentProgress`]'s per-id fold in [`consolidate`]. An open [`SpawnLaunched`] of the spawn
/// starts the count over, so a record of an earlier launch never classes a later one (spec 105),
/// by stream order and never by a comparison of seconds. PURE (no IO): `progress_events` is
/// already-read progress-store events, the host reading it after its own launch's open record.
/// `None` when no `StopFailure` event follows that open record.
pub fn latest_stop_failure_class(progress_events: &[Event], spawn_id: &str) -> Option<String> {
    let mut found = None;
    for e in progress_events {
        if let Some(launch) = decode_launch(e) {
            if launch.spawn == spawn_id && launch.is_open() {
                found = None;
            }
        } else if e.type_ == TYPE_STOP_FAILURE {
            if let Ok(sf) = serde_json::from_slice::<StopFailure>(&e.data) {
                if sf.spawn == spawn_id {
                    found = Some(sf.class);
                }
            }
        }
    }
    found
}

/// How many times `rigger hook stop` may hold one session of a writing spawn from stopping on a
/// tree its checkpoint would refuse, or a producer's tree holding work of its output outside a
/// commit, after which it lets the session stop with the refusal standing, for the conductor's
/// own handling to meet: a checkpoint's refusal, or a producer's uncommitted output, which fails
/// the stage's attempt. Three, as the conductor's bound on
/// conflict-resolution rounds (`CONFLICT_RESOLVE_BOUND`) is: room for a session to fix a cause
/// and take a second look, while a refusal no session can clear costs at most three turns.
/// Below Claude Code's own cap on consecutive stop-hook continuations, so the hook's bound is
/// the one that ends the loop.
pub const STOP_HOLD_BOUND: u32 = 3;

/// The prefix of the progress line `rigger hook stop` records each time it holds a session from
/// stopping: the one definition of a hold line, shared by the hook that writes it and
/// [`stop_holds_since_launch`], which counts them against [`STOP_HOLD_BOUND`].
pub const STOP_HELD_PREFIX: &str = "stop held";

/// The prefix of the progress line `rigger hook stop` records as it starts a check, before the
/// outcome line ([`STOP_ALLOWED_PREFIX`] or [`STOP_HELD_PREFIX`]) it records once the check ends.
pub const STOP_CHECK_PREFIX: &str = "stop check:";

/// The prefix of every progress line `rigger hook stop` records when it lets a session stop.
pub const STOP_ALLOWED_PREFIX: &str = "stop allowed";

/// The prefix of the progress line the host records when a session ended with a result while its
/// last stop check has no outcome line: the check, not the session, was cut short.
pub const STOP_UNANSWERED_PREFIX: &str = "stop check unanswered:";

/// The activities of `spawn_id`'s progress lines since its last open [`SpawnLaunched`], in
/// stream order: a relaunch or a resume is a new session, so its launch starts the lines over.
fn activities_since_launch(progress_events: &[Event], spawn_id: &str) -> Vec<AgentProgress> {
    let mut lines = Vec::new();
    for e in progress_events {
        if let Some(launch) = decode_launch(e) {
            if launch.spawn == spawn_id && launch.is_open() {
                lines.clear();
            }
        } else if e.type_ == TYPE_AGENT_PROGRESS {
            if let Ok(line) = serde_json::from_slice::<AgentProgress>(&e.data) {
                if line.id == spawn_id {
                    lines.push(line);
                }
            }
        }
    }
    lines
}

/// How many times `rigger hook stop` held `spawn_id`'s latest session from stopping: its progress
/// lines that begin with [`STOP_HELD_PREFIX`] since that spawn's last open [`SpawnLaunched`],
/// which starts the count over, since a relaunch or a resume is a new session with its own
/// bound. Scoped by stream order, as [`latest_stop_failure_class`] scopes its records. PURE (no
/// IO): `progress_events` is already-read progress-store events.
pub fn stop_holds_since_launch(progress_events: &[Event], spawn_id: &str) -> u32 {
    let lines = activities_since_launch(progress_events, spawn_id);
    let holds = lines
        .iter()
        .filter(|line| line.activity.starts_with(STOP_HELD_PREFIX))
        .count();
    u32::try_from(holds).unwrap_or(u32::MAX)
}

/// Whether `spawn_id`'s latest session has a stop check with no outcome after it: its last stop
/// line since its last open [`SpawnLaunched`] is a [`STOP_CHECK_PREFIX`] line, where an
/// allowance, a hold or an earlier [`STOP_UNANSWERED_PREFIX`] line would answer it. The host
/// cancels a stop hook at its bound without telling the hook, so the missing outcome line is
/// the only trace that check leaves. PURE (no IO): `progress_events` is already-read
/// progress-store events.
pub fn stop_check_unanswered_since_launch(progress_events: &[Event], spawn_id: &str) -> bool {
    let answers = [
        STOP_ALLOWED_PREFIX,
        STOP_HELD_PREFIX,
        STOP_UNANSWERED_PREFIX,
    ];
    activities_since_launch(progress_events, spawn_id)
        .iter()
        .rev()
        .map(|line| line.activity.as_str())
        .find(|a| a.starts_with(STOP_CHECK_PREFIX) || answers.iter().any(|p| a.starts_with(p)))
        .is_some_and(|a| a.starts_with(STOP_CHECK_PREFIX))
}

/// The event type an [`ApiRetry`] record serializes as (spec 105 LIVENESS). Recorded to the
/// progress store - never the run stream, same file boundary as [`TYPE_SPAWN_LAUNCHED`] - by
/// the Claude Code host, once per `system/api_retry` line of a session's stream.
pub const TYPE_API_RETRY: &str = "ApiRetry";

/// One retry a session announced on its stream: which spawn, how long it said it would wait
/// and why. Spec 105's LIVENESS names this record so an announced wait is never read as
/// silence.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApiRetry {
    /// The deterministic spawn id this retry belongs to (e.g. `u/implementer#0`).
    pub spawn: String,
    /// The delay the line announced before the retry, in milliseconds: its retry delay, or the
    /// header wait it announced for a retry the API sent no response headers for; `0` when it
    /// named none.
    pub delay_ms: u64,
    /// Claude Code's own error-category string (e.g. `rate_limit`), exactly as the line
    /// carried it; `unknown` when it named none.
    pub category: String,
}

impl RunStamped for ApiRetry {
    const EVENT_TYPE: &'static str = TYPE_API_RETRY;
}

/// The event type a [`SupervisorBeat`] record serializes as (spec 105 LIVENESS). Recorded to the
/// progress store - never the run stream, same file boundary as [`TYPE_SPAWN_LAUNCHED`] - by
/// `rigger run`, once per [`SUPERVISOR_BEAT_INTERVAL`].
pub const TYPE_SUPERVISOR_BEAT: &str = "SupervisorBeat";

/// How long a supervisor waits between two beats (spec 105 LIVENESS).
pub const SUPERVISOR_BEAT_INTERVAL: Duration = Duration::from_secs(30);

/// One beat of the supervisor, on the stream of the run current at that beat: the store's
/// `recorded_at` says when a supervisor was there, which is all spec 105's LIVENESS asks of it, so
/// the record itself carries nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupervisorBeat {}

impl RunStamped for SupervisorBeat {
    const EVENT_TYPE: &'static str = TYPE_SUPERVISOR_BEAT;
}

/// A live per-agent view (spec 14, unit 2): for one open request ([`open_requests`]), what stage it is at,
/// what it is currently doing (the latest progress line that says so, else [`STARTING`]), how
/// long since that line and last touched its liveness marker, and its last run-stream milestone
/// with its age. The blackout this feature closes is exactly `milestone_age_s` >> `activity_age_s`:
/// the run store went quiet while the agent kept working.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentActivity {
    /// The deterministic spawn id.
    pub id: String,
    /// The unit the spawn belongs to.
    pub unit: String,
    /// The lifecycle stage the spawn is (implementer, adversary, adjudicator, ...).
    pub stage: String,
    /// What the agent is doing: its latest progress line other than the host's
    /// [`MCP_SERVERS_PREFIX`] one, or [`STARTING`] while it has no such line.
    pub latest_activity: String,
    /// Whole seconds since that line was recorded, `None` for an agent still starting.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity_age_s: Option<u64>,
    /// Whole seconds the spawn's spec-10 liveness marker has stayed untouched (rigger reads
    /// the marker in Rust and PRESENTS this, so no consumer stats the file): outside the
    /// run's holds on `rigger status` and the console's Agents view, wall clock on every other
    /// view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liveness_age_s: Option<u64>,
    /// The type of the most recent run-stream milestone for this spawn's unit.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_milestone: Option<String>,
    /// Whole seconds since that milestone - the size of the current event-store blackout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub milestone_age_s: Option<u64>,
}

/// Consolidate rigger's signals into a live per-agent view of the current run's open requests.
/// PURE (no IO): `run_events` is the current run's slice, `progress_events` the progress
/// store's events for this run, its launch records among them, `liveness_ages` the marker age
/// per spawn id the caller read from the markers, and `now` fixes the clock for the age
/// arithmetic (deterministic in tests). One entry per request [`open_requests`] answers, in its
/// order.
pub fn consolidate(
    run_events: &[Event],
    progress_events: &[Event],
    liveness_ages: &HashMap<String, u64>,
    now: SystemTime,
) -> Result<Vec<AgentActivity>, serde_json::Error> {
    let open = open_requests(run_events, progress_events)?;

    // Latest progress per spawn id: the store appends in order, so a later event for the same
    // id overwrites the earlier one, leaving the most recent activity + when it was reported. The
    // helper-servers line, which every relaunch writes again, is no activity and overwrites none.
    let mut latest_prog: HashMap<String, (String, SystemTime)> = HashMap::new();
    for (e, ap) in decoded_progress(progress_events) {
        if !ap.activity.starts_with(MCP_SERVERS_PREFIX) {
            latest_prog.insert(ap.id, (ap.activity, e.recorded_at));
        }
    }

    // Latest run-stream milestone per unit: the most recent event whose data `id` is the unit
    // id (UnitStarted / UnitStatus / UnitIntegrated and the like - the unit's own lifecycle).
    let mut latest_ms: HashMap<String, (String, SystemTime)> = HashMap::new();
    for e in run_events {
        if let Some(uid) = event_unit_id(e) {
            latest_ms.insert(uid, (e.type_.clone(), e.recorded_at));
        }
    }

    let age = |t: SystemTime| now.duration_since(t).ok().map(|d| d.as_secs());
    Ok(open
        .into_iter()
        .map(|w: WaveItem| {
            let (latest_activity, activity_age_s) = match latest_prog.get(&w.id) {
                Some((a, t)) => (a.clone(), age(*t)),
                None => (STARTING.to_string(), None),
            };
            let (last_milestone, milestone_age_s) = match latest_ms.get(&w.unit) {
                Some((ty, t)) => (Some(ty.clone()), age(*t)),
                None => (None, None),
            };
            AgentActivity {
                liveness_age_s: liveness_ages.get(&w.id).copied(),
                id: w.id,
                unit: w.unit,
                stage: w.stage,
                latest_activity,
                activity_age_s,
                last_milestone,
                milestone_age_s,
            }
        })
        .collect())
}

/// THE OPEN REQUESTS of the run whose records are `run_events` and whose launch records are among
/// `progress_events`, by spawn id: each with no result ([`spawn::step_result`]), and each launched
/// again after it was stopped for silence ([`is_launched_again`]), whose liveness fault stands as its
/// result while the new launch works. Who is listed as at work, and whose marker is read, is asked
/// here; what the conductor and the driver do next is not. PURE.
pub fn open_requests(
    run_events: &[Event],
    progress_events: &[Event],
) -> Result<Vec<WaveItem>, serde_json::Error> {
    let mut open = spawn::step_result(run_events)?.wave;
    // `step_result` failed on a body that cannot be read, so the lenient reads here skip none.
    let again = (spawn::latest_results_lenient(run_events).into_iter())
        .filter(|(id, result)| is_launched_again(id, result, progress_events))
        .filter_map(|(id, _)| spawn::recorded_request_lenient(run_events, &id));
    open.extend(again.map(|request| WaveItem::from(&request)));
    open.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(open)
}

/// Whether the request `id`, whose latest result is the event `result`, was launched again: that
/// result is a liveness fault, and the latest launch of `id` among `progress_events` is open and was
/// recorded in a later second than the fault. An open launch recorded no later is the one the fault
/// stopped, whose close is still to come.
fn is_launched_again(id: &str, result: &Event, progress_events: &[Event]) -> bool {
    if !SpawnResult::from_event(result).is_ok_and(|result| result.is_liveness_fault()) {
        return false;
    }
    let second = |event: &Event| eventstore::to_nanos(event.recorded_at) / 1_000_000_000;
    let latest = latest_launch_of(&launch_records_of(progress_events, id));
    open_launches(progress_events)
        .iter()
        .any(|(opened, launch)| latest.contains(launch) && second(opened) > second(result))
}

/// THE REQUESTS AT WORK in the run whose records are `run_events`, which fold to `run`, and whose launch
/// records are among `progress_events`, by spawn id: each open request ([`open_requests`]), but one a
/// later request replaced, one from before its unit last failed, landed or escalated, and one of a unit
/// the latest plan does not name. A request whose driver died before its answer may never have a result,
/// so without these it would be at work for good. None in a run that is done ([`RunState::done`]) or
/// stopped on a spec defect ([`is_stopped_on_a_spec_defect`]).
pub fn requests_at_work(
    run_events: &[Event],
    progress_events: &[Event],
    run: &RunState,
) -> Result<Vec<WaveItem>, serde_json::Error> {
    if run.done() || is_stopped_on_a_spec_defect(run_events, run) {
        return Ok(Vec::new());
    }
    let is_planned = |unit: &str| run.owed.is_empty() || run.owed.contains(unit);
    let mut at_work = open_requests(run_events, progress_events)?;
    at_work.retain(|agent| is_planned(&agent.unit) && !is_over(run_events, agent));
    Ok(at_work)
}

/// The SIGN RECORDS: those a driver leaves as it moves a run. No other record moves when a run is
/// said to have stopped, a hold, its release and a decision made at a terminal among them.
const SIGNS: [&str; 9] = [
    TYPE_RUN_STARTED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_STATUS,
    TYPE_SPAWN_REQUESTED,
    TYPE_SPAWN_RESULT,
    TYPE_GATE_VERDICT,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_ESCALATED,
];

/// The newest record among `run_events` that is a sign that the run moved ([`SIGNS`]), which says when it
/// last did.
pub fn last_sign(run_events: &[Event]) -> Option<&Event> {
    let is_sign = |event: &&Event| SIGNS.contains(&event.type_.as_str());
    run_events.iter().rfind(is_sign)
}

/// Whether the run whose records are `run_events`, which fold to `run`, is stopped on a spec defect: until
/// an agent is asked for again, as one is once its workflow was amended, since the run's own flag stands
/// for good.
pub fn is_stopped_on_a_spec_defect(run_events: &[Event], run: &RunState) -> bool {
    let mut since = run_events.rsplit(|event| event.type_ == TYPE_SPEC_DEFECT);
    run.spec_defect && spawn::recorded_lenient(since.next().unwrap_or_default()).is_empty()
}

/// What tells the requests of one agent apart from every other's: its unit and role, and its attempt.
fn seat(id: &str) -> (&str, u32) {
    (spawn::unit_role_of(id), spawn::attempt_of(id))
}

/// Whether a record since the request of `agent` ended it with no result: its unit failed, landed or
/// escalated, or a request replaced it, one of its unit, role and attempt. The lanes of a speculation
/// group are one unit and role at an attempt each, side by side, so none of them replaces another.
fn is_over(run_events: &[Event], agent: &WaveItem) -> bool {
    for event in run_events.iter().rev() {
        match event.type_.as_str() {
            TYPE_SPAWN_REQUESTED => match SpawnRequest::from_event(event) {
                Ok(request) if request.id == agent.id => return false,
                Ok(request) if seat(&request.id) == seat(&agent.id) => return true,
                _ => {}
            },
            TYPE_UNIT_FAILED | TYPE_UNIT_INTEGRATED | TYPE_UNIT_ESCALATED
                if event_unit_id(event).as_ref() == Some(&agent.unit) =>
            {
                return true
            }
            _ => {}
        }
    }
    false
}

/// The units paused for a person's review in the run whose records are `run_events`, which fold to
/// `run`: each of its review inbox ([`RunState::manual_review`]) no agent was asked for since its own
/// latest pause, whenever another unit paused.
pub fn paused<'r>(run_events: &[Event], run: &'r RunState) -> Vec<&'r str> {
    let inbox = run.manual_review.iter().map(String::as_str);
    let pauses = |event: &Event, unit: &str| ledger::paused_unit(event).as_deref() == Some(unit);
    let is_paused = |unit: &&str| !asked_since(run_events, unit, |event| pauses(event, unit));
    inbox.filter(is_paused).collect()
}

/// Whether an agent was asked for on `unit` since the last of `run_events`, the records of one run,
/// that `marks` holds of, or at all where it holds of none.
pub fn asked_since(run_events: &[Event], unit: &str, marks: impl Fn(&Event) -> bool) -> bool {
    let since = run_events.rsplit(marks).next().unwrap_or_default();
    let asked = spawn::recorded_lenient(since);
    asked.into_values().any(|agent| agent.unit == unit)
}

/// The `id` field of a lifecycle event's JSON data - the unit id for `UnitStarted` /
/// `UnitStatus` / `UnitIntegrated` and the like - or `None` for an event carrying no such
/// field (or non-JSON data). A minimal parse: just enough to attribute a run event to a unit
/// for the "last milestone" view; events keyed on something else (a decision id, a spawn id)
/// simply do not contribute a unit milestone.
fn event_unit_id(e: &Event) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(&e.data).ok()?;
    v.get("id")?.as_str().map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A run's progress lives on its own stream; a report made before any run started lives on
    /// the unstamped [`STREAM`].
    #[test]
    fn each_run_reports_on_its_own_stream_and_a_run_less_report_on_the_bare_one() {
        assert_eq!(stream_of("run-c"), "progress/run-c");
        assert_eq!(stream_of(""), "progress");
    }
    use crate::eventstore::Event;
    use crate::run::{RunHeld, RunReleased, META_RUN_ID};
    use crate::spawn::SpawnEvent;
    use std::collections::HashMap;
    use std::time::SystemTime;

    #[test]
    fn consolidate_joins_frontier_progress_liveness_and_milestone() {
        // spec 14, criterion 2: for each in-flight spawn the consolidator yields its stage +
        // latest activity + activity-age + liveness-age + last milestone (and the milestone's
        // age - the blackout). The clock is passed in, so the ages are deterministic.
        use std::time::Duration;

        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);

        // The unit started 5 min ago; its implementer is parked (in-flight, no result).
        let mut started = Event::new("UnitStarted", b"{\"id\":\"u\"}".to_vec());
        started.recorded_at = now - Duration::from_secs(300);
        let req = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        let run_events = vec![started, req.to_event().unwrap()];

        // Two progress reports; the later one (20s ago) is the current activity.
        let mut p1 = AgentProgress {
            id: req.id.clone(),
            activity: "grep #1".into(),
            revision: None,
        }
        .to_stamped_event("run-1")
        .unwrap();
        p1.recorded_at = now - Duration::from_secs(200);
        let mut p2 = AgentProgress {
            id: req.id.clone(),
            activity: "grep #12: conductor.rs".into(),
            revision: None,
        }
        .to_stamped_event("run-1")
        .unwrap();
        p2.recorded_at = now - Duration::from_secs(20);
        let progress_events = vec![p1, p2];

        let liveness = HashMap::from([(req.id.clone(), 20u64)]);

        let view = consolidate(&run_events, &progress_events, &liveness, now).unwrap();
        assert_eq!(view.len(), 1, "one in-flight spawn");
        let a = &view[0];
        assert_eq!(a.id, req.id);
        assert_eq!(a.unit, "u");
        assert_eq!(a.stage, "u");
        assert_eq!(
            a.latest_activity, "grep #12: conductor.rs",
            "the LATEST report wins"
        );
        assert_eq!(a.activity_age_s, Some(20));
        assert_eq!(a.liveness_age_s, Some(20));
        assert_eq!(a.last_milestone.as_deref(), Some("UnitStarted"));
        assert_eq!(
            a.milestone_age_s,
            Some(300),
            "the blackout: 5 min since the last store event, vs 20s of live activity"
        );
    }

    /// One in-flight spawn whose progress store holds `lines`, each an activity and the seconds
    /// since it was recorded, oldest first, reads as `doing` since `age` seconds ago, on the wire
    /// both `rigger status --json` and the dash emit.
    fn assert_reads_as_doing(lines: &[(&str, u64)], doing: &str, age: Option<u64>) {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000);
        let req = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        let progress_events: Vec<Event> = (lines.iter())
            .map(|(activity, ago)| {
                let line = AgentProgress {
                    id: req.id.clone(),
                    activity: activity.to_string(),
                    revision: None,
                };
                let mut event = line.to_stamped_event("run-1").unwrap();
                event.recorded_at = now - Duration::from_secs(*ago);
                event
            })
            .collect();

        let view = consolidate(
            &[req.to_event().unwrap()],
            &progress_events,
            &HashMap::new(),
            now,
        )
        .unwrap();

        let mut want = serde_json::json!({
            "id": req.id, "unit": "u", "stage": "u", "latest_activity": doing,
        });
        if let Some(age) = age {
            want["activity_age_s"] = age.into();
        }
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            serde_json::json!([want])
        );
    }

    /// The line a host records for a session's helper servers, spelled as stores already hold it.
    const SERVERS: &str =
        r#"mcp servers: [Object {"name": String("rigger"), "status": String("connected")}]"#;

    crate::test_cases! {
        a_spawn_with_no_line_reads_as_starting: assert_reads_as_doing(&[], STARTING, None);
        a_spawn_with_only_mcp_servers_lines_reads_as_starting:
            assert_reads_as_doing(&[(SERVERS, 90), ("mcp servers: []", 20)], STARTING, None);
        a_host_line_after_the_mcp_servers_line_shows: assert_reads_as_doing(
            &[(SERVERS, 90), ("waiting: rate_limit (attempt 1, retrying in 618ms)", 20)],
            "waiting: rate_limit (attempt 1, retrying in 618ms)",
            Some(20),
        );
        a_host_line_before_the_mcp_servers_line_keeps_its_place_and_age: assert_reads_as_doing(
            &[("stream: launched as session a", 90), (SERVERS, 20)],
            "stream: launched as session a",
            Some(90),
        );
        a_relaunchs_mcp_servers_line_leaves_the_agents_own_report_and_its_age:
            assert_reads_as_doing(
                &[(SERVERS, 300), ("grep #1", 200), (SERVERS, 20)],
                "grep #1",
                Some(200),
            );
        a_report_that_only_mentions_mcp_servers_shows: assert_reads_as_doing(
            &[("reading the mcp servers: arm", 20)],
            "reading the mcp servers: arm",
            Some(20),
        );
    }

    /// `event` as a store records it `millis` milliseconds after the epoch.
    fn recorded_at_ms(mut event: Event, millis: u64) -> Event {
        event.recorded_at = SystemTime::UNIX_EPOCH + Duration::from_millis(millis);
        event
    }

    /// WHICH REQUESTS ARE OPEN (spec 324): each with no result, and each launched again, whose latest
    /// result is a liveness fault and whose latest launch is open and was recorded in a later second
    /// than that fault; by spawn id, whichever of the two each is.
    #[test]
    fn the_open_requests_are_those_with_no_result_and_those_launched_again() {
        const AGENT: &str = "u/implementer#0";
        const WAITING: &str = "u/lens:sdet#0";
        let requested = |id: &str| {
            let request = SpawnRequest {
                id: id.into(),
                unit: "u".into(),
                stage: "build".into(),
                ..SpawnRequest::default()
            };
            recorded_at_ms(request.to_event().unwrap(), 10_000)
        };
        let answered = |result: SpawnResult, ms| recorded_at_ms(result.to_event().unwrap(), ms);
        let fault = || {
            answered(
                SpawnResult::liveness_fault(AGENT, "silent", "infra"),
                60_400,
            )
        };
        let held = recorded_at_ms(RunHeld::default().to_event().unwrap(), 50_000);
        let released = recorded_at_ms(RunReleased::default().to_event().unwrap(), 90_000);
        let launched = |launch, ms| recorded_at_ms(opened(AGENT, launch), ms);
        let closed = |launch, ms| {
            let close = SpawnLaunched::closed(AGENT, launch, "s", ENDED_STOPPED, "");
            recorded_at_ms(close.to_stamped_event("run-1").unwrap(), ms)
        };
        let stopped = || vec![launched(0, 11_000), closed(0, 60_600)];
        let then = |mut records: Vec<Event>, more: Vec<Event>| {
            records.extend(more);
            records
        };
        let silent = || vec![requested(AGENT), fault()];
        let released_run = vec![requested(AGENT), held, fault(), released];
        // (case, the run's records, its launch records, the requests that are open)
        type Row = (
            &'static str,
            Vec<Event>,
            Vec<Event>,
            &'static [&'static str],
        );
        let rows: Vec<Row> = vec![
            ("no record", vec![], vec![], &[]),
            (
                "a request with no result and no launch record",
                vec![requested(AGENT)],
                vec![],
                &[AGENT],
            ),
            (
                "a run held and released, its silent agent launched again",
                released_run.clone(),
                then(stopped(), vec![launched(1, 100_000)]),
                &[AGENT],
            ),
            (
                "that run before the new launch",
                released_run,
                stopped(),
                &[],
            ),
            (
                "a fault whose own launch was never closed",
                silent(),
                vec![launched(0, 11_000)],
                &[],
            ),
            (
                "a launch recorded after the fault, in its second",
                silent(),
                then(stopped(), vec![launched(1, 60_999)]),
                &[],
            ),
            (
                "a launch recorded as the next second starts",
                silent(),
                then(stopped(), vec![launched(1, 61_000)]),
                &[AGENT],
            ),
            (
                "a new launch that closed",
                silent(),
                then(stopped(), vec![launched(1, 100_000), closed(1, 110_000)]),
                &[],
            ),
            (
                "a closed launch after one left open",
                silent(),
                vec![
                    launched(0, 70_000),
                    launched(1, 100_000),
                    closed(1, 110_000),
                ],
                &[],
            ),
            (
                "a fault and then a good result",
                then(
                    silent(),
                    vec![answered(SpawnResult::ok(AGENT, "done"), 120_000)],
                ),
                then(stopped(), vec![launched(1, 100_000)]),
                &[],
            ),
            (
                "an error that is no liveness fault",
                vec![
                    requested(AGENT),
                    answered(SpawnResult::failed(AGENT, "boom"), 60_400),
                ],
                vec![launched(0, 11_000), launched(1, 100_000)],
                &[],
            ),
            (
                "a fault, and a new launch of another agent",
                silent(),
                then(
                    stopped(),
                    vec![recorded_at_ms(opened("u/adversary#0", 1), 100_000)],
                ),
                &[],
            ),
            (
                "an agent launched again beside one with no result",
                then(vec![requested(WAITING)], silent()),
                then(stopped(), vec![launched(1, 100_000)]),
                &[AGENT, WAITING],
            ),
        ];
        for (case, run_events, launches, open) in rows {
            let item = |id: &&str| WaveItem {
                id: id.to_string(),
                unit: "u".into(),
                stage: "build".into(),
            };
            let want: Vec<WaveItem> = open.iter().map(item).collect();
            assert_eq!(
                open_requests(&run_events, &launches).unwrap(),
                want,
                "{case}"
            );
        }
    }

    /// WHICH REQUESTS ARE AT WORK (spec 324): the open ones, an agent launched again among them, but one
    /// a later request replaced, one from before its unit last failed and one of a unit the latest plan
    /// does not name; and none once the run is done, nor while it is stopped on a spec defect, until an
    /// agent is asked for again.
    #[test]
    fn the_requests_at_work_are_the_open_ones_no_later_record_ended_in_a_run_not_done_or_stopped() {
        use crate::test_support::{
            dated, ev_value, launched_again, of_unit, requested_spawn, stopped_for_silence,
        };
        const AGENT: &str = "u/implementer#0";
        const RETRY: &str = "u/implementer#0~retry1";
        const OTHER: &str = "v/implementer#0";
        let silent = |rest: Vec<Event>| {
            let silent = stopped_for_silence(AGENT).into_iter();
            let silent = silent.map(|(second, event)| dated(event, second));
            let rest = rest.into_iter().map(|event| dated(event, 100));
            silent.chain(rest).collect::<Vec<Event>>()
        };
        let launches = launched_again(AGENT).map(|(second, event)| dated(event, second));
        let [before, open, closed] = [2, 3, 4].map(|records| &launches[..records]);
        let defect = || ev_value(ledger::TYPE_SPEC_DEFECT, serde_json::json!({"reason": "r"}));
        let plan = |units: &[&str]| {
            ev_value(
                ledger::TYPE_DAG_RECORDED,
                serde_json::json!({"units": units}),
            )
        };
        // (case, the run's records, its launch records, the open requests, those at work)
        type Row<'a> = (
            &'static str,
            Vec<Event>,
            &'a [Event],
            &'static [&'static str],
            &'static [&'static str],
        );
        let rows: Vec<Row> = vec![
            (
                "before it is launched again",
                silent(vec![]),
                before,
                &[],
                &[],
            ),
            ("launched again", silent(vec![]), open, &[AGENT], &[AGENT]),
            ("that launch closed", silent(vec![]), closed, &[], &[]),
            (
                "launched again, and replaced by a later request",
                silent(vec![requested_spawn(RETRY)]),
                open,
                &[AGENT, RETRY],
                &[RETRY],
            ),
            (
                "launched again, and its unit failed since",
                silent(vec![of_unit(TYPE_UNIT_FAILED, "u")]),
                open,
                &[AGENT],
                &[],
            ),
            (
                "launched again, and its unit dropped from the plan",
                silent(vec![plan(&["v"])]),
                open,
                &[AGENT],
                &[],
            ),
            (
                "launched again beside one with no result, in the latest plan both",
                silent(vec![plan(&["u", "v"]), requested_spawn(OTHER)]),
                open,
                &[AGENT, OTHER],
                &[AGENT, OTHER],
            ),
            (
                "asked for since its unit landed, and the run done",
                silent(vec![
                    of_unit(TYPE_UNIT_INTEGRATED, "u"),
                    requested_spawn(RETRY),
                ]),
                open,
                &[AGENT, RETRY],
                &[],
            ),
            (
                "asked for since its unit landed, with another still to land",
                silent(vec![
                    of_unit(TYPE_UNIT_INTEGRATED, "u"),
                    of_unit(ledger::TYPE_UNIT_STARTED, "v"),
                    requested_spawn(RETRY),
                ]),
                open,
                &[AGENT, RETRY],
                &[RETRY],
            ),
            (
                "one with no result beside the agent launched again, the run stopped on a spec defect",
                silent(vec![requested_spawn(OTHER), defect()]),
                open,
                &[AGENT, OTHER],
                &[],
            ),
            (
                "an agent asked for since the defect",
                silent(vec![defect(), requested_spawn(OTHER)]),
                open,
                &[AGENT, OTHER],
                &[AGENT, OTHER],
            ),
        ];
        let ids = |agents: Vec<WaveItem>| -> Vec<String> {
            agents.into_iter().map(|agent| agent.id).collect()
        };
        for (case, run_events, launches, open, at_work) in rows {
            let run = ledger::project(&run_events).unwrap();
            let answered = (
                ids(open_requests(&run_events, launches).unwrap()),
                ids(requests_at_work(&run_events, launches, &run).unwrap()),
            );
            let want = [open, at_work].map(|ids| ids.iter().map(|id| id.to_string()).collect());
            assert_eq!(answered, want.into(), "{case}");
        }
    }

    /// An agent launched again after a silence stop is in the view with its last report, from before
    /// the stop, and the sign of life its marker gives, and is out of it once that launch closes.
    #[test]
    fn consolidate_answers_an_agent_launched_again_with_its_last_report_and_sign_of_life() {
        let request = crate::spawn::test_request("u", "u", "implementer", 0, "do it");
        let id = request.id.as_str();
        let fault = SpawnResult::liveness_fault(id, "silent", "infra");
        let run_events = [
            recorded_at_ms(request.to_event().unwrap(), 10_000),
            recorded_at_ms(fault.to_event().unwrap(), 60_000),
        ];
        let mut progress_events = vec![
            recorded_at_ms(opened(id, 0), 11_000),
            recorded_at_ms(said(id, "ran the tests"), 30_000),
            recorded_at_ms(opened(id, 1), 100_000),
        ];
        let ages = HashMap::from([(id.to_string(), 7)]);
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(130);
        let view = |progress_events: &[Event]| {
            let view = consolidate(&run_events, progress_events, &ages, now).unwrap();
            serde_json::to_value(view).unwrap()
        };
        assert_eq!(
            view(&progress_events),
            serde_json::json!([{
                "id": id, "unit": "u", "stage": "u", "latest_activity": "ran the tests",
                "activity_age_s": 100, "liveness_age_s": 7,
            }])
        );

        let close = SpawnLaunched::closed(id, 1, "s", ENDED_COMPLETED, "");
        let close = close.to_stamped_event("run-1").unwrap();
        progress_events.push(recorded_at_ms(close, 120_000));
        assert_eq!(view(&progress_events), serde_json::json!([]));
    }

    #[test]
    fn spawn_launched_to_event_carries_the_type_and_run_stamp() {
        // spec 104 criterion 1: the launch record serializes as SpawnLaunched, stamped
        // with its run exactly like AgentProgress - the event boundary this store's
        // isolation depends on, not a new mechanism.
        let launched = SpawnLaunched {
            spawn: "u104-launch/implementer#0".into(),
            launch: 0,
            session_id: "11111111-1111-4111-8111-111111111111".into(),
            resumed_from: None,
            started: 1_700_000_000,
            ended: None,
            class: None,
            revision: None,
            dir: "/scratch/u104-launch".into(),
            model: "sonnet".into(),
            fallback_model: "haiku".into(),
            effort: "high".into(),
            chosen_by: "persona".into(),
        };
        assert_stamped_with_its_run(launched, TYPE_SPAWN_LAUNCHED);
    }

    /// `record` serializes as the event type `type_`, stamped with the run `run-9`, and reads
    /// back as itself.
    fn assert_stamped_with_its_run<R>(record: R, type_: &str)
    where
        R: RunStamped + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let ev = record.to_stamped_event("run-9").unwrap();
        assert_eq!(ev.type_, type_);
        assert_eq!(ev.meta.get(META_RUN_ID).map(String::as_str), Some("run-9"));
        let back: R = serde_json::from_slice(&ev.data).unwrap();
        assert_eq!(back, record);
    }

    #[test]
    fn spawn_launched_omits_resumed_from_when_none() {
        // A fresh launch (every launch spec 104 itself performs) must not serialize a
        // `resumed_from` field at all - the future resume reader (spec 105) can then
        // treat "field absent" and "field null" the same way, and today's payload stays
        // minimal.
        let launched = SpawnLaunched {
            spawn: "u/implementer#0".into(),
            launch: 0,
            session_id: "s".into(),
            resumed_from: None,
            started: 1,
            ended: None,
            class: None,
            revision: None,
            dir: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            effort: String::new(),
            chosen_by: String::new(),
        };
        let ev = launched.to_stamped_event("").unwrap();
        let v: serde_json::Value = serde_json::from_slice(&ev.data).unwrap();
        assert!(
            v.get("resumed_from").is_none(),
            "resumed_from must be omitted, not null: {v:?}"
        );
        assert!(
            v.get("ended").is_none(),
            "ended must be omitted while open, not null: {v:?}"
        );
        assert!(
            v.get("class").is_none(),
            "class must be omitted while open, not null: {v:?}"
        );
        assert!(
            v.get("dir").is_none(),
            "an empty dir must be omitted, not an empty string: {v:?}"
        );
        assert!(
            !ev.meta.contains_key(META_RUN_ID),
            "an empty run_id carries no stamp, same as AgentProgress"
        );
    }

    #[test]
    fn spawn_launched_carries_a_relaunchs_resumed_from() {
        let launched = SpawnLaunched {
            spawn: "u/implementer#0".into(),
            launch: 1,
            session_id: "new-session".into(),
            resumed_from: Some("old-session".into()),
            started: 2,
            ended: None,
            class: None,
            revision: None,
            dir: String::new(),
            model: String::new(),
            fallback_model: String::new(),
            effort: String::new(),
            chosen_by: String::new(),
        };
        let ev = launched.to_stamped_event("run-1").unwrap();
        let back: SpawnLaunched = serde_json::from_slice(&ev.data).unwrap();
        assert_eq!(back.resumed_from.as_deref(), Some("old-session"));
        assert_eq!(back.launch, 1);
    }

    /// THE SESSION AT WORK (spec 211): that of the spawn's latest launch while it is open, told the
    /// questions up to the revision its open record holds, with each session it continues, another
    /// spawn's included, and the spawn each was, begun at the oldest revision among them. None for a spawn that launched
    /// nothing, whose latest launch closed, or whose open record holds no revision.
    #[test]
    fn the_session_at_work_is_the_open_latest_launchs_with_each_it_continues() {
        const SPAWN: &str = "u/implementer#1";
        let open =
            |spawn: &str, launch, session: &str, from: Option<&str>, revision| SpawnLaunched {
                spawn: spawn.to_string(),
                launch,
                session_id: session.to_string(),
                resumed_from: from.map(str::to_string),
                revision,
                ..SpawnLaunched::default()
            };
        let closed = |spawn: &str, launch, session: &str| {
            let close = SpawnLaunched::closed(spawn, launch, session, ENDED_INTERRUPTED, "");
            SpawnLaunched {
                revision: Some(1),
                ..close
            }
        };
        let at = |ran: &[(&str, &str)], launched_at, began_at| {
            Some(AtWork {
                session: ran[0].0.to_string(),
                sessions: ran.iter().map(|(session, _)| session.to_string()).collect(),
                spawns: ran.iter().map(|(_, spawn)| spawn.to_string()).collect(),
                launched_at,
                began_at,
            })
        };
        let prior = "u/implementer#0";
        // (the case, the launch records, the session at work)
        let rows = [
            ("no launch", vec![], None),
            (
                "another spawn's launch alone",
                vec![open(prior, 0, "a", None, Some(3))],
                None,
            ),
            (
                "one open launch",
                vec![open(SPAWN, 0, "a", None, Some(3))],
                at(&[("a", SPAWN)], 3, 3),
            ),
            (
                "its close, whose own revision is no mark",
                vec![open(SPAWN, 0, "a", None, Some(3)), closed(SPAWN, 0, "a")],
                None,
            ),
            (
                "an open record that holds no revision",
                vec![open(SPAWN, 0, "a", None, None)],
                None,
            ),
            (
                "a relaunch that starts afresh",
                vec![
                    open(SPAWN, 0, "a", None, Some(3)),
                    closed(SPAWN, 0, "a"),
                    open(SPAWN, 1, "b", None, Some(7)),
                ],
                at(&[("b", SPAWN)], 7, 7),
            ),
            (
                "a fork of a fork of another spawn's session",
                vec![
                    open(prior, 0, "a", None, Some(3)),
                    closed(prior, 0, "a"),
                    open(SPAWN, 0, "b", Some("a"), Some(5)),
                    closed(SPAWN, 0, "b"),
                    open(SPAWN, 1, "c", Some("b"), Some(7)),
                ],
                at(&[("c", SPAWN), ("b", SPAWN), ("a", prior)], 7, 3),
            ),
            (
                "a session it continues that holds no revision",
                vec![
                    open(prior, 0, "a", None, None),
                    closed(prior, 0, "a"),
                    open(SPAWN, 0, "b", Some("a"), Some(5)),
                ],
                at(&[("b", SPAWN), ("a", prior)], 5, 5),
            ),
            (
                "a session continued under its own id",
                vec![
                    open(prior, 0, "a", None, Some(3)),
                    closed(prior, 0, "a"),
                    open(SPAWN, 0, "a", Some("a"), Some(5)),
                ],
                at(&[("a", SPAWN), ("a", prior)], 5, 3),
            ),
            (
                "two that name each other, walked once a record",
                vec![
                    open(prior, 0, "a", Some("b"), Some(3)),
                    open(SPAWN, 0, "b", Some("a"), Some(5)),
                ],
                at(&[("b", SPAWN), ("a", prior), ("b", SPAWN)], 5, 3),
            ),
        ];
        for (case, records, expected) in rows {
            let events: Vec<Event> = (records.iter())
                .map(|record| record.to_stamped_event("run-1").unwrap())
                .collect();
            assert_eq!(at_work(&events, SPAWN), expected, "{case}");
        }
    }

    // ---- ended/class closing (spec 104 criteria 5/6) ----

    /// `SpawnLaunched::closed` over `ended`/`class` records `ended` and the class as `class`
    /// (an empty class stored as `None`); the record is returned for further checks.
    fn assert_closed(ended: &str, class: &str, want_class: Option<&str>) -> SpawnLaunched {
        let closing = SpawnLaunched::closed("u/implementer#0", 0, "sess-1", ended, class);
        assert_eq!(closing.ended.as_deref(), Some(ended));
        assert_eq!(closing.class.as_deref(), want_class);
        closing
    }

    crate::test_cases! {
        spawn_launched_closed_builds_a_closing_record_with_ended_and_class: {
            let closing = assert_closed("stopped", "infra", Some("infra"));
            assert_eq!(closing.spawn, "u/implementer#0");
            assert_eq!(closing.launch, 0);
            assert_eq!(closing.session_id, "sess-1");
        };
        // completed/interrupted carry no failure class.
        spawn_launched_closed_stores_an_empty_class_as_none: assert_closed("completed", "", None);
    }

    #[test]
    fn spawn_launched_closed_round_trips_through_json() {
        let closing = SpawnLaunched::closed("u/implementer#0", 2, "sess-9", "fault", "rate_limit");
        let ev = closing.to_stamped_event("run-1").unwrap();
        let back: SpawnLaunched = serde_json::from_slice(&ev.data).unwrap();
        assert_eq!(back, closing);
    }

    // ---- the launch's directory and the start-up reconciliation (spec 105, RESUME BY SESSION) ----

    /// The record opening launch `launch` of `spawn` in `dir`, its session `s<launch>`.
    fn open_in(spawn: &str, launch: u32, dir: &str) -> SpawnLaunched {
        SpawnLaunched {
            spawn: spawn.into(),
            launch,
            session_id: format!("s{launch}"),
            started: 1,
            dir: dir.into(),
            ..SpawnLaunched::default()
        }
    }

    /// The directory rides an open record that names one and stays off a record that has none,
    /// a close included, so a close serializes as it did before the field existed and a record
    /// written before it decodes with no directory.
    #[test]
    fn a_launch_directory_rides_an_open_record_and_stays_off_a_close() {
        let rows: [(&str, SpawnLaunched, serde_json::Value); 2] = [
            (
                "an open record in a directory",
                open_in("u/implementer#0", 0, "/scratch/u"),
                serde_json::json!({
                    "spawn": "u/implementer#0",
                    "launch": 0,
                    "session_id": "s0",
                    "started": 1,
                    "dir": "/scratch/u",
                }),
            ),
            (
                "a close",
                SpawnLaunched::closed("u/implementer#0", 0, "s0", ENDED_INTERRUPTED, ""),
                serde_json::json!({
                    "spawn": "u/implementer#0",
                    "launch": 0,
                    "session_id": "s0",
                    "started": 0,
                    "ended": "interrupted",
                }),
            ),
        ];
        for (name, record, body) in rows {
            assert_eq!(serde_json::to_value(&record).unwrap(), body, "{name}");
            assert_eq!(
                serde_json::from_value::<SpawnLaunched>(body).unwrap(),
                record,
                "{name}"
            );
        }
    }

    /// Every launch the progress store holds open, by the run its record is stamped with: the
    /// latest record of a (run, spawn, launch) decides, every other record type and a record
    /// that does not decode pass, and the answer is ordered by run, spawn and launch.
    #[test]
    fn the_open_launches_are_the_latest_records_of_each_run_spawn_and_launch_left_open() {
        const U: &str = "u/implementer#0";
        const V: &str = "v/reviewer#0";
        let on = |run: &str, record: &SpawnLaunched| record.to_stamped_event(run).unwrap();
        let close = |spawn: &str, launch: u32, ended: &str| {
            SpawnLaunched::closed(spawn, launch, format!("s{launch}"), ended, "")
        };
        let progress_line = AgentProgress {
            id: U.into(),
            activity: "a step".into(),
            revision: None,
        }
        .to_stamped_event("run-a")
        .unwrap();
        let undecodable =
            Event::new(TYPE_SPAWN_LAUNCHED, b"not json".to_vec()).with_meta(META_RUN_ID, "run-a");
        type Open = (&'static str, SpawnLaunched);
        let rows: [(&str, Vec<Event>, Vec<Open>); 10] = [
            ("an empty store", vec![], vec![]),
            (
                "one open launch",
                vec![on("run-a", &open_in(U, 0, "/s/u"))],
                vec![("run-a", open_in(U, 0, "/s/u"))],
            ),
            (
                "a launch its completed close ended",
                vec![
                    on("run-a", &open_in(U, 0, "/s/u")),
                    on("run-a", &close(U, 0, ENDED_COMPLETED)),
                ],
                vec![],
            ),
            (
                "a launch an interrupted close ended",
                vec![
                    on("run-a", &open_in(U, 0, "/s/u")),
                    on("run-a", &close(U, 0, ENDED_INTERRUPTED)),
                ],
                vec![],
            ),
            (
                "a launch reopened behind its close",
                vec![
                    on("run-a", &open_in(U, 0, "/s/old")),
                    on("run-a", &close(U, 0, ENDED_FAULT)),
                    on("run-a", &open_in(U, 0, "/s/new")),
                ],
                vec![("run-a", open_in(U, 0, "/s/new"))],
            ),
            (
                "a later launch of a spawn whose earlier launch closed",
                vec![
                    on("run-a", &open_in(U, 0, "/s/u")),
                    on("run-a", &close(U, 0, ENDED_FAULT)),
                    on("run-a", &open_in(U, 1, "")),
                ],
                vec![("run-a", open_in(U, 1, ""))],
            ),
            (
                "one launch on two runs, closed on one",
                vec![
                    on("run-a", &open_in(U, 0, "/s/a")),
                    on("run-b", &open_in(U, 0, "/s/b")),
                    on("run-b", &close(U, 0, ENDED_COMPLETED)),
                ],
                vec![("run-a", open_in(U, 0, "/s/a"))],
            ),
            (
                "a record no run stamped",
                vec![on("", &open_in(U, 0, "/s/u"))],
                vec![("", open_in(U, 0, "/s/u"))],
            ),
            (
                "another record type and an undecodable record",
                vec![progress_line, stop_failure(U, "rate_limit"), undecodable],
                vec![],
            ),
            (
                "ordered by run, spawn and launch",
                vec![
                    on("run-b", &open_in(U, 0, "")),
                    on("run-a", &open_in(V, 0, "")),
                    on("run-a", &open_in(U, 10, "")),
                    on("run-a", &open_in(U, 2, "")),
                ],
                vec![
                    ("run-a", open_in(U, 2, "")),
                    ("run-a", open_in(U, 10, "")),
                    ("run-a", open_in(V, 0, "")),
                    ("run-b", open_in(U, 0, "")),
                ],
            ),
        ];
        for (name, events, expected) in rows {
            let expected: Vec<(String, SpawnLaunched)> = expected
                .into_iter()
                .map(|(run, launch)| (run.to_string(), launch))
                .collect();
            let run = |event: &Event| event.meta.get(META_RUN_ID).cloned().unwrap_or_default();
            let open: Vec<(String, SpawnLaunched)> = open_launches(&events)
                .into_iter()
                .map(|(event, launch)| (run(event), launch))
                .collect();
            assert_eq!(open, expected, "{name}");
        }
    }

    // ---- StopFailure (spec 104 criterion 5: A FAILURE HAS A CLASS) ----

    #[test]
    fn stop_failure_to_event_carries_the_type_and_run_stamp() {
        let sf = StopFailure {
            spawn: "u104-fail-class/implementer#0".into(),
            class: "authentication_failed".into(),
        };
        assert_stamped_with_its_run(sf, TYPE_STOP_FAILURE);
    }

    #[test]
    fn stop_failure_omits_the_run_stamp_when_run_id_is_empty() {
        let sf = StopFailure {
            spawn: "u/implementer#0".into(),
            class: "rate_limit".into(),
        };
        let ev = sf.to_stamped_event("").unwrap();
        assert!(
            !ev.meta.contains_key(META_RUN_ID),
            "an empty run_id carries no stamp, same as SpawnLaunched/AgentProgress"
        );
    }

    // ---- ApiRetry (spec 105 LIVENESS) ----

    #[test]
    fn api_retry_to_event_carries_the_type_the_run_stamp_and_its_three_fields() {
        let retry = ApiRetry {
            spawn: "u105/implementer#0".into(),
            delay_ms: 618,
            category: "rate_limit".into(),
        };
        let ev = retry.to_stamped_event("run-9").unwrap();
        assert_eq!(ev.type_, "ApiRetry");
        assert_eq!(ev.meta.get(META_RUN_ID).map(String::as_str), Some("run-9"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&ev.data).unwrap(),
            serde_json::json!({
                "spawn": "u105/implementer#0",
                "delay_ms": 618,
                "category": "rate_limit",
            }),
            "the record's wire names are the three spec 105 LIVENESS names"
        );
        let back: ApiRetry = serde_json::from_slice(&ev.data).unwrap();
        assert_eq!(back, retry);
    }

    // ---- SupervisorBeat (spec 105 LIVENESS) ----

    #[test]
    fn supervisor_beat_to_event_carries_the_type_the_run_stamp_and_an_empty_body() {
        let ev = SupervisorBeat::default().to_stamped_event("run-9").unwrap();
        assert_eq!(ev.type_, "SupervisorBeat");
        assert_eq!(ev.meta.get(META_RUN_ID).map(String::as_str), Some("run-9"));
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&ev.data).unwrap(),
            serde_json::json!({}),
            "a beat says nothing but its type and the time the store stamps"
        );
    }

    /// The record opening launch `launch` of `spawn`, as a stamped event.
    fn opened(spawn: &str, launch: u32) -> Event {
        let mut record = SpawnLaunched::closed(spawn, launch, "s", ENDED_FAULT, "");
        record.ended = None;
        record.to_stamped_event("run-1").unwrap()
    }

    /// The progress line `activity` of spawn `id`, as a stamped event.
    fn said(id: &str, activity: &str) -> Event {
        AgentProgress {
            id: id.into(),
            activity: activity.into(),
            revision: None,
        }
        .to_stamped_event("run-1")
        .unwrap()
    }

    /// A launch close `ended` at `revision`, as a stamped event.
    fn closing(ended: &str, revision: Option<Revision>) -> Event {
        closing_as(ended, "", revision)
    }

    /// A launch close `ended` under `class` at `revision`, as a stamped event.
    fn closing_as(ended: &str, class: &str, revision: Option<Revision>) -> Event {
        SpawnLaunched {
            revision,
            ..SpawnLaunched::closed("u/implementer#0", 0, "s", ended, class)
        }
        .to_stamped_event("run-1")
        .unwrap()
    }

    /// A `StopFailure` of `class` on `spawn`, as a stamped event.
    fn stop_failure(spawn: &str, class: &str) -> Event {
        StopFailure {
            spawn: spawn.into(),
            class: class.into(),
        }
        .to_stamped_event("run-1")
        .unwrap()
    }

    /// A `StopFailure` classes only the launch it follows in stream order: one written before the
    /// launch opened is an earlier launch's, however it reads; a close, and another spawn's
    /// launch, open nothing of this spawn's.
    #[test]
    fn a_stop_failure_classes_only_the_launch_it_follows() {
        const SPAWN: &str = "u/implementer#0";
        const OTHER: &str = "other/implementer#0";
        let rows: [(&str, Vec<Event>, Option<&str>); 6] = [
            (
                "a record ahead of the launch",
                vec![stop_failure(SPAWN, "billing_error"), opened(SPAWN, 0)],
                None,
            ),
            (
                "a record behind the launch",
                vec![opened(SPAWN, 0), stop_failure(SPAWN, "billing_error")],
                Some("billing_error"),
            ),
            (
                "an earlier launch's record, its launch closed",
                vec![
                    opened(SPAWN, 0),
                    stop_failure(SPAWN, "billing_error"),
                    closing(ENDED_FAULT, None),
                    opened(SPAWN, 1),
                ],
                None,
            ),
            (
                "the later launch's own record over the earlier one's",
                vec![
                    opened(SPAWN, 0),
                    stop_failure(SPAWN, "billing_error"),
                    opened(SPAWN, 1),
                    stop_failure(SPAWN, "rate_limit"),
                ],
                Some("rate_limit"),
            ),
            (
                "another spawn's launch opening behind the record",
                vec![
                    opened(SPAWN, 0),
                    stop_failure(SPAWN, "billing_error"),
                    opened(OTHER, 0),
                ],
                Some("billing_error"),
            ),
            (
                "the launch's own close behind the record",
                vec![
                    opened(SPAWN, 0),
                    stop_failure(SPAWN, "billing_error"),
                    closing(ENDED_FAULT, None),
                ],
                Some("billing_error"),
            ),
        ];
        for (name, events, expected) in rows {
            assert_eq!(
                latest_stop_failure_class(&events, SPAWN).as_deref(),
                expected,
                "{name}"
            );
        }
    }

    /// The holds `rigger hook stop` counts against its bound: this spawn's hold lines since its
    /// latest launch opened. A launch opening starts the count over; a close, another spawn's
    /// lines or launch, and this spawn's other lines count nothing.
    #[test]
    fn stop_holds_count_this_spawns_hold_lines_since_its_latest_launch() {
        const SPAWN: &str = "u/implementer#0";
        const OTHER: &str = "other/implementer#0";
        let line = said;
        let held = |id: &str| line(id, &format!("{STOP_HELD_PREFIX} (1 of 3): refused"));
        let rows: [(&str, Vec<Event>, u32); 6] = [
            ("no line at all", vec![opened(SPAWN, 0)], 0),
            (
                "two holds behind the launch",
                vec![opened(SPAWN, 0), held(SPAWN), held(SPAWN)],
                2,
            ),
            (
                "an earlier launch's holds",
                vec![opened(SPAWN, 0), held(SPAWN), held(SPAWN), opened(SPAWN, 1)],
                0,
            ),
            (
                "the later launch's own hold",
                vec![opened(SPAWN, 0), held(SPAWN), opened(SPAWN, 1), held(SPAWN)],
                1,
            ),
            (
                "another spawn's hold and launch, and this spawn's close",
                vec![
                    opened(SPAWN, 0),
                    held(SPAWN),
                    held(OTHER),
                    opened(OTHER, 0),
                    closing(ENDED_FAULT, None),
                ],
                1,
            ),
            (
                "this spawn's other lines",
                vec![
                    opened(SPAWN, 0),
                    line(SPAWN, "stop check: reading the tree"),
                    line(SPAWN, "building"),
                    line(SPAWN, &format!("not {STOP_HELD_PREFIX}")),
                ],
                0,
            ),
        ];
        for (name, events, expected) in rows {
            assert_eq!(stop_holds_since_launch(&events, SPAWN), expected, "{name}");
        }
    }

    /// A stop check is unanswered when this spawn's last stop line since its latest launch opened
    /// is a check: an allowance, a hold or the host's unanswered line answers it, and a launch
    /// opening starts over. Another spawn's lines and this spawn's other lines answer nothing.
    #[test]
    fn a_stop_check_is_unanswered_until_an_outcome_line_follows_it_in_its_launch() {
        const SPAWN: &str = "u/implementer#0";
        const OTHER: &str = "other/implementer#0";
        let check = |id: &str| said(id, "stop check: /tree on rigger/u/x");
        let rows: [(&str, Vec<Event>, bool); 9] = [
            ("no stop line", vec![opened(SPAWN, 0)], false),
            ("a check alone", vec![opened(SPAWN, 0), check(SPAWN)], true),
            (
                "a check its allowance follows",
                vec![
                    opened(SPAWN, 0),
                    check(SPAWN),
                    said(SPAWN, "stop allowed: nothing refuses the checkpoint"),
                ],
                false,
            ),
            (
                "a check the bound's allowance follows",
                vec![
                    opened(SPAWN, 0),
                    check(SPAWN),
                    said(
                        SPAWN,
                        "stop allowed with the refusal standing after 3 holds: x",
                    ),
                ],
                false,
            ),
            (
                "a check its hold follows",
                vec![
                    opened(SPAWN, 0),
                    check(SPAWN),
                    said(SPAWN, &format!("{STOP_HELD_PREFIX} (1 of 3): x")),
                ],
                false,
            ),
            (
                "a check the host already said was unanswered",
                vec![
                    opened(SPAWN, 0),
                    check(SPAWN),
                    said(SPAWN, "stop check unanswered: no outcome line followed"),
                ],
                false,
            ),
            (
                "a second check after an answered one",
                vec![
                    opened(SPAWN, 0),
                    check(SPAWN),
                    said(SPAWN, &format!("{STOP_HELD_PREFIX} (1 of 3): x")),
                    check(SPAWN),
                    said(SPAWN, "building"),
                ],
                true,
            ),
            (
                "an earlier launch's check",
                vec![opened(SPAWN, 0), check(SPAWN), opened(SPAWN, 1)],
                false,
            ),
            (
                "another spawn's check, and its outcome after this spawn's check",
                vec![
                    opened(SPAWN, 0),
                    check(OTHER),
                    check(SPAWN),
                    said(OTHER, "stop allowed: nothing refuses the checkpoint"),
                ],
                true,
            ),
        ];
        for (name, events, expected) in rows {
            assert_eq!(
                stop_check_unanswered_since_launch(&events, SPAWN),
                expected,
                "{name}"
            );
        }
    }

    /// The count `api-unstable` reads (spec 105): failed closes newest first, ordered by revision,
    /// back to the later of the last `completed` close and the last `RunReleased`. A close
    /// stamped equal to the release is behind it, a tie of closes falls to stream order, and an
    /// unstamped close takes the stamp of the last stamped close before it in stream order, so it
    /// orders first only when no stamped close stands before it. A `fault` close the API refused
    /// (`R`, of an `invalid_request` class) neither counts nor resets.
    #[test]
    fn the_count_of_failed_closes_runs_since_the_later_of_the_last_completed_and_release() {
        const F: &str = ENDED_FAULT;
        const S: &str = ENDED_STOPPED;
        const C: &str = ENDED_COMPLETED;
        const I: &str = ENDED_INTERRUPTED;
        const R: &str = "a fault close the API refused";
        type Close = (&'static str, Option<Revision>);
        let rows: [(&str, Vec<Close>, Option<Revision>, usize); 22] = [
            ("no closes", vec![], None, 0),
            ("two faults", vec![(F, Some(1)), (F, Some(1))], None, 2),
            (
                "three faults",
                vec![(F, Some(1)), (F, Some(1)), (F, Some(1))],
                None,
                3,
            ),
            (
                "four faults",
                vec![(F, Some(1)), (F, Some(1)), (F, Some(1)), (F, Some(1))],
                None,
                4,
            ),
            (
                "a stopped close counts beside a fault",
                vec![(F, Some(1)), (S, Some(2)), (F, Some(2))],
                None,
                3,
            ),
            (
                "a completed close resets the count",
                vec![(F, Some(1)), (F, Some(1)), (C, Some(2)), (F, Some(3))],
                None,
                1,
            ),
            (
                "a completed close at the head leaves nothing",
                vec![(F, Some(1)), (F, Some(1)), (C, Some(1))],
                None,
                0,
            ),
            (
                "an interrupted close neither counts nor resets",
                vec![(F, Some(1)), (I, Some(1)), (F, Some(1))],
                None,
                2,
            ),
            (
                "a refused close neither counts nor resets",
                vec![(F, Some(1)), (R, Some(1)), (F, Some(1))],
                None,
                2,
            ),
            (
                "refused closes count nothing",
                vec![(R, Some(1)), (R, Some(1)), (R, Some(1))],
                None,
                0,
            ),
            (
                "a close stamped below the release",
                vec![(F, Some(4))],
                Some(5),
                0,
            ),
            (
                "a close stamped at the release",
                vec![(F, Some(5))],
                Some(5),
                1,
            ),
            (
                "a close stamped above the release",
                vec![(F, Some(6))],
                Some(5),
                1,
            ),
            (
                "the release later than the last completed close",
                vec![(C, Some(3)), (F, Some(4)), (F, Some(6))],
                Some(5),
                1,
            ),
            (
                "the last completed close later than the release",
                vec![(F, Some(6)), (C, Some(7)), (F, Some(8))],
                Some(5),
                1,
            ),
            (
                "unstamped closes count as they stand with no release",
                vec![(F, None), (F, None), (F, Some(3))],
                None,
                3,
            ),
            (
                "unstamped closes stand ahead of a release",
                vec![(F, None)],
                Some(0),
                0,
            ),
            (
                "a completed close whose head read failed ends the streak",
                vec![(F, Some(1)), (F, Some(1)), (C, None), (F, Some(1))],
                None,
                1,
            ),
            (
                "a fault tied behind a completed close counts",
                vec![(C, Some(3)), (F, Some(3))],
                None,
                1,
            ),
            (
                "a completed close tied behind a fault resets it",
                vec![(F, Some(3)), (C, Some(3))],
                None,
                0,
            ),
            (
                "the order is the revision, never the stream",
                vec![(C, Some(5)), (F, Some(4))],
                None,
                0,
            ),
            (
                "a later revision stands behind an earlier write",
                vec![(F, Some(5)), (C, Some(4))],
                None,
                1,
            ),
        ];
        for (name, closes, released, expected) in rows {
            let mut events: Vec<Event> = closes
                .iter()
                .map(|(ended, revision)| match *ended {
                    R => closing_as(F, "invalid_request", *revision),
                    ended => closing(ended, *revision),
                })
                .collect();
            events.push(opened("u/implementer#9", 0));
            events.push(stop_failure("u/implementer#9", "rate_limit"));
            let rejected = |class: &str| class == "invalid_request";
            assert_eq!(
                failed_closes_since(&events, released, rejected),
                expected,
                "{name}"
            );
        }
    }

    /// The run-stream revision stamp rides a record that carries it and stays off every record
    /// that has none, so a sparse body folds as `None`: a launch close beside an open record or a
    /// close written before the stamp existed, and a probe line beside any other progress line.
    #[test]
    fn a_revision_stamp_round_trips_and_stays_off_an_unstamped_record() {
        fn assert_stamp<T>(stamped: T, unstamped: [T; 2], stamp: fn(&T) -> Option<Revision>)
        where
            T: Serialize + serde::de::DeserializeOwned + std::fmt::Debug,
        {
            let body = serde_json::to_value(&stamped).unwrap();
            assert_eq!(body["revision"], 7, "{stamped:?}");
            assert_eq!(stamp(&serde_json::from_value(body).unwrap()), Some(7));
            for unstamped in unstamped {
                let body = serde_json::to_value(&unstamped).unwrap();
                assert_eq!(body.get("revision"), None, "{unstamped:?}");
                assert_eq!(stamp(&serde_json::from_value(body).unwrap()), None);
            }
        }
        assert_stamp(
            serde_json::from_slice(&closing(ENDED_FAULT, Some(7)).data).unwrap(),
            [
                SpawnLaunched::closed("u", 0, "s", ENDED_FAULT, ""),
                SpawnLaunched::default(),
            ],
            |launch: &SpawnLaunched| launch.revision,
        );
        assert_stamp(
            AgentProgress {
                id: "hold-probe".into(),
                activity: "probing".into(),
                revision: Some(7),
            },
            [
                AgentProgress {
                    id: "u/implementer#0".into(),
                    activity: "a step".into(),
                    revision: None,
                },
                AgentProgress::default(),
            ],
            |line: &AgentProgress| line.revision,
        );
    }

    #[test]
    fn latest_stop_failure_class_returns_none_when_no_record_names_the_spawn() {
        let events = vec![StopFailure {
            spawn: "other/implementer#0".into(),
            class: "rate_limit".into(),
        }
        .to_stamped_event("run-1")
        .unwrap()];
        assert_eq!(latest_stop_failure_class(&events, "u/implementer#0"), None);
    }

    #[test]
    fn latest_stop_failure_class_the_latest_record_for_the_spawn_wins() {
        // Two firings for the SAME spawn (a relaunch can each carry its own) - append order
        // breaks the tie, "latest wins", exactly like AgentProgress's own per-id fold.
        let events = vec![
            StopFailure {
                spawn: "u/implementer#0".into(),
                class: "rate_limit".into(),
            }
            .to_stamped_event("run-1")
            .unwrap(),
            StopFailure {
                spawn: "other/implementer#0".into(),
                class: "overloaded".into(),
            }
            .to_stamped_event("run-1")
            .unwrap(),
            StopFailure {
                spawn: "u/implementer#0".into(),
                class: "authentication_failed".into(),
            }
            .to_stamped_event("run-1")
            .unwrap(),
        ];
        assert_eq!(
            latest_stop_failure_class(&events, "u/implementer#0").as_deref(),
            Some("authentication_failed")
        );
    }

    #[test]
    fn latest_stop_failure_class_ignores_a_differently_typed_event() {
        let mut events = vec![AgentProgress {
            id: "u/implementer#0".into(),
            activity: "not a stop failure".into(),
            revision: None,
        }
        .to_stamped_event("run-1")
        .unwrap()];
        events.push(
            StopFailure {
                spawn: "u/implementer#0".into(),
                class: "billing_error".into(),
            }
            .to_stamped_event("run-1")
            .unwrap(),
        );
        assert_eq!(
            latest_stop_failure_class(&events, "u/implementer#0").as_deref(),
            Some("billing_error")
        );
    }
}
