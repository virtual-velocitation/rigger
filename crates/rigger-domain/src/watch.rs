//! The driver-independent watchdog (spec 69, criterion 2): `rigger watch` folds the
//! FIVE SIGNALS `rigger-watch-a-run` names for a manual look - escalated blockers,
//! heartbeat staleness vs live agent processes, dash liveness, reject-recurrence
//! trend, and frontier progress - into one line per anomaly, naming signal, subject,
//! and response, PLUS five checks the automated command runs beyond the skill's
//! five-point human skim: a gate stopped on a spec defect, a hold no probe ends, store
//! integrity, a red CI check on the run branch's tip, and an open obligation older than the
//! declared age bound (spec 138).
//! "Covers every signal the watch skill names" (spec 69, Done-when) is a superset
//! relation, not equality - each is the automation's own addition, not a look-signal a
//! human is asked to check by hand. Beside them it raises each question open about the run's
//! spec (spec 201), which is no fault of the run.
//!
//! Everything here is PURE over already-gathered inputs ([`detect`] takes a
//! [`WatchInputs`] built from data the caller already read) so it is unit-testable
//! without a store, a clock, or a process table, and so it can never reach for the
//! driver - exactly the process that may be dead (spec 69: "it must work with the
//! driver dead"). The composition root (`src/cli/observe.rs::cmd_watch`, through
//! `watch_poll`) does the I/O: one read of the run stream, whose current run's slice feeds
//! every store input but the open obligations and questions (store integrity included) and whose
//! whole read those two fold over, the age bound the workflow's `defaults:` declares, the step
//! lock and, inside its one take, the driver's record left in it and the size of the relaunched
//! driver's output file, liveness-marker ages, the dash probe and the run tip's CI - then hands the
//! resolved facts in here.
//!
//! The five signal NAMES below are pinned verbatim against `rigger-watch-a-run`
//! (spec 69, criterion 1's own headline test, `watch_a_run_names_all_five_signals_
//! each_mapped_to_its_response` in `crates/rigger-domain/src/docs.rs`) - the exact strings that skill's
//! rendered body contains, so the command and the skill can never silently drift
//! apart on what a signal is called.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use crate::eventstore::{Event, Position, Revision, NO_STREAM};
use crate::hash::fnv1a_64;
use crate::spawn::SpawnEvent;
use crate::{blocker, hold_probe, ledger, obligations, prompt_surface, questions, spawn};

/// The doc location a STORE INTEGRITY anomaly names for the documented repair
/// procedure (spec 71: "repair stays a documented operator procedure, not a
/// command"). There is no response SKILL for this signal - it is not one of the
/// five `rigger-watch-a-run` enumerates - so the anomaly line names this reference
/// instead. THE canonical location for this constant: `rigger validate`'s own
/// order-signature advisory (spec 71, `main.rs::order_signature_advisories`) reads
/// it from here too, rather than declaring its own copy, so the two surfaces that
/// both name this doc section can never drift apart in wording.
pub const ORDER_SIGNATURE_REPAIR_DOC_REF: &str =
    "docs/architecture.md, section 5.1.3: The store defends its own order";

/// A stream whose position order and revision order DISAGREE (spec 71): the signature a
/// write leaves when it lands at a revision the stream's own cursor would never reissue on
/// its own - typically a build predating the `MAX(revision)` append cursor landing in a
/// revision hole the derived-index compaction opened by deleting rows. On a stream that has
/// only ever been appended to by a correct writer, position order and revision order always
/// agree; this struct names the rows where they do not.
///
/// THE single shared shape for this concern (spec 69 criterion 2 / spec 71 criterion 3): both
/// `rigger validate`'s order-signature advisory and this module's own store-integrity signal
/// (6th, beyond `rigger-watch-a-run`'s five) detect the SAME corruption over the SAME
/// algorithm, so it lives here once rather than as two parallel reimplementations that would
/// have to be kept in sync by hand on any future fix.
#[derive(Debug)]
pub struct OrderSignature {
    pub stream: String,
    /// Out-of-order rows found in this stream: a row whose revision does not exceed the
    /// highest revision already seen (in position order) for the same stream.
    pub rows: usize,
    /// The inclusive global-position range spanning the first and last out-of-order row.
    pub first_position: Position,
    pub last_position: Position,
}

/// Find every [`OrderSignature`] in `events`, which callers hand in already in POSITION
/// order (exactly what `EventStore::read_all` returns). Pure over already-read events, so it
/// is unit-tested without touching a store.
///
/// Walks the events once, tracking each stream's running maximum revision. A row whose
/// revision does not exceed that maximum is OUT OF ORDER and is counted against its stream;
/// a row that only extends the maximum raises it but is never itself flagged. One signature
/// per affected stream is returned, in first-affected-row order; a clean log returns an
/// empty vec.
pub fn order_signatures(events: &[Event]) -> Vec<OrderSignature> {
    struct Acc {
        max_revision: Revision,
        rows: usize,
        first_position: Position,
        last_position: Position,
    }
    let mut by_stream: Vec<(String, Acc)> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for e in events {
        let idx = *index.entry(e.stream.clone()).or_insert_with(|| {
            by_stream.push((
                e.stream.clone(),
                Acc {
                    max_revision: NO_STREAM,
                    rows: 0,
                    first_position: 0,
                    last_position: 0,
                },
            ));
            by_stream.len() - 1
        });
        let (_, acc) = &mut by_stream[idx];
        if e.revision <= acc.max_revision {
            if acc.rows == 0 {
                acc.first_position = e.position;
            }
            acc.last_position = e.position;
            acc.rows += 1;
        } else {
            acc.max_revision = e.revision;
        }
    }
    by_stream
        .into_iter()
        .filter(|(_, acc)| acc.rows > 0)
        .map(|(stream, acc)| OrderSignature {
            stream,
            rows: acc.rows,
            first_position: acc.first_position,
            last_position: acc.last_position,
        })
        .collect()
}

/// The frontier-stall threshold (spec 69 Design: "a spawn id with >= 3 unconsumed
/// results").
pub const FRONTIER_STALL_THRESHOLD: u32 = 3;

/// The dead-driver conjunction's STORE-QUIET bound (spec 69 Design: "store quiet a
/// full hour").
pub const DEAD_DRIVER_QUIET_BOUND: Duration = Duration::from_secs(3600);

/// What `rigger watch` says, while the run is not done and no hold that no probe ends is open, of
/// a free step lock with anything left in it: `watch` relaunches nothing, so it names the
/// invocation that decides whether to relaunch the run.
pub const DRIVER_RECORD_LEFT: &str = "no driver holds the step lock, and a record is left in it; \
     `rigger status` from the main checkout decides whether to relaunch the run";

/// What `rigger status` and `rigger watch` say of a relaunched driver that ended before its run
/// did: the file at `output` holds what it said.
pub fn stopped_relaunch(output: &Path) -> String {
    format!(
        "relaunched driver: ended before its run did; what it said is in {}",
        output.display()
    )
}

/// The dead-driver conjunction's HEARTBEAT-STALE bound (spec 69 Design: "every
/// heartbeat stale >30 min").
pub const DEAD_DRIVER_HEARTBEAT_BOUND: Duration = Duration::from_secs(30 * 60);

/// The default poll interval `rigger watch`'s streaming mode uses absent
/// `--interval <s>` (spec 69 Design: "default 180s").
pub const DEFAULT_INTERVAL_SECS: u64 = 180;

/// The closed set of anomaly signals the watchdog reports. The five [`SKILL_SIGNAL_NAMES`]
/// signals are named BY THE SAME STRING `rigger-watch-a-run` uses (see [`Signal::name`]);
/// [`Signal::SpecDefect`], the two holds, [`Signal::StoreIntegrity`], [`Signal::CiRed`] and
/// [`Signal::ObligationOverdue`] are the automation's own additions beyond the skill's
/// five-signal human skim (module doc), and [`Signal::QuestionOpen`] is no fault at all.
/// Declared in the spec's own listed order, a stopped gate directly after the escalated
/// blockers as the attention wire ranks it, so a derived [`Ord`] sorts anomalies in that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Signal {
    Escalated,
    /// A plan-critique gate stopped the run on a spec defect (spec 112, criterion 5): an
    /// escalated unit whose escalation carries the stop's reason, reported here in place of
    /// [`Signal::Escalated`].
    SpecDefect,
    DeadDriver,
    /// An open hold no probe ends ([`hold_probe::is_probed`]) whose latest `RunHeld` needs no
    /// person: the conductor's on a fault of its own, that of a run left waiting for answers or a
    /// `model_not_found` hold, held for the orchestrator to resolve.
    OrchestratorHold,
    /// An open hold no probe ends whose latest `RunHeld` needs a person: the operator's, or a hold
    /// for the orchestrator whose fault recurred after a release or that landed on a person's hold.
    PersonHold,
    DashNotServing,
    RejectRecurrence,
    FrontierStall,
    StoreIntegrity,
    CiRed,
    /// An open obligation older than the age bound `defaults.obligation_age_bound` declares
    /// (spec 138, [`obligations::overdue`]), one anomaly per obligation.
    ObligationOverdue,
    /// A question open about the run's spec (spec 201), one anomaly per question, however old.
    QuestionOpen,
}

/// The five signal names, in Design order, verbatim against `rigger-watch-a-run`'s
/// rendered body - the single canonical list both this command and that skill's own
/// pin test check against (module doc: pinned so command and skill cannot drift).
pub const SKILL_SIGNAL_NAMES: [&str; 5] = [
    "escalated blockers",
    "heartbeat staleness",
    "dash liveness",
    "reject-recurrence trend",
    "frontier progress",
];

impl Signal {
    /// The canonical name printed on the anomaly line. The skill's five are the EXACT
    /// strings `rigger-watch-a-run` names (see [`SKILL_SIGNAL_NAMES`]); the response
    /// text is what "signal, subject, and response" (spec 69 Design) means.
    pub fn name(&self) -> &'static str {
        match self {
            Signal::Escalated => SKILL_SIGNAL_NAMES[0],
            Signal::SpecDefect => "spec defect",
            Signal::DeadDriver => SKILL_SIGNAL_NAMES[1],
            Signal::OrchestratorHold => "hold for the orchestrator",
            Signal::PersonHold => "hold for a person",
            Signal::DashNotServing => SKILL_SIGNAL_NAMES[2],
            Signal::RejectRecurrence => SKILL_SIGNAL_NAMES[3],
            Signal::FrontierStall => SKILL_SIGNAL_NAMES[4],
            Signal::StoreIntegrity => "store integrity",
            Signal::CiRed => "ci checks",
            Signal::ObligationOverdue => prompt_surface::OBLIGATION_OVERDUE_SIGNAL,
            Signal::QuestionOpen => prompt_surface::QUESTION_OPEN_SIGNAL,
        }
    }

    /// The response named for this signal (spec 69 Design: "each signal maps BY NAME
    /// to its response skill ... stall: stop the driver and diagnose before another
    /// round spends"). Four of the five name a response SKILL; the frontier-progress
    /// stall names the spec's own directive text instead (never a fifth invented
    /// skill - `rigger-watch-a-run`'s own pin test forbids that); a gate stopped on a
    /// spec defect names its Design's directive (spec 112, criterion 5), never the
    /// escalation skill; store integrity names the documented repair reference (spec 71),
    /// since it has no skill of its own; a red CI check names its directive, read the
    /// failed logs and fix at root; an overdue obligation names its directive, do what it
    /// owes and supersede it (spec 138); an open question names its own, answer it (spec 201).
    pub fn response(&self) -> &'static str {
        match self {
            Signal::Escalated => "rigger-handle-an-escalation",
            Signal::SpecDefect => "amend the spec and relaunch",
            Signal::DeadDriver => "rigger-resume-a-run",
            Signal::OrchestratorHold => "rigger-resume-a-run",
            Signal::PersonHold => "a person decides, then runs rigger release",
            Signal::DashNotServing => "rigger-restore-the-dash",
            Signal::RejectRecurrence => "rigger-diagnose-churn",
            Signal::FrontierStall => {
                "hold the run with rigger hold --reason <text>, then stop the driver and diagnose \
                 before another round spends"
            }
            Signal::StoreIntegrity => ORDER_SIGNATURE_REPAIR_DOC_REF,
            Signal::CiRed => {
                "read the failed logs with gh run view --log-failed and fix at root before the \
                 next landing"
            }
            Signal::ObligationOverdue => prompt_surface::OBLIGATION_OVERDUE_RESPONSE,
            Signal::QuestionOpen => prompt_surface::QUESTION_OPEN_RESPONSE,
        }
    }
}

/// One printed anomaly line's content: the [`Signal`], the SUBJECT it is about (a
/// unit id, a spawn id, a stream name, an obligation id, a question id, or a fixed label for a
/// run-level condition),
/// a numeric MAGNITUDE driving dedup, where a changed magnitude prints again (a streak or result
/// count, or a hash of the words a dash says; `0` for a signal with no natural magnitude, and one signal's lines may carry different
/// magnitudes, as the dead driver's do, so a switch between two lines of different magnitudes
/// prints), and human DETAIL folded into the line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anomaly {
    pub signal: Signal,
    pub subject: String,
    pub magnitude: u32,
    pub detail: String,
}

