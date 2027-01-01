//! Run scoping (spec 06, unit 1 - Gap 11): a run is the records of the append-only
//! `run` stream that are its own, from the [`TYPE_RUN_STARTED`] event carrying its fresh run id on;
//! any number of runs may be live there at once (spec 215), so other runs' stand among them.
//! The conductor folds ready work from ONLY the current run's records, so a fresh run
//! never resurrects the non-terminal residue of an aborted prior run; prior runs stay
//! visible as memory (decisions, findings, `rigger peers`) but can never become live
//! work.
//!
//! Three read-models fold run state from the one stream - the [`crate::ledger`]
//! (durable run state), the [`crate::spawn`] frontier (the pending wave), and the
//! [`crate::metrics`] (`rigger stats`): the first two scope through [`current_run`], and the last
//! through the clone's own run ([`live::own_records`]).
//! The run vocabulary (the `RunStarted` event type, the `RunHeld` and `RunReleased` hold
//! events, and the `run_id` metadata key every event of a run carries, beside the clone and the
//! orchestrator [`stamp`] names) lives here so those modules share one source of truth rather than
//! re-declaring it.

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_REVIEW_FINDING};
use crate::eventstore::{Error, Event, EventStore, Revision, TypeSelection};

/// The run reads a one-shot command folds (spec 101): the run from its boundary, with the
/// carried-over knowledge by type for a fold that takes it (spec 190), through the store
/// interface. Gated with [`crate::retention`], whose perception types they refuse.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod read;

/// The runs list the console shows (spec 212). Gated as [`read`] is, for the plan types it folds.
#[cfg(any(feature = "store", not(feature = "core")))]
pub mod list;
pub mod opened;

/// The workflows a run records and the one read of them (spec 220).
pub mod workflow;

/// Whose a record is (spec 215): its run, its clone and its orchestrator.
pub mod stamp;

/// The run a record belongs to, a clone's own run and the live runs (spec 215).
pub mod live;

/// What a run says of itself: the account each piece's writer records and its closing account (spec
/// 218).
pub mod accounts;

/// Where a run's work landed: the record of it and the one read (spec 218).
pub mod landing;

/// What a file is for: the one read of the accounts every run told of it (spec 221).
pub mod part_accounts;

/// The run's event stream name. Defined here (spec 93, criterion 1) rather than in
/// [`crate::conductor`] (which re-exports it): this module is `core`, `conductor` is the
/// `store`-gated orchestration use case excluded from `core`, and this module needs the
/// constant for [`current_run`] and friends.
pub const STREAM: &str = "run";

/// EVERY DECISION OF THE LOG: each `DecisionMade` on `stream`, whichever run recorded it, in log
/// order, and nothing else - the read of a fold over decisions alone.
pub fn read_decisions(store: &dyn EventStore, stream: &str) -> Result<Vec<Event>, Error> {
    read_decisions_from(store, stream, 0)
}

/// [`read_decisions`] of those recorded at revision `from` of the stream or after it.
pub fn read_decisions_from(
    store: &dyn EventStore,
    stream: &str,
    from: Revision,
) -> Result<Vec<Event>, Error> {
    store.read_stream_typed(stream, from, TypeSelection::Only(&[TYPE_DECISION_MADE]))
}

/// The event a run opens with: a fresh run id plus the acceptance criteria the run
/// satisfies. Deliberately NOT one of the lifecycle events the ledger folds - the
/// ledger and the context graph ignore an unknown type - so only the run-scoping
/// helpers here read it, exactly as [`crate::spawn::TYPE_SPAWN_REQUESTED`] is read only
/// by the spawn fold.
pub const TYPE_RUN_STARTED: &str = "RunStarted";

/// The event that holds a run, its body a [`RunHeld`]. A run is held while a `RunHeld` has no
/// later [`TYPE_RUN_RELEASED`]; [`crate::ledger::project`] folds the open hold onto
/// [`crate::ledger::RunState::hold`].
pub const TYPE_RUN_HELD: &str = "RunHeld";

/// The event that ends a run's hold, its body a [`RunReleased`].
pub const TYPE_RUN_RELEASED: &str = "RunReleased";

/// The [`RunHeld::by`] of the operator: a hold with any such `RunHeld` is an operator hold.
pub const HOLD_BY_OPERATOR: &str = "operator";

/// The `by` of a hold the host wrote, and of a release a done run or a mint wrote.
pub const HOLD_BY_HOST: &str = "host";

/// The `by` of a hold a failed probe wrote, and of the release a passing probe wrote.
pub const HOLD_BY_PROBE: &str = "probe";

/// The [`RunHeld::by`] of the conductor, on a fault of its own that ended the run's drive or once
/// nothing is left of the run but waiting: like an operator hold, only `rigger release` ends it,
/// save that what it held for its questions is released by an answer that leaves a piece no open
/// question, as the operator's, and by a run that is going, by this too, once a piece goes on with
/// its answer or none of them is left to answer.
pub const HOLD_BY_CONDUCTOR: &str = "conductor";

/// The metadata key that stamps every event a run appends, its conductor's, its host's and its
/// agents' alike, and every one a person makes while a run is live in their clone, with the id of
/// the run it belongs to (spec 06, unit 1; spec 215). Its value is that run's uuid. An event with no
/// such key names its clone alone where it is of no run, and one from before the stamps, which names
/// neither, is of the run it stands in on the stream ([`live::run_of_each`]).
pub const META_RUN_ID: &str = "run_id";

/// The metadata key carrying a definition hash on the events that pin one (spec 13, unit 1).
/// On a `--rebase-definition` supersession record it is the NEW (re-pinned) hash; the pin a
/// run opens with lives in the [`RunStarted::definition`] body. [`effective_definition`] reads
/// both through this one key + the body, so the current pin is a single fold over the run slice.
pub const META_DEFINITION: &str = "definition";

/// The metadata key carrying the OLD (superseded) definition hash on a `--rebase-definition`
/// record (spec 13, unit 1), so the supersession `old -> new` is legible in the log itself.
pub const META_DEFINITION_PRIOR: &str = "definition_prior";

/// The metadata key carrying the resolved run-branch base a run anchored on (spec 38,
/// criterion 3), stamped on the run's [`TYPE_RUN_STARTED`] event at mint. Persisting the base
/// here - stamped ONCE, when the run starts, from the same resolution `rigger run` anchors the
/// run branch with - is what lets a later `rigger status`/`rigger dash` name the
/// run's ACTUAL base in its ready-to-release handoff. Those surfaces run without the run's
/// `--base` flag on their argv and so cannot re-resolve it; reading this one persisted value
/// ([`current_run_base`]) keeps status, the dash, and the end-of-run summary on ONE base. It is
/// metadata, not a new event type, and empty on a run started before base persistence existed
/// (a legacy start), where the reader falls back to the live env/default resolution.
pub const META_BASE: &str = "base";

/// The metadata key carrying the workflow a run is driven by (spec 220), on the records that pin a
/// definition: the run's [`TYPE_RUN_STARTED`] and each re-pin since. Its value is the text
/// `wave::recorded_workflow` writes and [`workflow::workflows_of`] reads. Absent where the writer had
/// no workflow to record, as on every record from before it was kept.
pub const META_WORKFLOW: &str = "workflow";

/// The definition a record pins a run to: its hash, and the workflow in it as [`META_WORKFLOW`]
/// carries it, empty where there is none to record.
#[derive(Clone, Copy, Debug)]
pub struct Definition<'a> {
    pub hash: &'a str,
    pub workflow: &'a str,
}

/// A hash alone, from a caller with no workflow to record.
impl<'a> From<&'a str> for Definition<'a> {
    fn from(hash: &'a str) -> Self {
        Definition { hash, workflow: "" }
    }
}

/// `pin`, a record that pins a definition, carrying `workflow` as [`META_WORKFLOW`], or as it is
/// where there is none to record: the one way every such record carries it.
pub fn carrying_workflow(pin: Event, workflow: &str) -> Event {
    if workflow.is_empty() {
        return pin;
    }
    pin.with_meta(META_WORKFLOW, workflow)
}