impl Anomaly {
    /// The dedup identity: signal + subject, WITHOUT the magnitude - [`Dedup::step`]
    /// compares magnitude separately so a change re-alerts under the SAME key
    /// rather than being read as a brand-new anomaly.
    fn key(&self) -> (Signal, String) {
        (self.signal, self.subject.clone())
    }

    /// The one line `rigger watch` prints: `<signal>: <subject> - <detail> (respond:
    /// <response>)` - names signal, subject, and response exactly as spec 69 Design
    /// requires. Hyphens only (a gate rejects em dashes).
    pub fn line(&self) -> String {
        format!(
            "{}: {} - {} (respond: {})",
            self.signal.name(),
            self.subject,
            self.detail,
            self.signal.response()
        )
    }
}

/// The dash liveness probe's outcome (spec 69 Design signal 3), resolved by the
/// caller's I/O (a marker-or-URL read plus a real serve probe) and handed in already
/// classified - `detect` never touches a socket or a file.
///
/// TWO breadcrumbs can independently record a dash: a per-project MARKER (port + pid) and
/// the URL breadcrumb. `rigger run` (`spawn_run_dashboard`) writes both and removes the marker
/// when it reaps its dash, leaving the URL - so the caller's probe falls back to the URL's own
/// port when no marker exists, and [`NotServing`](DashProbe::NotServing) carries `pid: None`
/// in that case rather than inventing one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DashProbe {
    /// Neither a marker nor a URL was ever recorded for this project - a headless run
    /// by choice (e.g. `dash: off` / `RIGGER_NO_DASH`), not an anomaly.
    NotRecorded,
    /// Something answers the recorded port with the dash's own signature, and not that something is
    /// wrong.
    Serving,
    /// The dash on the recorded port serves and says that something is wrong with it (`words`, on one
    /// line). `pid` follows [`NotServing`](DashProbe::NotServing)'s rule.
    Unhealthy {
        pid: Option<u32>,
        port: u16,
        words: String,
    },
    /// Nothing verifiably serves the recorded port - the "hung holder" or
    /// dead-process case `rigger-restore-the-dash` diagnoses. `pid` names the
    /// culprit ONLY when a marker actually recorded one FOR THIS PORT; `None` when
    /// the probe fell back to the URL breadcrumb alone (no marker is recorded,
    /// e.g. after `rigger run` reaped its dash) or when the on-disk marker's port differs
    /// from the recorded URL's (`dash::dash_status`'s canonical mismatch handling: a
    /// mismatched marker's pid belongs to some other dash and is never named as this
    /// url's) - there is genuinely no pid to name in either case, never a guess.
    NotServing { pid: Option<u32>, port: u16 },
    /// Something holds the recorded port but did not answer within the probe window
    /// (`window_ms`, the caller's one probe-window constant) - a dash that is alive but
    /// busy (or hung), never proof it is gone. `pid` follows [`NotServing`](DashProbe::NotServing)'s
    /// rule: named only when a marker recorded one for this port.
    Unresponsive {
        pid: Option<u32>,
        port: u16,
        window_ms: u64,
    },
    /// The probe of the recorded port failed on the prober's side (`error`, its text), so
    /// nothing is known about the dash - never proof it is busy or gone. `pid` follows
    /// [`NotServing`](DashProbe::NotServing)'s rule.
    ProbeFailed {
        pid: Option<u32>,
        port: u16,
        error: String,
    },
}

/// What CI says about the run branch's tip commit - GitHub's check runs for that sha, read and
/// classified by the caller - so [`detect`] never runs `gh` or touches the network. Keyed by
/// the commit, the reading holds wherever the tip was pushed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CiProbe {
    /// The checkout has no run branch, so there is no tip to read CI for - nothing has run.
    NoRunTip,
    /// No remote has the run tip, the repository having none or the tip not pushed, so no CI has
    /// run on it: a run never pushes its branch mid-run. Not an anomaly, and not an unread CI
    /// either, so nothing is printed for it.
    Unpushed,
    /// `gh` could not read the checks (not installed, not logged in, or the call failed); the
    /// reason is printed beside the anomalies, never raised as one.
    Unknown(String),
    /// No check failed, and not every check has passed yet: one is still queued or running,
    /// was cancelled or awaits approval, or none has started on the tip.
    Pending,
    /// Every check on the tip concluded success, neutral or skipped.
    Green,
    /// The named checks concluded failure, timed out or could not start on the tip `sha`.
    Red { sha: String, checks: Vec<String> },
}

/// Everything [`detect`] needs, already gathered by the caller (store, process
/// table, and status - never the driver). Every signal but [`Signal::ObligationOverdue`] and
/// [`Signal::QuestionOpen`] reads ONE event slice: this project's CURRENT RUN (mirroring `rigger
/// status`'s own scope), so a poll costs the run's own events and never the project's history
/// (spec 101); those two read what the caller folded over the same read of the run stream, the
/// open obligations (spec 138) and the open questions about the run's spec (spec 201), since each
/// outlives the run that recorded it, and so does [`Signal::Escalated`] for the pieces handed back
/// for a question (spec 202), a question asked before the run started included. Store integrity is
/// therefore judged over the run too: a row a stale writer reissued INTO the run is
/// reported, while a disorder anywhere else in the log is `rigger validate`'s
/// whole-store order-signature detector's to report (spec 71), not a poll's.
pub struct WatchInputs<'a> {
    /// This project's current run's event slice (`conductor::STREAM`, run-scoped), in
    /// position order - the input of every signal but [`Signal::ObligationOverdue`] and
    /// [`Signal::QuestionOpen`], store integrity included.
    pub run_events: &'a [Event],
    /// The moment the caller gathered these inputs.
    pub now: SystemTime,
    /// When the run's last event was recorded, or `None` for an empty run.
    pub last_event_at: Option<SystemTime>,
    /// Whether the step lock is free: true when no `rigger run` holds it. A run holds it for
    /// its whole life, so a hung run keeps the alert silent.
    pub step_lock_free: bool,
    /// Whether the step lock holds a driver's record: with the lock free, a driver that died and
    /// left it, which `rigger status` relaunches (or `rigger release`, under a hold no probe ends).
    pub driver_record_left: bool,
    /// The file a relaunched driver's output went to, while it holds something: with the lock
    /// free and no record left, a relaunched driver that ended before its run did. The caller
    /// passes `Some` only from inside a take of the step lock that succeeded; `None` otherwise.
    pub relaunched_driver_output: Option<&'a Path>,
    /// Heartbeat-marker AGE in seconds, keyed by spawn id, for the run's CURRENTLY PARKED
    /// frontier, on wall clock: unlike `rigger status`'s, no open hold is subtracted. Empty when
    /// nothing is parked, which reads as "every heartbeat stale" vacuously.
    pub wave_liveness_ages: &'a BTreeMap<String, u64>,
    /// The dash liveness probe's already-classified outcome.
    pub dash: DashProbe,
    /// When THIS run began - its own [`crate::run::TYPE_RUN_STARTED`] event's
    /// `recorded_at` - or `None` when no run has started yet in the scope handed in.
    /// Used ONLY to scope Signal 3 (dash liveness); see
    /// [`Self::dash_breadcrumb_written_at`] for why.
    pub run_started_at: Option<SystemTime>,
    /// The last-modified moment of whichever breadcrumb file backed [`Self::dash`]'s
    /// classification (the marker when one was read, else the `dash.url` file), or
    /// `None` when neither breadcrumb exists ([`DashProbe::NotRecorded`], where
    /// Signal 3 never fires anyway) or its mtime could not be read.
    ///
    /// Round-6 fix (round-5 reject cause
    /// adv2-u69c1-r5-uphold-sdet-second-run-stale-marker): both dash breadcrumb
    /// files are project-level singletons an EARLIER, already-finished run may have
    /// left dead behind (see the module doc + [`DashProbe`] doc) - the round-5
    /// `!run.done()` gate alone only closes the DONE-run half of that; a FRESH,
    /// NOT-DONE run that never itself touched the dash still inherited an earlier
    /// run's stale breadcrumb as a false anomaly, since neither breadcrumb file
    /// carries a run identity to tell the two apart. Per
    /// adv2-u69c1-r5-root-cause-marker-lacks-run-identity, reshaping
    /// [`crate::dash::DashMarker`] to add one risks regressing spec 39's own
    /// documented cross-run-persistent-singleton idempotency contract (the marker
    /// is DELIBERATELY meant to survive across runs), so this pairs with
    /// [`Self::run_started_at`] instead: a SEPARATE per-run fact, derived from the
    /// breadcrumb file's own mtime, that answers "does THIS breadcrumb PROVABLY
    /// predate this run's own start?" without touching the marker's shape at all.
    /// The burden of proof runs toward reporting, not suppressing: `detect` only
    /// suppresses when BOTH this and [`Self::run_started_at`] are known and the
    /// breadcrumb is strictly older - either unknown still reports, exactly as
    /// before this field existed (round-3/4's own established behavior for a
    /// project with a dash breadcrumb but no run recorded yet) - AND
    /// [`Self::dash_attempted_this_run`] does not already prove otherwise.
    pub dash_breadcrumb_written_at: Option<SystemTime>,
    /// Round-8 fix (adv-u69c1r7-mint-order-bug-is-structural-not-a-coverage-gap): whether the
    /// CURRENTLY WATCHED run itself attempted a dash start THIS run - an EXPLICIT per-run fact
    /// (a run-id match against the caller's `DASH_ATTEMPT_FILE` read, `record_dash_attempt`'s
    /// write site in `src/cli/run.rs`), never inferred from wall-clock order.
    ///
    /// [`Self::dash_breadcrumb_written_at`] vs [`Self::run_started_at`] answers "did this
    /// breadcrumb predate this run" by ORDER, which the round-7 review's own (mistaken, see
    /// `DASH_ATTEMPT_FILE`'s doc) causality claim shows is easy to reason about backwards even
    /// when the order itself is right - it is still an INFERENCE about ownership, not the fact
    /// itself. This field is the fact itself: `true` only when the run this watch is scoped to
    /// (`run_events`'s own current run id) is the SAME run that most recently attempted the
    /// dash start, regardless of what any file's mtime says. When `true`, `detect`
    /// NEVER suppresses Signal 3 for a `NotServing` probe - this run vouched for the dash, so a
    /// dead dash is this run's own concern to report, full stop. When `false` (no attempt was
    /// ever recorded for this exact run - the shape every pre-round-8 test in this file and
    /// `tests/cli.rs` builds, since none of them drive the real dash-ensure call), `detect` falls
    /// back to the pre-existing `dash_breadcrumb_written_at`/`run_started_at` comparison
    /// unchanged, so no established suppression regresses.
    pub dash_attempted_this_run: bool,
    /// The run tip's CI reading, already classified by the caller.
    pub ci: CiProbe,
    /// The open obligations [`obligations::open`] folds over the run stream at [`Self::now`].
    pub obligations: &'a [obligations::Obligation],
    /// The age bound `defaults.obligation_age_bound` declares ([`obligations::bound`]), or
    /// `None` when none is declared or the workflow is unreadable: no obligation is overdue.
    pub obligation_age_bound: Option<Duration>,
    /// The open questions about the run's spec ([`questions::open_about_run`]), none for a run
    /// with no spec.
    pub questions: &'a [questions::Asked],
    /// The pieces waiting for a question that holds them, or going on with its answer
    /// ([`questions::waiting`], spec 202), folded over the same read of the run stream:
    /// [`Signal::Escalated`] names what each handed back waits on instead of a human.
    pub waiting: &'a BTreeMap<String, questions::Waiting>,
}

#[derive(Deserialize)]
struct UnitFailedCause {
    id: String,
    #[serde(default)]
    cause: String,
}

/// The unit's per-cause CONSECUTIVE failure streak (spec 69 Design: reject-recurrence
/// "counted and re-alerted PER FAILURE CAUSE - see the cause wire"): the trailing run
/// of `UnitFailed` events, in log order, that share the CURRENT (most recent) cause.
/// A cause change resets the streak to `1` - "a changed cause is progress" (spec 69
/// Design), never counted as continued churn. `cause` defaults to `"unknown"` on a
/// pre-criterion-3 event that carries none (additive, serde-defaulted; spec 69 c3's
/// own contract). Pure over the already-scoped run events.
fn reject_recurrence_streak(run_events: &[Event], unit_id: &str) -> (String, u32) {
    let mut cause = String::new();
    let mut streak = 0u32;
    for e in run_events {
        if e.type_ != ledger::TYPE_UNIT_FAILED {
            continue;
        }
        let Ok(p) = serde_json::from_slice::<UnitFailedCause>(&e.data) else {
            continue;
        };
        if p.id != unit_id {
            continue;
        }
        let this_cause = if p.cause.is_empty() {
            "unknown".to_string()
        } else {
            p.cause
        };
        if streak > 0 && this_cause == cause {
            streak += 1;
        } else {
            cause = this_cause;
            streak = 1;
        }
    }
    (cause, streak)
}