/// The body of a [`TYPE_RUN_STARTED`] event: the run id, the criteria fingerprint, and the
/// pinned definition hash.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStarted {
    /// The fresh run id (a uuid) every event in this run is scoped by.
    pub run: String,
    /// The acceptance criteria this run satisfies - the per-campaign fingerprint that
    /// tells a RESUME (same criteria: adopt this run) from a NEW campaign (different
    /// criteria: begin a fresh run). Empty for a no-spec workflow run.
    #[serde(default)]
    pub criteria: Vec<String>,
    /// The definition hash pinned at run start (spec 13, unit 1): a stable digest over the
    /// on-disk workflow.yml + agent-prompt set (see `main::definition_hash`). A live-run step
    /// whose recomputed on-disk hash differs from the run's EFFECTIVE pin
    /// ([`effective_definition`]) HALTS loudly - so a mid-campaign prompt edit can never
    /// silently change replay semantics - unless `--rebase-definition` records the supersession
    /// and re-pins. Empty on a legacy run started before pinning existed, and on any unpinned
    /// start; an empty pin never drifts. New runs are always free: a fresh boundary just pins
    /// the current hash.
    #[serde(default)]
    pub definition: String,
    /// The resolved run-branch base this run anchored on (spec 38, criterion 3): stamped as
    /// [`META_BASE`] metadata on the emitted event, NOT serialized into the body (so it never
    /// enters the criteria/definition fingerprint a resume compares). Read back only via the
    /// event's metadata ([`current_run_base`]), so this field is write-only - it carries the
    /// base into [`Self::to_event`] at mint and is left empty (`#[serde(skip)]`) on decode.
    #[serde(skip)]
    pub base: String,
    /// The workflow this run started with (spec 220), stamped as [`META_WORKFLOW`] metadata and
    /// write-only as [`Self::base`] is: read back through [`workflow::workflows_of`].
    #[serde(skip)]
    pub workflow: String,
    /// The run branch's tip commit sha AT THE MOMENT this run started: stamped
    /// once, at mint, from the same anchored run branch `base` was resolved against - never
    /// re-derived later. Persisted in the BODY (unlike `base`, which is metadata-only so it
    /// never enters the criteria/definition resume fingerprint): this field never affects run
    /// identity either (a resume compares only `criteria`), so body persistence is simply the
    /// plain decode convenience `spec` below already established, read back via
    /// [`current_run_base_tip`] and exported to every gate command and every spawn as
    /// `$RIGGER_RUN_BASE`. The
    /// check-in stage's gates diff the whole spec's work against THIS commit (a whole-spec
    /// diff gate is the example), never a `git merge-base` with the run branch: that stage's
    /// own worktree branches off the run branch AFTER every implement unit has already
    /// integrated, so a merge-base there is already HEAD and would diff nothing.
    /// `#[serde(default)]` so a
    /// legacy RunStarted (predating this field) or a repo-less run decodes empty;
    /// [`current_run_base_tip`] then reports `None` and a gate script's own `test -n
    /// "$RIGGER_RUN_BASE"` refuses loud rather than sweeping an empty diff.
    #[serde(default)]
    pub base_tip: String,
    /// The spec file path this run was launched with (spec 82, criterion 1) - e.g.
    /// `specs/82-unique-pr-heads.md`. Persisted in the BODY (unlike [`Self::base`]), so a
    /// plain decode of this event picks it up exactly like `run`/`criteria`/`definition`:
    /// [`crate::ledger::RunState::apply`] folds it from here to derive this run's
    /// per-run-unique PR head name (`pr/<spec-stem>-<run-short-id>`, spec 82) without a new
    /// parameter threaded through every `release_ready` caller. `#[serde(default)]` so a
    /// legacy RunStarted (predating this field) or a no-spec workflow run decodes with an
    /// empty spec, and the head-name derivation degrades to the run-short-id alone.
    #[serde(default)]
    pub spec: String,
}

impl RunStarted {
    /// Build the appendable event for this run start, with the run id stamped in
    /// [`META_RUN_ID`] so the RunStarted itself belongs to its own run's slice, and the
    /// resolved run-branch base stamped in [`META_BASE`] (only when non-empty) so status/dash
    /// can name the run's actual base (spec 38, criterion 3), and the workflow it started with in
    /// [`META_WORKFLOW`] likewise, and with [`accounts::META_ACCOUNTS`], which says the run records
    /// its accounts (spec 218). `pub` because its one caller
    /// outside this module, the impure mint path (`run_store::begin`), lives in the
    /// `rigger-store-sqlite` adapter crate.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the *_store sibling under core-only
    pub fn to_event(&self) -> Result<Event, serde_json::Error> {
        let mut ev = Event::new(TYPE_RUN_STARTED, serde_json::to_vec(self)?)
            .with_meta(META_RUN_ID, &self.run)
            .with_meta(accounts::META_ACCOUNTS, "recorded");
        if !self.base.is_empty() {
            ev = ev.with_meta(META_BASE, &self.base);
        }
        Ok(carrying_workflow(ev, &self.workflow))
    }
}

/// The body of a [`TYPE_RUN_HELD`] event. `#[serde(default)]`, so a sparse body folds as a hold
/// with empty fields rather than failing every reader of the run. `action` and `needs_person`
/// are set by the writer from the cause's row, so the fold and the console, which the core lane
/// builds without `agent`, read them without the table.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunHeld {
    /// The hold's cause: an error category, `api-unstable`, `operator`, `conductor-fault` or
    /// `waiting-for-answers`.
    pub cause: String,
    /// The error text of the line that sighted the hold, the conductor's fault as
    /// [`fault_detail`] writes it, else empty.
    pub detail: String,
    /// The action text of the cause's row, or the hold's own where that row names none.
    pub action: String,
    /// Whether the cause's row needs a person.
    pub needs_person: bool,
    /// Who held the run: [`HOLD_BY_HOST`], [`HOLD_BY_PROBE`], [`HOLD_BY_OPERATOR`] or
    /// [`HOLD_BY_CONDUCTOR`].
    pub by: String,
    /// The model the hold's probes ask, empty for the default model: a host hold names its
    /// launch's model, or the last one that launch fell to.
    pub model: String,
}

/// The body of a [`TYPE_RUN_RELEASED`] event. `#[serde(default)]`, as [`RunHeld`] is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunReleased {
    /// Who released the run: [`HOLD_BY_HOST`], [`HOLD_BY_PROBE`], [`HOLD_BY_OPERATOR`] or
    /// [`HOLD_BY_CONDUCTOR`].
    pub by: String,
    /// How long the hold lasted, in seconds.
    pub held_for_s: u64,
}

/// The latest [`RunStarted`] in `events`, decoded, or `None` when no run has started.
fn latest(events: &[Event]) -> Option<RunStarted> {
    current_run_start(events).and_then(Event::decode::<RunStarted>)
}

/// The run-stream event types [`adopted_run`] reads: the run starts, and the escalations and
/// resumes whose fold tells whether the latest run stopped on a spec defect. A caller hands it the
/// whole run stream or these types alone, and both answer the same.
pub const MINT_DECISION_TYPES: [&str; 3] = [
    TYPE_RUN_STARTED,
    crate::ledger::TYPE_UNIT_ESCALATED,
    crate::ledger::TYPE_UNIT_RESUMED,
];

/// THE MINT DECISION (spec 112): the run a command adopts, or `None` when it begins a new run.
/// A command begins a new run when `--fresh` was passed (`fresh`), when `events` (the run
/// stream, or its [`MINT_DECISION_TYPES`] events alone) holds no run, when the latest run's
/// criteria differ from `criteria`, or when the command names a spec (`by_spec`: a run entry
/// invoked with `--spec`) and the latest run stopped on a spec defect - a unit still escalated
/// with a reason in the fold of its slice ([`crate::ledger::RunState::spec_defect_reason`]):
/// such a run is terminal for adoption by spec, so a relaunch on the amended spec begins a new
/// run, which the critique refusal gates. Otherwise it adopts that latest run - a resume, with
/// or without `--rebase-definition`; a command naming no spec (the conductor's own adopt-or-mint,
/// which adopts the run its entry ensured, or a step with no spec) adopts a stopped run like any
/// other, and a slice the fold cannot decode is adopted, left to the conductor's fold of it to
/// fail loudly. A start in a repository then refuses a run it answers whose recorded spec names
/// another item ([`RunStart::OnAnotherItem`]). The one decision: the store's adopt-or-mint
/// (`run_store::ensure_started_pinned`) and the CLI's spec-critique refusal both ask it.
pub fn adopted_run(
    events: &[Event],
    criteria: &[String],
    fresh: bool,
    by_spec: bool,
) -> Option<RunStarted> {
    if fresh {
        return None;
    }
    let stopped = || {
        crate::ledger::project(&current_run(events))
            .is_ok_and(|run| run.spec_defect_reason().is_some())
    };
    latest(events).filter(|run| run.criteria == criteria && !(by_spec && stopped()))
}

/// The current run's records of `events`: those from the LAST [`TYPE_RUN_STARTED`] on that are of the
/// run it starts ([`live::run_of_each`]). Another live run's records stand among them on a record
/// clones share (spec 215), and are none of its. Over a read of the run ([`read`]), whose one start
/// is the own run's, the current run is the reader's own; over a whole log it is the newest. When no
/// run has started (a legacy store, or one this feature has never scoped), it is every record
/// that names no run - so a store predating run scoping folds exactly as before, and what a clone that
/// has started none reads of others' runs is no run of its own.
///
/// Everything before that boundary - a prior run's events, or pre-run-id legacy events - is excluded
/// and can never become live work. Borrowed where they stand together at the end of `events`.
pub fn current_run(events: &[Event]) -> Cow<'_, [Event]> {
    records_at(events, &current_run_places(events))
}

/// The records of `events` at `places`, in order: borrowed where they stand together at its end.
pub(crate) fn records_at<'e>(events: &'e [Event], places: &[usize]) -> Cow<'e, [Event]> {
    let from = places.first().copied().unwrap_or(events.len());
    if places.len() == events.len() - from {
        return Cow::Borrowed(&events[from..]);
    }
    places.iter().map(|place| events[*place].clone()).collect()
}

/// The places in `events` of the current run's records ([`current_run`]), in order.
pub(crate) fn current_run_places(events: &[Event]) -> Vec<usize> {
    let start = events.iter().rposition(|e| e.type_ == TYPE_RUN_STARTED);
    let run = start.and_then(|start| live::started_run(&events[start]));
    let from = start.unwrap_or(0);
    (live::run_of_each(&events[from..]).enumerate())
        .filter(|(_, of)| *of == run)
        .map(|(at, _)| from + at)
        .collect()
}

/// The current run's boundary: the LAST [`TYPE_RUN_STARTED`] in `events`, the first event of
/// [`current_run`]'s records, or `None` when no run has started.
pub fn current_run_start(events: &[Event]) -> Option<&Event> {
    events.iter().rfind(|e| e.type_ == TYPE_RUN_STARTED)
}

/// The id of the current (latest) run, or `None` when no run has started.
pub fn current_run_id(events: &[Event]) -> Option<String> {
    latest(events).map(|r| r.run)
}

/// The spec path the current (latest) run was launched with, its [`RunStarted::spec`] exactly as
/// recorded, or empty when no run has started or the run carries none.
pub fn current_run_spec_path(events: &[Event]) -> String {
    latest(events).map(|r| r.spec).unwrap_or_default()
}

/// The resolved run-branch base the current (latest) run anchored on, read from its
/// [`TYPE_RUN_STARTED`] event's [`META_BASE`] metadata (spec 38, criterion 3). `None` when no
/// run has started, or when the latest run was started before base persistence existed (a
/// legacy start carries no `META_BASE`) or without a real repo (an empty base is not stamped).
///
/// This is the SINGLE persisted-base authority: `rigger status`, `rigger dash`, and the
/// end-of-run summary all read the run's actual base from here, so they name ONE base even
/// though status/dash run without the run's `--base` flag on their argv. A caller falls back
/// to the live env/default resolution ([`crate::resolve_run_base`] in `main`) only when this
/// returns `None`, preserving legacy behavior for a run that never persisted its base.
pub fn current_run_base(events: &[Event]) -> Option<String> {
    current_run_start(events)
        .and_then(|e| e.meta.get(META_BASE))
        .filter(|b| !b.is_empty())
        .cloned()
}

/// The run branch's tip commit sha the current (latest) run started AT, read from
/// [`RunStarted::base_tip`] in the BODY of its [`TYPE_RUN_STARTED`] event. `None`
/// when no run has started, or when the latest run predates this field (a legacy start
/// decodes an empty `base_tip`) or ran without a real repo (an empty tip is never stamped).
///
/// This is the SINGLE authority this value is exported to every gate command and every agent
/// spawn through, as `$RIGGER_RUN_BASE` (see [`crate::conductor`]'s build environment): the run
/// branch's tip AT THE MOMENT the run started, never a live re-resolution and never a `git
/// merge-base` with the run branch (which has already moved past this point by the time the
/// checkin stage's own worktree exists). `None` here is exactly the "this run has nothing to
/// diff the whole spec against" case a gate script's own `test -n "$RIGGER_RUN_BASE"` guard
/// refuses loud on.
pub fn current_run_base_tip(events: &[Event]) -> Option<String> {
    latest(events).map(|r| r.base_tip).filter(|b| !b.is_empty())
}

/// How a provenance-bearing event is attributed to a run (spec 21, unit 1).
///
/// The context graph spans runs by design (a unit inherits prior decisions), so a
/// decision or finding must be traced to the run it is of ([`live::run_of_each`]) - that
/// provenance is what tells a live decision from dead-run noise. This is the SINGLE authority
/// for run attribution: `rigger reset --runs` derives its disposition from this one rule, never a
/// second inline boundary scan.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOf {
    /// A decision or finding of a run: this run id.
    Run(String),
    /// A decision or finding of no run: one recorded BEFORE the first [`TYPE_RUN_STARTED`], or the
    /// project's own, made in a clone while no run was live in it (spec 215). While no run has
    /// started there is no closed run and it is live; once one has, it is live from the first kept
    /// run's start on, and before it is dead-run noise that `reset --runs` drops
    /// ([`RunOf::is_live`]).
    NoRun,
    /// A [`TYPE_LESSON_LEARNED`]: durable cross-run value, EXEMPT from attribution. A lesson
    /// is never placed in a run and so is never pruned as dead-run noise, regardless of its
    /// position (even one recorded before the first boundary). This is the "never attributed
    /// away" guarantee - a lesson is kept by its own rule, not by belonging to the active run.
    Lesson,
}

impl RunOf {
    /// Whether this node, of the record at the place `at` in the log, is live against the runs
    /// `kept` ([`live::kept`], `None` while no run has started). This is the single
    /// `not-live => historical` rule: `reset --runs` keeps a node when this holds OR it is a
    /// lesson - one rule, one answer. A log with no `RunStarted` has no closed run, so nothing in it
    /// is dead (spec 101); once a run has started a node is live while a kept run holds its record
    /// ([`live::Kept::holds`]). A [`RunOf::Lesson`] is deliberately NOT "live" (it is exempt, kept by
    /// a different rule).
    pub fn is_live(&self, at: usize, kept: Option<&live::Kept>) -> bool {
        let run = match self {
            RunOf::Run(run) => Some(run.as_str()),
            RunOf::NoRun => None,
            RunOf::Lesson => return false,
        };
        kept.is_none_or(|kept| kept.holds(at, run))
    }
}