/// How many [`spawn::TYPE_SPAWN_RESULT`] events each spawn id has recorded, keyed by
/// id - NOT deduped to the latest (unlike [`spawn::result_of`]): a spawn answered
/// more than once is exactly the STALLED-FRONTIER signature (spec 69 Design: "a
/// spawn answered more than twice without the run advancing burns full agent cost
/// per round"). Malformed result bodies are skipped (never panicked on), matching
/// every other read-model in this codebase's fail-soft-on-decode convention.
fn spawn_result_counts(run_events: &[Event]) -> BTreeMap<String, u32> {
    let mut counts = BTreeMap::new();
    for e in run_events {
        if e.type_ == spawn::TYPE_SPAWN_RESULT {
            if let Ok(r) = spawn::SpawnResult::from_event(e) {
                *counts.entry(r.id).or_insert(0u32) += 1;
            }
        }
    }
    counts
}

/// Streams where POSITION order and REVISION order disagree (spec 71's own
/// corruption signature: a row whose revision does not exceed the highest revision
/// already seen, in position order, for its stream), returned as `(stream, count)`
/// pairs at the granularity this command's anomaly line needs (a count, not the
/// full position-range detail `validate`'s advisory prints). Delegates to
/// [`order_signatures`] - the SAME shared detector `rigger validate`'s own
/// order-signature advisory (spec 71) calls - rather than a second parallel
/// implementation of the running-max-revision algorithm; the two surfaces can
/// never drift apart on what counts as out of order.
fn out_of_order_streams(events: &[Event]) -> Vec<(String, usize)> {
    order_signatures(events)
        .into_iter()
        .map(|s| (s.stream, s.rows))
        .collect()
}

/// The anomaly an open hold no probe ends reports: for the orchestrator or for a person as its
/// latest `RunHeld` needs one, the hold told as its cause, its detail's first line and its action
/// ([`ledger::Hold::told`]), and its magnitude the run's `RunHeld` count, so each hold the run
/// takes re-alerts.
fn held(hold: &ledger::Hold, run_events: &[Event]) -> Anomaly {
    let signal = if hold.latest.needs_person {
        Signal::PersonHold
    } else {
        Signal::OrchestratorHold
    };
    let taken = run_events
        .iter()
        .filter(|e| e.type_ == crate::run::TYPE_RUN_HELD)
        .count();
    Anomaly {
        signal,
        subject: "run".to_string(),
        magnitude: u32::try_from(taken).unwrap_or(u32::MAX),
        detail: hold.told(),
    }
}

/// Fold [`WatchInputs`] into the anomalies to report - `rigger watch`'s whole domain
/// core, PURE and store/process/status-only (never the driver). One [`Anomaly`] per
/// condition found; an empty vec on a clean run. Deterministically sorted by
/// [`Signal`] (Design order) then subject.
pub fn detect(inputs: &WatchInputs) -> Vec<Anomaly> {
    let run = ledger::project(inputs.run_events).unwrap_or_default();
    let mut out = Vec::new();

    // Signal 1: escalated blockers - a gate stopped on a spec defect under its own signal,
    // its escalation's reason the detail (spec 112, criterion 5); a piece that waits for a
    // question, whatever its status, names the questions it waits on (spec 202).
    for (id, u) in &run.units {
        if u.status == ledger::Status::Escalated || questions::Waiting::waits(inputs.waiting, id) {
            let (signal, detail) = match (u.spec_defect_reason(), inputs.waiting.get(id)) {
                (Some(reason), _) => (Signal::SpecDefect, reason.to_string()),
                (None, Some(waits)) => (Signal::Escalated, waits.line()),
                (None, None) => (
                    Signal::Escalated,
                    "escalated - awaiting a human".to_string(),
                ),
            };
            out.push(Anomaly {
                signal,
                subject: id.clone(),
                magnitude: 0,
                detail,
            });
        }
    }

    // Signal 4: reject-recurrence trend, counted per cause.
    for (id, u) in &run.units {
        if u.status != ledger::Status::Failed {
            continue;
        }
        let (cause, streak) = reject_recurrence_streak(inputs.run_events, id);
        if streak >= blocker::REJECT_RECURRENCE_DIAGNOSE_THRESHOLD {
            out.push(Anomaly {
                signal: Signal::RejectRecurrence,
                subject: id.clone(),
                magnitude: streak,
                detail: format!("reject-recurrence #{streak} (cause: {cause})"),
            });
        }
    }

    // Signal 5: frontier progress (a spawn stalled at the frontier).
    for (id, count) in spawn_result_counts(inputs.run_events) {
        if count >= FRONTIER_STALL_THRESHOLD {
            out.push(Anomaly {
                signal: Signal::FrontierStall,
                subject: id,
                magnitude: count,
                detail: format!("{count} recorded results without the run advancing"),
            });
        }
    }

    // Signal 2: heartbeat staleness vs live agent processes (the dead driver). Never fires on a
    // DONE run - a finished run's quiet store is success, not a dead driver. With the step lock
    // free, a driver is dead by the first of: a record left in the lock; a relaunched driver's
    // output standing, which names the file holding what that driver said; the store quiet an
    // hour with every heartbeat stale. So a poll raises at most one. The stopped line carries
    // magnitude 1 and the other two 0, so streaming dedup prints a switch between the stopped
    // line and either other, both ways. Every open hold no probe ends is reported in its place,
    // whoever resolves it, with or without a driver: nothing retries by itself into it, so its
    // line is the push that tells the orchestrator, and it stands in for a dead driver, `rigger
    // release` relaunching the run it stops.
    if !run.done() {
        let quiet = inputs
            .last_event_at
            .and_then(|t| inputs.now.duration_since(t).ok())
            .is_some_and(|age| age >= DEAD_DRIVER_QUIET_BOUND);
        let every_heartbeat_stale = inputs
            .wave_liveness_ages
            .values()
            .all(|age| Duration::from_secs(*age) > DEAD_DRIVER_HEARTBEAT_BOUND);
        let dead = if inputs.step_lock_free && inputs.driver_record_left {
            Some((DRIVER_RECORD_LEFT.to_string(), 0))
        } else if let (true, Some(output)) =
            (inputs.step_lock_free, inputs.relaunched_driver_output)
        {
            Some((stopped_relaunch(output), 1))
        } else if quiet && inputs.step_lock_free && every_heartbeat_stale {
            Some((
                "store quiet an hour, no step or run holds the step lock, every heartbeat stale \
                 past 30m"
                    .to_string(),
                0,
            ))
        } else {
            None
        };
        match run
            .hold
            .as_ref()
            .filter(|hold| !hold_probe::is_probed(hold))
        {
            Some(hold) => out.push(held(hold, inputs.run_events)),
            None => out.extend(dead.map(|(detail, magnitude)| Anomaly {
                signal: Signal::DeadDriver,
                subject: "run".to_string(),
                magnitude,
                detail,
            })),
        }
    }

    // Signal 3: dash liveness. A dash that says something is wrong answered, so it is told whatever
    // run its breadcrumb came from: both tests below are of a breadcrumb whose dash is gone. Its
    // magnitude is of its words, so other words print again, and so do these after a line of any
    // other dash state, whose magnitude is 0.
    let says_wrong = match &inputs.dash {
        DashProbe::Unhealthy { words, .. } => Some(fnv1a_64(words.as_bytes()) as u32),
        _ => None,
    };
    // Any other dash state never fires on a DONE run, mirroring Signal 2 above -
    // `.rigger/dash.url` and `.rigger/dash.marker` are project-level singleton files
    // that are never removed once their dash exits, so a finished run's stale
    // breadcrumb is success (the dash did its job and stopped), not a permanent
    // anomaly (round-4 reject: adv-u69c1r4-dash-anomaly-permanent-false-positive).
    if says_wrong.is_some() || !run.done() {
        if let Some(detail) = dash_anomaly_detail(&inputs.dash) {
            // Round-6 fix (round-5 reject cause adv2-u69c1-r5-uphold-sdet-second-run-
            // stale-marker): `!run.done()` alone only closes the DONE-run half of the
            // stale-breadcrumb problem. Both dash breadcrumb files are project-level
            // singletons an EARLIER, already-finished run may have left dead behind, so a
            // FRESH, NOT-DONE run that never itself touched the dash must not inherit that
            // stale breadcrumb either. Neither file carries a run id (see
            // `dash_breadcrumb_written_at`'s doc for why this does not reshape the marker
            // to add one), so suppress ONLY when the breadcrumb DEFINITIVELY predates THIS
            // run - the one per-run fact available without touching that shape. The
            // burden of proof is on demonstrating staleness, not on demonstrating
            // freshness: either side unknown (no run has started yet in this project - the
            // `watch_once_output_matches_what_restore_the_dash_promises_about_a_dead_
            // marker` integration test's own shape, `rigger watch --once` run before any
            // `rigger run` - or the breadcrumb's mtime could not be read) still reports,
            // exactly as it did before this fix; only a PROVEN-earlier breadcrumb is new
            // grounds to suppress.
            //
            // Round-8 fix (adv-u69c1r7-mint-order-bug-is-structural-not-a-coverage-gap):
            // `dash_attempted_this_run` short-circuits the whole comparison to FALSE (never
            // suppress) when this exact run is EXPLICITLY known to have attempted the dash
            // start - a run-id fact, not a timestamp inference. Only when
            // that explicit fact is absent (the pre-round-8 shape every existing test still
            // builds) does the mtime comparison run at all, so it is now a fallback, not the
            // sole authority; see `WatchInputs::dash_attempted_this_run`'s doc for why an
            // explicit fact replaces reasoning about wall-clock order here.
            let breadcrumb_predates_this_run = !inputs.dash_attempted_this_run
                && matches!(
                    (inputs.dash_breadcrumb_written_at, inputs.run_started_at),
                    (Some(written), Some(started)) if written < started
                );
            if says_wrong.is_some() || !breadcrumb_predates_this_run {
                out.push(Anomaly {
                    signal: Signal::DashNotServing,
                    subject: "dash".to_string(),
                    magnitude: says_wrong.unwrap_or(0),
                    detail,
                });
            }
        }
    }

    // Signal 7 (beyond the skill's five): a red CI check on the run tip. Raised whether or not
    // the run is done: a red tip is what the next landing builds on.
    if let CiProbe::Red { sha, checks } = &inputs.ci {
        out.push(Anomaly {
            signal: Signal::CiRed,
            subject: sha.clone(),
            magnitude: checks.len() as u32,
            detail: format!(
                "{} check(s) failed on the run tip: {}",
                checks.len(),
                checks.join(", ")
            ),
        });
    }

    // Signal 6 (beyond the skill's five): store integrity, over the run.
    for (stream, rows) in out_of_order_streams(inputs.run_events) {
        out.push(Anomaly {
            signal: Signal::StoreIntegrity,
            subject: stream,
            magnitude: rows as u32,
            detail: format!("{rows} row(s) where position order and revision order disagree"),
        });
    }

    // Signal 8 (beyond the skill's five): each open obligation past the declared age bound,
    // raised whether or not a run is live, since an obligation outlives its run (spec 138).
    let bound = inputs.obligation_age_bound;
    for o in inputs.obligations {
        if obligations::overdue(o.age, bound) {
            out.push(Anomaly {
                signal: Signal::ObligationOverdue,
                subject: o.id.clone(),
                magnitude: 0,
                detail: obligations::line(o, bound),
            });
        }
    }

    // Signal 9 (beyond the skill's five): each open question about the run's spec, raised whether
    // or not a run is live and never as overdue (spec 201). An open question's answers are the "I
    // don't know"s said to it and each handing over to the owner, so each new one prints it again, and
    // so does each restatement and each claim on it.
    out.extend(inputs.questions.iter().map(|q| Anomaly {
        signal: Signal::QuestionOpen,
        subject: q.id.clone(),
        magnitude: (q.stated.len() - 1 + q.answers.len() + q.claims.len()) as u32,
        detail: questions::one_line(q),
    }));

    out.sort_by_key(|a| (a.signal, a.subject.clone()));
    out
}

/// How a dash that serves and cannot read its record is told of, ahead of its words, by `rigger
/// watch` and `rigger status` alike, and quoted by the `rigger-restore-the-dash` skill.
pub const DASH_SAYS_WRONG: &str = "answers that something is wrong";