/// Attribute every provenance-bearing event in the ordered stream to its run (spec 21,
/// unit 1) - the single authority the run-closure prune reuses.
///
/// Returns a map from an event's index in `events` to its [`RunOf`], with an entry ONLY
/// for the three provenance types ([`TYPE_DECISION_MADE`], [`TYPE_REVIEW_FINDING`],
/// [`TYPE_LESSON_LEARNED`]); a [`TYPE_RUN_STARTED`] or any lifecycle event is absent.
///
/// `events` MUST be the whole [`STREAM`] in forward (append) order, exactly as
/// [`current_run`] expects: the run a record is of is the one it names, wherever it stands, and for a
/// record from before the stamps the one it stands in ([`live::run_of_each`]). A decision or finding
/// of none is [`RunOf::NoRun`], and a `LessonLearned` is always [`RunOf::Lesson`] - it is exempt and
/// never attributed away. The `BTreeMap` iterates in index order, so the derivation is deterministic
/// (a spec-21 global constraint).
pub fn run_attribution(events: &[Event]) -> BTreeMap<usize, RunOf> {
    let run_of = |(i, (e, run)): (usize, (&Event, Option<String>))| {
        let run_of = match e.type_.as_str() {
            // Exempt whatever its run - a lesson is never attributed away.
            TYPE_LESSON_LEARNED => RunOf::Lesson,
            TYPE_DECISION_MADE | TYPE_REVIEW_FINDING => run.map_or(RunOf::NoRun, RunOf::Run),
            _ => return None,
        };
        Some((i, run_of))
    };
    let of_each = events.iter().zip(live::run_of_each(events));
    of_each.enumerate().filter_map(run_of).collect()
}

/// Each of `events` with the run it stands in, by its place alone: the run of the last
/// [`TYPE_RUN_STARTED`] at or before it, `None` before the first. A start that does not decode opens
/// no run and leaves what follows in the run before.
fn windows(events: &[Event]) -> impl Iterator<Item = (&Event, Option<String>)> + '_ {
    let mut current: Option<String> = None;
    events.iter().map(move |e| {
        if e.type_ == TYPE_RUN_STARTED {
            if let Some(run) = live::started_run(e) {
                current = Some(run);
            }
        }
        (e, current.clone())
    })
}

/// The definition hash currently in force for a run (spec 13, unit 1): the hash the run
/// pinned at start ([`RunStarted::definition`]), advanced by any re-pin recorded since - an
/// operator's `--rebase-definition` supersession, or the run's own landing of a definition
/// change - each carrying the re-pinned hash in [`META_DEFINITION`].
/// The LAST authority wins, so a rebased run's effective pin is the rebased-to hash and a
/// plain step after a rebase no longer re-halts. Empty when the run pinned nothing (a
/// legacy/unpinned start), which the drift check reads as "unpinned - never drifts".
///
/// `run_slice` must be the CURRENT run's slice ([`current_run`]): it opens with the run's
/// one [`TYPE_RUN_STARTED`] and any rebase records for this run follow it.
pub fn effective_definition(run_slice: &[Event]) -> String {
    let mut pinned = String::new();
    for e in run_slice {
        if e.type_ == TYPE_RUN_STARTED {
            if let Some(rs) = e.decode::<RunStarted>() {
                pinned = rs.definition;
            }
        } else if let Some(rebased) = e.meta.get(META_DEFINITION) {
            pinned = rebased.clone();
        }
    }
    pinned
}

/// The live run of another clone that builds the item a start's spec names, so that the start begins
/// no second one (spec 215): its id, the clone it was started from by its path and host, and the item
/// ([`crate::ledger::item_branch`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuiltElsewhere {
    pub run: String,
    pub clone: String,
    pub host: String,
    pub item: String,
}

impl std::fmt::Display for BuiltElsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let BuiltElsewhere {
            run,
            clone,
            host,
            item,
        } = self;
        write!(
            f,
            "run {run} of the clone {clone} on {host} is live and builds {item:?}, so no second run \
             of it is started; it is live until it is done or that clone starts another run"
        )
    }
}

/// A live run another clone started, as every clone on the record sees it (spec 216): its id, the
/// clone it was started from by its path and host, the orchestrator whose it is, the path of its spec,
/// empty for a run of none, and the files its pieces at work name ([`live::files_at_work`]),
/// empty while none is recorded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveElsewhere {
    pub run: String,
    pub clone: String,
    pub host: String,
    pub orchestrator: String,
    pub spec: String,
    pub files: Vec<String>,
}

/// The outcome of ensuring a definition-pinned run (spec 13, unit 1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunStart {
    /// The free path: a fresh run was minted (empty store / new campaign / `--fresh`) pinning
    /// the current definition, OR an in-force run was adopted whose effective pin agrees with
    /// the on-disk definition (or is unpinned). `.0` is the run id; nothing halts.
    Ready(String),
    /// A live run was adopted but its effective pinned definition DRIFTED from the on-disk
    /// hash and no rebase was requested: the caller must HALT loudly. Carries the run id, the
    /// pinned (old) hash, and the current on-disk (new) hash for the halt message.
    Drifted {
        run: String,
        pinned: String,
        current: String,
    },
    /// A live run drifted and `--rebase-definition` recorded the supersession
    /// (`pinned -> current`); the run continues on the re-pinned definition.
    Rebased {
        run: String,
        pinned: String,
        current: String,
    },
    /// The run a start would adopt recorded a spec of another item (spec 165): the caller must
    /// refuse, and nothing was appended. Carries the run id, the item its recorded spec names and
    /// the item the start's spec names ([`crate::ledger::item_branch`]).
    OnAnotherItem {
        run: String,
        recorded: String,
        current: String,
    },
    /// The start would begin a run of an item another clone's live run builds (spec 215): the caller
    /// must refuse, and nothing was appended but, where that run began as this start ended a held
    /// run of its own, that hold's release.
    BuiltElsewhere(BuiltElsewhere),
}

impl RunStart {
    /// The id of the run the outcome names, whichever this is: the other clone's for
    /// [`RunStart::BuiltElsewhere`].
    pub fn run(&self) -> &str {
        match self {
            RunStart::Ready(run) => run,
            RunStart::Drifted { run, .. }
            | RunStart::Rebased { run, .. }
            | RunStart::OnAnotherItem { run, .. }
            | RunStart::BuiltElsewhere(BuiltElsewhere { run, .. }) => run,
        }
    }
}

/// THE TYPES THE RUN-CLOSURE RULE READS (spec 21, spec 101): [`superseded_graph_nodes`] and
/// [`superseded_edge_boundary`] answer the same over a log and over that log's events of these types
/// alone, in order - so a cold rebuild that keeps only these while it folds re-derives the prune
/// `rigger reset --runs` derives from the whole log, in the same ordered pass. A lesson is exempt
/// from the rule, so it is not among them.
pub const RUN_CLOSURE_TYPES: [&str; 3] =
    [TYPE_RUN_STARTED, TYPE_DECISION_MADE, TYPE_REVIEW_FINDING];

/// The retention cutoff `rigger reset --runs` reclaims superseded structural edges beneath
/// (spec 41): the nanosecond `valid_from` of the FIRST kept run's `RunStarted`, the newest run's on a
/// record of one clone - of the SAME kept runs ([`live::kept`]) [`superseded_graph_nodes`] keeps the
/// nodes of. A superseded edge (`valid_to IS NOT NULL`) retired BEFORE this cutoff belongs to a
/// prior run and is dead cruft the log can re-derive; one retired at or after it is recent history
/// kept inside the window. `None` when no run has started (a legacy store) - then nothing is
/// reclaimed, so LIVE and recent history are both untouched.
///
/// Pure over the whole forward stream. The cutoff is the graph's own `to_nanos` time base
/// (nanoseconds since the Unix epoch), so it compares directly to an edge's stored `valid_to`.
pub fn superseded_edge_boundary(events: &[Event]) -> Option<i64> {
    let since = kept_in_the_graph(events)?.since?;
    let started = events[since]
        .valid_from
        .duration_since(std::time::UNIX_EPOCH);
    Some(started.map(|d| d.as_nanos() as i64).unwrap_or(0))
}

/// The runs whose nodes the graph keeps: each clone's newest ([`live::kept`]). Whether a clone still
/// stands is never asked, so a reset and a rebuild of the graph, on whichever machine, keep the same.
fn kept_in_the_graph(events: &[Event]) -> Option<live::Kept> {
    live::kept(events, |_, _| false)
}