/// The Signal 3 detail a dash probe warrants, or `None` when it warrants none (never recorded,
/// or serving). A dash that did not answer within the probe window is reported busy, and one
/// whose probe failed is reported with the probe's error - never with the dead /
/// does-not-answer wording a verifiably absent dash gets. One that says something is wrong is
/// reported with its words.
fn dash_anomaly_detail(probe: &DashProbe) -> Option<String> {
    let named = |pid: &Option<u32>| pid.map(|p| format!(" (pid {p})")).unwrap_or_default();
    Some(match probe {
        DashProbe::NotRecorded | DashProbe::Serving => return None,
        DashProbe::Unhealthy { pid, port, words } => format!(
            "dash on port {port}{} {DASH_SAYS_WRONG}: {words}",
            named(pid)
        ),
        DashProbe::Unresponsive {
            pid,
            port,
            window_ms,
        } => format!(
            "dash on port {port}{} did not answer within {window_ms}ms - busy, not dead",
            named(pid)
        ),
        DashProbe::ProbeFailed { pid, port, error } => format!(
            "dash on port {port}{} could not be probed: {error} - unknown, not dead",
            named(pid)
        ),
        DashProbe::NotServing {
            pid: Some(pid),
            port,
        } => format!("marker names dead pid {pid} on port {port}"),
        // No MATCHING marker: either none is recorded (a run reaped its dash) or the
        // one on disk names a different port than the recorded dash.url's - either way there is
        // genuinely no pid to name for THIS url (dash_status's canonical mismatch handling).
        DashProbe::NotServing { pid: None, port } => {
            format!("recorded dash.url port {port} does not answer (no matching marker, no pid)")
        }
    })
}

/// Streaming-mode dedup (spec 69 Design: "Alerts dedupe until cleared, DEDUP STATE
/// LIVES IN PROCESS MEMORY ONLY"). Kept in the caller's process, never persisted -
/// a restarted watch re-alerts standing anomalies once, which is the accepted,
/// spec-named consequence for a fresh observer.
#[derive(Default)]
pub struct Dedup {
    seen: BTreeMap<(Signal, String), u32>,
}

impl Dedup {
    pub fn new() -> Self {
        Self::default()
    }