/// The decision and finding graph-node ids `rigger reset --runs` drops (spec 21, unit 2):
/// every provenance node that is NEITHER live ([`RunOf::is_live`]) NOR a lesson - the
/// decision/finding of a run a later run of its clone followed, or one of no run recorded before
/// every kept run started. A decision or finding is dead only against a kept run: a log with no
/// `RunStarted` has no closed run, so the shared rule calls every node in it live and the drop set
/// is empty (spec 101), exactly as [`superseded_edge_boundary`] reclaims no edge from it. Pure over
/// the whole run stream, reusing the SINGLE run-attribution authority
/// (`run::run_attribution` + `run::live::kept`) - never a second inline boundary scan.
///
/// `events` MUST be the whole [`STREAM`] in forward order - or its events of the
/// [`RUN_CLOSURE_TYPES`], the only ones this reads - exactly as
/// `run_attribution` and `live::kept` require: the attribution keys by an event's INDEX
/// in this slice, so each node id is read back from `events[i]`'s own body (the `id` field
/// the projector folds the node under) - one whole-stream read feeds both the attribution and
/// the id lookup, never two different slices.
///
/// The keep invariant is enforced by SUBTRACTION, not by skipping live indices: a decision or
/// finding id can be recorded in BOTH a dead run AND a kept run (id reuse across runs), so
/// the same graph node has one index attributed dead and another attributed live. We collect
/// the kept runs' node ids into a keep set and return `drop_candidates` MINUS that keep set,
/// so a reused id is PRESERVED (closes the active-node-pruned-on-cross-run-id-reuse hazard) -
/// dropping a candidate index alone would delete the shared node the kept run still needs.
/// Returns a sorted, de-duplicated list (determinism is a spec-21 constraint), leaving every
/// `LessonLearned` (exempt) and every kept run's node out of the drop set.
pub fn superseded_graph_nodes(events: &[Event]) -> Vec<String> {
    use std::collections::BTreeSet;
    let kept = kept_in_the_graph(events);
    let attribution = run_attribution(events);
    let mut drop_candidates: BTreeSet<String> = BTreeSet::new();
    let mut keep: BTreeSet<String> = BTreeSet::new();
    for (&i, run_of) in &attribution {
        // A lesson is exempt (kept by its own rule, never "live" and never dropped).
        if matches!(run_of, RunOf::Lesson) {
            continue;
        }
        // Skip a malformed / empty-id body exactly as the projector's own fold skips it, so a
        // corrupt event never contributes a bogus id to either set.
        let Some(id) = graph_node_id(&events[i]) else {
            continue;
        };
        // A live node id - a kept run's, or any recorded before a run has started - must be
        // KEPT; everything else - a superseded run's node, or one of no run from before every kept
        // run - is a drop CANDIDATE. A single id can land in both sets when it is reused
        // across a dead run and a kept run.
        if run_of.is_live(i, kept.as_ref()) {
            keep.insert(id);
        } else {
            drop_candidates.insert(id);
        }
    }
    // Subtract the kept ids: a node id present in BOTH a dead run and a kept run must be
    // PRESERVED (dropping its dead-run index alone would delete the shared node the kept run
    // still needs). The difference of two `BTreeSet`s iterates sorted, so the result is
    // deterministic (a spec-21 constraint).
    drop_candidates.difference(&keep).cloned().collect()
}

/// THE KEPT RECORD HOLDING GRAPH-NODE ID `id` - the record a reader of that node meets, since the
/// graph keeps one node per id, the latest fold of it: the latest decision, lesson or finding in
/// `events` whose [`graph_node_id`] is `id` and which the run-closure rule keeps, live against the
/// kept runs ([`RunOf::is_live`]) or a lesson, never attributed away. A superseded run's record
/// holds nothing: it is history `rigger reset --runs` drops. `None` when no kept record holds
/// `id`. `events` is the run stream in forward order, or a read of it that holds every run's start and
/// every decision, lesson and finding, which attribute every record the same answer.
pub fn kept_holder<'e>(events: &'e [Event], id: &str) -> Option<&'e Event> {
    let kept = kept_in_the_graph(events);
    run_attribution(events)
        .into_iter()
        .rev()
        .filter(|(at, run_of)| run_of.is_live(*at, kept.as_ref()) || *run_of == RunOf::Lesson)
        .map(|(i, _)| &events[i])
        .find(|e| graph_node_id(e).as_deref() == Some(id))
}

/// The graph-node id the projector folds a `DecisionMade` / `LessonLearned` / `ReviewFinding`
/// event under: the `id` field of its JSON body (the exact key `contextgraph`'s fold reads,
/// verbatim - a record id is never alias-resolved). `None` for a body that is not a JSON object,
/// or whose `id` is missing, not a string or empty, so such an event names no node and never
/// drops an unrelated one; the projector's fold also reads an array body by position, which this
/// reader does not.
pub fn graph_node_id(e: &Event) -> Option<String> {
    let body: serde_json::Value = serde_json::from_slice(&e.data).ok()?;
    let id = body.get("id")?.as_str()?;
    (!id.is_empty()).then(|| id.to_string())
}

impl RunHeld {
    /// Build the appendable [`TYPE_RUN_HELD`] event carrying this body. `pub` because its writers
    /// outside this module, the hold writers of `run_store`, live in the `rigger-store-sqlite`
    /// adapter crate.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the *_store sibling under core-only
    pub fn to_event(&self) -> Result<Event, serde_json::Error> {
        Ok(Event::new(TYPE_RUN_HELD, serde_json::to_vec(self)?))
    }

    /// The first line of [`RunHeld::detail`], all of it when it holds no line feed: the line a
    /// hold is named by and [`RunHeld::same_fault`] compares.
    pub fn first_line(&self) -> &str {
        self.detail.split('\n').next().unwrap_or_default()
    }

    /// Whether `other` holds the run on the same fault as this hold (spec 105): the bytes compared
    /// are the cause and the detail up to its first line feed ([`RunHeld::first_line`]), each
    /// byte for byte, as their writers recorded them; the action, the need for a person, the
    /// writer, the model and every later line of the detail are not compared.
    pub fn same_fault(&self, other: &RunHeld) -> bool {
        self.cause == other.cause && self.first_line() == other.first_line()
    }
}

/// The detail a conductor-fault hold records for `fault`, the fault's text: each line with its
/// runs of whitespace collapsed to one space and its ends trimmed, blank lines dropped. The
/// fault's first line, which [`RunHeld::same_fault`] compares, names what failed; a fault that
/// varies from one occurrence to the next, such as a prompt's size or the API's own words, puts
/// that on a later line.
pub fn fault_detail(fault: &str) -> String {
    fault
        .lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A fault's text in the shape a hold tells one fault from another by
/// ([`RunHeld::same_fault`]): `what` failed on the first line, which reads alone and reads the
/// same each time the fault recurs, and what `varied` between two occurrences of it - a spawn id,
/// a spawn's output, an error's own words, a count, a revision - on the lines below, so the same
/// fault met again after a release is the recurrence a person is held for.
pub fn fault_text(what: impl std::fmt::Display, varied: impl std::fmt::Display) -> String {
    format!("{what}\n{varied}")
}

impl RunReleased {
    /// Build the appendable [`TYPE_RUN_RELEASED`] event carrying this body, `pub` for the same
    /// adapter-crate writers [`RunHeld::to_event`] serves.
    #[cfg_attr(all(feature = "core", not(feature = "store")), allow(dead_code))] // only called from the *_store sibling under core-only
    pub fn to_event(&self) -> Result<Event, serde_json::Error> {
        Ok(Event::new(TYPE_RUN_RELEASED, serde_json::to_vec(self)?))
    }
}

#[cfg(test)]
mod tests {
    /// The run-closure rule reads only the types [`super::RUN_CLOSURE_TYPES`] names: over a log
    /// mixing them with every other kind of event, it answers exactly what it answers over that
    /// log's events of those types alone - so a rebuild that keeps only those types while it folds
    /// derives the drop set and the edge boundary `rigger reset --runs` derives from the whole log.
    #[test]
    fn the_run_closure_rule_reads_only_the_run_closure_types() {
        use super::*;
        let at = |t: &str, body: &str, secs: u64| {
            let mut e = Event::new(t, body.as_bytes().to_vec());
            e.valid_from = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
            e
        };
        let decision =
            |id: &str| format!(r#"{{"id":"{id}","summary":"s","governs":[],"supersedes":""}}"#);
        let log = vec![
            at(TYPE_DECISION_MADE, &decision("d-pre"), 1),
            at("UnitStarted", r#"{"id":"u1"}"#, 2),
            at(TYPE_RUN_STARTED, r#"{"run":"r1","spec":"s.md"}"#, 3),
            at(TYPE_DECISION_MADE, &decision("d-dead"), 4),
            at(TYPE_REVIEW_FINDING, r#"{"id":"f-dead","about":[]}"#, 5),
            at(TYPE_DECISION_MADE, &decision("shared"), 6),
            at(TYPE_LESSON_LEARNED, r#"{"id":"l1","about":[]}"#, 7),
            at("EdgeInferred", r#"{"file":"a.rs","name":"f"}"#, 8),
            at(TYPE_RUN_STARTED, r#"{"run":"r2","spec":"s.md"}"#, 9),
            at("UnitIntegrated", r#"{"id":"u1"}"#, 10),
            at(TYPE_DECISION_MADE, &decision("d-live"), 11),
            at(TYPE_DECISION_MADE, &decision("shared"), 12),
        ];
        let kept: Vec<Event> = log
            .iter()
            .filter(|e| RUN_CLOSURE_TYPES.contains(&e.type_.as_str()))
            .cloned()
            .collect();
        let rule = |events: &[Event]| {
            (
                superseded_graph_nodes(events),
                superseded_edge_boundary(events),
            )
        };
        assert_eq!(
            (rule(&log), rule(&kept), kept.len()),
            (
                (
                    vec![
                        "d-dead".to_string(),
                        "d-pre".to_string(),
                        "f-dead".to_string()
                    ],
                    Some(9_000_000_000)
                ),
                (
                    vec![
                        "d-dead".to_string(),
                        "d-pre".to_string(),
                        "f-dead".to_string()
                    ],
                    Some(9_000_000_000)
                ),
                8
            ),
            "the closed runs' and pre-boundary nodes drop, the reused id and the lesson stay, and \
             the kept types alone answer the same"
        );
    }

    use super::*;
    use crate::test_support::{ev, stamped};

    fn run_started(run: &str, criteria: &[&str]) -> Event {
        RunStarted {
            run: run.to_string(),
            criteria: criteria.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
        .to_event()
        .unwrap()
    }

    /// The terminal-for-adoption rule (spec 112, *Relaunch*): a latest run whose plan-critique
    /// gate stopped on a spec defect - a unit escalated with a reason, still escalated in the
    /// fold of the run's slice - is never adopted by a command naming a spec, which begins a new
    /// run; a command naming none (the conductor's own adopt-or-mint, a step with no spec)
    /// adopts it as before, and a command naming a spec adopts the latest run once an operator
    /// has resumed the stopped unit, when its escalation carries no reason, or when a later run
    /// follows the stopped one. The mint decision reads the run stream whole or its
    /// [`MINT_DECISION_TYPES`] alone and answers the same.
    #[test]
    fn a_run_stopped_on_a_spec_defect_is_never_adopted_by_a_command_naming_a_spec() {
        let stop = ev(
            crate::ledger::TYPE_UNIT_ESCALATED,
            r#"{"id":"plan-critique","reason":"amend the spec"}"#,
        );
        let plain = ev(crate::ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#);
        let resumed = ev(
            crate::ledger::TYPE_UNIT_RESUMED,
            r#"{"unit":"plan-critique","attempts_granted":1}"#,
        );
        let started = ev("UnitStarted", r#"{"id":"plan-critique"}"#);
        let adopted = |events: &[Event], by_spec: bool| {
            let criteria = vec!["a".to_string()];
            let typed: Vec<Event> = events
                .iter()
                .filter(|e| MINT_DECISION_TYPES.contains(&e.type_.as_str()))
                .cloned()
                .collect();
            let whole = adopted_run(events, &criteria, false, by_spec).map(|run| run.run);
            assert_eq!(
                whole,
                adopted_run(&typed, &criteria, false, by_spec).map(|run| run.run),
                "the whole stream and its mint-decision types answer the same"
            );
            whole
        };
        let r1 = || run_started("r1", &["a"]);
        assert_eq!(
            [
                adopted(&[r1(), started, stop.clone()], true),
                adopted(&[r1(), stop.clone()], false),
                adopted(&[r1(), plain], true),
                adopted(&[r1(), stop.clone(), resumed], true),
                adopted(&[r1(), stop, run_started("r2", &["a"])], true),
            ],
            [
                None,
                Some("r1".to_string()),
                Some("r1".to_string()),
                Some("r1".to_string()),
                Some("r2".to_string()),
            ]
        );
    }

    fn decision(id: &str) -> Event {
        ev(TYPE_DECISION_MADE, &format!(r#"{{"id":"{id}"}}"#))
    }
    fn finding(id: &str) -> Event {
        ev(TYPE_REVIEW_FINDING, &format!(r#"{{"id":"{id}"}}"#))
    }
    fn lesson(id: &str) -> Event {
        ev(TYPE_LESSON_LEARNED, &format!(r#"{{"id":"{id}"}}"#))
    }

    /// THE MINT DECISION (spec 112): a command adopts the latest run when that run's criteria
    /// equal the spec's and `--fresh` was not passed; it begins a new run on `--fresh`, on a
    /// stream holding no run, and when the latest run's criteria differ - an earlier run with
    /// equal criteria is never adopted past a later one.
    #[test]
    fn a_command_adopts_the_latest_run_only_for_equal_criteria_without_fresh() {
        let log = vec![
            run_started("r1", &["a", "b"]),
            decision("d1"),
            run_started("r2", &["a"]),
            ev("UnitStarted", r#"{"id":"u"}"#),
        ];
        let adopted = |events: &[Event], criteria: &[&str], fresh: bool| {
            let criteria: Vec<String> = criteria.iter().map(|c| c.to_string()).collect();
            adopted_run(events, &criteria, fresh, !criteria.is_empty()).map(|run| run.run)
        };
        assert_eq!(
            [
                adopted(&log, &["a"], false),
                adopted(&log, &["a"], true),
                adopted(&log, &["a", "b"], false),
                adopted(&log, &["b"], false),
                adopted(&log[..2], &["a", "b"], false),
                adopted(&[], &[], false),
                adopted(&[run_started("r0", &[])], &[], false),
            ],
            [
                Some("r2".to_string()),
                None,
                None,
                None,
                Some("r1".to_string()),
                None,
                Some("r0".to_string()),
            ],
            "equal criteria adopt the latest run; --fresh, other criteria, an earlier run's \
             criteria and an empty stream begin a new one; a spec-less run adopts a spec-less one"
        );
    }

    #[test]
    fn run_attribution_maps_decisions_to_their_window_and_never_attributes_lessons_away() {
        // Spec 21, unit 1 done-when: a decision/finding is attributed to the run whose
        // [RunStarted, next RunStarted) window contains its producing event, and a
        // LessonLearned is NEVER attributed away - it is exempt, even before the first
        // boundary. One store, two runs, plus pre-boundary residue.
        let events = vec![
            // Pre-boundary: recorded before any RunStarted - belongs to no run.
            decision("pre-d"),                      // 0
            finding("pre-f"),                       // 1
            lesson("pre-lesson"), // 2  a lesson before any boundary - still exempt
            run_started("r1", &["crit"]), // 3
            decision("d1"),       // 4
            finding("f1"),        // 5
            lesson("lesson-1"),   // 6  a lesson inside r1's window - exempt, not Run(r1)
            ev("UnitStarted", r#"{"id":"noise"}"#), // 7  not a provenance event
            run_started("r2", &["crit"]), // 8
            decision("d2"),       // 9
            lesson("lesson-2"),   // 10
        ];

        let attr = run_attribution(&events);

        // Pre-boundary decision/finding => NoRun (dead-run noise, belongs to no run).
        assert_eq!(attr.get(&0), Some(&RunOf::NoRun));
        assert_eq!(attr.get(&1), Some(&RunOf::NoRun));
        // A lesson is exempt regardless of position - even a pre-boundary one is Lesson.
        assert_eq!(attr.get(&2), Some(&RunOf::Lesson));
        // r1's decision and finding are attributed to r1's window.
        assert_eq!(attr.get(&4), Some(&RunOf::Run("r1".into())));
        assert_eq!(attr.get(&5), Some(&RunOf::Run("r1".into())));
        // A lesson INSIDE a run's window is still exempt - Lesson, never Run("r1").
        assert_eq!(attr.get(&6), Some(&RunOf::Lesson));
        // r2's decision is attributed to r2's window.
        assert_eq!(attr.get(&9), Some(&RunOf::Run("r2".into())));
        assert_eq!(attr.get(&10), Some(&RunOf::Lesson));
        // Boundaries and non-provenance events carry no attribution entry.
        assert!(!attr.contains_key(&3), "a RunStarted is not attributed");
        assert!(
            !attr.contains_key(&7),
            "a lifecycle event is not attributed"
        );
        assert!(!attr.contains_key(&8), "a RunStarted is not attributed");
        // Exactly the provenance events (3 decisions + 2 findings + 3 lessons), and only
        // those - the two boundaries and the lifecycle event carry no entry.
        assert_eq!(
            attr.len(),
            8,
            "every decision/finding/lesson event, and only those"
        );

        // The not-active => historical rule the prune reuses: with r2 the active run, r2's
        // decision is live and r1's is historical; a lesson is never "live" (kept
        // by its own exempt rule) and a pre-boundary node never matches the active run.
        let kept = live::kept(&events, |_, _| false);
        assert_eq!(current_run_id(&events).as_deref(), Some("r2"));
        assert!(
            attr[&9].is_live(9, kept.as_ref()),
            "active-run decision is live"
        );
        assert!(
            !attr[&4].is_live(4, kept.as_ref()),
            "superseded-run decision is historical"
        );
        assert!(
            !attr[&10].is_live(10, kept.as_ref()),
            "a lesson is exempt, not live"
        );
        assert!(
            !attr[&0].is_live(0, kept.as_ref()),
            "a pre-boundary node is historical"
        );
    }

    #[test]
    fn current_run_is_the_whole_slice_when_no_run_has_started() {
        // A legacy store (pre-run-id events, no RunStarted) folds whole-stream, exactly
        // as before run scoping - so every existing direct fold is untouched.
        let events = vec![
            ev("UnitStarted", r#"{"id":"a"}"#),
            ev("UnitStarted", r#"{"id":"b"}"#),
        ];
        assert_eq!(current_run(&events).len(), 2);
        assert!(current_run_id(&events).is_none());
    }

    #[test]
    fn current_run_is_the_suffix_from_the_last_run_started() {
        // Two prior units, then a run begins, then one live unit. The current run is the
        // RunStarted and everything after it - never the prior units.
        let events = vec![
            ev("UnitStarted", r#"{"id":"zombie-1"}"#),
            ev("UnitStarted", r#"{"id":"zombie-2"}"#),
            run_started("r1", &["crit"]),
            ev("UnitStarted", r#"{"id":"live"}"#),
        ];
        let slice = current_run(&events);
        assert_eq!(
            slice.len(),
            2,
            "RunStarted + the one live unit, never the zombies"
        );
        assert_eq!(slice[0].type_, TYPE_RUN_STARTED);
        assert_eq!(current_run_id(&events).as_deref(), Some("r1"));
        // None of the prior zombie units are in the current run's slice.
        assert!(
            !slice
                .iter()
                .any(|e| String::from_utf8_lossy(&e.data).contains("zombie")),
            "prior-run residue is excluded from the current run"
        );
    }

    /// The spec path the current run was launched with (spec 112, criterion 5: the plan-critique
    /// stop names it): the LATEST run's `RunStarted.spec` exactly as recorded - never an earlier
    /// run's, never stemmed - and empty when no run has started or the run carries no spec.
    #[test]
    fn current_run_spec_path_is_the_latest_runs_spec_as_recorded() {
        let launched = |run: &str, spec: &str| {
            RunStarted {
                run: run.to_string(),
                spec: spec.to_string(),
                ..Default::default()
            }
            .to_event()
            .unwrap()
        };
        let two_runs = vec![
            launched("r1", "specs/1-old.md"),
            ev("UnitStarted", r#"{"id":"u"}"#),
            launched("r2", "./specs/2-new.md"),
        ];
        let no_spec = vec![launched("r1", "specs/1-old.md"), run_started("r2", &[])];
        assert_eq!(
            (
                current_run_spec_path(&two_runs),
                current_run_spec_path(&no_spec),
                current_run_spec_path(&[ev("UnitStarted", r#"{"id":"u"}"#)]),
            ),
            ("./specs/2-new.md".to_string(), String::new(), String::new()),
            "the latest run's spec as recorded; empty for a run with no spec or no run at all"
        );
    }

    #[test]
    fn current_run_is_the_suffix_from_the_latest_of_several_runs() {
        let events = vec![
            run_started("r1", &["a"]),
            ev("UnitStarted", r#"{"id":"r1-unit"}"#),
            run_started("r2", &["b"]),
            ev("UnitStarted", r#"{"id":"r2-unit"}"#),
        ];
        let slice = current_run(&events);
        assert_eq!(slice.len(), 2);
        assert_eq!(current_run_id(&events).as_deref(), Some("r2"));
        assert!(String::from_utf8_lossy(&slice[1].data).contains("r2-unit"));
    }

    /// THE CURRENT RUN IS THE NEWEST RUN'S OWN RECORDS (spec 215): another live run's records that
    /// stand among them are not its, by the run each names, nor is the project's own, which names a
    /// clone and no run; and with no run started, what names one is of a run whose start is not
    /// there to read.
    #[test]
    fn current_run_leaves_out_the_records_of_other_runs_that_stand_among_its_own() {
        let of = |run: &str, event: Event| stamped(event, [run, "/work", "host", "me"]);
        let (a, b) = (|| of("a", ev("Any", "{}")), || of("b", ev("Any", "{}")));
        let start = |run: &str| of(run, run_started(run, &[]));
        let projects = || ev("Any", "{}").with_meta(stamp::META_CLONE, "/work");
        let unsaid = || ev("Any", "{}");
        // (the case, the log, the places of the current run's records in it)
        let rows: [(&str, Vec<Event>, &[usize]); 5] = [
            (
                "another live run's records after its start",
                vec![start("a"), a(), start("b"), b(), a(), b()],
                &[2, 3, 5],
            ),
            (
                "another live run's records after its last",
                vec![start("b"), start("a"), a(), b()],
                &[1, 2],
            ),
            (
                "the project's own record, and one that says nothing of whose it is",
                vec![start("a"), projects(), unsaid(), a()],
                &[0, 2, 3],
            ),
            (
                "no run started, one named",
                vec![unsaid(), a(), unsaid()],
                &[0, 2],
            ),
            ("no run started, one named alone", vec![a()], &[]),
        ];
        for (case, log, places) in rows {
            let own: Vec<Event> = places.iter().map(|at| log[*at].clone()).collect();
            assert_eq!(current_run(&log).to_vec(), own, "{case}");
        }
    }

    /// A log with no `RunStarted` has no closed run, so nothing in it is dead: the run-closure
    /// rule drops no decision or finding and reclaims no edge. Once a run starts, what was
    /// recorded before it is pre-boundary and drops, and the lesson never does.
    #[test]
    fn a_log_without_a_run_boundary_has_nothing_dead() {
        let before_any_run = vec![decision("d1"), finding("f1"), lesson("l1")];
        let mut started = before_any_run.clone();
        started.push(run_started("r1", &["crit"]));
        assert_eq!(
            (
                superseded_graph_nodes(&before_any_run),
                superseded_edge_boundary(&before_any_run),
                superseded_graph_nodes(&started),
            ),
            (
                Vec::<String>::new(),
                None,
                vec!["d1".to_string(), "f1".to_string()]
            ),
            "no run, nothing dead; a run started, the pre-boundary decision and finding drop"
        );
    }

    /// The no-run rule lives in the one run attribution its consumers share, the run-closure prune
    /// ([`superseded_graph_nodes`]) and the kept holder of a node id ([`kept_holder`]): with no
    /// active run a pre-boundary decision or finding is live - there is no closed run for it to
    /// belong to - and once a run is active it is historical; a run's own node is live only while
    /// that run is the active one, and a lesson is never live, whatever runs.
    #[test]
    fn a_pre_boundary_node_is_live_exactly_while_no_run_is_active() {
        let run = RunOf::Run("r1".to_string());
        let active = |run: &str| live::kept(&[lesson("l"), run_started(run, &[])], |_, _| false);
        let (r1, r2) = (active("r1"), active("r2"));
        assert_eq!(
            [
                RunOf::NoRun.is_live(0, None),
                RunOf::NoRun.is_live(0, r1.as_ref()),
                RunOf::NoRun.is_live(1, r1.as_ref()),
                run.is_live(0, r1.as_ref()),
                run.is_live(1, r2.as_ref()),
                RunOf::Lesson.is_live(0, None),
                RunOf::Lesson.is_live(1, r1.as_ref()),
            ],
            [true, false, true, true, false, false, false],
            "live before any run, historical once one is active"
        );
    }

    /// EACH CLONE'S NEWEST RUN KEEPS ITS RECORDS (spec 215): given two clones' runs interleaved on one
    /// log, one of them followed by its clone's next, when the graph's prune is derived, then it drops
    /// the records of the run that was followed and what was recorded before every kept run, wherever
    /// they stand; it keeps each kept run's, whichever start stands before them, and the project's own
    /// made since the first of them started; the edge boundary is that first start; an id is held by
    /// the records it keeps alone; and the types the rule reads answer the same without the rest.
    #[test]
    fn each_clones_newest_run_keeps_its_records_whichever_start_stands_before_them() {
        use crate::test_support::of_run;
        let start = |run: &str, clone: &str| of_run(run_started(run, &[]), run, clone);
        let mut log = vec![
            decision("d-pre"),
            start("a-1", "/a"),
            start("b-1", "/b"),
            of_run(decision("d-a1"), "a-1", "/a"),
            of_run(decision("shared"), "a-1", "/a"),
            of_run(lesson("l-a1"), "a-1", "/a"),
            of_run(decision("d-b1"), "b-1", "/b"),
            of_run(decision("d-ours"), "", "/a"),
            ev("UnitStarted", r#"{"id":"u1"}"#),
            start("a-2", "/a"),
            of_run(finding("f-b1"), "b-1", "/b"),
            of_run(finding("f-a1"), "a-1", "/a"),
            of_run(decision("d-a2"), "a-2", "/a"),
            of_run(decision("shared"), "b-1", "/b"),
        ];
        for (event, secs) in log.iter_mut().zip(1..) {
            event.valid_from = std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs);
        }
        let read: Vec<Event> = log
            .iter()
            .filter(|e| RUN_CLOSURE_TYPES.contains(&e.type_.as_str()))
            .cloned()
            .collect();
        for (events, which) in [(&log, "the whole log"), (&read, "the types the rule reads")] {
            assert_eq!(
                (
                    superseded_graph_nodes(events),
                    superseded_edge_boundary(events)
                ),
                (
                    ["d-a1", "d-pre", "f-a1"].map(String::from).to_vec(),
                    Some(3_000_000_000)
                ),
                "{which}"
            );
        }
        let held = [
            ("d-pre", None),
            ("d-a1", None),
            ("f-a1", None),
            ("shared", Some(13)),
            ("l-a1", Some(5)),
            ("d-b1", Some(6)),
            ("d-ours", Some(7)),
            ("f-b1", Some(10)),
            ("d-a2", Some(12)),
        ];
        for (id, at) in held {
            assert_eq!(kept_holder(&log, id), at.map(|at: usize| &log[at]), "{id}");
        }
    }

    /// `body` is written as exactly `json`, every field by its decided name and in the decided
    /// order, reads back from it unchanged, and a body naming no field reads as the empty one.
    fn assert_wire<T>(body: T, json: &str)
    where
        T: Serialize + serde::de::DeserializeOwned + PartialEq + Default + std::fmt::Debug,
    {
        assert_eq!(serde_json::to_string(&body).unwrap(), json);
        assert_eq!(serde_json::from_str::<T>(json).unwrap(), body);
        assert_eq!(serde_json::from_str::<T>("{}").unwrap(), T::default());
    }

    /// THE EVENTS decides each hold event's fields, and a sparse body degrades to the empty one.
    #[test]
    fn each_hold_event_keeps_the_body_the_spec_decides() {
        assert_wire(
            RunHeld {
                cause: "api-unstable".to_string(),
                detail: "overloaded".to_string(),
                action: "wait for the canary".to_string(),
                needs_person: true,
                by: "host".to_string(),
                model: "m1".to_string(),
            },
            r#"{"cause":"api-unstable","detail":"overloaded","action":"wait for the canary","needs_person":true,"by":"host","model":"m1"}"#,
        );
        assert_wire(
            RunReleased {
                by: "probe".to_string(),
                held_for_s: 90,
            },
            r#"{"by":"probe","held_for_s":90}"#,
        );
    }

    /// THE SAME FAULT (spec 105): a conductor fault's detail keeps the fault's lines, each with
    /// its whitespace collapsed and blank lines dropped, and two holds name the same fault exactly
    /// when their causes and their details' first lines are the same bytes; a later line, the
    /// action, the need for a person, the writer and the model never enter the comparison.
    #[test]
    fn two_holds_name_the_same_fault_by_their_cause_and_first_line_alone() {
        use super::*;
        assert_eq!(
            fault_detail("  worktree:\tgit  failed \r\n\n   \n fatal:  locked\n"),
            "worktree: git failed\nfatal: locked",
            "each line collapsed and trimmed, blank lines dropped"
        );
        let fault = |cause: &str, detail: &str| RunHeld {
            cause: cause.to_string(),
            detail: detail.to_string(),
            action: "fix it".to_string(),
            by: HOLD_BY_CONDUCTOR.to_string(),
            ..RunHeld::default()
        };
        let first = fault(
            "conductor-fault",
            "the API refused spawn u/w#0 of unit u\na prompt of 9",
        );
        let cases = [
            (
                "a later line differs",
                fault(
                    "conductor-fault",
                    "the API refused spawn u/w#0 of unit u\na prompt of 12",
                ),
                true,
            ),
            (
                "one line alone",
                fault("conductor-fault", "the API refused spawn u/w#0 of unit u"),
                true,
            ),
            (
                "the action, the person, the writer and the model differ",
                RunHeld {
                    action: "a person decides".to_string(),
                    needs_person: true,
                    by: HOLD_BY_OPERATOR.to_string(),
                    model: "opus".to_string(),
                    ..first.clone()
                },
                true,
            ),
            (
                "the first line differs",
                fault(
                    "conductor-fault",
                    "the API refused spawn u/w#1 of unit u\na prompt of 9",
                ),
                false,
            ),
            (
                "the first line differs in case",
                fault("conductor-fault", "The API refused spawn u/w#0 of unit u"),
                false,
            ),
            (
                "the cause differs",
                fault("operator", "the API refused spawn u/w#0 of unit u"),
                false,
            ),
            ("an empty detail", fault("conductor-fault", ""), false),
        ];
        for (name, other, same) in cases {
            assert_eq!(
                (first.same_fault(&other), other.same_fault(&first)),
                (same, same),
                "{name}"
            );
        }
        assert_eq!(first.first_line(), "the API refused spawn u/w#0 of unit u");
        assert_eq!(fault("operator", "").first_line(), "");
    }
}