    /// Given this poll's CURRENT anomalies, return only the ones to PRINT: one not
    /// seen on the prior poll, or one whose MAGNITUDE changed since - a climbing
    /// churn count is itself new information, so it re-alerts under the same
    /// signal+subject key rather than being suppressed as a repeat (spec 69
    /// Done-when: "re-alerts a churn count on each increment"), and one signal's lines may
    /// carry different magnitudes, so a switch under the same key between two lines whose
    /// magnitudes differ prints, whichever way the magnitude moved. An anomaly no longer
    /// present is dropped from memory, so if it recurs LATER it re-alerts fresh
    /// ("dedupes a persisting anomaly UNTIL IT CLEARS").
    pub fn step(&mut self, current: Vec<Anomaly>) -> Vec<Anomaly> {
        let mut still_present: BTreeMap<(Signal, String), u32> = BTreeMap::new();
        let mut to_print = Vec::new();
        for a in current {
            let key = a.key();
            if self.seen.get(&key) != Some(&a.magnitude) {
                to_print.push(a.clone());
            }
            still_present.insert(key, a.magnitude);
        }
        self.seen = still_present;
        to_print
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::ev;

    fn positioned(mut events: Vec<Event>) -> Vec<Event> {
        for (i, e) in events.iter_mut().enumerate() {
            e.position = (i + 1) as u64;
            e.revision = i as Revision;
            if e.stream.is_empty() {
                e.stream = "run".to_string();
            }
        }
        events
    }

    fn empty_inputs<'a>(events: &'a [Event], ages: &'a BTreeMap<String, u64>) -> WatchInputs<'a> {
        WatchInputs {
            run_events: events,
            now: SystemTime::now(),
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: ages,
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: const { &BTreeMap::new() },
        }
    }

    /// A `RunHeld` of `cause` by `by`, its detail, action and need for a person as given.
    fn run_held(cause: &str, detail: &str, action: &str, needs_person: bool, by: &str) -> Event {
        let body = crate::run::RunHeld {
            cause: cause.to_string(),
            detail: detail.to_string(),
            action: action.to_string(),
            needs_person,
            by: by.to_string(),
            model: String::new(),
        };
        body.to_event().unwrap()
    }

    /// The `RunHeld` `rigger hold --reason <reason>` appends.
    fn operator_hold(reason: &str) -> Event {
        let by = crate::run::HOLD_BY_OPERATOR;
        run_held(crate::agent::OPERATOR, "", reason, true, by)
    }

    /// EVERY OPEN HOLD NO PROBE ENDS IS PUSHED TO THE ORCHESTRATOR (spec 105): a conductor fault's
    /// and a `model_not_found` hold are reported for the orchestrator, naming the cause, the
    /// detail's first line and the action, the response `rigger-resume-a-run`, and so is
    /// the hold of a run left waiting for answers (spec 202); a recurred fault's and an operator's
    /// hold for a person; a hold a probe ends, a released hold and an unheld run
    /// report none. Each hold the run takes re-alerts, a release then a different fault
    /// included, while one standing hold alerts once.
    #[test]
    fn every_open_hold_no_probe_ends_is_reported_for_whoever_resolves_it() {
        use crate::agent::{cause_row, CONDUCTOR_FAULT, FAULT_RECURRED};
        use crate::run::{RunReleased, HOLD_BY_CONDUCTOR, HOLD_BY_HOST};
        use crate::test_support::waiting_hold;
        const DETAIL: &str = "worktree: git worktree add failed\nfatal: locked";
        let row = cause_row(CONDUCTOR_FAULT);
        let fault = |detail| {
            run_held(
                CONDUCTOR_FAULT,
                detail,
                row.action,
                false,
                HOLD_BY_CONDUCTOR,
            )
        };
        let recurred = run_held(
            CONDUCTOR_FAULT,
            DETAIL,
            FAULT_RECURRED.action,
            true,
            HOLD_BY_CONDUCTOR,
        );
        let host =
            |cause, needs_person| run_held(cause, "the line", "act", needs_person, HOLD_BY_HOST);
        let released = || {
            let body = RunReleased {
                by: crate::run::HOLD_BY_OPERATOR.to_string(),
                held_for_s: 0,
            };
            body.to_event().unwrap()
        };
        let orchestrator_line = format!(
            "hold for the orchestrator: run - conductor-fault: worktree: git worktree add failed \
             - {} (respond: rigger-resume-a-run)",
            row.action
        );
        let person_line = |told: &str| {
            format!("hold for a person: run - {told} (respond: a person decides, then runs rigger release)")
        };
        let waiting = waiting_hold("q-x (holds u1)", "");
        let rows: [(&str, Vec<Event>, Vec<String>); 10] = [
            (
                "a run left waiting for answers",
                vec![waiting.to_event().unwrap()],
                vec![format!(
                    "hold for the orchestrator: run - waiting-for-answers - {} (respond: \
                     rigger-resume-a-run)",
                    waiting.action
                )],
            ),
            (
                "a conductor fault",
                vec![fault(DETAIL)],
                vec![orchestrator_line.clone()],
            ),
            (
                "a conductor fault that recurred",
                vec![fault(DETAIL), released(), recurred.clone()],
                vec![person_line(&format!(
                    "conductor-fault: worktree: git worktree add failed - {}",
                    FAULT_RECURRED.action
                ))],
            ),
            (
                "an operator hold",
                vec![operator_hold("moving quota")],
                vec![person_line("operator - moving quota")],
            ),
            (
                "a model_not_found hold",
                vec![host("model_not_found", false)],
                vec![
                    "hold for the orchestrator: run - model_not_found: the line - act (respond: \
                     rigger-resume-a-run)"
                        .to_string(),
                ],
            ),
            (
                "a model_not_found hold that recurred",
                vec![host("model_not_found", true)],
                vec![person_line("model_not_found: the line - act")],
            ),
            (
                "an api-unstable hold",
                vec![host("api-unstable", false)],
                vec![],
            ),
            (
                "a credential hold",
                vec![host("authentication_failed", true)],
                vec![],
            ),
            (
                "a released conductor fault",
                vec![fault(DETAIL), released()],
                vec![],
            ),
            ("an unheld run", vec![], vec![]),
        ];
        let ages = BTreeMap::new();
        for (name, log, lines) in rows {
            let events = positioned(log);
            let found = detect(&empty_inputs(&events, &ages))
                .iter()
                .filter(|a| a.signal != Signal::DeadDriver)
                .map(Anomaly::line)
                .collect::<Vec<_>>();
            assert_eq!(found, lines, "{name}");
        }

        // A first fault, the same hold polled again, a second fault landing on it, its release,
        // then a third fault.
        let polls = [
            vec![fault(DETAIL)],
            vec![fault(DETAIL)],
            vec![fault(DETAIL), fault("plan landing failed")],
            vec![fault(DETAIL), fault("plan landing failed"), released()],
            vec![
                fault(DETAIL),
                fault("plan landing failed"),
                released(),
                fault("probe failed"),
            ],
        ];
        let mut dedup = Dedup::new();
        let alerted = polls
            .into_iter()
            .map(|log| {
                let events = positioned(log);
                let found = detect(&empty_inputs(&events, &ages));
                let held = found.into_iter().filter(|a| a.signal != Signal::DeadDriver);
                let printed = dedup.step(held.collect());
                printed.iter().map(|a| a.detail.clone()).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let told = |first: &str| format!("conductor-fault: {first} - {}", row.action);
        assert_eq!(
            alerted,
            [
                vec![told("worktree: git worktree add failed")],
                vec![],
                vec![told("plan landing failed")],
                vec![],
                vec![told("probe failed")],
            ],
            "each hold alerts once"
        );
    }

    // --- Signal::name() is pinned verbatim against rigger-watch-a-run ---

    #[test]
    fn the_five_signal_names_match_skill_signal_names_in_design_order() {
        assert_eq!(
            [
                Signal::Escalated.name(),
                Signal::DeadDriver.name(),
                Signal::DashNotServing.name(),
                Signal::RejectRecurrence.name(),
                Signal::FrontierStall.name(),
            ],
            SKILL_SIGNAL_NAMES
        );
    }

    #[test]
    fn the_four_named_responses_and_the_stall_directive_match_the_skills_own_pin_table() {
        // The exact five (signal, response) pairs `rigger-watch-a-run`'s own headline
        // test pins (spec 69 c1: watch_a_run_names_all_five_signals_each_mapped_to_
        // its_response, crates/rigger-domain/src/docs.rs) - so this command and that skill cannot silently
        // drift on what each signal is called or what it routes to.
        assert_eq!(Signal::Escalated.response(), "rigger-handle-an-escalation");
        assert_eq!(Signal::DeadDriver.response(), "rigger-resume-a-run");
        assert_eq!(Signal::DashNotServing.response(), "rigger-restore-the-dash");
        assert_eq!(Signal::RejectRecurrence.response(), "rigger-diagnose-churn");
        assert!(Signal::FrontierStall
            .response()
            .contains("stop the driver and diagnose"));
        // Never a fifth invented skill name for the stall signal.
        assert!(!Signal::FrontierStall.response().starts_with("rigger-"));
    }

    // --- detect(): a clean run prints nothing ---

    /// One started-then-failed round of unit `u` per entry of `causes`, the n-th failure carrying
    /// `attempts: n` and that entry's cause.
    fn failed_rounds(causes: &[&str]) -> Vec<Event> {
        causes
            .iter()
            .enumerate()
            .flat_map(|(i, cause)| {
                [
                    ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
                    ev(
                        ledger::TYPE_UNIT_FAILED,
                        &format!(r#"{{"id":"u","attempts":{},"cause":"{cause}"}}"#, i + 1),
                    ),
                ]
            })
            .collect()
    }

    /// `events` (positioned) with no heartbeats and no dash detect no anomaly.
    fn assert_no_anomaly(events: Vec<Event>) {
        let events = positioned(events);
        assert!(detect(&empty_inputs(&events, &BTreeMap::new())).is_empty());
    }

    /// `events` (positioned) with no heartbeats and no dash detect exactly one anomaly, of
    /// `signal` on `subject` at `magnitude`, which is returned for any further assertion.
    fn one_anomaly(events: Vec<Event>, signal: Signal, subject: &str, magnitude: u32) -> Anomaly {
        let events = positioned(events);
        let mut anomalies = detect(&empty_inputs(&events, &BTreeMap::new()));
        assert_eq!(anomalies.len(), 1);
        let a = anomalies.remove(0);
        assert_eq!(a.signal, signal);
        assert_eq!(a.subject, subject);
        assert_eq!(a.magnitude, magnitude);
        a
    }

    crate::test_cases! {
        a_clean_store_detects_no_anomalies: assert_no_anomaly(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#),
        ]);
        two_failures_below_threshold_is_not_reported:
            assert_no_anomaly(failed_rounds(&["gate:fmt", "gate:fmt"]));
        /// A changed cause is progress, not continued churn (spec 69 Design): the streak
        /// restarts at 1, so the third failure is only #1 of the new cause.
        a_cause_change_resets_the_streak_so_three_failures_split_across_two_causes_do_not_alert:
            assert_no_anomaly(failed_rounds(&["gate:fmt", "gate:fmt", "integrate-conflict"]));
        a_spawn_answered_twice_is_below_the_frontier_stall_threshold: assert_no_anomaly(vec![
            ev(spawn::TYPE_SPAWN_RESULT, r#"{"id":"u/implementer#0"}"#),
            ev(spawn::TYPE_SPAWN_RESULT, r#"{"id":"u/implementer#0"}"#),
        ]);
        a_unit_at_reject_recurrence_three_same_cause_is_reported: {
            let a = one_anomaly(
                failed_rounds(&["gate:fmt", "gate:fmt", "gate:fmt"]),
                Signal::RejectRecurrence,
                "u",
                3,
            );
            assert!(a.detail.contains("gate:fmt"));
            assert!(a.line().contains("rigger-diagnose-churn"));
        };
        a_spawn_answered_three_times_is_reported_as_a_frontier_stall: {
            let a = one_anomaly(
                ["a", "b", "c"]
                    .iter()
                    .map(|out| {
                        ev(
                            spawn::TYPE_SPAWN_RESULT,
                            &format!(r#"{{"id":"u/implementer#0","output":"{out}"}}"#),
                        )
                    })
                    .collect(),
                Signal::FrontierStall,
                "u/implementer#0",
                3,
            );
            assert!(a.line().contains("frontier progress"));
            assert!(a
                .line()
                .contains("stop the driver and diagnose before another round spends"));
        };
    }

    #[test]
    fn an_empty_run_detects_no_anomalies() {
        assert!(detect(&empty_inputs(&[], &BTreeMap::new())).is_empty());
    }

    // --- Signal 1: escalated blockers ---

    #[test]
    fn an_escalated_unit_is_reported_naming_the_unit_and_the_escalation_response() {
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
        ]);
        let anomalies = detect(&empty_inputs(&events, &BTreeMap::new()));
        assert_eq!(anomalies.len(), 1);
        let a = &anomalies[0];
        assert_eq!(a.signal, Signal::Escalated);
        assert_eq!(a.subject, "u-esc");
        let line = a.line();
        assert!(line.contains("escalated blockers"));
        assert!(line.contains("u-esc"));
        assert!(line.contains("rigger-handle-an-escalation"));
    }

    /// Spec 202: a piece waiting for a question is reported under the escalated blockers with the
    /// questions it waits on, and those left, as its detail, one that ended with its work kept
    /// unmerged included; an escalated one no question holds, as awaiting a human; and one that went
    /// on with its answers, not at all.
    #[test]
    fn an_escalated_piece_handed_back_for_a_question_names_the_questions_it_waits_on() {
        let escalated = ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#);
        let reviewed = ev(
            ledger::TYPE_UNIT_STATUS,
            r#"{"id":"u-esc","status":"reviewed"}"#,
        );
        let waits = questions::Waiting {
            questions: vec!["q-1".to_string(), "q-2".to_string()],
            left: vec!["q-2".to_string()],
            answered: vec![("q-1".to_string(), "sam".to_string())],
            going: false,
        };
        let line = format!(
            "handed back for questions q-1, q-2 (left: q-2), answered by sam (q-1){}",
            crate::test_support::what_an_answer_does("it")
        );
        let went_on = questions::Waiting {
            going: true,
            ..waits.clone()
        };
        let waiting = |waits| BTreeMap::from([("u-esc".to_string(), waits)]);
        let human = "escalated - awaiting a human";
        // (the unit's latest record, what waits, the detail it is reported with, if it is)
        let rows = [
            (&escalated, BTreeMap::new(), Some(human)),
            (&escalated, waiting(waits.clone()), Some(&*line)),
            (&reviewed, waiting(waits), Some(&*line)),
            (&reviewed, waiting(went_on), None),
        ];
        for (latest, waiting, detail) in rows {
            let started = ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#);
            let events = positioned(vec![started, latest.clone()]);
            let anomalies = detect(&WatchInputs {
                waiting: &waiting,
                ..empty_inputs(&events, &BTreeMap::new())
            });
            let reported = detail.map(|detail| Anomaly {
                signal: Signal::Escalated,
                subject: "u-esc".to_string(),
                magnitude: 0,
                detail: detail.to_string(),
            });
            assert_eq!(anomalies, Vec::from_iter(reported), "{detail:?}");
        }
    }

    /// Spec 112, criterion 5: a gate stopped on a spec defect is reported under its own signal,
    /// its escalation's reason the detail and the Design's directive the response - never as an
    /// escalated blocker routed to the escalation skill.
    #[test]
    fn a_gate_stopped_on_a_spec_defect_is_reported_under_its_own_signal_with_the_amend_route() {
        let reason = "amend the spec and relaunch: plan-critique found a spec defect in x";
        let escalated = serde_json::json!({"id": "plan-critique", "reason": reason}).to_string();
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"plan-critique"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, &escalated),
        ]);
        let anomalies = detect(&empty_inputs(&events, &BTreeMap::new()));
        assert_eq!(
            anomalies
                .iter()
                .map(|a| (a.signal, a.subject.as_str(), a.detail.as_str(), a.line()))
                .collect::<Vec<_>>(),
            vec![(
                Signal::SpecDefect,
                "plan-critique",
                reason,
                format!(
                    "spec defect: plan-critique - {reason} (respond: amend the spec and relaunch)"
                )
            )]
        );
    }

    // --- Signal 4: reject-recurrence, per cause ---

    #[test]
    fn a_cause_less_failure_reads_as_unknown_and_still_counts_toward_the_streak() {
        // Additive, serde-defaulted: a prior event with no `cause` at all (predating
        // spec 69 c3's cause wire) reads as "unknown", not a decode failure.
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":2}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":3}"#),
        ]);
        let anomalies = detect(&empty_inputs(&events, &BTreeMap::new()));
        assert_eq!(anomalies.len(), 1);
        assert!(anomalies[0].detail.contains("unknown"));
    }

    // --- Signal 5: frontier progress (stalled) ---

    // --- Signal 2: dead driver (the conjunction) ---

    #[test]
    fn a_quiet_store_with_the_step_lock_free_and_every_heartbeat_stale_is_a_dead_driver() {
        let events = positioned(vec![ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#)]);
        let now = SystemTime::now();
        let ages = every_heartbeat_stale();
        let inputs = WatchInputs {
            run_events: &events,
            now,
            last_event_at: Some(now - Duration::from_secs(4000)),
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &ages,
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        let anomalies = detect(&inputs);
        assert_eq!(anomalies.len(), 1);
        assert_eq!(anomalies[0].signal, Signal::DeadDriver);
        assert_eq!(anomalies[0].subject, "run");
        assert_eq!(anomalies[0].detail, QUIET_HOUR);
    }

    /// One parked heartbeat an hour old: every heartbeat past 30 m.
    fn every_heartbeat_stale() -> BTreeMap<String, u64> {
        [("u/implementer#0".to_string(), 3600u64)]
            .into_iter()
            .collect()
    }

    /// The quiet-hour line of the dead-driver conjunction.
    const QUIET_HOUR: &str =
        "store quiet an hour, no step or run holds the step lock, every heartbeat stale past 30m";

    /// The `DeadDriver` anomaly of the run that `detect` raises with `detail` at `magnitude`.
    fn dead_driver(detail: &str, magnitude: u32) -> Anomaly {
        Anomaly {
            signal: Signal::DeadDriver,
            subject: "run".to_string(),
            magnitude,
            detail: detail.to_string(),
        }
    }

    /// A driver's record left in the step lock is a dead driver at once, whatever the store's
    /// quiet, while no driver holds the lock and the run is not done: `watch` names what brings it
    /// back. With no record left, a relaunched driver's output standing in a free lock is a dead
    /// driver too, at magnitude 1, named by the file holding what it said, ahead of the quiet
    /// hour and whatever stops the log records; an empty lock with no output is not. A held lock
    /// is a live driver, and a done run has nothing to bring back. Under an operator hold, one no
    /// probe ends, the hold is reported in place of a dead driver, the record, the output and the
    /// hour's quiet included, and with a live driver too: `rigger release` relaunches the run it
    /// stops.
    #[test]
    fn a_driver_record_left_in_a_free_step_lock_is_a_dead_driver_at_once() {
        let started = || ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#);
        let open = positioned(vec![started()]);
        let held = positioned(vec![started(), operator_hold("moving quota")]);
        let stopped = positioned(vec![
            ev(ledger::TYPE_DAG_RECORDED, r#"{"units":["a","b"]}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"a"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"a"}"#),
        ]);
        let ages = every_heartbeat_stale();
        let now = SystemTime::now();
        let hour_quiet = now - Duration::from_secs(4000);
        let out = Some(Path::new("/p/.rigger/driver.out"));
        let held_signal = Anomaly {
            signal: Signal::PersonHold,
            subject: "run".to_string(),
            magnitude: 1,
            detail: "operator - moving quota".to_string(),
        };
        let left_line = dead_driver(DRIVER_RECORD_LEFT, 0);
        let stopped_line = dead_driver(&stopped_relaunch(Path::new("/p/.rigger/driver.out")), 1);
        // Each row: whether the lock is free, whether a record is left, the relaunched driver's
        // output, the run's events, when the run last wrote, and the dead-driver and held
        // anomalies raised.
        let rows = [
            (true, true, None, &open, now, vec![left_line.clone()]),
            (
                true,
                true,
                None,
                &open,
                now,
                vec![dead_driver(
                    "no driver holds the step lock, and a record is left in it; `rigger status` \
                     from the main checkout decides whether to relaunch the run",
                    0,
                )],
            ),
            (false, true, None, &open, now, vec![]),
            (true, false, None, &open, now, vec![]),
            (true, true, None, &held, now, vec![held_signal.clone()]),
            (
                true,
                false,
                None,
                &held,
                hour_quiet,
                vec![held_signal.clone()],
            ),
            (false, true, None, &held, now, vec![held_signal.clone()]),
            (true, false, out, &open, now, vec![stopped_line.clone()]),
            (
                true,
                false,
                out,
                &open,
                now,
                vec![dead_driver(
                    "relaunched driver: ended before its run did; what it said is in \
                     /p/.rigger/driver.out",
                    1,
                )],
            ),
            (true, true, out, &open, now, vec![left_line.clone()]),
            (false, false, out, &open, now, vec![]),
            (true, false, out, &held, now, vec![held_signal.clone()]),
            (
                true,
                false,
                out,
                &open,
                hour_quiet,
                vec![stopped_line.clone()],
            ),
            (true, false, out, &stopped, now, vec![stopped_line.clone()]),
            (
                true,
                false,
                None,
                &open,
                hour_quiet,
                vec![dead_driver(QUIET_HOUR, 0)],
            ),
        ];
        for (row, (free, left, output, events, last, raised)) in rows.into_iter().enumerate() {
            let inputs = WatchInputs {
                last_event_at: Some(last),
                step_lock_free: free,
                driver_record_left: left,
                relaunched_driver_output: output,
                ..empty_inputs(events, &ages)
            };
            let dead_or_held: Vec<Anomaly> = detect(&inputs)
                .into_iter()
                .filter(|a| {
                    matches!(
                        a.signal,
                        Signal::DeadDriver | Signal::OrchestratorHold | Signal::PersonHold
                    )
                })
                .collect();
            assert_eq!(
                dead_or_held, raised,
                "row {row}: lock free {free}, record left {left}, output {output:?}"
            );
        }
        let done = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#),
        ]);
        // A run with nothing left to drive raises no dead driver, by a record left in the free
        // lock or by a relaunched driver's output standing there. Each row: whether a record is
        // left, and the relaunched driver's output.
        for (left, output) in [(true, None), (true, out), (false, out)] {
            let inputs = WatchInputs {
                driver_record_left: left,
                relaunched_driver_output: output,
                ..empty_inputs(&done, &ages)
            };
            let dead: Vec<Anomaly> = detect(&inputs)
                .into_iter()
                .filter(|a| a.signal == Signal::DeadDriver)
                .collect();
            assert_eq!(
                dead,
                vec![],
                "done run: record left {left}, output {output:?}"
            );
        }
    }

    #[test]
    fn a_held_step_lock_suppresses_the_dead_driver_alert() {
        let events = positioned(vec![ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#)]);
        let now = SystemTime::now();
        let inputs = WatchInputs {
            run_events: &events,
            now,
            last_event_at: Some(now - Duration::from_secs(4000)),
            // A step or a run holds the lock - not dead, just slow.
            step_lock_free: false,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(detect(&inputs).is_empty());
    }

    /// A store quiet for 4000 s with the step lock free - every other half of the dead-driver
    /// conjunction met - and one `u/implementer#0` heartbeat `age_secs` stale detects no
    /// anomaly (`why`).
    fn assert_heartbeat_suppresses_the_dead_driver_alert(age_secs: u64, why: &str) {
        let events = positioned(vec![ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#)]);
        let now = SystemTime::now();
        let ages: BTreeMap<String, u64> = [("u/implementer#0".to_string(), age_secs)]
            .into_iter()
            .collect();
        let inputs = WatchInputs {
            last_event_at: Some(now - Duration::from_secs(4000)),
            now,
            ..empty_inputs(&events, &ages)
        };
        assert!(detect(&inputs).is_empty(), "{why}");
    }

    crate::test_cases! {
        /// The tuned false positive spec 69 names: "an alert firing on quiet-but-heartbeating
        /// work teaches operators to ignore the watchdog." A long-running test/build can leave
        /// the store quiet an hour while an agent is genuinely still working - one fresh
        /// heartbeat must suppress the whole conjunction.
        a_fresh_heartbeat_suppresses_the_dead_driver_alert_even_with_a_quiet_store:
            assert_heartbeat_suppresses_the_dead_driver_alert(60, "a fresh heartbeat suppresses");
        /// Boundary-straddling: 10 minutes (600s) sits well BELOW the real 30-minute (1800s)
        /// bound but well ABOVE a degenerate 90s bound (`30 + 60`, a plausible `*` -> `+`
        /// mutant of the `30 * 60` that builds [`DEAD_DRIVER_HEARTBEAT_BOUND`]) - so this pins
        /// the bound is actually 30 MINUTES, not just "some threshold a big number clears and a
        /// small one doesn't."
        a_heartbeat_ten_minutes_stale_does_not_cross_the_thirty_minute_bound:
            assert_heartbeat_suppresses_the_dead_driver_alert(
                600,
                "a heartbeat only 10 minutes stale must not cross the 30-minute dead-driver bound",
            );
        /// The bound is STRICTLY greater than 30 minutes (spec 69 Design: "every heartbeat
        /// stale >30 min") - a heartbeat at EXACTLY the bound has not yet crossed it. Pins `>`
        /// against a `>=` mutant of the comparison itself, and (since it sits exactly on
        /// `DEAD_DRIVER_HEARTBEAT_BOUND`) against a mutant that shrinks the bound's derivation
        /// too.
        a_heartbeat_exactly_thirty_minutes_stale_does_not_yet_cross_the_bound:
            assert_heartbeat_suppresses_the_dead_driver_alert(
                DEAD_DRIVER_HEARTBEAT_BOUND.as_secs(),
                "a heartbeat AT exactly the 30-minute bound has not yet crossed it (the bound is \
                 a strict >, not >=)",
            );
    }

    #[test]
    fn a_done_run_never_reports_a_dead_driver_however_quiet_the_store() {
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#),
        ]);
        let now = SystemTime::now();
        let inputs = WatchInputs {
            run_events: &events,
            now,
            last_event_at: Some(now - Duration::from_secs(999_999)),
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(detect(&inputs).is_empty());
    }

    /// A quiet run between one unit's landing and the next unit's start is
    /// not done while its recorded DAG owes a unit not yet started, so the dead-driver signal
    /// still fires there; once every owed unit has landed the run is done and it stays quiet.
    /// An operator hold on such a run, or the one it took for its questions, reads held, not dead, whether the driver is found dead by
    /// the quiet store or by the record it left.
    #[test]
    fn a_dead_driver_is_reported_while_the_recorded_dag_owes_an_unstarted_unit() {
        let landed_a = [
            ev(ledger::TYPE_DAG_RECORDED, r#"{"units":["a","b"]}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"a"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"a","commit":"c"}"#),
        ];
        let landed_b = [
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"b"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"b","commit":"d"}"#),
        ];
        let landed_all = [&landed_a[..], &landed_b[..]].concat();
        let held = |events: &[Event]| [events, &[operator_hold("moving quota")]].concat();
        let waiting = crate::test_support::waiting_hold("q-x (holds b)", "");
        let waiting = waiting.to_event().unwrap();
        // (case, the events, whether a driver record is left, the signals detected)
        let rows = [
            (
                "an owed unit not yet started",
                landed_a.to_vec(),
                false,
                vec![Signal::DeadDriver],
            ),
            (
                "an owed unit not yet started, its driver record left",
                landed_a.to_vec(),
                true,
                vec![Signal::DeadDriver],
            ),
            (
                "an owed unit not yet started, under an operator hold",
                held(&landed_a),
                false,
                vec![Signal::PersonHold],
            ),
            (
                "an owed unit not yet started, its driver record left, under an operator hold",
                held(&landed_a),
                true,
                vec![Signal::PersonHold],
            ),
            (
                "an owed unit not yet started, its driver record left, the run left waiting",
                [&landed_a[..], &[waiting]].concat(),
                true,
                vec![Signal::OrchestratorHold],
            ),
            ("every owed unit landed", landed_all.clone(), false, vec![]),
            (
                "every owed unit landed, its driver record left, under an operator hold",
                held(&landed_all),
                true,
                vec![],
            ),
        ];
        let ages = BTreeMap::new();
        for (case, events, left, signals) in rows {
            let events = positioned(events);
            let now = SystemTime::now();
            let inputs = WatchInputs {
                last_event_at: Some(now - Duration::from_secs(999_999)),
                now,
                driver_record_left: left,
                ..empty_inputs(&events, &ages)
            };
            assert_eq!(
                detect(&inputs).iter().map(|a| a.signal).collect::<Vec<_>>(),
                signals,
                "{case}"
            );
        }
    }

    /// Round-4 reject (adv-u69c1r4-dash-anomaly-permanent-false-positive): `.rigger/
    /// dash.url` and `.rigger/dash.marker` are project-level singleton files never
    /// removed once a dash exits, so a done run's stale breadcrumb must not read as
    /// an anomaly either - mirrors
    /// `a_done_run_never_reports_a_dead_driver_however_quiet_the_store` above but
    /// for Signal 3 instead of Signal 2, closing the exact gap that test's own
    /// neighbor left open.
    #[test]
    fn a_done_run_never_reports_a_dead_dash_either() {
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#),
        ]);
        let inputs = WatchInputs {
            run_events: &events,
            now: SystemTime::now(),
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotServing {
                pid: None,
                port: 7420,
            },
            // Irrelevant here: `!run.done()` short-circuits before either field is read.
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(detect(&inputs).is_empty());
    }

    // --- Signal 3: dash liveness ---

    /// `detect` over an otherwise quiet run whose dash probe reads `dash`: exactly one line - a
    /// dash that is not verifiably serving is never silently healthy - carrying `wording` and none
    /// of the `never` wordings another dash state gets.
    fn assert_dash_line(dash: DashProbe, wording: &str, never: &[&str]) {
        let no_heartbeats = BTreeMap::new();
        let inputs = WatchInputs {
            dash,
            ..empty_inputs(&[], &no_heartbeats)
        };
        let anomalies = detect(&inputs);
        assert_eq!(anomalies.len(), 1, "one dash line, never silently healthy");
        let line = anomalies[0].line();
        assert!(line.contains(wording), "expected {wording:?}; got: {line}");
        for other in never {
            assert!(!line.contains(other), "never {other:?}; got: {line}");
        }
    }

    crate::test_cases! {
        /// A dash whose port is held but which did not answer within the probe window is busy,
        /// not dead: `detect` reports exactly that (naming port, pid and window) and never the
        /// dead-pid / does-not-answer wording, and never reads it as healthy.
        an_unresponsive_dash_is_reported_busy_never_dead: assert_dash_line(
            DashProbe::Unresponsive {
                pid: Some(4242),
                port: 7420,
                window_ms: 750,
            },
            "dash on port 7420 (pid 4242) did not answer within 750ms - busy, not dead",
            &["dead pid", "does not answer"],
        );
        /// A dash the probe could not reach because the probe itself failed is reported with the
        /// probe's error: nothing proved it busy or dead, so neither wording appears.
        a_dash_whose_probe_failed_is_reported_with_the_probe_error: assert_dash_line(
            DashProbe::ProbeFailed {
                pid: Some(4242),
                port: 7420,
                error: "Too many open files (os error 24)".to_string(),
            },
            "dash on port 7420 (pid 4242) could not be probed: Too many open files (os error 24) \
             - unknown, not dead",
            &["busy", "dead pid", "does not answer"],
        );
    }

    /// A dash that answers that something is wrong is there to be told of: its words are the line
    /// beside a run that is done and beside a breadcrumb written before the run began, both of which
    /// silence a dash that is gone.
    #[test]
    fn a_dash_that_says_something_is_wrong_is_told_whatever_run_recorded_it() {
        let now = SystemTime::now();
        let no_heartbeats = BTreeMap::new();
        let done = positioned(vec![
            ev("RunStarted", r#"{"run":"r1"}"#),
            ev("UnitStarted", r#"{"id":"u"}"#),
            ev("UnitIntegrated", r#"{"id":"u"}"#),
        ]);
        assert!(ledger::project(&done).unwrap().done());
        let unhealthy = DashProbe::Unhealthy {
            pid: Some(4242),
            port: 7420,
            words: "the record cannot be read".to_string(),
        };
        let gone = DashProbe::NotServing {
            pid: Some(4242),
            port: 7420,
        };
        let line = "dash liveness: dash - dash on port 7420 (pid 4242) answers that something is \
                    wrong: the record cannot be read (respond: rigger-restore-the-dash)";
        // (the case, the run's events, how long before now the run began, the breadcrumb a minute old)
        let cases = [("done", &done[..], 90), ("begun since", &[], 30)];
        for (case, run_events, began) in cases {
            for (dash, wanted) in [(&unhealthy, vec![line.to_string()]), (&gone, vec![])] {
                let told = detect(&WatchInputs {
                    dash: dash.clone(),
                    now,
                    run_started_at: Some(now - Duration::from_secs(began)),
                    dash_breadcrumb_written_at: Some(now - Duration::from_secs(60)),
                    ..empty_inputs(run_events, &no_heartbeats)
                });
                let told: Vec<String> = told.iter().map(Anomaly::line).collect();
                assert_eq!(told, wanted, "{case}, {dash:?}");
            }
        }
    }

    /// A watch that goes on tells what a dash says is wrong once, again when it says something else,
    /// and also where the line before was that the dash is busy.
    #[test]
    fn a_watch_tells_a_dashs_new_words_and_not_the_same_ones_again() {
        let no_heartbeats = BTreeMap::new();
        let says = |words: &str| DashProbe::Unhealthy {
            pid: None,
            port: 7420,
            words: words.to_string(),
        };
        let busy = DashProbe::Unresponsive {
            pid: None,
            port: 7420,
            window_ms: 750,
        };
        // (what the poll finds, whether it prints)
        let polls = [
            (busy, true),
            (says("no answer"), true),
            (says("no answer"), false),
            (says("cannot be read"), true),
            (DashProbe::Serving, false),
            (says("cannot be read"), true),
        ];
        let mut dedup = Dedup::new();
        for (poll, (dash, prints)) in polls.into_iter().enumerate() {
            let told = detect(&WatchInputs {
                dash,
                ..empty_inputs(&[], &no_heartbeats)
            });
            assert_eq!(dedup.step(told).len(), usize::from(prints), "poll {poll}");
        }
    }

    /// A dash on port 7420 probed `NotServing` (naming `pid`, when a marker recorded one) for a
    /// run that began `run_started_ago` seconds ago with its breadcrumb written
    /// `breadcrumb_ago` seconds ago, `attempted` this run, must be reported as exactly one
    /// `DashNotServing` anomaly whose detail names `detail` (`why`); returned for any further
    /// assertion.
    fn dead_dash_anomaly(
        pid: Option<u32>,
        run_started_ago: u64,
        breadcrumb_ago: u64,
        attempted: bool,
        detail: &str,
        why: &str,
    ) -> Anomaly {
        let now = SystemTime::now();
        let no_heartbeats = BTreeMap::new();
        let inputs = WatchInputs {
            dash: DashProbe::NotServing { pid, port: 7420 },
            run_started_at: Some(now - Duration::from_secs(run_started_ago)),
            dash_breadcrumb_written_at: Some(now - Duration::from_secs(breadcrumb_ago)),
            dash_attempted_this_run: attempted,
            ci: CiProbe::NoRunTip,
            now,
            ..empty_inputs(&[], &no_heartbeats)
        };
        let mut anomalies = detect(&inputs);
        assert_eq!(anomalies.len(), 1, "{why}");
        let a = anomalies.remove(0);
        assert_eq!(a.signal, Signal::DashNotServing);
        assert!(a.detail.contains(detail));
        a
    }

    crate::test_cases! {
        /// The breadcrumb was written AFTER this run began - THIS run's own dash.
        a_dash_marker_naming_a_dead_pid_is_reported: assert!(dead_dash_anomaly(
            Some(424_242),
            60,
            30,
            false,
            "424242",
            "this run's own dead dash is reported",
        )
        .line()
        .contains("rigger-restore-the-dash"));
        /// The marker-absent case (the URL a `rigger run` leaves once it has reaped its dash
        /// and removed its marker - see `DashProbe` docs): a dead port is STILL reported,
        /// with no pid invented. This is the round-3 reject's own root cause
        /// (adv-u69c1r3-watch-once-inherits-marker-absent-blindspot) - before this fix
        /// `NotServing` required a `u32` pid unconditionally, so the caller had nothing to
        /// construct here and had to map this exact shape to `NotRecorded`, the non-anomaly
        /// variant, leaving `rigger watch --once` silently blind for 2 of the 3 real drivers.
        a_dead_dash_url_with_no_marker_is_reported_without_inventing_a_pid: {
            let a = dead_dash_anomaly(None, 60, 30, false, "7420", "a marker-absent dead dash");
            assert!(
                !a.detail.contains("pid ") || a.detail.contains("no pid"),
                "a marker-absent report must never claim a specific pid: {}",
                a.detail
            );
            assert!(a.line().contains("rigger-restore-the-dash"));
        };
        /// Round-8 fix (spec 69, adv-u69c1r7-mint-order-bug-is-structural-not-a-coverage-gap):
        /// the EXACT SAME timestamp shape as the sibling test
        /// `a_dead_marker_predating_this_runs_own_start_is_not_this_runs_anomaly` - a
        /// breadcrumb mtime strictly OLDER than `run_started_at`, which alone would suppress per
        /// the pre-existing fallback comparison. The only difference: `dash_attempted_this_run`
        /// is `true` here - an explicit, run-id-matched fact (in production,
        /// `watch_poll` setting it means `DASH_ATTEMPT_FILE` names THIS exact run, written by
        /// `record_dash_attempt` from `start_run_dashboard`).
        /// This proves the explicit fact WINS over the timestamp fallback: a real per-run
        /// attempt is never suppressed by a stale-looking mtime pair, however that pair arose (a
        /// coarse filesystem clock, a future refactor that reorders the mint relative to the
        /// ensure call, or any other reason the timestamps alone might mislead) - exactly the
        /// robustness round 7's review asked for: a fact, not an inference from wall-clock
        /// order.
        dash_attempted_this_run_overrides_a_breadcrumb_that_looks_like_it_predates_the_run:
            dead_dash_anomaly(
                Some(424_242),
                30,
                60,
                true,
                "424242",
                "an explicit dash_attempted_this_run=true fact must force reporting even when \
                 the mtime fallback alone would suppress",
            );
    }

    /// A `Dedup` fed `a` (when `present`) or nothing each poll of `polls` alerts `a` exactly on
    /// the polls marked `alerts`.
    fn assert_dedup_alerts(a: Anomaly, polls: &[(bool, bool)]) {
        let mut d = Dedup::new();
        for (i, (present, alerts)) in polls.iter().enumerate() {
            let input = if *present { vec![a.clone()] } else { vec![] };
            let expected = if *alerts { vec![a.clone()] } else { vec![] };
            assert_eq!(d.step(input), expected, "poll {i}");
        }
    }

    crate::test_cases! {
        /// Same anomaly, same poll again: suppressed.
        dedup_suppresses_a_persisting_anomaly_at_the_same_magnitude: assert_dedup_alerts(
            Anomaly {
                signal: Signal::Escalated,
                subject: "u".to_string(),
                magnitude: 0,
                detail: "escalated".to_string(),
            },
            &[(true, true), (true, false), (true, false)],
        );
        /// It clears (an empty poll), then recurs: re-alerts fresh, not suppressed as a stale
        /// repeat.
        dedup_re_alerts_a_cleared_and_later_recurring_anomaly: assert_dedup_alerts(
            Anomaly {
                signal: Signal::DashNotServing,
                subject: "dash".to_string(),
                magnitude: 0,
                detail: "dead".to_string(),
            },
            &[(true, true), (false, false), (true, true)],
        );
    }

    /// An otherwise quiet run whose dash probe reads `dash` draws no anomaly.
    fn assert_dash_probe_is_not_an_anomaly(dash: DashProbe) {
        let inputs = WatchInputs {
            run_events: &[],
            now: SystemTime::now(),
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(detect(&inputs).is_empty());
    }

    crate::test_cases! {
        no_dash_ever_recorded_is_not_an_anomaly: assert_dash_probe_is_not_an_anomaly(DashProbe::NotRecorded);
        a_serving_dash_is_not_an_anomaly: assert_dash_probe_is_not_an_anomaly(DashProbe::Serving);
    }

    /// Round-6 fix (round-5 reject cause adv2-u69c1-r5-uphold-sdet-second-run-stale-marker):
    /// a dead marker whose mtime PREDATES this run's own `RunStarted` is an EARLIER run's
    /// leftover breadcrumb, not this run's own dash - `!run.done()` alone (the round-5 fix)
    /// only closes the done-run half of that; this closes the not-done half directly at the
    /// pure `detect` level, mirroring `watch_once_reports_no_dash_anomaly_for_a_fresh_run_
    /// that_inherits_an_earlier_runs_dead_marker` (tests/cli.rs) which drives the identical
    /// shape through the real compiled binary and I/O seam.
    #[test]
    fn a_dead_marker_predating_this_runs_own_start_is_not_this_runs_anomaly() {
        let now = SystemTime::now();
        let inputs = WatchInputs {
            run_events: &[],
            now,
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotServing {
                pid: Some(424_242),
                port: 7420,
            },
            // This run began AFTER the breadcrumb was last written - an earlier run's
            // leftover, never this run's own.
            run_started_at: Some(now - Duration::from_secs(30)),
            dash_breadcrumb_written_at: Some(now - Duration::from_secs(60)),
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(
            detect(&inputs).is_empty(),
            "a breadcrumb written BEFORE this run began must never be reported as this run's \
             own dead dash"
        );
    }

    /// The burden of proof runs toward REPORTING, not suppressing: only a breadcrumb
    /// DEFINITIVELY (both sides known) older than this run's own start is grounds to
    /// suppress. Either side unknown - no run has started yet in this project (the
    /// realistic case: a dash breadcrumb exists but `rigger run` never has, exactly the
    /// shape `watch_once_output_matches_what_restore_the_dash_promises_about_a_dead_
    /// marker`, tests/cli.rs, drives through the real binary), or the breadcrumb's mtime
    /// could not be read - must still report, exactly as Signal 3 always has.
    #[test]
    fn unknown_run_started_at_or_breadcrumb_mtime_still_reports_the_dead_dash() {
        let now = SystemTime::now();
        let ages = BTreeMap::new();

        for (run_started_at, dash_breadcrumb_written_at, case) in [
            (None, None, "both sides unknown - e.g. no run recorded yet"),
            (
                None,
                Some(now),
                "run_started_at unknown, breadcrumb mtime known",
            ),
            (
                Some(now),
                None,
                "breadcrumb mtime unknown, run_started_at known",
            ),
        ] {
            let inputs = WatchInputs {
                run_events: &[],
                now,
                last_event_at: None,
                step_lock_free: true,
                driver_record_left: false,
                relaunched_driver_output: None,
                wave_liveness_ages: &ages,
                dash: DashProbe::NotServing {
                    pid: Some(424_242),
                    port: 7420,
                },
                run_started_at,
                dash_breadcrumb_written_at,
                dash_attempted_this_run: false,
                ci: CiProbe::NoRunTip,
                obligations: &[],
                obligation_age_bound: None,
                questions: &[],
                waiting: &BTreeMap::new(),
            };
            assert_eq!(detect(&inputs).len(), 1, "{case}");
        }
    }

    // --- order_signatures: the shared detector `rigger validate`'s own order-signature
    // advisory (spec 71) also calls, so its own boundary coverage (including the duplicate-
    // revision case below) protects BOTH callers at once, not just this module's. ---

    fn order_sig_ev(stream: &str, position: u64, revision: Revision) -> Event {
        let mut e = ev("Seed", "{}");
        e.stream = stream.to_string();
        e.position = position;
        e.revision = revision;
        e
    }

    /// Two orders coexist per event: position (global, store-assigned, never itself
    /// disordered) and revision (per-stream, also store-assigned). On a healthy stream the
    /// two agree - later position always means higher revision. `order_signatures` walks
    /// `events` (which callers hand it already in POSITION order, exactly as
    /// `EventStore::read_all` returns them) tracking each stream's running maximum revision;
    /// a row whose revision does not exceed that maximum is OUT OF ORDER. Only the rows that
    /// broke the maximum are flagged - a row that only extends it is untouched - and an
    /// unrelated, cleanly-ordered stream interleaved by position draws nothing at all. Row 6
    /// is a DUPLICATE revision (equal to, not less than, the running maximum) - a distinct
    /// corruption shape from a strict decrease: two events can never legitimately share one
    /// revision in the same stream, so `<=` (not `<`) must catch this too.
    #[test]
    fn order_signatures_flags_rows_whose_revision_does_not_exceed_the_streams_running_maximum() {
        let events = vec![
            order_sig_ev("run", 1, 0),
            order_sig_ev("run", 2, 1),
            order_sig_ev("other", 3, 0), // unrelated, clean stream, interleaved by position
            order_sig_ev("run", 4, 2),
            order_sig_ev("run", 5, 1), // OUT OF ORDER: 1 <= running max 2
            order_sig_ev("run", 6, 2), // OUT OF ORDER (duplicate): 2 <= running max 2, still
            order_sig_ev("run", 7, 5), // back in order: 5 > 2
            order_sig_ev("other", 8, 1),
        ];
        let signatures = order_signatures(&events);
        assert_eq!(
            signatures.len(),
            1,
            "only the disordered stream is flagged: {signatures:?}"
        );
        let s = &signatures[0];
        assert_eq!(s.stream, "run");
        assert_eq!(s.rows, 2, "two rows broke the running maximum: {s:?}");
        assert_eq!(s.first_position, 5);
        assert_eq!(s.last_position, 6);
    }

    /// A log where every stream's revisions strictly increase with position - the shape a
    /// correctly functioning append always produces on its own - draws no signature.
    #[test]
    fn order_signatures_is_empty_on_a_cleanly_ordered_log() {
        let events = vec![
            order_sig_ev("run", 1, 0),
            order_sig_ev("other", 2, 0),
            order_sig_ev("run", 3, 1),
            order_sig_ev("other", 4, 1),
            order_sig_ev("run", 5, 2),
        ];
        assert!(
            order_signatures(&events).is_empty(),
            "a cleanly ordered log must draw no signature"
        );
    }

    // --- Signal 6: store integrity (out-of-order tail) ---

    #[test]
    fn an_out_of_order_tail_is_reported_naming_the_stream_and_row_count() {
        let mut events = vec![ev("E", "{}"), ev("E", "{}"), ev("E", "{}")];
        for (i, e) in events.iter_mut().enumerate() {
            e.stream = "s".to_string();
            e.position = (i + 1) as u64;
        }
        // Position order 1,2,3 with revisions 0,3,1: row 3 (revision 1) does not
        // exceed the running max (3) - an out-of-order tail.
        events[0].revision = 0;
        events[1].revision = 3;
        events[2].revision = 1;
        let inputs = WatchInputs {
            run_events: &events,
            now: SystemTime::now(),
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        let anomalies = detect(&inputs);
        assert_eq!(anomalies.len(), 1);
        let a = &anomalies[0];
        assert_eq!(a.signal, Signal::StoreIntegrity);
        assert_eq!(a.subject, "s");
        assert_eq!(a.magnitude, 1);
        assert!(a
            .line()
            .contains("position order and revision order disagree"));
        assert!(a.line().contains(ORDER_SIGNATURE_REPAIR_DOC_REF));
    }

    #[test]
    fn a_cleanly_ordered_log_reports_no_store_integrity_anomaly() {
        let mut events = vec![ev("E", "{}"), ev("E", "{}"), ev("E", "{}")];
        for (i, e) in events.iter_mut().enumerate() {
            e.stream = "s".to_string();
            e.position = (i + 1) as u64;
            e.revision = i as Revision;
        }
        let inputs = WatchInputs {
            run_events: &events,
            now: SystemTime::now(),
            last_event_at: None,
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        assert!(detect(&inputs).is_empty());
    }

    // --- Signal 7 (beyond the skill's five): a red CI check on the run tip ---

    /// A check that failed on the run branch's tip raises `CiRed`, naming the tip, every failed
    /// check and the response, whether or not the run is done - a red tip is what the next
    /// landing builds on. A pending or green CI, a checkout with no run tip, and a CI `gh` could
    /// not read (not installed, not logged in) raise nothing: an unread CI is reported beside
    /// the anomalies, never as one.
    #[test]
    fn a_red_check_on_the_run_tip_raises_ci_red_and_unknown_raises_nothing() {
        let done = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"c"}"#),
        ]);
        let no_heartbeats = BTreeMap::new();
        for events in [&[][..], &done[..]] {
            let detect_with = |ci: CiProbe| {
                detect(&WatchInputs {
                    ci,
                    ..empty_inputs(events, &no_heartbeats)
                })
            };
            let red = detect_with(CiProbe::Red {
                sha: "0123abcd".to_string(),
                checks: vec!["build-test".to_string(), "kurrentdb".to_string()],
            });
            assert_eq!(red.len(), 1, "{red:?}");
            assert_eq!(
                (red[0].signal, red[0].subject.as_str(), red[0].magnitude),
                (Signal::CiRed, "0123abcd", 2)
            );
            let line = red[0].line();
            assert!(
                line.contains("build-test, kurrentdb") && line.contains("gh run view --log-failed"),
                "the line names every failed check and the response: {line}"
            );
            for quiet in [
                CiProbe::Unknown("gh is not installed".to_string()),
                CiProbe::NoRunTip,
                CiProbe::Unpushed,
                CiProbe::Pending,
                CiProbe::Green,
            ] {
                assert!(
                    detect_with(quiet.clone()).is_empty(),
                    "{quiet:?} raises no anomaly"
                );
            }
        }
    }

    // --- Signal 8 (beyond the skill's five): an open obligation past the age bound ---

    /// WATCH RAISES AN OVERDUE OBLIGATION (spec 138): each open obligation older than the declared
    /// age bound raises one `ObligationOverdue`, its id the subject, magnitude 0 and
    /// `obligations::line` the detail. One a second within the bound or at it raises none, and
    /// with no bound declared none is raised however old. The anomalies sort by subject, after
    /// `CiRed`.
    #[test]
    fn an_obligation_past_the_age_bound_raises_one_obligation_overdue_after_ci_red() {
        use crate::obligations::{line, Obligation};
        use crate::test_support::open_obligation;
        let aged = |id: &str, age: u64| open_obligation(id, "s", "operator", age);
        let hour = Some(Duration::from_secs(3600));
        let overdue = |o: &Obligation| Anomaly {
            signal: Signal::ObligationOverdue,
            subject: o.id.clone(),
            magnitude: 0,
            detail: line(o, hour),
        };
        let red = CiProbe::Red {
            sha: "0123abcd".to_string(),
            checks: vec!["build-test".to_string()],
        };
        let ci_red = Anomaly {
            signal: Signal::CiRed,
            subject: "0123abcd".to_string(),
            magnitude: 1,
            detail: "1 check(s) failed on the run tip: build-test".to_string(),
        };
        let none = CiProbe::NoRunTip;
        // (the case, the open obligations, the bound, the CI reading, the anomalies raised)
        let cases = [
            ("nothing open", vec![], hour, none.clone(), vec![]),
            (
                "one a second past the bound",
                vec![aged("o-1", 3601)],
                hour,
                none.clone(),
                vec![overdue(&aged("o-1", 3601))],
            ),
            (
                "one at the bound",
                vec![aged("o-1", 3600)],
                hour,
                none.clone(),
                vec![],
            ),
            (
                "one a second within the bound",
                vec![aged("o-1", 3599)],
                hour,
                none.clone(),
                vec![],
            ),
            (
                "one far past any bound with no bound declared",
                vec![aged("o-1", 999_999)],
                None,
                none.clone(),
                vec![],
            ),
            (
                "several, only those past the bound, by id",
                vec![
                    aged("o-c", 7200),
                    aged("o-b", 3600),
                    aged("o-a", 3601),
                    aged("o-d", 3599),
                ],
                hour,
                none.clone(),
                vec![overdue(&aged("o-a", 3601)), overdue(&aged("o-c", 7200))],
            ),
            (
                "one past the bound beside a red CI check",
                vec![aged("o-1", 3601)],
                hour,
                red,
                vec![ci_red, overdue(&aged("o-1", 3601))],
            ),
        ];
        let no_heartbeats = BTreeMap::new();
        for (case, obligations, bound, ci, expected) in cases {
            let raised = detect(&WatchInputs {
                ci,
                obligations: &obligations,
                obligation_age_bound: bound,
                ..empty_inputs(&[], &no_heartbeats)
            });
            assert_eq!(raised, expected, "{case}");
        }

        let signal = Signal::ObligationOverdue;
        assert_eq!(
            (signal.name(), signal.response()),
            (
                crate::prompt_surface::OBLIGATION_OVERDUE_SIGNAL,
                crate::prompt_surface::OBLIGATION_OVERDUE_RESPONSE
            ),
            "the name and response are the registry's"
        );
        assert_eq!(
            overdue(&aged("o-1", 3601)).line(),
            "obligation overdue: o-1 - 3601s o-1 OVERDUE operator: s (why: r; closes: c) \
             (respond: do what it owes, then emit a `DecisionMade` whose `supersedes` names it, or \
             answer an ask by the command its `closes` gives)"
        );
    }

    // --- Signal 9 (beyond the skill's five): an open question about the run's spec ---

    /// WHAT CHANGES ON A QUESTION IS NEWS (spec 201): a streaming watch prints an open question
    /// once, again for each "I don't know" said to it, that line naming who said it, again when it
    /// is restated, with its new words, again for each claim made on it (spec 202), and again when it is
    /// handed to the owner (spec 241).
    #[test]
    fn a_streaming_watch_prints_an_open_question_again_for_each_thing_recorded_to_it() {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::questions::{one_line, open};
        use crate::test_support::{
            a_harm, asking_about, claiming, ev_value, handing_over, not_knowing,
        };
        let mut log = vec![ev_value(
            TYPE_DECISION_MADE,
            asking_about("q-1", "specs/x.md"),
        )];
        let mut dedup = Dedup::new();
        let no_heartbeats = BTreeMap::new();
        let unsure = |id: &str| Some(not_knowing(id, "q-1"));
        let mut restated = asking_about("q-1", "specs/x.md");
        restated["summary"] = serde_json::json!("wait longer?");
        // (the record made before the poll, whether the poll prints the question)
        let polls = [
            (None, true),
            (None, false),
            (unsure("a-1"), true),
            (None, false),
            (Some(restated), true),
            (None, false),
            (unsure("a-2"), true),
            (Some(claiming("c-1", "q-1", a_harm())), true),
            (None, false),
            (Some(handing_over("h-1", "q-1", "only he knows")), true),
            (None, false),
        ];
        for (n, (recorded, prints)) in polls.into_iter().enumerate() {
            log.extend(recorded.map(|payload| ev_value(TYPE_DECISION_MADE, payload)));
            let questions = open(&log);
            let printed = dedup.step(detect(&WatchInputs {
                questions: &questions,
                ..empty_inputs(&[], &no_heartbeats)
            }));
            let details: Vec<String> = printed.into_iter().map(|raised| raised.detail).collect();
            let expected: Vec<String> = questions.iter().filter(|_| prints).map(one_line).collect();
            assert_eq!(details, expected, "poll {n}");
        }
    }

    /// WATCH RAISES EVERY OPEN QUESTION (spec 201): each question given raises one `QuestionOpen`,
    /// its id the subject, its magnitude how often it was restated, answered "I don't know" or
    /// claimed on, 0 here, and the question on one line the detail, whatever its age, the age bound declared or not and the run finished or not, after every other signal and by
    /// id.
    #[test]
    fn each_open_question_raises_one_line_after_every_overdue_obligation_and_never_overdue() {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::questions::{asked, one_line};
        use crate::test_support::{asking_about, ev_value, open_obligation};
        let ask = |id: &str| ev_value(TYPE_DECISION_MADE, asking_about(id, "specs/x.md"));
        let questions = asked(&[ask("q-2"), ask("q-1")]);
        let raised_for = |q: &crate::questions::Asked| Anomaly {
            signal: Signal::QuestionOpen,
            subject: q.id.clone(),
            magnitude: 0,
            detail: one_line(q),
        };
        let expected = [raised_for(&questions[1]), raised_for(&questions[0])];
        let done = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(
                ledger::TYPE_UNIT_INTEGRATED,
                r#"{"id":"u1","commit":"abc"}"#,
            ),
        ]);
        let no_heartbeats = BTreeMap::new();
        for run in [&[][..], &done[..]] {
            for bound in [None, Some(Duration::from_secs(1))] {
                let raised = detect(&WatchInputs {
                    questions: &questions,
                    obligation_age_bound: bound,
                    ..empty_inputs(run, &no_heartbeats)
                });
                assert_eq!(raised, expected, "under {bound:?}");
            }
        }

        let owed = open_obligation("z", "s", "operator", 3601);
        let signals: Vec<Signal> = detect(&WatchInputs {
            questions: &questions[..1],
            obligations: &[owed],
            obligation_age_bound: Some(Duration::from_secs(3600)),
            ..empty_inputs(&[], &no_heartbeats)
        })
        .into_iter()
        .map(|raised| raised.signal)
        .collect();
        assert_eq!(signals, [Signal::ObligationOverdue, Signal::QuestionOpen]);
        assert_eq!(
            raised_for(&questions[1]).line(),
            format!(
                "open question: q-1 - {} (respond: {})",
                one_line(&questions[1]),
                prompt_surface::QUESTION_OPEN_RESPONSE
            )
        );
    }

    // --- The seeded multi-anomaly scenario (spec 69 Done-when's own combination) ---

    #[test]
    fn a_store_seeded_with_a_multi_result_spawn_an_escalated_unit_reject_recurrence_three_and_an_out_of_order_tail_prints_one_line_each(
    ) {
        let mut run_events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-fail","attempts":1,"cause":"gate:fmt"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-fail","attempts":2,"cause":"gate:fmt"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            ev(
                ledger::TYPE_UNIT_FAILED,
                r#"{"id":"u-fail","attempts":3,"cause":"gate:fmt"}"#,
            ),
            ev(
                spawn::TYPE_SPAWN_RESULT,
                r#"{"id":"u-stall/implementer#0"}"#,
            ),
            ev(
                spawn::TYPE_SPAWN_RESULT,
                r#"{"id":"u-stall/implementer#0"}"#,
            ),
            ev(
                spawn::TYPE_SPAWN_RESULT,
                r#"{"id":"u-stall/implementer#0"}"#,
            ),
        ]);
        // An out-of-order tail in the run itself: rows a stale writer reissued at revisions
        // behind the run's head.
        let mut ooo = vec![ev("E", "{}"), ev("E", "{}"), ev("E", "{}")];
        for (i, e) in ooo.iter_mut().enumerate() {
            e.stream = "run".to_string();
            e.position = (100 + i) as u64;
        }
        ooo[0].revision = 100;
        ooo[1].revision = 105;
        ooo[2].revision = 102;
        run_events.extend(ooo);

        let inputs = WatchInputs {
            run_events: &run_events,
            now: SystemTime::now(),
            last_event_at: run_events.last().map(|e| e.recorded_at),
            step_lock_free: true,
            driver_record_left: false,
            relaunched_driver_output: None,
            wave_liveness_ages: &BTreeMap::new(),
            dash: DashProbe::NotRecorded,
            run_started_at: None,
            dash_breadcrumb_written_at: None,
            dash_attempted_this_run: false,
            ci: CiProbe::NoRunTip,
            obligations: &[],
            obligation_age_bound: None,
            questions: &[],
            waiting: &BTreeMap::new(),
        };
        let anomalies = detect(&inputs);
        let signals: Vec<Signal> = anomalies.iter().map(|a| a.signal).collect();
        assert_eq!(
            signals,
            vec![
                Signal::Escalated,
                Signal::RejectRecurrence,
                Signal::FrontierStall,
                Signal::StoreIntegrity,
            ]
        );
        assert!(anomalies.iter().all(|a| !a.line().is_empty()));
        run_events.clear(); // silence an unused-mut warning on some toolchains
        let _ = run_events;
    }

    // --- Dedup ---

    #[test]
    fn dedup_re_alerts_when_the_magnitude_increments() {
        let mut d = Dedup::new();
        let at = |n: u32| Anomaly {
            signal: Signal::RejectRecurrence,
            subject: "u".to_string(),
            magnitude: n,
            detail: format!("#{n}"),
        };
        assert_eq!(d.step(vec![at(3)]), vec![at(3)]);
        assert!(d.step(vec![at(3)]).is_empty());
        // The churn count climbed: re-alert.
        assert_eq!(d.step(vec![at(4)]), vec![at(4)]);
        assert!(d.step(vec![at(4)]).is_empty());
    }

    /// One streaming `Dedup` fed what `detect` raises at each poll prints each dead-driver line
    /// the first poll it appears, though all three share one signal and subject: the stopped
    /// line's magnitude 1 differs from the record left's 0, and the quiet hour's 0 differs from
    /// the stopped line's 1, so a switch either way prints. An unchanged stopped line does not.
    #[test]
    fn dedup_prints_each_dead_driver_line_the_first_poll_it_appears() {
        let events = positioned(vec![ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#)]);
        let ages = every_heartbeat_stale();
        let now = SystemTime::now();
        let hour_quiet = now - Duration::from_secs(4000);
        let output = Path::new("/p/.rigger/driver.out");
        // Each step: whether a record is left, the relaunched driver's output, when the run last
        // wrote, and what the dedup prints.
        let steps = [
            (true, None, now, vec![dead_driver(DRIVER_RECORD_LEFT, 0)]),
            (
                false,
                Some(output),
                now,
                vec![dead_driver(&stopped_relaunch(output), 1)],
            ),
            (false, Some(output), now, vec![]),
            (false, None, hour_quiet, vec![dead_driver(QUIET_HOUR, 0)]),
        ];
        let mut dedup = Dedup::new();
        for (step, (left, relaunched, last, printed)) in steps.into_iter().enumerate() {
            let inputs = WatchInputs {
                last_event_at: Some(last),
                driver_record_left: left,
                relaunched_driver_output: relaunched,
                ..empty_inputs(&events, &ages)
            };
            assert_eq!(dedup.step(detect(&inputs)), printed, "step {step}");
        }
    }
}
