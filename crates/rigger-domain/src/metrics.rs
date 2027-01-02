//! Operator metrics, projected from the conductor's event log.
//!
//! This is a third CQRS read-model over the one append-only event stream, beside
//! [`crate::ledger`] (durable run state) and [`crate::contextgraph`] (the
//! knowledge graph). It answers a distinct question - *is the implement -> review
//! loop earning its cost?* - by folding an ordered `&[Event]` slice into a
//! [`Metrics`] summary: first-pass yield, per-gate remediation counts, escalation
//! rate, and review approve/reject counts.
//!
//! Like the other projections it is a pure replay: [`project`] mirrors
//! [`crate::ledger::project`], applies each event in order, and ignores unknown or
//! malformed events so the same shared log can feed all three read-models. It
//! single-sources the event-type *vocabulary* (it imports the `TYPE_*` constants of [`crate::ledger`] and
//! [`crate::contextgraph::TYPE_GATE_VERDICT`] rather than re-declaring them); the wire
//! *payload* structs in those modules are private, so the few fields this fold
//! needs are decoded locally with [`field_str`] / [`GateVerdictView`].
//!
//! # Review approve/reject classification
//!
//! A unit's review outcome is read off the conductor's three review paths:
//!
//! - **Per-unit review** (`run_single_stage`): the conductor emits a `verified`
//!   `UnitStatus` once the gates pass, *then* runs the adjudicator. An approve
//!   integrates; a reject loops back into `UnitFailed` with no intervening
//!   `reviewed`. So a per-unit reject is detected by `verified`-then-`UnitFailed`,
//!   and a gate failure (which never emits `verified`) is correctly not counted.
//! - **Fan-out / standalone review** (`run_fan_out_review_loop`): this path emits
//!   `reviewed` on approve but only a bare `UnitFailed` on reject, with **no
//!   `verified`**. There is no per-unit cause discriminator on `UnitFailed`, so a
//!   fan-out reject is inferred from the unit's `UnitStarted` carrying an **empty
//!   `agent`** (the necessary condition for `is_fan_out`).
//! - **Speculation candidates** (`run_speculation`): a first-green-wins group defers
//!   the winner's `verified`/`reviewed` and emits nothing for a losing lane's
//!   lifecycle - a rejected candidate cannot ride a `verified`+`UnitFailed` pair
//!   without folding the shared unit out of `Fresh` and mis-routing a resume. So an
//!   adjudicator-rejected candidate instead rides a fold-neutral
//!   [`STATUS_SPECULATION_REJECTED`] `UnitStatus` marker (not a `ledger::Status`, so
//!   the ledger fold ignores it) that this fold counts DIRECTLY as one review reject.
//!   It is an EXACT signal (the conductor emits it only on an adjudicator reject), not
//!   the lossy empty-`agent` heuristic, and being an in-process `UnitStatus` it
//!   survives on a live driver - unlike the adjudicator `SpawnResult`, which only an
//!   out-of-process driver records.
//!
//! The empty-`agent` signal is a **lossy heuristic, not an exact classifier**: an
//! empty agent is *necessary* for a fan-out / review-only stage but not
//! *sufficient*. A non-fan-out stage may also be authored with an empty `agent`
//! (config validation never requires one) and run real code gates; its bare
//! gate-failure `UnitFailed` then has the same shape as a review reject and is
//! counted as one. This **known, accepted false positive** is the price of the
//! conductor not stamping a cause on `UnitFailed`; an exact split would need a
//! `cause` field on the producer, which is out of this read-model's scope. The
//! regression test `agentless_gate_failure_is_counted_as_a_review_reject_known_false_positive`
//! pins the trade-off. The approve count (`reviewed`) is exact.
//!
//! A unit's **meeting** (spec 234) is read from the run's record too ([`MeetingCounts`]). An
//! attempt that held one is a review reject only where its `UnitFailed` names the reject as its
//! cause ([`CAUSE_REJECT`]): a change the builder left red there fails the attempt on a gate.
//! How a meeting ended has one rule ([`meeting_ends`]), which gives each end to its own attempt's.
//!
//! Reject counts are reported in **aggregate only**. The spec allows splitting
//! rejects by flagging tier *where the actor metadata makes it derivable*, but the
//! conductor stamps no `META_ACTOR` on either `UnitFailed` emit site (both route
//! through `emit_with_actor("")`), so a per-tier split would be permanently empty
//! on any real log - the spec's "otherwise report the aggregate" applies.
//!
//! # Review-quality attribution across the two driver paths
//!
//! The actor-keyed review-quality folds - **finding survival**, **adversary
//! precision**, and the **per-tier cost-per-upheld** - join two signals that must
//! meet on ONE log: a finding's *attribution* (who raised it) and the adjudicator's
//! *verdict* (which findings it upheld, recorded as its `SpawnResult`). Those signals
//! reach the log by different mechanisms on the two drivers, so attribution is carried
//! the SAME way on both:
//!
//! - **In-process (the cli driver):** that driver records **no**
//!   adjudicator `SpawnResult` (the verdict gates the stage in-memory). So `upheld` is
//!   0 on this path - the `raised` and overlap signals are exact, but a finding's
//!   survival cannot be computed without a recorded verdict. This is a real per-driver
//!   limitation, not a defect: the render discloses it (an all-zero-upheld panel over a
//!   run with findings but no recorded verdicts is this path, not reviewer failure).
//! - **Out-of-process (`rigger run`'s headless host):** the
//!   reviewer runs as its own process and emits its finding through `rigger_emit` or
//!   `rigger emit`, which stamp no `META_ACTOR`; the adjudicator's verdict IS recorded, as
//!   the `SpawnResult` the host records from the session's stream or `rigger result` writes. So the
//!   finding's own **`by`** field is the attribution, and the conductor's `review_protocol` makes
//!   every out-of-process reviewer carry its ROLE token there. On THIS path attribution and the
//!   verdict co-occur, so all three folds produce real values - which is the single production path
//!   the folds are measured on (see `courier_path_single_log_feeds_all_three_actor_keyed_folds`).
//!
//! Carrying the reviewer's **role token** (`lens:<agent-id>` / `adversary`, with a `@k` suffix
//! from a kind's second step on, the same [`crate::spawn::spawn_id`] role the per-tier
//! `SpawnResult` cost fold reads) as BOTH the emit callback's `META_ACTOR` and the out-of-process
//! `by` means a finding is attributed one single way regardless of which driver recorded it -
//! not two reconciled schemes.
//!
//! There remains a THIRD way an upheld numerator goes unfed even when a verdict IS
//! recorded: the adjudicator upholds a finding id that carries no attribution on THIS
//! log - a pre-contract finding emitted without a `by` token, or a historical / cross-log
//! id the current slice never saw raised. The empty-actor sentinel in the finalize pass
//! drops those from every per-actor fold (they key on no actor), so an aggregate store can
//! record a verdict AND raised findings yet fold zero upheld per actor. That drop is
//! counted as [`ReviewQuality::upheld_unattributed`] and the render discloses it, so an
//! all-zero-upheld panel with `adjudications > 0` is never misread as "the review tier
//! upheld nothing" when the truth is "the upheld findings were unattributed here".

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contextgraph::query::referenced_id;
use crate::contextgraph::{META_ACTOR, TYPE_GATE_VERDICT, TYPE_REVIEW_FINDING};
use crate::eventstore::{Event, META_REPLAY_KEY};
use crate::ledger::{
    CAUSE_REJECT, CAUSE_UNANSWERED, MISSING, STATUS_ANSWERED, STATUS_CHECKS_START,
    STATUS_SPECULATION_UNJUDGED, TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::run::accounts::settlers;
use crate::run::live::run_of_each;
use crate::run::stamp::clone_of;
use crate::run::{META_RUN_ID, TYPE_RUN_STARTED};
use crate::spawn::{
    attempt_of, latest_results_lenient, review_step_of, spawn_role, tokens_of, turn_of, unit_of,
    verdict_approves, ReviewKind, SpawnEvent, SpawnRequest, SpawnResult, ROLE_ADJUDICATOR,
    TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};

// The following consts and the two partition functions below moved here from
// `conductor.rs` (spec 93, criterion 1): they are audit-metadata vocabulary and pure
// partition logic this (declared `core`) module reads/calls directly, so they cannot
// stay behind a module that also depends on `AgentDriver`/`EventStore`. `conductor.rs`
// re-exports each one (`pub use crate::metrics::X;`), so every existing
// `conductor::X` call site is unchanged.

/// A unit's computed two-view blast radius, recorded as PURE AUDIT (spec 16 unit 3,
/// architecture 5.5.9). It carries the unit, the `precise` seed view, the uncapped
/// `safe`-superset view scheduling and tier-routing key on, the grounder's `index_stamp`
/// provenance, and `partitioned`, whether the unit's stage asks for a `by-blast-radius`
/// partition (absent from logs recorded before it) - emitted on EVERY structural-grounding path
/// including the empty-radius fail-safe, so "why the full panel?" is always answerable and the
/// wave-level parallelism-retention metric (`metrics::project`) is reconstructable from the log.
/// It adds no graph node/edge: the context-graph projector matches no fold arm for it and so
/// ignores it idempotently. It rides ONLY when a STRUCTURAL grounder is active (a non-empty
/// `index_stamp`); a `grep` or `nop` grounder emits nothing new and stays byte-for-byte
/// unchanged. This is the ONE new event type the spec authorizes.
pub const TYPE_BLAST_RADIUS_COMPUTED: &str = "BlastRadiusComputed";

/// The metadata key carrying the REQUESTED model ALIAS on a spawn's recorded unit events
/// (spec 05 line 52). It is the alias the agent was spawned with, its persona's or one chosen
/// for it (the same value that rides the [`SpawnRequest`](crate::spawn::SpawnRequest)),
/// copied here onto the ledger unit-lifecycle events the conductor emits FOR that spawn -
/// UnitStarted and the green/verified/reviewed statuses - so every spawn's events name the
/// model that was asked for, not only the request event. Stamped as metadata (never a new
/// event type, per spec 05's Global constraints); folds and projections ignore it, exactly
/// like [`contextgraph::META_ACTOR`](crate::contextgraph::META_ACTOR).
pub const META_MODEL_ALIAS: &str = "model_alias";

/// The metadata key carrying the RESOLVED model id a spawn's session started on (spec 05
/// line 52). Unlike the requested [`META_MODEL_ALIAS`], the resolved id is known only
/// AFTER the agent runs: the headless host reads it off the session's stream (see
/// [`spawn::META_RESOLVED_MODEL`](crate::spawn::META_RESOLVED_MODEL)), it lands in the spawn's
/// [`SpawnResult`](crate::spawn::SpawnResult) `meta`, the driver surfaces it on
/// `AgentResult::resolved_model`, and the conductor copies it here onto the unit events it
/// emits once it has consumed that spawn's result (green/verified for the implementer,
/// reviewed for the adjudicator). Empty (and so omitted) when none was reported.
pub const META_MODEL_RESOLVED: &str = "model_resolved";

/// The metadata key carrying the WORKTREE HEAD sha the review tiers judged (spec 11,
/// unit 1). Stamped on the review-boundary events - the `verified` status, the
/// review-reject `UnitFailed`, and the `reviewed` status - mirroring the commit sha
/// [`ledger::TYPE_UNIT_INTEGRATED`](crate::ledger::TYPE_UNIT_INTEGRATED) already carries, so the metrics fold can tell a
/// genuine reject-then-approve-on-NEW-code from a flip-flop (two verdicts on the SAME
/// sha = reviewer noise). Like [`META_MODEL_ALIAS`] it is audit metadata on events that
/// already exist - no new event type (spec 11's Global constraints) - so folds and
/// projections ignore it. Empty (and so omitted) on a repo-less run with no worktree.
pub const META_WORKTREE_SHA: &str = "worktree_sha";

/// The `UnitStatus.status` token a REVIEW-REJECTED speculation candidate carries (spec 13,
/// unit 3). Like `STATUS_SPECULATION_CANCELLED` it is deliberately NOT a [`ledger::Status`](crate::ledger::Status)
/// variant, so the LEDGER fold leaves the shared unit's real status untouched - driven by the
/// WINNER's lifecycle, or the group's escalation. A rejected candidate must never fold the
/// unit out of `Fresh`, which would mis-route a resume of the still-racing group onto the
/// canonical lane (the resume hazard the winner-status deferral is built to avoid). UNLIKE the
/// cancelled marker, the METRICS fold DOES count it: it is the in-process review-reject signal
/// that makes an adjudicator-rejected candidate visible to the spec-11 review-quality fold
/// exactly as the single-lane `verified`-then-`UnitFailed` pair is, WITHOUT a resume-corrupting
/// lifecycle status (addresses adv-u13-speculation-losers-invisible-to-review-metrics). The CLAIM
/// fold ([`crate::questions::asked`]) reads it too, with the `attempt` it carries: a lane counted
/// lost is never reviewed again, so its review is over for the claims made in it (spec 202). It is
/// recorded IN-PROCESS by the conductor (like every `UnitStatus`), so it survives on a live
/// driver - unlike the adjudicator `SpawnResult` verdict, which only the out-of-process path
/// records (adj-u1-verdict-reject-disjoint-attribution), so a fold keyed on that would be
/// always-zero in production.
pub const STATUS_SPECULATION_REJECTED: &str = "speculation-rejected";

/// The `UnitStatus.status` token of the mark that a speculation lane's meeting settled (spec 234),
/// which approves its work with no adjudicator's verdict on record: the lane's `reviewed` waits until it
/// wins, and a lane brought back before that reads here that it was approved. The ledger fold ignores
/// it; by it the meeting of the attempt its replay key names ended settled ([`meeting_ends`]).
pub const STATUS_MEETING_SETTLED: &str = "meeting-settled";

/// Whether `mark`, the data of a `UnitStatus`, counts the lane at its `attempt` lost in its review, which is
/// then never run again: its adjudicator did not approve it ([`STATUS_SPECULATION_REJECTED`]), or nobody
/// ruled on it ([`STATUS_SPECULATION_UNJUDGED`]).
pub(crate) fn loses_a_lane(mark: &Value) -> bool {
    [STATUS_SPECULATION_REJECTED, STATUS_SPECULATION_UNJUDGED]
        .iter()
        .any(|lost| mark["status"] == *lost)
}

/// Whether two units' safe-superset radii CONFLICT - the ONE co-scheduling rule (§3.2, §8): they
/// share a file, or either is EMPTY. An empty radius is a TOTAL grounding miss, the worst
/// unassessable case, and the whole hazard this rule exists to prevent is co-scheduling two units
/// that touch a file the grounding failed to surface - so an empty radius conflicts with every
/// other radius (the same fail-safe stance `route_review_tier` takes: empty -> full panel). A hub
/// symbol needs no rule of its own: its whole neighborhood is already in its safe view. The
/// conductor's wave scheduling and [`partition_by_blast_radius`] (the retention metric's
/// partition) both decide through this, so the live schedule and the metric never drift.
pub fn radii_conflict(a: &[String], b: &[String]) -> bool {
    if a.is_empty() || b.is_empty() {
        return true;
    }
    let taken: HashSet<&str> = a.iter().map(String::as_str).collect();
    b.iter().any(|f| taken.contains(f.as_str()))
}

/// A `BlastRadiusComputed` audit event's `(unit, safe files)`, or `None` for any other event or
/// one with no unit id. The retention fold and the conductor's wave scheduling both read a unit's
/// radius through it, so the schedule and the metric read the same recorded radius.
pub fn recorded_radius(e: &Event) -> Option<(String, Vec<String>)> {
    radius_view(e, "safe")
}

/// The files the same event records the unit as naming: its `(unit, files)`, the `precise` ones its
/// own criteria name, then those its planner `named` for it, each once, without the ones it only
/// might touch. A record from before planners' files were recorded holds none of the latter.
pub fn named_files(e: &Event) -> Option<(String, Vec<String>)> {
    let (unit, mut files) = radius_view(e, "precise")?;
    let (_, named) = radius_view(e, "named")?;
    for file in named {
        if !files.contains(&file) {
            files.push(file);
        }
    }
    Some((unit, files))
}

/// The ONE decoder of a recorded radius: the unit and the files `view` holds.
fn radius_view(e: &Event, view: &str) -> Option<(String, Vec<String>)> {
    if e.type_ != TYPE_BLAST_RADIUS_COMPUTED {
        return None;
    }
    Some((field_str(e, "id")?, field_str_vec(e, view)))
}

/// Greedily group stage names into batches no two members of which [`radii_conflict`] (§3.2,
/// §8). `items` pairs each stage name with the files of its safe radius. A stage joins the FIRST
/// existing batch it conflicts with no member of; otherwise it opens a new batch - so an EMPTY
/// radius always takes its own batch. Deterministic: `items` is consumed in order and batches
/// keep insertion order, so a stable input yields a stable partition.
pub fn partition_by_blast_radius(items: &[(String, Vec<String>)]) -> Vec<Vec<String>> {
    let mut batches: Vec<Vec<usize>> = Vec::new();
    for (i, (_, files)) in items.iter().enumerate() {
        match batches
            .iter_mut()
            .find(|batch| batch.iter().all(|&j| !radii_conflict(files, &items[j].1)))
        {
            Some(batch) => batch.push(i),
            None => batches.push(vec![i]),
        }
    }
    batches
        .into_iter()
        .map(|batch| batch.into_iter().map(|i| items[i].0.clone()).collect())
        .collect()
}

/// The tier a review spawn belongs to, recovered from its deterministic
/// [`spawn_id`](crate::spawn::spawn_id) `{unit}/{role}#{attempt}` (a retry id may add a
/// `~retryN` suffix, which is trimmed here). Returns the tier label the fold keys cost
/// under - [`ReviewKind::tier`], so every step of a kind is that kind's - or `None` for a
/// spawn whose role is no review token (the implementer, a spelling
/// [`review_step_of`] refuses).
fn review_tier(spawn_id: &str) -> Option<&'static str> {
    review_step_of(spawn_role(spawn_id)).map(|(kind, _)| kind.tier())
}

/// The tier a finding's ACTOR belongs to for cost/precision accounting: an adversary-kind
/// role token, bare or stepped, is the adversary tier; every other finding-raising actor is
/// a lens (the adjudicator raises no findings). Single-sources the lens-vs-adversary split
/// the per-tier cost and adversary-precision folds share.
fn actor_tier(actor: &str) -> &'static str {
    match review_step_of(actor) {
        Some((ReviewKind::Adversary, _)) => crate::spawn::TIER_ADVERSARY,
        _ => crate::spawn::TIER_LENS,
    }
}

/// Pass/fail tallies for one gate id across a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GateCounts {
    /// `GateVerdict` events with `pass:true` (legacy artifact-tagged ones excluded).
    pub pass: u64,
    /// `GateVerdict` events with `pass:false` - the remediation signal.
    pub fail: u64,
}

impl GateCounts {
    /// Total real gate runs recorded for this gate.
    pub fn total(&self) -> u64 {
        self.pass + self.fail
    }
}

/// What the meetings of pieces did (spec 234). A meeting is one attempt of one piece in which a
/// turn was asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeetingCounts {
    /// Meetings held.
    pub held: u64,
    /// Of those, the ones that settled, with no decider called.
    pub settled: u64,
    /// Of the settled ones, those in which the builder changed the code.
    pub changed: u64,
    /// Meetings whose decider was called.
    pub decided: u64,
    /// Turns that recorded words, over all the meetings.
    pub turns: u64,
}

/// The operator-facing metrics for one run, folded from the event log.
///
/// Percentages (`first_pass_yield`, `escalation_rate`) are derived on demand
/// rather than stored, so the struct stays a plain count aggregate. It derives
/// [`PartialEq`] but not [`Eq`], because `parallelism_retention` is an
/// `Option<f64>` (a ratio, not a count) and `f64` is not [`Eq`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Metrics {
    /// Distinct units that emitted a `UnitStarted` (deduplicated across resumes).
    pub units_started: u64,
    /// Units that reached `Integrated` with no failed attempt for their id - a clean
    /// first pass. The numerator of first-pass yield. "Failed" here is any `UnitFailed`
    /// OR a rejected speculation candidate (the [`STATUS_SPECULATION_REJECTED`] marker):
    /// a first-green-wins unit whose review rejected one candidate is not a clean pass,
    /// exactly as a single-lane unit that rejected then re-implemented is not.
    pub first_pass_clean: u64,
    /// Per-gate pass/fail tallies, excluding the legacy artifact-tagged `GateVerdict`s
    /// older logs hold. Sorted by gate id (`BTreeMap`) for stable reporting.
    pub gates: BTreeMap<String, GateCounts>,
    /// Distinct units that emitted `UnitEscalated`. The numerator of the
    /// escalation rate.
    pub units_escalated: u64,
    /// Reviews that approved: a `reviewed` `UnitStatus` (exact count).
    pub review_approve: u64,
    /// Reviews that rejected and looped back into `UnitFailed` without
    /// integrating on that attempt. Aggregate only.
    ///
    /// Detected on all three conductor review paths: the per-unit path arms on a
    /// `verified` `UnitStatus` then counts a `UnitFailed`-while-armed; the
    /// fan-out / review-only path is inferred from an empty-`agent` `UnitStarted`
    /// then a `UnitFailed`; a rejected speculation candidate rides an exact
    /// [`STATUS_SPECULATION_REJECTED`] marker counted directly. The fan-out signal is
    /// **lossy** - see the module doc for the known/accepted false positive (an
    /// agentless gated stage's bare gate failure).
    pub review_reject: u64,
    /// What the meetings did; all zero on a record that holds none.
    pub meetings: MeetingCounts,
    /// The spec-11 unit-1 review-QUALITY telemetry (is the review tier RIGHT, not just
    /// how often it rejects), folded from the sha-stamped review-boundary events, the
    /// `ReviewFinding`s the tiers raise, and the adjudicator `SpawnResult` verdicts.
    pub review_quality: ReviewQuality,
    /// The runtime PARALLELISM-RETENTION metric (spec 16 unit 3, architecture 5.5.9), derived
    /// from the `BlastRadiusComputed` audit events: the share of grounded units that STAY
    /// co-schedulable (land in a partition batch with a peer) once each unit's safe-superset
    /// radius is partitioned by the SAME [`radii_conflict`] rule the conductor's wave scheduling
    /// runs. It is a RUN-WIDE estimate
    /// over all units' latest radii, not a per-wave reconstruction (the audit carries no wave
    /// id), so it reads how PACKABLE the fleet's radii are rather than any one wave's exact
    /// batching. `None` when no `BlastRadiusComputed` event was recorded (a `grep` or
    /// `nop` grounder emits none, so the metric is absent rather than a spurious `1.0`). An
    /// all-empty (fully unassessable) fleet reads `0.0`, never the fail-open `1.0` an
    /// empty-collapses partition would report.
    pub parallelism_retention: Option<f64>,
    /// The grounded units [`parallelism_retention`](Metrics::parallelism_retention) measured over
    /// (each unit's latest recorded radius), so a reading states its own denominator.
    pub grounded_units: u64,
    /// How many of those [`grounded_units`](Metrics::grounded_units) have an EMPTY radius - a
    /// criterion naming no code, which the partition runs alone, so it lowers the retention by
    /// construction.
    pub empty_radii: u64,
    /// Whether a declared `by-blast-radius` partition held the grounded units apart, from the
    /// radii's `partitioned` field: `Some(true)` when any recorded radius was taken under one,
    /// `Some(false)` when radii record the field and none was, and `None` when no radius records
    /// it (a log from before the field), which reports as before.
    pub partitioned: Option<bool>,
    /// Per-agent wall-clock duration aggregates (spec 61, SPAWN TIMING), keyed by the spawn's
    /// ROLE token ([`spawn_role`], e.g. `"implementer"`, `"adversary"`, `"lens:sdet"`) - the SAME
    /// per-agent breakdown the review-tier cost fold uses, but covering EVERY recorded spawn
    /// role, not only the review tiers. Each recorded [`TYPE_SPAWN_REQUESTED`] is paired with its
    /// [`TYPE_SPAWN_RESULT`] by `(run, spawn id)` - NEVER by the bare spawn id, since
    /// [`crate::spawn::spawn_id`] carries no run component and this project namespace routinely
    /// reuses spawn ids across independent runs (a re-proposed or relaunched unit). The run is the
    /// one each event belongs to ([`run_of_each`]): the run it names, else the one it stands in,
    /// so a request that names its run pairs with a result from before the stamps that names
    /// none. A request with no recorded result in its run (a dead worker) - or
    /// whose paired result yields a non-positive duration (see
    /// [`unpaired_spawns`](Metrics::unpaired_spawns)) - contributes to no entry here and is
    /// counted there instead: a fabricated, cross-run, or zero-or-negative duration never enters a
    /// mean. Sorted by role for stable reporting.
    pub spawn_timing: BTreeMap<String, SpawnTiming>,
    /// Recorded spawn requests excluded from every [`spawn_timing`](Metrics::spawn_timing)
    /// aggregate (spec 61, SPAWN TIMING), for either of two reasons:
    ///   - **no matching result** on this slice in the SAME run - a dead/unanswered
    ///     worker (or a request whose only same-id result belongs to a DIFFERENT run, which
    ///     the `(run, spawn id)` pairing key makes unpairable by construction - a
    ///     cross-run id collision can never synthesize a bogus duration under `rigger stats
    ///     --all`);
    ///   - **a paired result with a non-positive duration** - SUSPECT, not a real measurement:
    ///     either the request and result landed in the same store-append batch (an exact zero,
    ///     since the store stamps one `recorded_at` per batch) or the result was recorded before
    ///     its request (clock skew / a replayed re-record).
    ///
    /// Reported here as its own count, so neither a stalled spawn, a cross-run collision, nor a
    /// suspect zero-or-negative reading can masquerade as a real duration measurement.
    pub unpaired_spawns: u64,
    /// What the spawns' results report of the tokens they spent.
    pub tokens: RunTokens,
}

/// The token figures of the latest result of each spawn of each run (spec 324).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RunTokens {
    /// The sum of the figures ([`tokens_of`]) those results give.
    pub sum: u64,
    /// How many of them give one.
    pub reported: u64,
    /// How many of them there are.
    pub results: u64,
}

impl Metrics {
    /// How many spawn requests were folded, a request recorded again counted once: those paired with
    /// their result and those that are not ([`Metrics::unpaired_spawns`]).
    pub fn spawns_requested(&self) -> u64 {
        let paired: u64 = self.spawn_timing.values().map(|timing| timing.count).sum();
        paired + self.unpaired_spawns
    }
}

/// One spawn role's wall-clock duration aggregate (spec 61, SPAWN TIMING): how many recorded
/// spawns paired a [`TYPE_SPAWN_REQUESTED`] to its [`TYPE_SPAWN_RESULT`] by id under this role,
/// and their summed duration. The mean is derived on demand ([`SpawnTiming::mean`]), never
/// stored, mirroring how the rest of [`Metrics`] derives its rates rather than persisting them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpawnTiming {
    /// Paired request/result spawns folded under this role.
    pub count: u64,
    /// Their summed wall-clock duration: each pair's
    /// `SpawnResult event's recorded_at - SpawnRequested event's recorded_at`.
    pub total: Duration,
}

impl SpawnTiming {
    /// The mean duration per spawn, or [`Duration::ZERO`] when `count == 0` (never a division by
    /// zero).
    pub fn mean(&self) -> Duration {
        if self.count == 0 {
            Duration::ZERO
        } else {
            self.total / self.count as u32
        }
    }
}

/// The share of `radii` (each a unit's safe-superset file set) that stays CO-SCHEDULABLE once
/// partitioned by [`partition_by_blast_radius`] - the SAME [`radii_conflict`] rule the conductor's
/// wave scheduling runs, so the runtime metric cannot drift from the live schedule; an all-empty
/// (fully unassessable) fleet therefore correctly reads `0.0` and warns. A unit is co-schedulable
/// iff its batch has a peer (size >= 2). Returns the co-schedulable count over the total unit
/// count, or `None` for an empty input (no units => no parallelism to measure).
///
/// This is a RUN-WIDE approximation, NOT a per-wave reconstruction: the `BlastRadiusComputed`
/// audit carries no wave id, so all units' latest radii are partitioned in one pass. It measures
/// whether the fleet's radii are PACKABLE, not the exact schedule any single wave ran - so it is
/// the runtime cousin of `blast_radius_eval::parallelism_retention`, computed from the audit log
/// rather than a corpus, sharing the conflict rule but not claiming per-wave fidelity.
fn parallelism_retention_of(radii: &[Vec<String>]) -> Option<f64> {
    if radii.is_empty() {
        return None;
    }
    let items: Vec<(String, Vec<String>)> = radii
        .iter()
        .enumerate()
        .map(|(i, files)| (i.to_string(), files.clone()))
        .collect();
    let batches = partition_by_blast_radius(&items);
    let co_schedulable: usize = batches.iter().filter(|b| b.len() >= 2).map(Vec::len).sum();
    Some(co_schedulable as f64 / radii.len() as f64)
}

/// Raised-vs-upheld tally for one review actor's (or tier's) findings. `survival` is the
/// fraction the adjudicator upheld - the review-quality signal the aggregate reject
/// count cannot see.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindingCounts {
    /// Findings this actor RAISED (distinct `ReviewFinding` ids attributed to it).
    pub raised: u64,
    /// Of those, how many an adjudicator listed in its `upheld` verdict field.
    pub upheld: u64,
}

impl FindingCounts {
    /// The fraction of this actor's raised findings the adjudicator upheld, in
    /// `[0.0, 1.0]`; `0.0` when it raised none (never `NaN`).
    pub fn survival(&self) -> f64 {
        ratio(self.upheld, self.raised)
    }
}

/// Per-tier review cost proxy: how many review spawns that tier ran against how many of
/// its findings survived adjudication. A spawn-count proxy (not a dollar figure): the
/// Gap-6 model stamps that would price each spawn ride the same events, but weighting
/// them by a price table is Wave-4 acting-on-measurements, out of this read-model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TierCost {
    /// `SpawnResult`s recorded for this tier's role (the cost incurred).
    pub spawns: u64,
    /// Findings this tier raised that were upheld (the value delivered).
    pub upheld: u64,
}

impl TierCost {
    /// Review spawns per upheld finding for this tier - lower is cheaper review. `0.0`
    /// when the tier upheld nothing (the ratio is undefined; render it as "not yet
    /// earning" rather than a division by zero).
    pub fn cost_per_upheld(&self) -> f64 {
        if self.upheld == 0 {
            0.0
        } else {
            self.spawns as f64 / self.upheld as f64
        }
    }
}

/// Review-quality telemetry (spec 11, unit 1 - "the cheap six"): measures whether the
/// review tier is RIGHT, folded from the same run stream as the rest of [`Metrics`].
/// Every field is an integer count, so `ReviewQuality` itself derives [`Eq`]; the rates
/// are derived on demand. (The enclosing [`Metrics`] derives only [`PartialEq`], not
/// [`Eq`] - its `parallelism_retention` is an `Option<f64>` and `f64` is not [`Eq`].)
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReviewQuality {
    /// Review REJECTIONS later APPROVED on the SAME worktree sha (spec 11): the tiers
    /// flipped their verdict on unchanged code, so this is reviewer noise. Paired via the
    /// [`META_WORKTREE_SHA`] stamp on the review-reject `UnitFailed` and the `reviewed`.
    pub flip_flops: u64,
    /// Per-actor finding survival (upheld / raised), keyed by the finding's raiser (its
    /// whole ROLE token, e.g. `lens:<agent-id>`, `adversary` or `adversary@2`, so a later
    /// step is its own row), sorted for stable reporting.
    /// The raiser resolves from the conductor-stamped [`META_ACTOR`] when present, else the
    /// finding's `by` field. The `raised` side is fed on EITHER driver path, but the
    /// `upheld` numerator is fed only when the finding's attribution AND the adjudicator's
    /// `SpawnResult` (which carries `upheld`) land on the SAME log: the out-of-process
    /// courier path records the `SpawnResult` but stamps no `META_ACTOR`, so the reviewer's
    /// `by`-carried role token (the conductor's `review_protocol` puts it there) is what
    /// supplies attribution on THAT path and on the headless host's; the cli driver
    /// records no adjudicator `SpawnResult`, so its `upheld` stays 0 (no
    /// verdict to fold) - a genuine per-driver limitation, disclosed here and rendered as
    /// such, not a silent always-zero.
    pub finding_survival: BTreeMap<String, FindingCounts>,
    /// Files carrying findings from TWO OR MORE distinct actors - the same defect flagged
    /// by more than one reviewer. An actor is a role token, so a step of the panel is its own
    /// actor: one adversary agent at two steps, or one lens at two, overlaps with itself, the
    /// second step being an independent reading of the diff. The numerator of the lens-overlap
    /// rate (retroactive over all history).
    pub overlap_files: u64,
    /// Files carrying at least one finding - the denominator of the lens-overlap rate.
    pub finding_files: u64,
    /// Review rejections split by the adjudicator-declared `cause`
    /// (`genuine-defect` / `spec-ambiguity` / `decomposition-conflict` / `infra-fault`),
    /// sorted by cause.
    pub rejections_by_cause: BTreeMap<String, u64>,
    /// Escalations split by the `cause` of the escalating unit's FINAL rejection.
    pub escalations_by_cause: BTreeMap<String, u64>,
    /// Adversary-ONLY findings (raised by any adversary step about files no lens step also
    /// flagged, a lens step that ran after it included) upheld vs raised - the adversary's
    /// unique catch rate, its precision.
    pub adversary_only: FindingCounts,
    /// Per-tier cost proxy (`"lens"` / `"adversary"` / `"adjudicator"`): review spawns vs
    /// upheld findings, every step of a kind under its tier, sorted by tier.
    pub tier_cost: BTreeMap<String, TierCost>,
    /// Adjudicator verdicts RECORDED as a `SpawnResult` and parsed for their upheld/cause
    /// (the headless host and `rigger result` record these; the cli driver does not).
    /// This is the numerator source for every upheld-based fold, so when it is `0` there simply is no
    /// verdict on this run's driver to compute survival/precision/cost-per-upheld from -
    /// the render discloses that rather than showing a misleading `0%` survival.
    pub adjudications: u64,
    /// Of the finding ids the adjudicator UPHELD, how many carry NO attribution the fold
    /// could key on - the finding either was never recorded on this log, or was recorded
    /// with neither a conductor-stamped [`META_ACTOR`] nor a `by` role token (a pre-contract
    /// / historical / cross-log id). These are the upheld findings the empty-actor sentinel
    /// in the finalize pass silently drops from `finding_survival` (and thus from
    /// `adversary_only` and `tier_cost`), so they contribute to NO per-actor upheld count.
    /// When this is `> 0` the upheld-based panels can render all-zero even though the
    /// adjudicator DID uphold findings - a genuinely UNFED numerator, distinct from the
    /// adjudicator having upheld nothing (which leaves this `0`). The render keys its
    /// "unfed on this log" disclosure on this so the drop stops being silent.
    pub upheld_unattributed: u64,
}

impl ReviewQuality {
    /// The lens-overlap rate in `[0.0, 1.0]`: files flagged by two or more actors over
    /// files flagged at all. `0.0` when no findings touched any file.
    pub fn lens_overlap_rate(&self) -> f64 {
        ratio(self.overlap_files, self.finding_files)
    }

    /// Adversary precision in `[0.0, 1.0]`: adversary-only findings upheld over
    /// adversary-only findings raised. `0.0` when the adversary raised no unique finding.
    pub fn adversary_precision(&self) -> f64 {
        self.adversary_only.survival()
    }
}

impl Metrics {
    /// First-pass yield as a fraction in `[0.0, 1.0]`: clean first passes over
    /// total units started. Zero when no units started (no division by zero).
    pub fn first_pass_yield(&self) -> f64 {
        ratio(self.first_pass_clean, self.units_started)
    }

    /// Escalation rate as a fraction in `[0.0, 1.0]`: escalated units over total
    /// units started. Zero when no units started.
    pub fn escalation_rate(&self) -> f64 {
        ratio(self.units_escalated, self.units_started)
    }

    /// Rejection flip-flop rate in `[0.0, 1.0]`: rejections later approved on the SAME
    /// worktree sha over all review rejections. Zero when nothing was rejected. This is
    /// the share of rejects that were reviewer noise (a verdict flip on unchanged code).
    pub fn flip_flop_rate(&self) -> f64 {
        ratio(self.review_quality.flip_flops, self.review_reject)
    }
}

/// The headline run metrics as a labeled BASELINE-vs-CANDIDATE comparison (spec 13, unit 2 -
/// trajectory replay): one row per metric as `(label, baseline, candidate)` pre-rendered
/// strings, so `rigger replay` prints the stats DIFF between a recorded run and its re-drive
/// under a candidate config without the render re-deriving each ratio. Pure and order-stable
/// (so a change flags deterministically); the two arguments are folded identically by
/// [`project`], the recorded baseline and the isolated re-drive.
pub fn diff_rows(baseline: &Metrics, candidate: &Metrics) -> Vec<(&'static str, String, String)> {
    vec![
        (
            "units started",
            baseline.units_started.to_string(),
            candidate.units_started.to_string(),
        ),
        (
            "first-pass yield",
            pct(baseline.first_pass_yield()),
            pct(candidate.first_pass_yield()),
        ),
        (
            "escalation rate",
            pct(baseline.escalation_rate()),
            pct(candidate.escalation_rate()),
        ),
        (
            "review approved",
            baseline.review_approve.to_string(),
            candidate.review_approve.to_string(),
        ),
        (
            "review rejected",
            baseline.review_reject.to_string(),
            candidate.review_reject.to_string(),
        ),
        (
            "gate runs",
            gate_total(baseline).to_string(),
            gate_total(candidate).to_string(),
        ),
    ]
}

/// A fraction in `[0.0, 1.0]` rendered as a one-decimal percentage, for the replay diff.
fn pct(f: f64) -> String {
    format!("{:.1}%", f * 100.0)
}

/// Total gate verdicts folded into `m` (summed across every gate) - the denominator-free
/// gate-activity count the replay diff carries. This is a RAW fold over `m.gates`, so WHICH
/// verdicts it counts is entirely determined by which the caller folded into `m`: it makes no
/// config judgement of its own. `rigger replay` re-scopes the CANDIDATE `Metrics` UPSTREAM
/// (in `cmd_replay`) to only the gates the re-drive actually reaches - a gate the candidate
/// config removed or renamed has its seeded verdict dropped BEFORE this fold - so the
/// candidate "gate runs" column reflects the candidate config, not the seeded baseline. The
/// baseline `Metrics` is the raw recorded run, so its total is every gate the run really ran.
fn gate_total(m: &Metrics) -> u64 {
    m.gates.values().map(|g| g.total()).sum()
}

/// A guarded fraction: `num / den`, or `0.0` when `den == 0` (never `NaN`).
fn ratio(num: u64, den: u64) -> f64 {
    if den == 0 {
        0.0
    } else {
        num as f64 / den as f64
    }
}

/// Per-unit fold state, keyed by unit id so concurrently-interleaved units in the
/// append-only stream never bleed into each other.
#[derive(Default)]
struct UnitFold {
    /// Saw a real `UnitStarted` (the dedup + numerator-subset guard).
    started: bool,
    /// The unit's `UnitStarted` carried an empty `agent` - the necessary (lossy)
    /// signal for a fan-out / review-only stage whose reject is a bare
    /// `UnitFailed`.
    review_only: bool,
    /// A `verified` `UnitStatus` is in flight (per-unit review armed): the next
    /// `UnitFailed` for this id is a review reject, not a gate failure.
    armed: bool,
    /// This unit emitted at least one `UnitFailed`, so it cannot be a clean first
    /// pass even if it later integrates.
    failed: bool,
    /// This unit reached `Integrated`.
    integrated: bool,
    /// This unit's escalation has already been tallied (idempotency guard against
    /// a malformed double-emit; the conductor emits `UnitEscalated` once per id).
    escalated: bool,
    /// Worktree shas this unit was review-REJECTED on. A later `reviewed` (approve)
    /// on any sha in this set is a flip-flop (spec 11): a verdict reversal on the same
    /// code the tiers already rejected.
    rejected_shas: BTreeSet<String>,
    /// The adjudicator-declared `cause` of this unit's most recent review rejection,
    /// carried so a subsequent `UnitEscalated` can attribute the escalation to it.
    last_reject_cause: Option<String>,
}

/// How the meeting on a piece ended (spec 239).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MeetingEnd {
    /// No reviewer had anything left, and nobody was called.
    Settled,
    /// The decider approved the piece.
    Approved,
    /// The decider sent the piece back.
    SentBack,
    /// The attempt failed with no ruling: on the cause its failure names, or, where a lane's mark
    /// ([`loses_a_lane`]) ended it, on [`CAUSE_UNANSWERED`] if the mark names files left unanswered for and
    /// else on none.
    Failed(Option<String>),
}

/// How the meeting on each piece at each attempt ended, by the piece's id and the attempt's number, as
/// `events`, the records of one run, say: THE one rule of it. An attempt that is not in it has not ended;
/// one that held no meeting can be.
///
/// Each record ends the attempt it names, itself or by its replay key, and no other. An attempt whose
/// reviewers settled, or whose decider ruled, ended so, whatever failed it later. Of more failures of one
/// attempt the first stands: a lane's mark, which its group's failure follows.
pub fn meeting_ends<'e>(
    events: impl IntoIterator<Item = &'e Event>,
) -> BTreeMap<(String, u32), MeetingEnd> {
    let ends = ends_on_record(events).into_iter();
    ends.map(|(attempt, (end, _))| (attempt, end)).collect()
}

/// [`meeting_ends`], each beside the record the meeting ended at: the first in the log that says so. A lane's
/// settling, or a ruling, is said again by the approve that follows it.
pub(crate) fn ends_on_record<'e>(
    events: impl IntoIterator<Item = &'e Event>,
) -> BTreeMap<(String, u32), (MeetingEnd, &'e Event)> {
    let events: Vec<&Event> = events.into_iter().collect();
    let results = latest_results_lenient(events.iter().copied());
    let rulings = results.values().filter_map(|e| Some((ruling(e)?, *e)));
    let recorded = events.iter().filter_map(|e| Some((recorded_end(e)?, *e)));
    let (failures, approvals): (Vec<_>, Vec<_>) =
        recorded.partition(|((_, end), _)| matches!(end, MeetingEnd::Failed(_)));
    let mut ends: BTreeMap<_, (MeetingEnd, &Event)> = BTreeMap::new();
    for ((attempt, end), at) in approvals.into_iter().chain(rulings) {
        let (_, first) = ends.entry(attempt).or_insert((end, at));
        if at.position < first.position {
            *first = at;
        }
    }
    for ((attempt, end), at) in failures {
        ends.entry(attempt).or_insert((end, at));
    }
    ends
}

/// How one record says the meeting on a piece at an attempt ended.
type Ended = ((String, u32), MeetingEnd);

/// What `result` ruled, where it is a ruling of a decider ([`SpawnResult::gives_a_ruling`]).
fn ruling(result: &Event) -> Option<Ended> {
    let result = SpawnResult::from_event(result).ok();
    let ruling = result.filter(SpawnResult::gives_a_ruling)?;
    let end = match verdict_approves(&ruling.output) {
        true => MeetingEnd::Approved,
        false => MeetingEnd::SentBack,
    };
    let piece = unit_of(&ruling.id)?.to_string();
    Some(((piece, attempt_of(&ruling.id)), end))
}

/// The end the lifecycle record `e` says: an approve, by the reviewers it names ([`settlers`]) or else by
/// the decider, or the settling a lane's mark records, or a failure, an attempt's or a lane's.
fn recorded_end(e: &Event) -> Option<Ended> {
    let is_failure = e.type_ == TYPE_UNIT_FAILED;
    let said = (is_failure || e.type_ == TYPE_UNIT_STATUS).then(|| e.decode::<Value>())??;
    let end = match said["status"].as_str() {
        _ if is_failure => MeetingEnd::Failed(said["cause"].as_str().map(str::to_string)),
        Some(STATUS_MEETING_SETTLED) => MeetingEnd::Settled,
        Some("reviewed") if settlers(&said).is_some() => MeetingEnd::Settled,
        Some("reviewed") => MeetingEnd::Approved,
        _ if loses_a_lane(&said) => {
            let files = said[MISSING]["files"].as_array();
            let unanswered = files.filter(|files| !files.is_empty());
            MeetingEnd::Failed(unanswered.map(|_| CAUSE_UNANSWERED.to_string()))
        }
        _ => return None,
    };
    let keyed = || (e.meta.get(META_REPLAY_KEY)).map(|key| attempt_of(key));
    let attempt = field_u32(e, "attempt").or_else(keyed)?;
    Some(((said["id"].as_str()?.to_string(), attempt), end))
}

/// What the record says of one meeting of a unit, beside how it ended ([`meeting_ends`]).
#[derive(Default)]
struct MeetingFold {
    /// The builder changed the code in it.
    changed: bool,
    /// The adjudicator was called on it.
    decided: bool,
}

/// Fold an ordered event slice into the operator [`Metrics`], mirroring
/// [`crate::ledger::project`]. Pure and replay-safe: unknown event types and
/// malformed payloads are ignored, so the same shared log feeds this read-model
/// alongside the ledger and the context graph. `events` may hold any number of runs, live at once
/// or one after another: each record is folded into the run it belongs to ([`run_of_each`]).
pub fn project(events: &[Event]) -> Metrics {
    // The run a unit or a spawn is of, and its id within that run.
    type OfRun = (Option<String>, String);
    let mut units: BTreeMap<OfRun, UnitFold> = BTreeMap::new();
    // Each meeting by its unit, in its own run, and attempt.
    let mut meetings: BTreeMap<(OfRun, u32), MeetingFold> = BTreeMap::new();
    let mut metrics = Metrics::default();

    // Review-quality accumulators (spec 11, unit 1), resolved into `metrics.review_quality`
    // after the pass. Findings are folded as they are raised; the adjudicator verdicts that
    // uphold them and stamp a rejection `cause` arrive later in the same forward stream.
    // A finding, and a file one is about, is keyed by its run as a unit is.
    // finding -> the actor that raised it (empty when unattributed).
    let mut finding_actor: BTreeMap<OfRun, String> = BTreeMap::new();
    // finding -> the files it concerns (for adversary-only attribution).
    let mut finding_about: BTreeMap<OfRun, Vec<String>> = BTreeMap::new();
    // file -> the distinct non-empty actors that raised a finding about it (lens overlap).
    let mut file_actors: BTreeMap<OfRun, BTreeSet<String>> = BTreeMap::new();
    // findings an adjudicator upheld (union across all of a run's verdicts).
    let mut upheld: BTreeSet<OfRun> = BTreeSet::new();
    // review rejections split by adjudicator-declared cause.
    let mut rejections_by_cause: BTreeMap<String, u64> = BTreeMap::new();
    // per-unit rejection cause stashed by the adjudicator verdict, consumed by the
    // matching review-reject `UnitFailed` (the verdict precedes the failure in-stream).
    let mut pending_cause: BTreeMap<OfRun, String> = BTreeMap::new();
    // review spawns recorded per tier (the cost side of cost-per-upheld).
    let mut tier_spawns: BTreeMap<String, u64> = BTreeMap::new();
    // per-unit LATEST safe-superset radius (spec 16 unit 3), for the
    // runtime parallelism-retention metric. Latest-per-unit so a remediation attempt's re-record
    // supersedes the prior attempt's radius rather than double-counting the same unit.
    let mut blast_radii: BTreeMap<OfRun, Vec<String>> = BTreeMap::new();
    // Any number of runs may be in `events` at once (`rigger stats --all`), their records interleaved
    // and their units and spawns named alike, so a spawn is keyed by its run ([`run_of_each`]) and its
    // id, and never by the id alone, which would pair one run's request with another's result.
    //
    // Value semantics per key: the request's FIRST sighting wins (the true request moment; a
    // re-park is an idempotency violation the replay driver prevents) and the result's LATEST
    // recorded time wins, read per run after the pass through spawn's one later-wins pick (a
    // corrected re-record supersedes the earlier one). Paired by key after that. How each run's
    // meetings ended is read after the pass too ([`meeting_ends`]).
    let mut spawn_requested_at: BTreeMap<OfRun, SystemTime> = BTreeMap::new();
    let mut of_each_run: BTreeMap<&Option<String>, Vec<&Event>> = BTreeMap::new();
    // A unit and a finding are keyed the same way where their run's start names a clone. The runs from
    // before the stamps share one count of each id, as they always have.
    let runs: Vec<Option<String>> = run_of_each(events).collect();
    let stamped: BTreeSet<&String> = (events.iter().zip(&runs))
        .filter(|(e, _)| e.type_ == TYPE_RUN_STARTED && clone_of(e).is_some())
        .filter_map(|(_, run)| run.as_ref())
        .collect();

    for (e, run) in events.iter().zip(&runs) {
        of_each_run.entry(run).or_default().push(e);
        let of_its_run =
            |id: String| -> OfRun { (run.clone().filter(|run| stamped.contains(run)), id) };
        match e.type_.as_str() {
            TYPE_UNIT_STARTED => {
                // The conductor emits UnitStarted with `id` and `agent`; on resume
                // it re-emits for a not-yet-integrated unit, so dedup on first sight
                // keeps units_started (the yield / escalation denominator) honest.
                let Some(id) = field_str(e, "id") else {
                    continue;
                };
                let u = units.entry(of_its_run(id)).or_default();
                if !u.started {
                    u.started = true;
                    // Empty agent is the necessary (lossy) marker of a fan-out /
                    // review-only stage; see the module doc for the false positive.
                    u.review_only = field_str(e, "agent").unwrap_or_default().is_empty();
                    metrics.units_started += 1;
                }
            }
            TYPE_UNIT_STATUS => {
                let Some(id) = field_str(e, "id") else {
                    continue;
                };
                let Some(status) = field_str(e, "status") else {
                    continue;
                };
                let meeting_of = (run.clone(), id.clone());
                let u = units.entry(of_its_run(id)).or_default();
                match status.as_str() {
                    // Per-unit review: `verified` means gates passed and the
                    // adjudicator is about to run; arm the reject detector so a
                    // following UnitFailed is read as a review reject (a gate
                    // failure never reaches `verified`).
                    "verified" => u.armed = true,
                    // The attempt an answer gives a piece starts over from its builder, so what
                    // fails before its own `verified` is no review's reject.
                    STATUS_ANSWERED => u.armed = false,
                    // A `reviewed` status is the standalone/fan-out approve signal,
                    // exact. Gate the increment on a started unit so the count stays
                    // a subset of units_started.
                    "reviewed" if u.started => {
                        metrics.review_approve += 1;
                        // Flip-flop (spec 11): an approve on a sha this unit was already
                        // REJECTED on is a verdict reversal over unchanged code - reviewer
                        // noise. Matched by the worktree-sha meta stamped on both events.
                        if let Some(sha) = e.meta.get(META_WORKTREE_SHA).filter(|s| !s.is_empty()) {
                            if u.rejected_shas.contains(sha) {
                                metrics.review_quality.flip_flops += 1;
                            }
                        }
                    }
                    // A speculation candidate the adjudicator REJECTED (spec 13, unit 3). The
                    // producer cannot arm the shared unit with a real `verified`+`UnitFailed`
                    // pair - that lifecycle status would fold the SHARED unit out of `Fresh` and
                    // mis-route a resume of the still-racing group onto the canonical lane - so
                    // the reject rides this fold-neutral marker (the ledger fold ignores it). It
                    // is an EXACT reject signal: the conductor emits it only on an adjudicator
                    // reject, so count it DIRECTLY (no `verified` arming needed), mirroring the
                    // single-lane reject. Gated on `started` so the count stays a subset of
                    // units_started, and it spoils first_pass_clean exactly as a single-lane
                    // reject's `UnitFailed` does. The reviewed sha it carries pairs with a later
                    // approve on the SAME sha for the flip-flop fold, symmetric with the
                    // `UnitFailed` reject path.
                    s if s == STATUS_SPECULATION_REJECTED && u.started => {
                        metrics.review_reject += 1;
                        u.failed = true;
                        if let Some(sha) = e.meta.get(META_WORKTREE_SHA).filter(|s| !s.is_empty()) {
                            u.rejected_shas.insert(sha.clone());
                        }
                    }
                    STATUS_CHECKS_START => {
                        // The lane's own mark names no attempt: only a change in a meeting does.
                        let at = field_u32(e, "attempt");
                        if let Some(m) = at.and_then(|at| meetings.get_mut(&(meeting_of, at))) {
                            m.changed = true;
                        }
                    }
                    _ => {}
                }
            }
            TYPE_UNIT_FAILED => {
                let Some(id) = field_str(e, "id") else {
                    continue;
                };
                let in_a_meeting = field_u32(e, "attempt")
                    .is_some_and(|at| meetings.contains_key(&((run.clone(), id.clone()), at)));
                let is_no_review =
                    in_a_meeting && field_str(e, "cause").is_none_or(|cause| cause != CAUSE_REJECT);
                let key = of_its_run(id);
                let u = units.entry(key.clone()).or_default();
                u.failed = true;
                // Classify the failure as a review reject on either review path,
                // gated on a started unit so review_reject stays a subset of
                // units_started:
                //   - per-unit: a `verified` status armed the reject;
                //   - fan-out / review-only: the lossy empty-`agent` heuristic (see
                //     the module doc for the accepted false positive).
                // A gate / spawn failure of a normal, agent-named unit matches
                // neither arm and is correctly not counted.
                if u.started && (u.armed || u.review_only) && !is_no_review {
                    metrics.review_reject += 1;
                    // Record the rejected sha so a later approve on it reads as a
                    // flip-flop (spec 11).
                    if let Some(sha) = e.meta.get(META_WORKTREE_SHA).filter(|s| !s.is_empty()) {
                        u.rejected_shas.insert(sha.clone());
                    }
                    // Attribute the reject to the cause the adjudicator's verdict stashed
                    // for this unit (cause-split rejection rate); carry it so an escalation
                    // of this unit can inherit its final cause.
                    if let Some(cause) = pending_cause.remove(&key) {
                        *rejections_by_cause.entry(cause.clone()).or_default() += 1;
                        u.last_reject_cause = Some(cause);
                    }
                }
                // The reject (or remediation) is consumed; disarm so a later retry's
                // gate failure on the same id is not double-counted.
                u.armed = false;
            }
            TYPE_UNIT_ESCALATED => {
                let Some(id) = field_str(e, "id") else {
                    continue;
                };
                let u = units.entry(of_its_run(id)).or_default();
                if !u.escalated {
                    u.escalated = true;
                    metrics.units_escalated += 1;
                    // Cause-split escalation rate (spec 11): attribute this escalation to
                    // the cause of the unit's final review rejection, when one was recorded.
                    if let Some(cause) = &u.last_reject_cause {
                        *metrics
                            .review_quality
                            .escalations_by_cause
                            .entry(cause.clone())
                            .or_default() += 1;
                    }
                }
            }
            TYPE_UNIT_INTEGRATED => {
                let Some(id) = field_str(e, "id") else {
                    continue;
                };
                units.entry(of_its_run(id)).or_default().integrated = true;
            }
            TYPE_GATE_VERDICT => {
                // Decode only the three fields this read-model needs. Artifact-tagged
                // verdicts are legacy landing bookkeeping older logs hold (one per
                // landed file and gate), NOT real gate runs, so exclude them - the
                // count must reflect gate noise, not how many files a unit touched.
                let Some(v) = e.decode::<GateVerdictView>() else {
                    continue;
                };
                if !v.row.records_a_run() {
                    continue;
                }
                let counts = metrics.gates.entry(v.gate).or_default();
                if v.pass {
                    counts.pass += 1;
                } else {
                    counts.fail += 1;
                }
            }
            TYPE_REVIEW_FINDING => {
                // A finding a lens or the adversary raised. Attribute it to the
                // conductor-stamped META_ACTOR (falling back to the payload `by`, exactly
                // as the context-graph fold resolves provenance), and record the files it
                // concerns for the lens-overlap and adversary-only folds, a `path:line`
                // citation read as the file it cites ([`referenced_id`]). First sighting
                // per id wins (a defensive dedup against a replayed finding).
                let Some(id) = field_str(e, "id").map(of_its_run) else {
                    continue;
                };
                if finding_actor.contains_key(&id) {
                    continue;
                }
                let actor = e
                    .meta
                    .get(META_ACTOR)
                    .filter(|a| !a.is_empty())
                    .cloned()
                    .or_else(|| field_str(e, "by").filter(|b| !b.is_empty()))
                    .unwrap_or_default();
                let about: Vec<String> = field_str_vec(e, "about")
                    .iter()
                    .map(|f| referenced_id(f).to_string())
                    .collect();
                if !actor.is_empty() {
                    for f in &about {
                        file_actors
                            .entry(of_its_run(f.clone()))
                            .or_default()
                            .insert(actor.clone());
                    }
                }
                finding_about.insert(id.clone(), about);
                finding_actor.insert(id, actor);
            }
            TYPE_SPAWN_REQUESTED => {
                // spec 61 SPAWN TIMING: the park time of a recorded spawn request. First
                // sighting wins - the true request moment - so a malformed re-park (an
                // idempotency violation the replay driver is responsible for preventing)
                // cannot silently shift an already-folded spawn's start time.
                let Ok(req) = SpawnRequest::from_event(e) else {
                    continue;
                };
                if let Some(unit) = unit_of(&req.id) {
                    let of_the_unit = (run.clone(), unit.to_string());
                    let at = attempt_of(&req.id);
                    if turn_of(&req.id).is_some() {
                        meetings.entry((of_the_unit, at)).or_default();
                    } else if spawn_role(&req.id) == ROLE_ADJUDICATOR {
                        if let Some(m) = meetings.get_mut(&(of_the_unit, at)) {
                            m.decided = true;
                        }
                    }
                }
                spawn_requested_at
                    .entry((run.clone(), req.id))
                    .or_insert(e.recorded_at);
            }
            TYPE_SPAWN_RESULT => {
                // A recorded review spawn: count it under its tier (cost side), and - for
                // the adjudicator - parse the grown verdict JSON for the findings it upheld
                // and the rejection cause (spec 11's already-durably-logged raw output).
                let Ok(res) = SpawnResult::from_event(e) else {
                    continue;
                };
                let Some(tier) = review_tier(&res.id) else {
                    continue;
                };
                *tier_spawns.entry(tier.to_string()).or_default() += 1;
                // The adjudicator's disposition, read through the single
                // `SpawnResult::adjudication` authority (self-gates on the adjudicator role,
                // so a non-adjudicator result yields `None`); the context-graph finding-expiry
                // reads the SAME parse, so the metric and the graph never diverge.
                if let Some(adj) = res.adjudication() {
                    // A verdict was RECORDED on this run's driver (the out-of-process path):
                    // the upheld-based folds have a numerator source to fold from.
                    metrics.review_quality.adjudications += 1;
                    for fid in adj.upheld {
                        upheld.insert(of_its_run(fid));
                    }
                    // The cause rides only a REJECT verdict (contract); stash it for the
                    // matching review-reject UnitFailed, keyed by this spawn's unit.
                    if let Some(cause) = adj.cause {
                        let unit = res.id.split('/').next().unwrap_or(&res.id).to_string();
                        pending_cause.insert(of_its_run(unit), cause);
                    }
                }
            }
            TYPE_BLAST_RADIUS_COMPUTED => {
                // A unit's computed blast radius (spec 16 unit 3), pure audit. Fold the LATEST
                // safe view per unit for the parallelism-retention metric; nothing else in this
                // read-model reacts to it. A `serialize` key an older log carries is ignored: only
                // an overlap keeps two units apart.
                if let Some((id, safe)) = recorded_radius(e) {
                    blast_radii.insert(of_its_run(id), safe);
                }
                let value = serde_json::from_slice::<serde_json::Value>(&e.data).ok();
                if let Some(p) = value.and_then(|v| v.get("partitioned")?.as_bool()) {
                    metrics.partitioned = Some(metrics.partitioned == Some(true) || p);
                }
            }
            // Unknown / foreign event types (DecisionMade, LessonLearned, ...) are
            // ignored so the same shared log feeds every read-model.
            _ => {}
        }
    }
    // Runtime parallelism-retention (spec 16 unit 3): partition every unit's latest safe radius by
    // the same `radii_conflict` rule `run_wave` admits by and measure the share that stays
    // co-schedulable, with the count of empty radii that explains a low reading. Absent when
    // no `BlastRadiusComputed` was recorded (a `grep` or `nop` grounder), so a run
    // with no structural grounding reports no retention rather than a spurious full-parallelism
    // reading.
    let radii: Vec<Vec<String>> = blast_radii.into_values().collect();
    metrics.parallelism_retention = parallelism_retention_of(&radii);
    metrics.grounded_units = radii.len() as u64;
    metrics.empty_radii = radii.iter().filter(|r| r.is_empty()).count() as u64;

    // spec 61 SPAWN TIMING: every spawn's LATEST result time in its run, whatever its role (the
    // implementer included, not just the review tiers), through spawn's one later-wins pick over
    // that run's own results.
    let mut spawn_result_at: BTreeMap<OfRun, SystemTime> = BTreeMap::new();
    let mut settled: BTreeSet<(OfRun, u32)> = BTreeSet::new();
    for (run, events) in of_each_run {
        for ((unit, at), end) in meeting_ends(events.iter().copied()) {
            if end == MeetingEnd::Settled {
                settled.insert(((run.clone(), unit), at));
            }
        }
        for (id, e) in latest_results_lenient(events) {
            let said = SpawnResult::from_event(e).ok();
            metrics.tokens.results += 1;
            if let Some(figure) = said.as_ref().and_then(tokens_of) {
                metrics.tokens.reported += 1;
                metrics.tokens.sum = metrics.tokens.sum.saturating_add(figure);
            }
            if turn_of(&id).is_some() && said.is_some_and(|said| said.words().is_ok()) {
                metrics.meetings.turns += 1;
            }
            spawn_result_at.insert((run.clone(), id), e.recorded_at);
        }
    }

    for (of, meeting) in &meetings {
        let settled = settled.contains(of);
        metrics.meetings.held += 1;
        metrics.meetings.settled += u64::from(settled);
        metrics.meetings.changed += u64::from(settled && meeting.changed);
        metrics.meetings.decided += u64::from(meeting.decided);
    }

    // ---- Finalize the spec-61 SPAWN TIMING fold: pair each recorded request with its result by
    // (run, spawn id), bucketed per spawn ROLE. Two cases fall through to `unpaired_spawns`
    // rather than a real aggregate entry, both SUSPECT rather than a genuine measurement:
    //   - no result of its run at all (dead worker, OR the only same-id result is another run's,
    //     which the composite key made unpairable);
    //   - a result of its run whose `duration_since` is non-positive: either an EXACT zero (the
    //     request and result landed in the same store-append batch, which stamps one
    //     `recorded_at` per batch) or an `Err` (the result recorded BEFORE its request - clock
    //     skew / a replayed re-record). Neither is a real wall-clock duration, so neither may
    //     silently enter a mean as a fabricated zero.
    for (key, requested_at) in &spawn_requested_at {
        let paired_duration = spawn_result_at
            .get(key)
            .and_then(|result_at| result_at.duration_since(*requested_at).ok())
            .filter(|d| *d > Duration::ZERO);
        match paired_duration {
            Some(duration) => {
                let t = metrics
                    .spawn_timing
                    .entry(spawn_role(&key.1).to_string())
                    .or_default();
                t.count += 1;
                t.total += duration;
            }
            None => metrics.unpaired_spawns += 1,
        }
    }

    // ---- Finalize the review-quality folds from the accumulated findings/verdicts ----
    metrics.review_quality.rejections_by_cause = rejections_by_cause;
    // Upheld findings the empty-actor sentinel below WILL drop from every per-actor fold:
    // an id the adjudicator upheld but which carries no attribution (the finding was never
    // recorded on this log, or was recorded with neither META_ACTOR nor a `by` role token).
    // Counted BEFORE the sentinel skips them so the render can disclose the dropped
    // numerator instead of presenting an all-zero-upheld panel as "review upheld nothing".
    metrics.review_quality.upheld_unattributed = upheld
        .iter()
        .filter(|id| finding_actor.get(*id).map(String::is_empty).unwrap_or(true))
        .count() as u64;
    // Per-actor finding survival and the adversary's unique-catch precision.
    for (id, actor) in &finding_actor {
        if actor.is_empty() {
            continue;
        }
        let is_upheld = upheld.contains(id);
        let c = metrics
            .review_quality
            .finding_survival
            .entry(actor.clone())
            .or_default();
        c.raised += 1;
        if is_upheld {
            c.upheld += 1;
        }
        // Adversary-ONLY: a finding of any adversary step about files NO lens step also
        // flagged, whichever ran first.
        if actor_tier(actor) == crate::spawn::TIER_ADVERSARY {
            let files = finding_about.get(id).cloned().unwrap_or_default();
            let shared_with_a_lens = files.iter().any(|f| {
                let of_that_run = (id.0.clone(), f.clone());
                file_actors.get(&of_that_run).is_some_and(|acts| {
                    acts.iter()
                        .any(|a| !a.is_empty() && actor_tier(a) == crate::spawn::TIER_LENS)
                })
            });
            if !shared_with_a_lens {
                metrics.review_quality.adversary_only.raised += 1;
                if is_upheld {
                    metrics.review_quality.adversary_only.upheld += 1;
                }
            }
        }
    }
    // Lens overlap: files flagged by two or more distinct actors, over files flagged at
    // all (retroactive across the whole slice).
    metrics.review_quality.finding_files = file_actors.len() as u64;
    metrics.review_quality.overlap_files =
        file_actors.values().filter(|acts| acts.len() >= 2).count() as u64;
    // Per-tier cost: the spawn count for each tier joined with the upheld findings that
    // tier delivered (`actor_tier` rolls every lens and adversary step up to its kind).
    let mut tier_cost: BTreeMap<String, TierCost> = BTreeMap::new();
    for (tier, &spawns) in &tier_spawns {
        tier_cost.entry(tier.clone()).or_default().spawns = spawns;
    }
    for (actor, counts) in &metrics.review_quality.finding_survival {
        tier_cost
            .entry(actor_tier(actor).to_string())
            .or_default()
            .upheld += counts.upheld;
    }
    metrics.review_quality.tier_cost = tier_cost;

    // First-pass-clean numerator: integrated with zero failures, gated on a real
    // UnitStarted so the numerator stays a subset of units_started.
    metrics.first_pass_clean = units
        .values()
        .filter(|u| u.started && u.integrated && !u.failed)
        .count() as u64;

    metrics
}

/// The minimal `GateVerdict` view this fold and the console's table of gates need. The canonical payload
/// struct in [`crate::contextgraph`] is private, so the three load-bearing fields are decoded
/// locally; the event-*type* constant is still single-sourced from there.
#[derive(Deserialize)]
pub struct GateVerdictView {
    pub gate: String,
    /// Whether the gate passed, a flaky pass included.
    #[serde(default)]
    pub pass: bool,
    #[serde(flatten)]
    pub row: GateRow,
}

/// What of a `GateVerdict`'s body says whether the row records a run of its gate.
#[derive(Deserialize)]
pub struct GateRow {
    /// The file a row of an older log keeps of a landing, which is no gate run.
    #[serde(default)]
    artifact: String,
    /// Set on a row that says a gate was not run, a blast-radius SKIP (spec 12, unit 3) among them:
    /// the inner loop logged that the gate's `inputs:` miss the blast radius.
    #[serde(default)]
    skipped: bool,
}

impl GateRow {
    /// Whether the row records a run of its gate, and not that it was skipped or a file of a landing.
    pub fn records_a_run(&self) -> bool {
        !self.skipped && self.artifact.is_empty()
    }
}

/// Pull a single string field out of an event's JSON payload, or `None` if the
/// payload is not a JSON object or the field is absent / not a string. This is the
/// sentinel that lets the fold ignore malformed events without panicking.
fn field_str(e: &Event, key: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(&e.data).ok()?;
    value.get(key)?.as_str().map(str::to_owned)
}

/// Pull a number field out of an event's JSON payload, as [`field_str`] pulls a string one.
fn field_u32(e: &Event, key: &str) -> Option<u32> {
    let value: serde_json::Value = serde_json::from_slice(&e.data).ok()?;
    value.get(key)?.as_u64()?.try_into().ok()
}

/// Pull a string-array field out of an event's JSON payload as a `Vec<String>`; empty
/// when the payload is malformed, the field is absent, or it is not an array of strings.
/// The `about` files of a `ReviewFinding` are read this way.
fn field_str_vec(e: &Event, key: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&e.data) else {
        return Vec::new();
    };
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Count the `grep-fallback:` progress lines in `progress_events` - the recorded
/// graph-coverage gaps (spec 58): each is an agent reporting it fell back to grep over the
/// project's sources because the graph could not answer. The fallback rate is the standing
/// signal of whether the graph is the whole lookup surface, so this metric surfaces it in the
/// dash run-over-run.
///
/// A read over the SEPARATE progress store, NOT the run stream: it takes the progress slice
/// the caller already scoped to the run (the same slice [`crate::progress::consolidate`]
/// reads), so [`project`] and the replay-authoritative run-stream folds stay byte-identical
/// whether or not any progress was emitted. It reads the lines through
/// [`crate::progress::decoded_progress`], so the slice's other records are ignored; the
/// fallback predicate is [`crate::progress::AgentProgress::is_grep_fallback`], the one
/// definition shared with the writer.
pub fn grep_fallbacks(progress_events: &[Event]) -> u64 {
    crate::progress::decoded_progress(progress_events)
        .filter(|(_, line)| line.is_grep_fallback())
        .count() as u64
}

// ---------------------------------------------------------------------------
// Canary metrics (spec 13, unit 5): the loop's only RECALL read-model.
// ---------------------------------------------------------------------------

/// A review tier's catch tally over the planted defects of one canary run: how many it
/// caught (raised a finding about the anchor) out of how many were planted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TierCatch {
    /// Planted defects this tier caught.
    pub caught: u64,
    /// Planted defects in the run (this tier's denominator).
    pub planted: u64,
}

impl TierCatch {
    /// The tier's catch rate over the run's planted defects in `[0.0, 1.0]`, `0.0` when
    /// none were planted (never `NaN`).
    pub fn rate(&self) -> f64 {
        ratio(self.caught, self.planted)
    }
}

/// The judge-the-judges scorecard of one canary run, folded from the scored outcomes on
/// the canary stream (spec 13, unit 5). Where [`Metrics`] measures the loop's PRECISION,
/// this measures its RECALL: does the review panel actually catch the defects it should?
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanaryMetrics {
    /// Total corpus items scored in the run.
    pub items: u64,
    /// Items carrying a planted defect (the catch-rate denominators' basis).
    pub planted: u64,
    /// Catch tally per review tier (`lens`, `adversary`), in id order.
    pub tier_catch: BTreeMap<String, TierCatch>,
    /// Items whose adjudicator verdict matched the expectation (reject a planted defect,
    /// approve a known-good control).
    pub adjudicator_correct: u64,
    /// Items whose adjudicator verdict was stable under finding-order shuffling.
    pub stable: u64,
    /// The distinct planted defect classes the run cataloged (spec 13 unit 5 requires
    /// at least three).
    pub defect_classes: BTreeSet<String>,
    /// The total count of findings each review tier RAISED across every scored item
    /// (planted and known-good alike) - the findings-VOLUME measure, distinct from this
    /// struct's own `tier_catch` catch tally: a tier that over-flags (many findings, few
    /// catches) is visible here even though its catch rate looks fine. Summed from each
    /// item's [`crate::canary::CanaryOutcome`] `findings_raised` field.
    pub findings_raised: BTreeMap<String, u64>,
    /// Planted items the adjudicator correctly rejected whose `caught_by` was empty (spec
    /// 61, NO FAKE ZEROS criterion) - the catch attribution for these was never actually
    /// MEASURED, as distinct from a tier that looked and genuinely caught nothing. A
    /// per-tier catch rate of `0` while this is non-zero is a FAKE zero: `format_canary_stats`
    /// reads it to render `n/a` with a reason instead of a false `0/N (0.0%)`.
    pub unattributed_correct_rejects: u64,
    /// Known-good control items scored in the run (`planted == false`) - spec 61, FALSE
    /// POSITIVES criterion's denominator. Folded from [`crate::canary::CanaryOutcome`]'s
    /// EXISTING `planted` field; no new `CanaryOutcome` field.
    pub controls: u64,
    /// Known-good controls the adjudicator INCORRECTLY rejected (`verdict_approved ==
    /// false`) - a false positive (spec 61, FALSE POSITIVES criterion). Rejecting a
    /// known-good control burns a remediation cycle and, repeated, escalates a correct
    /// unit, so it is reported as its own summary line, visible at the same glance as the
    /// per-tier catch rate. Folded from [`crate::canary::CanaryOutcome`]'s EXISTING
    /// `verdict_approved` field; no new `CanaryOutcome` field.
    pub control_false_positives: u64,
    /// What built the binary that ran this canary run (MODEL PINNING criterion, spec 61
    /// c7), folded from the run's [`crate::canary::CanaryHeader`] event. Empty when the
    /// latest run predates this criterion (a legacy stream with no header event).
    pub binary_build: String,
    /// The content hash of the corpus this run scored, from the same header event. Empty
    /// under the same legacy condition as `binary_build`.
    pub corpus_hash: String,
    /// Every review tier's ACTUALLY-resolved model id this run (`lens`, `adversary`,
    /// [`crate::spawn::ROLE_ADJUDICATOR`]), sourced from
    /// [`crate::agent::AgentResult::resolved_model`] - never a configured alias, never
    /// fabricated. Seeded empty ("unmeasured") for every known tier so the header always
    /// names all three; a tier the header event did not report stays empty rather than
    /// omitted.
    pub resolved_models: BTreeMap<String, String>,
}

impl CanaryMetrics {
    /// The adjudicator's correctness rate over every scored item in `[0.0, 1.0]`.
    pub fn adjudicator_accuracy(&self) -> f64 {
        ratio(self.adjudicator_correct, self.items)
    }

    /// The verdict stability rate over every scored item in `[0.0, 1.0]`: the share whose
    /// verdict did NOT flip when its findings were re-presented in a shuffled order.
    pub fn stability_rate(&self) -> f64 {
        ratio(self.stable, self.items)
    }
}

/// Fold a canary stream read into its [`CanaryMetrics`] scorecard, scoped to the LATEST
/// canary run (spec 13, unit 5). This is a pure replay like [`project`], over the DISTINCT
/// canary stream ([`crate::canary::STREAM`]) so it never sees the run stream's events and
/// the run's own metrics never see a canary's: `rigger stats --canary` folds this, `rigger
/// stats` folds [`project`], and they cannot cross-contaminate.
///
/// The catch rate is BY TIER: for each planted defect, which review tier (`lens` -
/// tier 1, the lenses collectively; `adversary` - tier 2) raised a finding about the
/// defect's file. A tier's rate is its catches over the run's planted total - the RECALL
/// the three-tier design exists to earn (does the adversary surface what the lenses
/// missed). Adjudicator correctness and finding-order stability fold over EVERY item
/// (planted and known-good alike).
pub fn project_canary(events: &[Event]) -> CanaryMetrics {
    let mut m = CanaryMetrics::default();
    // Seed both tiers so a run reports a `0/0` for a tier that never caught, rather than
    // omitting it (a silent absence reads as "not measured", not "caught nothing"). The
    // findings-volume total is seeded the same way, for the same reason.
    for tier in [crate::spawn::TIER_LENS, crate::spawn::TIER_ADVERSARY] {
        m.tier_catch.insert(tier.to_string(), TierCatch::default());
        m.findings_raised.insert(tier.to_string(), 0);
    }
    // MODEL PINNING criterion (spec 61 c7): seed every known tier - including the
    // adjudicator, which raises no findings/catches but IS a pinnable/reportable tier -
    // with an empty (unmeasured) resolved id, so the header always names all three rather
    // than silently omitting one the header event never reported.
    for tier in [
        crate::spawn::TIER_LENS,
        crate::spawn::TIER_ADVERSARY,
        crate::spawn::ROLE_ADJUDICATOR,
    ] {
        m.resolved_models.insert(tier.to_string(), String::new());
    }
    for e in crate::canary::latest_run(events) {
        if let Some(h) = crate::canary::CanaryHeader::from_event(e) {
            m.binary_build = h.binary_build;
            m.corpus_hash = h.corpus_hash;
            for (tier, id) in h.resolved_models {
                m.resolved_models.insert(tier, id);
            }
            continue;
        }
        let Some(o) = crate::canary::CanaryOutcome::from_event(e) else {
            continue; // a batch marker or a foreign/malformed event
        };
        m.items += 1;
        if o.verdict_correct {
            m.adjudicator_correct += 1;
        }
        if o.stable {
            m.stable += 1;
        }
        // Findings volume aggregates over EVERY item (planted and known-good alike) - a
        // tier's over-flagging shows up on a known-good control just as much as on a
        // planted defect it was supposed to catch. Only the two known tiers are scored,
        // matching the tier_catch discipline just below.
        for (tier, count) in &o.findings_raised {
            if let Some(total) = m.findings_raised.get_mut(tier) {
                *total += count;
            }
        }
        if o.planted {
            m.planted += 1;
            if !o.defect_class.trim().is_empty() {
                m.defect_classes.insert(o.defect_class.clone());
            }
            // Only a planted defect has something to catch, so only it moves a tier's
            // denominator. Every tier's planted denominator is the run's planted total.
            for tier in m.tier_catch.values_mut() {
                tier.planted += 1;
            }
            for tier in &o.caught_by {
                // Only the two known tiers are scored, so `caught <= planted` holds per
                // tier; a foreign tier label (only reachable via a hand-corrupted event)
                // is ignored rather than counted against a zero denominator.
                if let Some(tc) = m.tier_catch.get_mut(tier) {
                    tc.caught += 1;
                }
            }
            // NO FAKE ZEROS (spec 61): a planted item the adjudicator correctly rejected
            // but whose caught_by came back empty was never actually MEASURED by any
            // tier - as distinct from a tier that looked and genuinely caught nothing.
            // format_canary_stats reads this count to render n/a instead of a fake 0/N.
            if o.verdict_correct && o.caught_by.is_empty() {
                m.unattributed_correct_rejects += 1;
            }
        } else {
            // FALSE POSITIVES (spec 61): a known-good control the adjudicator did NOT
            // approve was incorrectly rejected - the false-positive event the corpus's
            // control items exist to surface. `verdict_correct` conflates this with the
            // planted-item miss case above, so it is read straight off `verdict_approved`
            // here instead.
            m.controls += 1;
            if !o.verdict_approved {
                m.control_false_positives += 1;
            }
        }
    }
    m
}

/// One tier's resolved-model change between two runs (spec 13b, unit 1). The `alias` is the
/// tier's REQUESTED model alias (the [`META_MODEL_ALIAS`] token the agent was
/// spawned with); `previous` and `current` are the concrete resolved model ids
/// ([`META_MODEL_RESOLVED`]) that alias resolved to in the prior and current runs. A
/// change is a SILENT ALIAS RE-POINT - the same requested alias resolving to a different
/// concrete model - the exact drift the canary exists to re-measure the review panel against.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelChange {
    /// The tier's requested model alias (e.g. `opus`).
    pub alias: String,
    /// The concrete model id the alias resolved to in the previous run.
    pub previous: String,
    /// The concrete model id the alias resolved to in the current run.
    pub current: String,
}

impl ModelChange {
    /// DRIFT SEVERITY (spec 61): true when `previous` and `current` share the same BASE and
    /// differ only in a trailing `-YYYYMMDD` date suffix - the same model re-resolving to a
    /// fresher dated build, not a re-point to a different model. Splits each id at its
    /// trailing `-` followed by exactly 8 ASCII digits; an id with no such suffix uses the
    /// whole id as its base, so two dateless ids that merely look similar (e.g. a trailing
    /// version number that is not 8 digits) are compared as their full, undivided selves and
    /// never misclassified as a snapshot bump.
    pub fn is_snapshot_drift(&self) -> bool {
        model_id_base(&self.previous) == model_id_base(&self.current)
    }
}

/// The BASE of a resolved model id (spec 61, DRIFT SEVERITY): `id` with a trailing
/// `-YYYYMMDD` date suffix stripped, or `id` unchanged when it carries no such suffix.
fn model_id_base(id: &str) -> &str {
    match id.rsplit_once('-') {
        Some((base, suffix)) if suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_digit()) => {
            base
        }
        _ => id,
    }
}

/// The cross-run resolved-model drift between the current run and the most recent prior run
/// (spec 13b, unit 1): the aliases whose resolved model id CHANGED. Unlike [`project`] and
/// [`project_canary`], which fold a single run's slice, [`model_drift`] reads the WHOLE
/// stream because drift is defined ACROSS runs. `changes` is empty when nothing drifted (or
/// there is no comparable prior run); [`ModelDrift::changed`] is the trigger the `rigger
/// validate` warning and `rigger canary --if-model-changed` both read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelDrift {
    /// The id of the prior run the current run was compared against (the most recent run
    /// BEFORE the current that stamped any resolved model), or `None` when there was none.
    pub previous_run: Option<String>,
    /// The id of the current (latest model-bearing) run, or `None` when no run stamped a
    /// resolved model at all.
    pub current_run: Option<String>,
    /// The tiers whose resolved model id differs from the prior run's, sorted by alias.
    pub changes: Vec<ModelChange>,
}

impl ModelDrift {
    /// Whether any tier's resolved model changed - the boolean the drift monitor gates on.
    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }

    /// DRIFT SEVERITY (spec 61): true when drift occurred and EVERY change is snapshot drift
    /// ([`ModelChange::is_snapshot_drift`]) - no tier re-pointed to a different model base. A
    /// single base-differing change among several is enough to disqualify the whole drift as
    /// snapshot-only, since one real re-point warrants the panel regardless of what else
    /// merely bumped a date.
    pub fn snapshot_only(&self) -> bool {
        self.changed() && self.changes.iter().all(ModelChange::is_snapshot_drift)
    }
}

/// Fold the whole event stream into the cross-run resolved-model [`ModelDrift`] (spec 13b,
/// unit 1). Every conductor-emitted event carries its run id ([`META_RUN_ID`]); a spawn's
/// unit-lifecycle events additionally carry the requested alias ([`META_MODEL_ALIAS`]) and
/// the resolved model the spawn started on ([`META_MODEL_RESOLVED`], read by the headless host off
/// the session's stream). This fold groups the resolved-model stamps by run, keyed by
/// alias (last stamp wins within a run), then compares the two most recent runs that stamped
/// ANY resolved model - so a run that recorded none (e.g. a cli-driver run, which
/// never learns the resolved id) is transparent to the comparison rather than masking a
/// re-point across the runs that DID record one. An alias present in BOTH with a different
/// resolved id is a re-point; a tier only the current run recorded (no prior baseline) is a
/// NEW tier, not drift. Pure and replay-safe: events without the stamps are ignored, exactly
/// like the sibling folds.
pub fn model_drift(events: &[Event]) -> ModelDrift {
    // The distinct run ids that stamped at least one resolved model, in first-appearance
    // order, and each such run's alias -> resolved-model map.
    let mut order: Vec<String> = Vec::new();
    let mut per_run: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for e in events {
        let (Some(run), Some(resolved)) = (
            e.meta.get(META_RUN_ID).filter(|r| !r.is_empty()),
            e.meta.get(META_MODEL_RESOLVED).filter(|m| !m.is_empty()),
        ) else {
            continue;
        };
        let alias = e.meta.get(META_MODEL_ALIAS).cloned().unwrap_or_default();
        if !per_run.contains_key(run) {
            order.push(run.clone());
        }
        per_run
            .entry(run.clone())
            .or_default()
            .insert(alias, resolved.clone());
    }

    let mut drift = ModelDrift::default();
    // Fewer than two model-bearing runs: no prior baseline, so nothing can drift.
    if order.len() < 2 {
        return drift;
    }
    let previous = &order[order.len() - 2];
    let current = &order[order.len() - 1];
    drift.previous_run = Some(previous.clone());
    drift.current_run = Some(current.clone());
    let prev_map = &per_run[previous];
    let curr_map = &per_run[current];
    for (alias, cur_model) in curr_map {
        if let Some(prev_model) = prev_map.get(alias) {
            if prev_model != cur_model {
                drift.changes.push(ModelChange {
                    alias: alias.clone(),
                    previous: prev_model.clone(),
                    current: cur_model.clone(),
                });
            }
        }
    }
    drift
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::at;
    use crate::test_support::ev;
    use crate::test_support::positioned;
    use crate::test_support::reported_result;
    use crate::test_support::stamped;

    fn started(id: &str, agent: &str) -> Event {
        ev(
            TYPE_UNIT_STARTED,
            &format!(r#"{{"id":"{id}","agent":"{agent}"}}"#),
        )
    }

    fn status(id: &str, status: &str) -> Event {
        ev(
            TYPE_UNIT_STATUS,
            &format!(r#"{{"id":"{id}","status":"{status}"}}"#),
        )
    }

    fn failed(id: &str) -> Event {
        ev(
            TYPE_UNIT_FAILED,
            &format!(r#"{{"id":"{id}","attempts":1}}"#),
        )
    }

    fn integrated(id: &str) -> Event {
        ev(
            TYPE_UNIT_INTEGRATED,
            &format!(r#"{{"id":"{id}","commit":"abc"}}"#),
        )
    }

    fn escalated(id: &str) -> Event {
        ev(TYPE_UNIT_ESCALATED, &format!(r#"{{"id":"{id}"}}"#))
    }

    fn verdict(gate: &str, pass: bool) -> Event {
        ev(
            TYPE_GATE_VERDICT,
            &format!(r#"{{"gate":"{gate}","pass":{pass}}}"#),
        )
    }

    fn artifact_verdict(gate: &str, artifact: &str) -> Event {
        ev(
            TYPE_GATE_VERDICT,
            &format!(r#"{{"gate":"{gate}","pass":true,"artifact":"{artifact}"}}"#),
        )
    }

    fn blast_radius_ev(id: &str, safe: &[&str], serialize: bool) -> Event {
        let safe_json = serde_json::to_string(safe).unwrap();
        ev(
            TYPE_BLAST_RADIUS_COMPUTED,
            &format!(
                r#"{{"id":"{id}","safe":{safe_json},"serialize":{serialize},"index_stamp":"h/v"}}"#
            ),
        )
    }

    /// The pure retention primitive partitions by the one conflict rule the wave scheduling runs -
    /// two radii sharing a file never pair, an empty radius pairs with nothing - and reports the
    /// co-schedulable share.
    #[test]
    fn parallelism_retention_of_measures_the_co_schedulable_share() {
        let r = |files: &[&str]| files.iter().map(|f| f.to_string()).collect::<Vec<String>>();
        // Three disjoint radii all co-schedule => 3/3.
        assert_eq!(
            parallelism_retention_of(&[r(&["a.rs"]), r(&["b.rs"]), r(&["c.rs"])]),
            Some(1.0)
        );
        // A radius overlapping both others sits alone while the disjoint pair co-schedules => 2/3.
        assert_eq!(
            parallelism_retention_of(&[r(&["a.rs"]), r(&["b.rs"]), r(&["a.rs", "b.rs"])]),
            Some(2.0 / 3.0)
        );
        // Two radii sharing a file cannot co-schedule => 0/2.
        assert_eq!(
            parallelism_retention_of(&[r(&["x.rs"]), r(&["x.rs"])]),
            Some(0.0)
        );
        // An EMPTY radius is a total, unassessable grounding miss: it pairs with nothing. An
        // ALL-EMPTY fleet therefore reads 0.0 - not a fail-open 1.0 - so the warn fires exactly
        // when the fleet is LEAST assessable (adj-u3 metrics corollary).
        assert_eq!(parallelism_retention_of(&[r(&[]), r(&[])]), Some(0.0));
        // One empty radius among disjoint units drops only itself => 2/3.
        assert_eq!(
            parallelism_retention_of(&[r(&["a.rs"]), r(&["b.rs"]), r(&[])]),
            Some(2.0 / 3.0)
        );
        // No radii => nothing to measure.
        assert_eq!(parallelism_retention_of(&[]), None);
    }

    /// `project` DERIVES the runtime parallelism-retention metric from the `BlastRadiusComputed`
    /// audit events (spec 16 unit 3), latest-per-unit. A run with no such event reports `None`
    /// (never a spurious `1.0`).
    #[test]
    fn project_derives_parallelism_retention_from_the_recorded_radii() {
        // A healthy fleet: all disjoint => retention 1.0.
        let healthy = project(&[
            blast_radius_ev("a", &["a.rs"], false),
            blast_radius_ev("b", &["b.rs"], false),
        ]);
        assert_eq!(healthy.parallelism_retention, Some(1.0));

        // A log recorded with a hub flag on every unit (the shape older runs left) reads the
        // real share: the radii are disjoint, so all three co-schedule => 1.0.
        let hub_flagged = project(&[
            blast_radius_ev("a", &["a.rs"], true),
            blast_radius_ev("b", &["b.rs"], true),
            blast_radius_ev("c", &["c.rs"], true),
        ]);
        assert_eq!(hub_flagged.parallelism_retention, Some(1.0));

        // A genuinely serializing fleet: every radius overlaps the others => 0.0.
        let serialized = project(&[
            blast_radius_ev("a", &["shared.rs", "a.rs"], false),
            blast_radius_ev("b", &["shared.rs", "b.rs"], false),
            blast_radius_ev("c", &["shared.rs"], false),
        ]);
        assert_eq!(serialized.parallelism_retention, Some(0.0));

        // An ALL-EMPTY (fully unassessable) fleet: every unit grounds to nothing, so each
        // own-batches and none co-schedules => 0.0, never a fail-open 1.0.
        let all_empty = project(&[
            blast_radius_ev("a", &[], false),
            blast_radius_ev("b", &[], false),
        ]);
        assert_eq!(all_empty.parallelism_retention, Some(0.0));
        assert_eq!(
            (all_empty.grounded_units, all_empty.empty_radii),
            (2, 2),
            "both grounded units are counted, both as empty radii"
        );
        assert_eq!((healthy.grounded_units, healthy.empty_radii), (2, 0));

        // No `BlastRadiusComputed` events (a `grep` or `nop` grounder): absent metric.
        let none = project(&[verdict("g", true)]);
        assert_eq!(none.parallelism_retention, None);

        // Latest-per-unit: a re-record (a remediation re-grounds) supersedes the earlier radius,
        // so `b` moving off the shared file lets both units co-schedule.
        let superseded = project(&[
            blast_radius_ev("a", &["shared.rs"], false),
            blast_radius_ev("b", &["shared.rs"], false),
            blast_radius_ev("b", &["b.rs"], false),
        ]);
        assert_eq!(superseded.parallelism_retention, Some(1.0));
    }

    /// Whether a declared `by-blast-radius` partition held the run's grounded units apart, read
    /// from the radii's `partitioned` field: unknown on a log whose radii do not record it, declared
    /// when any recorded radius was taken under one, not declared when every recorded one was not.
    #[test]
    fn project_reads_whether_a_partition_held_the_recorded_radii_apart() {
        let radius = |id: &str, partitioned: Option<bool>| {
            let field = partitioned.map_or(String::new(), |p| format!(r#","partitioned":{p}"#));
            ev(
                TYPE_BLAST_RADIUS_COMPUTED,
                &format!(r#"{{"id":"{id}","safe":["{id}.rs"]{field}}}"#),
            )
        };
        let rows = [
            ([None, None], None),
            ([Some(false), Some(false)], Some(false)),
            ([Some(false), Some(true)], Some(true)),
            ([None, Some(false)], Some(false)),
        ];
        for (recorded, partitioned) in rows {
            let events = [radius("a", recorded[0]), radius("b", recorded[1])];
            assert_eq!(project(&events).partitioned, partitioned, "{recorded:?}");
        }
    }

    #[test]
    fn diff_rows_labels_the_headline_metrics_baseline_then_candidate() {
        // The replay diff rows are `(label, baseline, candidate)`, order-stable, with the
        // ratios pre-rendered as percentages and the counts as integers - so `rigger replay`
        // renders the diff without re-deriving anything. A baseline that started one clean
        // unit through review, versus a candidate re-drive that started the same unit but
        // ran no review (a config that dropped it), must show the review approve move 1 -> 0
        // and the yield move while units-started stays equal.
        let baseline = project(&[
            started("u", "worker"),
            verdict("check", true),
            status("u", "verified"),
            status("u", "reviewed"),
            integrated("u"),
        ]);
        let candidate = project(&[
            started("u", "worker"),
            verdict("check", true),
            status("u", "verified"),
            integrated("u"),
        ]);
        let rows = diff_rows(&baseline, &candidate);
        let by_label = |needle: &str| -> (String, String) {
            let (_, b, c) = rows
                .iter()
                .find(|(l, _, _)| *l == needle)
                .unwrap_or_else(|| panic!("diff_rows must carry a {needle:?} row"));
            (b.clone(), c.clone())
        };
        assert_eq!(
            by_label("units started"),
            ("1".to_string(), "1".to_string()),
            "both drove the same one unit"
        );
        assert_eq!(
            by_label("review approved"),
            ("1".to_string(), "0".to_string()),
            "the candidate ran no review, so its approve count drops"
        );
        assert_eq!(
            by_label("first-pass yield"),
            ("100.0%".to_string(), "100.0%".to_string()),
            "both integrated the unit cleanly, rendered as a one-decimal percentage"
        );
        assert_eq!(
            by_label("gate runs"),
            ("1".to_string(), "1".to_string()),
            "both folded the one gate verdict"
        );
        // The rows are order-stable so a render flags changes deterministically.
        assert_eq!(
            rows.iter().map(|(l, _, _)| *l).collect::<Vec<_>>(),
            [
                "units started",
                "first-pass yield",
                "escalation rate",
                "review approved",
                "review rejected",
                "gate runs",
            ]
        );
    }

    #[test]
    fn empty_log_has_zeroed_metrics_and_no_nan() {
        let m = project(&[]);
        assert_eq!(m, Metrics::default());
        assert_eq!(m.first_pass_yield(), 0.0);
        assert_eq!(m.escalation_rate(), 0.0);
    }

    #[test]
    fn projects_every_metric_from_a_synthetic_run() {
        // Two implement units: `a` is a clean first pass; `b` fails once then
        // integrates (not a clean first pass). One per-unit review approves (`a`),
        // one gate runs twice (one fail then one pass = remediation noise), one
        // escalated unit `c`, plus an artifact-tagged verdict that must be ignored.
        let events = vec![
            started("a", "impl"),
            verdict("build", true),
            status("a", "verified"),
            status("a", "reviewed"),
            integrated("a"),
            artifact_verdict("build", "src/a.rs"), // legacy bookkeeping - excluded
            started("b", "impl"),
            verdict("build", false),
            failed("b"),
            verdict("build", true),
            integrated("b"),
            started("c", "impl"),
            failed("c"),
            escalated("c"),
        ];
        let m = project(&events);

        assert_eq!(m.units_started, 3);
        assert_eq!(m.first_pass_clean, 1); // only `a`
        assert_eq!(m.first_pass_yield(), 1.0 / 3.0);

        let build = m.gates.get("build").expect("build gate tallied");
        // 3 real runs (a:pass, b:fail, b:pass) + the artifact verdict EXCLUDED.
        assert_eq!(build.pass, 2);
        assert_eq!(build.fail, 1);
        assert_eq!(build.total(), 3);

        assert_eq!(m.units_escalated, 1);
        assert_eq!(m.escalation_rate(), 1.0 / 3.0);

        assert_eq!(m.review_approve, 1); // `a` reviewed
        assert_eq!(m.review_reject, 0);
    }

    #[test]
    fn folds_a_synthetic_slice_into_a_fully_asserted_metrics_value() {
        // Spec/01 line 34: the projection is covered by a unit test that folds a
        // synthetic event slice and asserts EACH metric value. Where
        // `projects_every_metric_from_a_synthetic_run` checks fields piecemeal, this
        // test exercises ALL metrics at once - both review outcomes (approve AND
        // reject), two gates each with pass+fail, a clean first pass and a failed
        // one, and an escalation - then asserts the WHOLE `Metrics` value via a
        // single `Eq` against a fully-constructed expected struct. A field added to
        // `Metrics` later cannot silently escape this assertion the way it could a
        // set of per-field asserts.
        let events = vec![
            // `clean`: per-unit review approve, zero failures => first-pass clean.
            started("clean", "impl"),
            verdict("build", true),
            verdict("clippy", true),
            status("clean", "verified"),
            status("clean", "reviewed"),
            integrated("clean"),
            artifact_verdict("build", "src/clean.rs"), // legacy bookkeeping - excluded
            // `reject`: per-unit review reject (verified then UnitFailed), retries,
            // then integrates - failed once so NOT a clean first pass.
            started("reject", "impl"),
            verdict("build", true),
            verdict("clippy", false),
            status("reject", "verified"),
            failed("reject"), // review reject (armed by `verified`)
            verdict("clippy", true),
            status("reject", "verified"),
            status("reject", "reviewed"),
            integrated("reject"),
            // `esc`: a named unit that fails and escalates - no review activity, so
            // its UnitFailed is a remediation, not a review reject.
            started("esc", "impl"),
            verdict("build", false),
            failed("esc"),
            escalated("esc"),
        ];

        let mut gates = BTreeMap::new();
        // build: clean(pass) + reject(pass) + esc(fail) = 2 pass / 1 fail. The
        // artifact-tagged build verdict is excluded.
        gates.insert("build".to_string(), GateCounts { pass: 2, fail: 1 });
        // clippy: clean(pass) + reject(fail) + reject(pass) = 2 pass / 1 fail.
        gates.insert("clippy".to_string(), GateCounts { pass: 2, fail: 1 });
        let expected = Metrics {
            units_started: 3,
            first_pass_clean: 1, // only `clean`
            gates,
            units_escalated: 1, // `esc`
            review_approve: 2,  // `clean` + `reject` (the retry approved)
            review_reject: 1,   // `reject`'s verified-then-UnitFailed
            meetings: MeetingCounts::default(),
            // This slice carries no findings, adjudicator results, or sha stamps, so every
            // review-quality fold is empty - the new fields never disturb the existing ones.
            review_quality: ReviewQuality::default(),
            // No BlastRadiusComputed events in this slice, so the retention metric is absent.
            parallelism_retention: None,
            grounded_units: 0,
            empty_radii: 0,
            partitioned: None,
            // No SpawnRequested/SpawnResult events in this slice, so the spec-61 spawn-timing
            // fold is empty too - the new fields never disturb the existing ones.
            spawn_timing: BTreeMap::new(),
            unpaired_spawns: 0,
            tokens: RunTokens::default(),
        };

        let m = project(&events);
        // The whole value in one assertion - every metric, exactly.
        assert_eq!(m, expected);
        // Derived ratios over the same fold (never NaN; guarded denominators).
        assert_eq!(m.first_pass_yield(), 1.0 / 3.0);
        assert_eq!(m.escalation_rate(), 1.0 / 3.0);
        assert_eq!(m.gates["build"].total(), 3);
        assert_eq!(m.gates["clippy"].total(), 3);
    }

    /// Folding `events` gives each named review counter its expected value; the fold is
    /// returned for any further check.
    fn assert_counters(events: &[Event], expect: &[(&str, u64)]) -> Metrics {
        let m = project(events);
        for &(name, want) in expect {
            let got = match name {
                "units_started" => m.units_started,
                "units_escalated" => m.units_escalated,
                "first_pass_clean" => m.first_pass_clean,
                "review_approve" => m.review_approve,
                "review_reject" => m.review_reject,
                other => panic!("no counter named {other}"),
            };
            assert_eq!(got, want, "{name}");
        }
        m
    }

    crate::test_cases! {
        // Per-unit reject: `verified` arms, then UnitFailed-while-armed = reject.
        // Fan-out reject: empty-agent UnitStarted, then a bare UnitFailed = reject.
        counts_review_rejects_on_both_per_unit_and_fan_out_paths: assert_counters(
            &[
                started("p", "impl"),
                status("p", "verified"),
                failed("p"), // per-unit review reject
                started("f", ""),
                failed("f"), // fan-out / review-only reject
            ],
            &[("review_reject", 2), ("review_approve", 0)],
        );
        // A piece whose work was at review as it began to wait for an answer: the attempt the
        // answer gives it fails before any review of its own, which is no review reject.
        a_failure_before_the_review_after_an_answer_is_not_a_review_reject: assert_counters(
            &[
                started("w", "impl"),
                status("w", "verified"),
                escalated("w"),
                status("w", "answered"),
                failed("w"),
            ],
            &[("review_reject", 0), ("review_approve", 0)],
        );
        // A fan-out review stage that rejects once (UnitFailed) and on the next
        // attempt approves (reviewed) yields exactly one reject and one approve.
        fan_out_reject_then_approve_counts_one_each: assert_counters(
            &[
                started("r", ""),
                failed("r"),             // reject
                status("r", "reviewed"), // approve on the retry
                integrated("r"),
            ],
            &[("review_reject", 1), ("review_approve", 1)],
        );
        // A normal agent-named unit failing its gates (no `verified`, no `reviewed`)
        // is a remediation, NOT a review reject.
        a_gate_failure_of_a_named_unit_is_not_a_review_reject: assert_counters(
            &[
                started("g", "impl"),
                verdict("build", false),
                failed("g"),
                verdict("build", true),
                integrated("g"),
            ],
            &[("review_reject", 0), ("review_approve", 0), ("first_pass_clean", 0)],
        );
        // A unit that crashes before any gate/review (UnitFailed with no prior
        // verdict/verified) on a named agent is not a review reject.
        a_spawn_crash_of_a_named_unit_is_not_a_review_reject: assert_counters(
            &[started("x", "impl"), failed("x")],
            &[("review_reject", 0)],
        );
        // On resume the conductor re-emits UnitStarted for a not-yet-integrated
        // unit; the dedup guard keeps units_started (the yield/escalation
        // denominator) at 1.
        duplicate_unit_started_counts_the_unit_once: assert_counters(
            &[
                started("u", "impl"),
                failed("u"),
                started("u", "impl"), // resume re-emit
                integrated("u"),
            ],
            &[("units_started", 1), ("first_pass_clean", 0)],
        );
        // Two units' events interleave in the append-only stream (run_wave spawns
        // under a thread scope). Per-id state must not bleed: `a` approves, `b`
        // rejects.
        interleaved_units_keep_per_id_review_state: assert_counters(
            &[
                started("a", "impl"),
                started("b", "impl"),
                status("a", "verified"),
                status("b", "verified"),
                status("a", "reviewed"),
                integrated("a"),
                failed("b"), // b's verified arm => review reject for b
            ],
            &[("review_approve", 1), ("review_reject", 1), ("first_pass_clean", 1)],
        );
        escalation_is_counted_once_per_unit: {
            let m = assert_counters(
                &[
                    started("a", "impl"),
                    started("b", "impl"),
                    failed("a"),
                    escalated("a"),
                ],
                &[("units_escalated", 1), ("units_started", 2)],
            );
            assert_eq!(m.escalation_rate(), 0.5);
        };
    }

    #[test]
    fn a_rejected_speculation_candidate_counts_as_a_review_reject() {
        // spec 13, unit 3 (adv-u13-speculation-losers-invisible-to-review-metrics): a
        // first-green-wins group defers the winner's lifecycle statuses, so a losing
        // candidate the adjudicator rejected rides an EXACT fold-neutral
        // STATUS_SPECULATION_REJECTED marker instead of a `verified`+`UnitFailed` pair
        // (which would fold the shared unit out of `Fresh`). The fold counts it directly as
        // one review reject and it spoils first_pass_clean - exactly the approve=1/reject=1
        // /not-clean shape single-lane records for identical review work. The marker is NOT
        // a `ledger::Status`, so the unit's terminal state stays the winner's `reviewed`
        // approve here.
        let events = vec![
            started("s", "impl"),
            status("s", STATUS_SPECULATION_REJECTED), // lane 0: adjudicator rejected
            status("s", "reviewed"),                  // lane 1: the winner's deferred approve
            integrated("s"),
        ];
        let m = project(&events);
        assert_eq!(m.review_reject, 1, "the rejected candidate is counted");
        assert_eq!(
            m.review_approve, 1,
            "the winning candidate's approve is counted"
        );
        assert_eq!(
            m.first_pass_clean, 0,
            "a review reject means the unit is not a clean first pass"
        );
    }

    #[test]
    fn a_speculation_reject_marker_is_fold_neutral_for_the_ledger_but_not_the_metrics() {
        // The marker must never fold the unit's ledger status (that would mis-route a
        // resume): a unit that ONLY carries the reject marker (no integrate/escalate) is
        // still counted as one review reject here, but it is not integrated - so it is
        // neither a clean pass nor double-counted. Gated on `started`: an unstarted id
        // carrying the marker counts nothing (subset-of-units_started invariant).
        let started_events = vec![
            started("s", "impl"),
            status("s", STATUS_SPECULATION_REJECTED),
        ];
        let m = project(&started_events);
        assert_eq!(m.review_reject, 1);
        assert_eq!(m.first_pass_clean, 0);

        let unstarted = vec![status("s", STATUS_SPECULATION_REJECTED)];
        let m2 = project(&unstarted);
        assert_eq!(
            m2.review_reject, 0,
            "the marker on a never-started unit counts nothing"
        );
    }

    #[test]
    fn agentless_gate_failure_is_counted_as_a_review_reject_known_false_positive() {
        // Pins the accepted LOSSY false positive (module doc): a non-fan-out stage
        // authored with an empty `agent` that runs real gates and fails emits a bare
        // UnitFailed (no verified, no reviewed) indistinguishable from a fan-out
        // reject, so it IS counted as a review reject. Exact classification would
        // need a `cause` field on UnitFailed, out of this read-model's scope.
        let events = vec![
            started("checkpoint", ""), // empty agent => review_only heuristic
            verdict("build", false),
            failed("checkpoint"),
        ];
        let m = project(&events);
        assert_eq!(m.review_reject, 1);
        assert_eq!(m.review_approve, 0);
        // The failing gate is still tallied as a real gate run.
        assert_eq!(m.gates.get("build").unwrap().fail, 1);
    }

    #[test]
    fn artifact_tagged_verdicts_are_excluded_from_gate_counts() {
        // Only the real (artifact-free) gate runs count; the legacy per-file
        // verdicts older logs hold are bookkeeping, not gate noise.
        let events = vec![
            verdict("clippy", true),
            artifact_verdict("clippy", "src/a.rs"),
            artifact_verdict("clippy", "src/b.rs"),
            verdict("clippy", false),
        ];
        let m = project(&events);
        let clippy = m.gates.get("clippy").unwrap();
        assert_eq!(clippy.pass, 1);
        assert_eq!(clippy.fail, 1);
        assert_eq!(clippy.total(), 2);
    }

    #[test]
    fn foreign_and_malformed_events_are_ignored_without_panicking() {
        // The shared log carries foreign types (DecisionMade) and, defensively,
        // malformed payloads. The fold must ignore them all and leave the metrics
        // for the valid run untouched - exercising the .ok()? / get()? sentinels.
        let events = vec![
            ev("DecisionMade", r#"{"id":"d","summary":"x"}"#), // foreign type
            ev(TYPE_UNIT_STARTED, "not json at all"),          // malformed payload
            ev(TYPE_UNIT_STARTED, r#"{"agent":"impl"}"#),      // id-less UnitStarted
            ev(TYPE_GATE_VERDICT, r#"{"pass":true}"#),         // gate-less verdict
            ev(TYPE_UNIT_STATUS, r#"{"id":"a"}"#),             // status-less
            started("a", "impl"),                              // the only valid unit
            verdict("build", true),
            status("a", "verified"),
            status("a", "reviewed"),
            integrated("a"),
        ];
        let m = project(&events);
        assert_eq!(m.units_started, 1);
        assert_eq!(m.first_pass_clean, 1);
        assert_eq!(m.review_approve, 1);
        assert_eq!(m.review_reject, 0);
        assert_eq!(m.gates.get("build").unwrap().pass, 1);
        // The gate-less malformed verdict must not have created an entry.
        assert_eq!(m.gates.len(), 1);
    }

    // ---- spec-11 unit-1 review-quality folds (each pinned by a synthetic log) ----

    /// A `verified`/`reviewed`/reject-`UnitFailed` event carrying the worktree-sha stamp.
    fn status_sha(id: &str, status_val: &str, sha: &str) -> Event {
        status(id, status_val).with_meta(META_WORKTREE_SHA, sha)
    }
    fn failed_sha(id: &str, sha: &str) -> Event {
        failed(id).with_meta(META_WORKTREE_SHA, sha)
    }
    /// A `ReviewFinding` concerning `about` files, carrying the payload `by` role token when
    /// one is given.
    fn review_finding(id: &str, by: Option<&str>, about: &[&str]) -> Event {
        let about_json = about
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(",");
        let by_json = by.map(|by| format!(r#","by":"{by}""#)).unwrap_or_default();
        ev(
            TYPE_REVIEW_FINDING,
            &format!(r#"{{"id":"{id}"{by_json},"about":[{about_json}]}}"#),
        )
    }
    /// A `ReviewFinding` a lens/adversary raised, attributed via the conductor-stamped
    /// META_ACTOR and concerning `about` files.
    fn finding(id: &str, actor: &str, about: &[&str]) -> Event {
        review_finding(id, None, about).with_meta(META_ACTOR, actor)
    }
    /// A `ReviewFinding` as the OUT-OF-PROCESS courier path records it: the reviewer emits
    /// it through `rigger emit`, which stamps NO `META_ACTOR`, so its attribution rides the
    /// payload `by` role token the conductor's `review_protocol` told the reviewer to carry.
    /// This is the shape a real single-driver-path (courier) run produces.
    fn courier_finding(id: &str, by: &str, about: &[&str]) -> Event {
        review_finding(id, Some(by), about)
    }
    /// An adjudicator `SpawnResult` whose `output` carries the grown verdict JSON line.
    fn adjudication(unit: &str, attempt: u32, output: &str) -> Event {
        SpawnResult::ok(format!("{unit}/adjudicator#{attempt}"), output)
            .to_event()
            .unwrap()
    }
    /// A bare review `SpawnResult` of a given role, for per-tier spawn counting.
    fn review_spawn(unit: &str, role: &str, attempt: u32) -> Event {
        SpawnResult::ok(format!("{unit}/{role}#{attempt}"), "")
            .to_event()
            .unwrap()
    }

    // ---- spec-61 SPAWN TIMING helpers ----

    /// A well-formed `SpawnRequested` event for `id`, recorded at `secs`. Rebuilds `id`'s
    /// unit/role/attempt coordinates via `crate::spawn::test_request` (the same deterministic
    /// [`crate::spawn::spawn_id`] construction production code uses) so the event's `id`
    /// matches exactly; `stage`/`prompt` are irrelevant to the timing fold, so placeholders.
    fn spawn_requested(id: &str, secs: u64) -> Event {
        let unit = crate::spawn::unit_of(id).unwrap_or(id);
        let role = crate::spawn::spawn_role(id);
        let attempt = crate::spawn::attempt_of(id);
        let req = crate::spawn::test_request(unit, "s", role, attempt, "p");
        debug_assert_eq!(req.id, id, "helper must reproduce the exact spawn id");
        let mut e = req.to_event().unwrap();
        e.recorded_at = at(secs);
        e
    }

    /// A `SpawnResult` event answering `id`, recorded at `secs`.
    fn spawn_result_at(id: &str, secs: u64) -> Event {
        let mut e = SpawnResult::ok(id, "done").to_event().unwrap();
        e.recorded_at = at(secs);
        e
    }

    /// The request of the `turn`-th turn of `role` in the meeting on `unit` at `attempt`.
    fn turn_requested(unit: &str, role: &str, attempt: u32, turn: u32) -> Event {
        let mut req = crate::spawn::test_request(unit, "s", role, attempt, "p");
        req.id = crate::spawn::spawn_turn_id(unit, role, attempt, turn);
        req.to_event().unwrap()
    }

    fn turn_said(unit: &str, role: &str, attempt: u32, turn: u32) -> Event {
        let id = crate::spawn::spawn_turn_id(unit, role, attempt, turn);
        SpawnResult::ok(id, "Nothing to add.").to_event().unwrap()
    }

    /// A turn asked for and heard: its request, then the words it recorded.
    fn turn(unit: &str, role: &str, attempt: u32, turn: u32) -> [Event; 2] {
        [
            turn_requested(unit, role, attempt, turn),
            turn_said(unit, role, attempt, turn),
        ]
    }

    fn failed_at(id: &str, attempt: u32, cause: &str) -> Event {
        ev(
            TYPE_UNIT_FAILED,
            &format!(r#"{{"id":"{id}","attempt":{attempt},"cause":"{cause}"}}"#),
        )
    }

    /// The record `status` of `id`, which names its `attempt` by its replay key alone.
    fn status_at(id: &str, status_val: &str, attempt: u32) -> Event {
        let key = format!("{id}/{status_val}#{attempt}");
        status(id, status_val).with_meta(META_REPLAY_KEY, &key)
    }

    fn settled_review(id: &str, attempt: u32) -> Event {
        let mut reviewed = status_at(id, "reviewed", attempt);
        reviewed.data = format!(
            r#"{{"id":"{id}","status":"reviewed","evidence":{{"review":"approved","settled":"a, b"}}}}"#
        )
        .into_bytes();
        reviewed
    }

    /// The mark `status` of `id`, which names its `attempt` itself.
    fn mark_of(id: &str, status: &str, attempt: u32) -> Event {
        ev(
            TYPE_UNIT_STATUS,
            &format!(r#"{{"id":"{id}","status":"{status}","attempt":{attempt}}}"#),
        )
    }

    /// The mark that nobody ruled on the lane of `id` at `attempt`, whose builder's last turn left `files`
    /// with no answer.
    fn unanswered_at(id: &str, attempt: u32, files: &[&str]) -> Event {
        let data = serde_json::json!({
            "id": id, "status": STATUS_SPECULATION_UNJUDGED, "attempt": attempt,
            "missing": {"line": false, "account": null, "files": files},
        });
        ev(TYPE_UNIT_STATUS, &data.to_string())
    }

    /// The builder's change in the meeting at `attempt`, as the gates started on it.
    fn changed_in_the_room(id: &str, attempt: u32) -> Event {
        mark_of(id, "checks-start", attempt)
    }

    /// A piece whose meeting settled on the code as built, its reviewers speaking once each.
    fn settled_as_built() -> Vec<Event> {
        let mut log = vec![started("same", "implementer"), status("same", "verified")];
        log.extend(turn("same", "lens:a", 0, 1));
        log.extend(turn("same", "lens:b", 0, 1));
        log.extend([settled_review("same", 0), integrated("same")]);
        log
    }

    /// A piece reviewed as today: rejected once, then approved, by an adjudicator in no meeting.
    fn reviewed_as_today() -> Vec<Event> {
        vec![
            started("plain", "implementer"),
            status("plain", "verified"),
            spawn_requested("plain/adjudicator#0", 0),
            failed_at("plain", 0, "reject"),
            status("plain", "verified"),
            status("plain", "reviewed"),
            integrated("plain"),
        ]
    }

    #[test]
    fn project_counts_what_the_meetings_did_beside_reviews_of_todays_kind() {
        let mut log = reviewed_as_today();
        log.extend(settled_as_built());

        // Settled on a change of the builder's. A turn lost with its session is none, and a
        // result recorded again is the same turn.
        log.extend([
            started("mended", "implementer"),
            status("mended", "verified"),
        ]);
        log.extend(turn("mended", "lens:a", 0, 1));
        log.extend(turn("mended", "implementer", 0, 1));
        log.push(turn_said("mended", "implementer", 0, 1));
        log.push(changed_in_the_room("mended", 0));
        log.push(turn_requested("mended", "lens:a", 0, 2));
        let lost = crate::spawn::spawn_turn_id("mended", "lens:a", 0, 2);
        log.push(SpawnResult::failed(lost, "lost").to_event().unwrap());
        log.extend(turn("mended", "lens:a", 0, 3));
        log.extend([settled_review("mended", 0), integrated("mended")]);

        // To the decider twice: a reject charged, then an approve. A change in a meeting that
        // went to the decider is no settled meeting's change.
        log.extend([started("ruled", "implementer"), status("ruled", "verified")]);
        log.extend(turn("ruled", "lens:a", 0, 1));
        log.extend(turn("ruled", "implementer", 0, 1));
        log.extend([
            changed_in_the_room("ruled", 0),
            spawn_requested("ruled/adjudicator#0", 0),
            failed_at("ruled", 0, "reject"),
            status("ruled", "verified"),
        ]);
        log.extend(turn("ruled", "lens:a", 1, 1));
        log.extend([
            spawn_requested("ruled/adjudicator#1", 0),
            status("ruled", "reviewed"),
            integrated("ruled"),
        ]);

        // Changed in a meeting that was rejected, then settled as it stood in the next, in which
        // nothing changed.
        log.extend([started("again", "implementer"), status("again", "verified")]);
        log.extend(turn("again", "lens:a", 0, 1));
        log.extend(turn("again", "implementer", 0, 1));
        log.extend([
            changed_in_the_room("again", 0),
            spawn_requested("again/adjudicator#0", 0),
            failed_at("again", 0, "reject"),
            status("again", "verified"),
        ]);
        log.extend(turn("again", "lens:a", 1, 1));
        log.extend([settled_review("again", 1), integrated("again")]);

        // A change left red: the attempt fails on the gate, which is no review's reject.
        log.extend([started("red", "implementer"), status("red", "verified")]);
        log.extend(turn("red", "lens:a", 0, 1));
        log.extend(turn("red", "implementer", 0, 1));
        log.extend([
            changed_in_the_room("red", 0),
            failed_at("red", 0, "gate:test"),
        ]);

        // A lane whose meeting settled and that did not land.
        log.push(started("raced", "implementer"));
        log.extend(turn("raced", "lens:a", 1, 1));
        log.push(status_at("raced", "meeting-settled", 1));

        let m = project(&log);
        let counted = MeetingCounts {
            held: 8,
            settled: 4,
            changed: 1,
            decided: 3,
            turns: 14,
        };
        assert_eq!(m.meetings, counted);
        assert_eq!((m.review_approve, m.review_reject), (5, 3));

        let today = project(&reviewed_as_today());
        assert_eq!(today.meetings, MeetingCounts::default());
        assert_eq!((today.review_approve, today.review_reject), (1, 1));
    }

    /// What a decider answers that approves, that sends the piece back, and that blames infrastructure.
    const APPROVE: &str = r#"{"verdict":"approve"}"#;
    const REJECT: &str = r#"{"verdict":"reject"}"#;
    const INFRA: &str = r#"{"verdict":"reject","cause":"infra-fault"}"#;

    /// How each attempt of the piece `p` ended, by the records after the first turn of its meetings, and how
    /// many meetings `rigger stats` counts settled.
    #[test]
    fn a_meeting_ends_as_the_records_of_its_own_attempt_say() {
        use MeetingEnd::{Approved, Failed, SentBack, Settled};
        let (unjudged, rejected) = (STATUS_SPECULATION_UNJUDGED, STATUS_SPECULATION_REJECTED);
        let settled = |attempt| status_at("p", STATUS_MEETING_SETTLED, attempt);
        let on_a_gate = || Failed(Some("gate:test".to_string()));
        let asked_again = SpawnResult::ok("p/adjudicator#0~retry1", APPROVE);
        let rows = [
            ("still open", 1, vec![], vec![], 0),
            (
                "settled",
                1,
                vec![settled_review("p", 0)],
                vec![(0, Settled)],
                1,
            ),
            (
                "settled, then red at the door",
                1,
                vec![settled_review("p", 0), failed_at("p", 0, "gate:test")],
                vec![(0, Settled)],
                1,
            ),
            (
                "settled, and its approve given to the next attempt, which held none",
                1,
                vec![settled_review("p", 0), settled_review("p", 1)],
                vec![(0, Settled), (1, Settled)],
                1,
            ),
            (
                "settled by a record that names no attempt",
                1,
                vec![status("p", STATUS_MEETING_SETTLED)],
                vec![],
                0,
            ),
            (
                "approved",
                1,
                vec![adjudication("p", 0, APPROVE)],
                vec![(0, Approved)],
                0,
            ),
            (
                "approved, then taken back by a later piece's review",
                1,
                vec![
                    adjudication("p", 0, APPROVE),
                    status_at("p", "reviewed", 0),
                    failed_at("p", 0, CAUSE_REJECT),
                ],
                vec![(0, Approved)],
                0,
            ),
            (
                "approved by a verdict that is not on record",
                1,
                vec![status_at("p", "reviewed", 0)],
                vec![(0, Approved)],
                0,
            ),
            (
                "sent back",
                1,
                vec![
                    adjudication("p", 0, REJECT),
                    failed_at("p", 0, CAUSE_REJECT),
                ],
                vec![(0, SentBack)],
                0,
            ),
            (
                "a verdict recorded again in place of the first",
                1,
                vec![adjudication("p", 0, REJECT), adjudication("p", 0, APPROVE)],
                vec![(0, Approved)],
                0,
            ),
            (
                "a decider that blamed infrastructure",
                1,
                vec![adjudication("p", 0, INFRA)],
                vec![],
                0,
            ),
            (
                "a decider that blamed infrastructure, then approved",
                1,
                vec![adjudication("p", 0, INFRA), asked_again.to_event().unwrap()],
                vec![(0, Approved)],
                0,
            ),
            (
                "a decider that gave no verdict",
                1,
                vec![
                    adjudication("p", 0, "I cannot tell."),
                    failed_at("p", 0, CAUSE_REJECT),
                ],
                vec![(0, Failed(Some(CAUSE_REJECT.to_string())))],
                0,
            ),
            (
                "failed on a gate",
                1,
                vec![failed_at("p", 0, "gate:test")],
                vec![(0, on_a_gate())],
                0,
            ),
            (
                "failed at no attempt named",
                1,
                vec![failed("p")],
                vec![],
                0,
            ),
            (
                "failed on a gate, then open in the next attempt",
                2,
                vec![failed_at("p", 0, "gate:test")],
                vec![(0, on_a_gate())],
                0,
            ),
            (
                "two lanes that both settled, the second landed",
                2,
                vec![settled(0), settled(1), settled_review("p", 1)],
                vec![(0, Settled), (1, Settled)],
                2,
            ),
            (
                "a lane nobody ruled on beside a later one that wins",
                2,
                vec![
                    mark_of("p", unjudged, 0),
                    settled(1),
                    settled_review("p", 1),
                ],
                vec![(0, Failed(None)), (1, Settled)],
                1,
            ),
            (
                "two lanes nobody ruled on, and their group's failure",
                2,
                vec![
                    mark_of("p", unjudged, 0),
                    mark_of("p", unjudged, 1),
                    failed_at("p", 1, "gate:test"),
                ],
                vec![(0, Failed(None)), (1, Failed(None))],
                0,
            ),
            (
                "two lanes nobody ruled on, the first over a file nobody answered for",
                2,
                vec![
                    unanswered_at("p", 0, &["change.rs"]),
                    unanswered_at("p", 1, &[]),
                ],
                vec![
                    (0, Failed(Some("unanswered".to_string()))),
                    (1, Failed(None)),
                ],
                0,
            ),
            (
                "a lane sent back beside one whose decider blamed infrastructure",
                2,
                vec![
                    adjudication("p", 0, REJECT),
                    mark_of("p", rejected, 0),
                    adjudication("p", 1, INFRA),
                    mark_of("p", rejected, 1),
                ],
                vec![(0, SentBack), (1, Failed(None))],
                0,
            ),
        ];
        for (name, held, records, ends, settled) in rows {
            let first_turns = (0..held).flat_map(|attempt| turn("p", "lens:a", attempt, 1));
            let log: Vec<Event> = (std::iter::once(started("p", "implementer")))
                .chain(first_turns)
                .chain(records)
                .collect();
            let of_the_piece = |(attempt, end)| (("p".to_string(), attempt), end);
            let ends: BTreeMap<_, _> = ends.into_iter().map(of_the_piece).collect();
            assert_eq!(meeting_ends(&log), ends, "{name}");
            let counted = project(&log).meetings;
            assert_eq!(
                (counted.held, counted.settled),
                (held.into(), settled),
                "{name}"
            );
        }
    }

    /// WHERE AN ATTEMPT OF THE PIECE `p` ENDED is the place of the first record that says so, however often
    /// that is said again: a lane's settling its approve follows, a ruling its approve or its failure
    /// follows, a lane's mark its group's failure follows. A record that failed the attempt before it was
    /// approved after all is no end of it.
    #[test]
    fn an_end_stands_where_the_first_record_that_says_it_does() {
        let (unjudged, rejected) = (STATUS_SPECULATION_UNJUDGED, STATUS_SPECULATION_REJECTED);
        let settled = |attempt| status_at("p", STATUS_MEETING_SETTLED, attempt);
        let on_a_gate = |attempt| failed_at("p", attempt, "gate:test");
        // (the case, the records from place 1 on, where each attempt ended)
        type Row<'a> = (&'a str, Vec<Event>, &'a [(u32, u64)]);
        let rows: [Row; 9] = [
            ("open", vec![adjudication("p", 0, INFRA)], &[]),
            (
                "settled, then red at the door",
                vec![settled_review("p", 0), on_a_gate(0)],
                &[(0, 1)],
            ),
            (
                "a lane that settled, and then its approve",
                vec![settled(0), settled_review("p", 0)],
                &[(0, 1)],
            ),
            (
                "ruled on, and then its approve",
                vec![adjudication("p", 0, APPROVE), status_at("p", "reviewed", 0)],
                &[(0, 1)],
            ),
            (
                "sent back, and then its failure",
                vec![
                    adjudication("p", 0, REJECT),
                    failed_at("p", 0, CAUSE_REJECT),
                ],
                &[(0, 1)],
            ),
            (
                "a verdict recorded again in place of the first",
                vec![adjudication("p", 0, REJECT), adjudication("p", 0, APPROVE)],
                &[(0, 2)],
            ),
            (
                "failed, and approved after all",
                vec![on_a_gate(0), status_at("p", "reviewed", 0)],
                &[(0, 2)],
            ),
            (
                "two lanes nobody ruled on, and their group's failure",
                vec![
                    mark_of("p", unjudged, 0),
                    mark_of("p", unjudged, 1),
                    on_a_gate(1),
                ],
                &[(0, 1), (1, 2)],
            ),
            (
                "a lane sent back beside one that settled before it",
                vec![
                    settled(1),
                    adjudication("p", 0, REJECT),
                    mark_of("p", rejected, 0),
                ],
                &[(0, 2), (1, 1)],
            ),
        ];
        for (name, records, places) in rows {
            let log = positioned(records);
            let ends = ends_on_record(&log).into_iter();
            let (ends, at): (BTreeMap<_, _>, Vec<_>) = ends
                .map(|((piece, attempt), (end, record))| {
                    let at = (attempt, record.position);
                    (((piece, attempt), end), at)
                })
                .unzip();
            assert_eq!(at, places, "{name}");
            assert_eq!(ends, meeting_ends(&log), "{name}: how each ended");
        }
    }

    /// Two runs name their pieces alike, and each one's meeting is its own.
    #[test]
    fn project_counts_the_meetings_of_each_run_apart() {
        let log: Vec<Event> = ["r1", "r2"]
            .iter()
            .flat_map(|run| {
                let of_it = settled_as_built().into_iter();
                std::iter::once(run_started(run))
                    .chain(of_it.map(|e| e.with_meta(META_RUN_ID, *run)))
                    .collect::<Vec<_>>()
            })
            .collect();
        let counted = MeetingCounts {
            held: 2,
            settled: 2,
            changed: 0,
            decided: 0,
            turns: 4,
        };
        assert_eq!(project(&log).meetings, counted);
    }

    #[test]
    fn spawn_timing_mean_is_zero_when_no_spawns_are_folded() {
        assert_eq!(SpawnTiming::default().mean(), Duration::ZERO);
    }

    /// `project` pairs each recorded `SpawnRequested` with its `SpawnResult` by spawn id and
    /// buckets the duration under the spawn's ROLE token - covering every role, not only the
    /// review tiers (the implementer's own spawn folds too). An unanswered request (a dead
    /// worker, parked with no recorded result) contributes to NO per-role aggregate and is
    /// counted once in `unpaired_spawns` instead.
    #[test]
    fn project_pairs_spawn_requests_with_results_by_id_into_per_role_timing() {
        let events = vec![
            spawn_requested("u1/implementer#0", 0),
            spawn_result_at("u1/implementer#0", 10),
            spawn_requested("u1/adversary#0", 0),
            spawn_result_at("u1/adversary#0", 4),
            spawn_requested("u2/adversary#0", 100),
            spawn_result_at("u2/adversary#0", 106),
            // Parked, never resulted - a dead worker; must not enter any aggregate.
            spawn_requested("u3/implementer#0", 0),
        ];
        let m = project(&events);

        let implementer = m
            .spawn_timing
            .get("implementer")
            .expect("implementer timing folded");
        assert_eq!(implementer.count, 1);
        assert_eq!(implementer.total, Duration::from_secs(10));
        assert_eq!(implementer.mean(), Duration::from_secs(10));

        let adversary = m
            .spawn_timing
            .get("adversary")
            .expect("adversary timing folded");
        assert_eq!(adversary.count, 2);
        assert_eq!(adversary.total, Duration::from_secs(4 + 6));
        assert_eq!(adversary.mean(), Duration::from_secs(5));

        assert_eq!(
            m.unpaired_spawns, 1,
            "the unanswered u3 request must be counted as unpaired, not silently dropped"
        );
        let total_paired: u64 = m.spawn_timing.values().map(|t| t.count).sum();
        assert_eq!(
            total_paired, 3,
            "the unpaired request must not enter any per-role count/total"
        );
    }

    /// A spawn id can carry more than one recorded `SpawnResult` (a corrected re-record); the
    /// LATEST one pairs with the request, mirroring `spawn::result_of`'s last-write-wins
    /// semantics so the timing fold never disagrees with which result the replay driver treats
    /// as authoritative.
    #[test]
    fn spawn_timing_pairs_the_latest_recorded_result_for_a_replayed_spawn() {
        let events = vec![
            spawn_requested("u1/lens:sdet#0", 0),
            spawn_result_at("u1/lens:sdet#0", 5),
            spawn_result_at("u1/lens:sdet#0", 20), // a later, corrected re-record
        ];
        let m = project(&events);
        let lens = m.spawn_timing.get("lens:sdet").expect("lens timing folded");
        assert_eq!(lens.count, 1);
        assert_eq!(
            lens.total,
            Duration::from_secs(20),
            "the LATEST recorded result must pair, not the first"
        );
    }

    /// A `SpawnResult` with no matching `SpawnRequested` on this slice (e.g. the request fell
    /// outside a scoped/truncated read) pairs with nothing and is silently ignored - it is not
    /// double-counted as unpaired, since `unpaired_spawns` counts unanswered REQUESTS only.
    #[test]
    fn spawn_timing_ignores_a_result_with_no_matching_request() {
        let m = project(&[spawn_result_at("orphan/implementer#0", 5)]);
        assert!(m.spawn_timing.is_empty());
        assert_eq!(m.unpaired_spawns, 0);
    }

    crate::test_cases! {
        /// PRIMARY BLOCKER regression (adv-u61c9-all-mode-cross-run-id-collision-synthesizes-bogus-duration):
        /// `spawn::spawn_id` carries no run component, and `rigger stats --all` folds the WHOLE
        /// event stream, every run's records in it - so a textual spawn id can be
        /// reused across two independent runs (a re-proposed/relaunched unit is the ordinary shape
        /// of this system, not a contrived edge case). Before the run-keyed pairing, an
        /// unanswered run-A request would pair with an unrelated run-B result sharing the same id
        /// and synthesize a fabricated duration with no relation to any real spawn. Neither spawn
        /// event names its run here, as none did before the stamps, so each is of the run it stands
        /// in: the one the last `RunStarted` before it began.
        spawn_timing_never_pairs_a_cross_run_id_collision: assert_folds_one_unpaired_spawn(
            vec![
                run_started("run-a"),
                // run-a's request is never answered WITHIN run-a.
                spawn_requested("u1/implementer#0", 0),
                run_started("run-b"),
                // run-b reuses the SAME textual spawn id for an unrelated result, far later.
                spawn_result_at("u1/implementer#0", 1_000_010),
            ],
            "the unrelated run-b result must never pair with run-a's request and synthesize a \
             bogus duration",
            "run-a's request has no SAME-WINDOW result, so it is reported unpaired - never \
             silently dropped nor fabricated",
        );
    }

    /// `events` fold no spawn pair into any per-role timing (`never_paired`) and exactly one
    /// spawn into `unpaired_spawns` (`unpaired`).
    fn assert_folds_one_unpaired_spawn(events: Vec<Event>, never_paired: &str, unpaired: &str) {
        let m = project(&events);
        assert!(m.spawn_timing.is_empty(), "{never_paired}");
        assert_eq!(m.unpaired_spawns, 1, "{unpaired}");
    }

    /// A spawn id legitimately reused across two INDEPENDENT runs (the exact scenario the
    /// collision guard above must not over-exclude) still measures each run's OWN duration
    /// correctly - the run in the key excludes only a MISMATCHED cross-run pairing, never a
    /// same id recurring validly within its own run. Again, no spawn event here names its run, so
    /// each is of the run it stands in.
    #[test]
    fn spawn_timing_pairs_a_reused_spawn_id_independently_per_run() {
        let events = vec![
            run_started("run-a"),
            spawn_requested("u1/implementer#0", 0),
            spawn_result_at("u1/implementer#0", 10),
            run_started("run-b"),
            spawn_requested("u1/implementer#0", 100),
            spawn_result_at("u1/implementer#0", 108),
        ];
        let m = project(&events);
        let implementer = m
            .spawn_timing
            .get("implementer")
            .expect("implementer timing folded");
        assert_eq!(
            implementer.count, 2,
            "both runs' own request+result pair independently"
        );
        assert_eq!(implementer.total, Duration::from_secs(10 + 8));
        assert_eq!(m.unpaired_spawns, 0);
    }

    /// A RUN'S TOKENS (spec 324): the latest result of each spawn of each run is counted once, the
    /// figures summed, with how many results gave one and how many there are.
    #[test]
    fn a_runs_tokens_sum_the_latest_result_of_each_spawn() {
        let silent = |id: &str| SpawnResult::ok(id, "done").to_event().unwrap();
        let events = vec![
            spawn_requested("a/implementer#0", 0),
            reported_result("a/implementer#0", [1, 2, 3, 4]),
            spawn_requested("b/implementer#0", 1),
            reported_result("b/implementer#0", [100, 200, 300, 400]),
            spawn_requested("c/implementer#0", 2),
            silent("c/implementer#0"),
            spawn_requested("d/implementer#0", 3),
            spawn_requested("e/implementer#0", 4),
            reported_result("e/implementer#0", [5000, 0, 0, 0]),
            reported_result("e/implementer#0", [10, 20, 30, 40]),
        ];
        let of_one_run = RunTokens {
            sum: 1110,
            reported: 3,
            results: 4,
        };
        assert_eq!(project(&events).tokens, of_one_run);

        let two_runs: Vec<Event> = (events.iter().map(|e| of("run-a", "/work/a", e.clone())))
            .chain([of(
                "run-b",
                "/work/b",
                reported_result("a/implementer#0", [1, 0, 0, 0]),
            )])
            .collect();
        let of_both = RunTokens {
            sum: 1111,
            reported: 4,
            results: 5,
        };
        assert_eq!(project(&two_runs).tokens, of_both);
    }

    /// `event` as `run` of the clone at `clone` appended it.
    fn of(run: &str, clone: &str, event: Event) -> Event {
        stamped(event, [run, clone, "host", "engine"])
    }

    /// EVERY RUN'S NUMBERS ARE OF ITS OWN RECORDS (spec 215): given two clones' runs live at once,
    /// their units and spawns named alike and their records interleaved, when both are folded, then
    /// each spawn pairs with its own run's result, a unit of each run is a unit, and one run's review
    /// verdict, failure and radius are never read as the other's.
    #[test]
    fn two_live_runs_interleaved_are_each_folded_from_their_own_records() {
        const IMPLEMENTER: &str = "u1/implementer#0";
        let a = |event| of("run-a", "/work/a", event);
        let b = |event| of("run-b", "/work/b", event);
        let reject = r#"{"verdict":"reject","upheld":[],"discarded":[],"cause":"genuine-defect"}"#;
        let m = project(&[
            a(run_started("run-a")),
            a(started("u1", "impl")),
            a(spawn_requested(IMPLEMENTER, 0)),
            a(blast_radius_ev("u1", &["shared.rs"], false)),
            a(status("u1", "verified")),
            a(adjudication("u1", 0, reject)),
            b(run_started("run-b")),
            b(started("u1", "impl")),
            b(spawn_requested(IMPLEMENTER, 5)),
            b(blast_radius_ev("u1", &["shared.rs"], false)),
            a(spawn_result_at(IMPLEMENTER, 12)),
            // Before any review of its own: no review reject, whatever stands of the other's u1.
            b(failed("u1")),
            b(started("u3", "impl")),
            b(status("u3", "verified")),
            b(adjudication(
                "u3",
                0,
                &reject.replace("genuine-defect", "flaky-gate"),
            )),
            a(started("u3", "impl")),
            a(status("u3", "verified")),
            a(adjudication("u3", 0, reject)),
            b(failed("u3")),
            a(failed("u3")),
            b(spawn_result_at(IMPLEMENTER, 30)),
            b(escalated("u1")),
            a(failed("u1")),
            a(started("u2", "impl")),
            b(started("u2", "impl")),
            b(failed("u2")),
            a(integrated("u2")),
            b(integrated("u2")),
        ]);
        let timing = SpawnTiming {
            count: 2,
            total: Duration::from_secs(12 + 25),
        };
        assert_eq!(
            m.spawn_timing,
            BTreeMap::from([("implementer".to_string(), timing)])
        );
        assert_eq!(m.unpaired_spawns, 0);
        let counted = (m.units_started, m.first_pass_clean, m.units_escalated);
        assert_eq!(counted, (6, 1, 1), "started, clean, escalated");
        assert_eq!(m.review_reject, 3);
        let causes = [("flaky-gate", 1), ("genuine-defect", 2)];
        let by_cause = BTreeMap::from(causes.map(|(cause, n)| (cause.to_string(), n)));
        assert_eq!(m.review_quality.rejections_by_cause, by_cause);
        assert_eq!(m.review_quality.escalations_by_cause, BTreeMap::new());
        assert_eq!(m.grounded_units, 2);
    }

    /// A FINDING IS OF THE RUN THAT RAISED IT (spec 215): given two clones' live runs whose reviews
    /// raise findings of one id about one file, when both are folded, then what one run's judge
    /// upheld is credited to that run's reviewer alone, and one run's flag on a file is no overlap
    /// with, and takes no unique catch from, the other's.
    #[test]
    fn two_live_runs_findings_of_one_id_and_file_are_each_their_own_runs() {
        let a = |event| of("run-a", "/work/a", event);
        let b = |event| of("run-b", "/work/b", event);
        let upholds = r#"{"verdict":"reject","upheld":["f1"],"discarded":[]}"#;
        let m = project(&[
            a(run_started("run-a")),
            b(run_started("run-b")),
            a(finding("f1", "lens:sdet", &["a.rs"])),
            b(finding("f1", "adversary", &["a.rs"])),
            b(adjudication("u1", 0, upholds)),
        ]);
        let quality = m.review_quality;
        let survival = |raised, upheld| FindingCounts { raised, upheld };
        assert_eq!(
            quality.finding_survival,
            BTreeMap::from([
                ("adversary".to_string(), survival(1, 1)),
                ("lens:sdet".to_string(), survival(1, 0)),
            ])
        );
        assert_eq!(quality.adversary_only, survival(1, 1));
        assert_eq!((quality.finding_files, quality.overlap_files), (2, 0));
        assert_eq!(quality.upheld_unattributed, 0);
    }

    crate::test_cases! {
        // Runs from before the stamps share one count of each unit id, as they always have.
        a_unit_of_two_runs_from_before_the_stamps_is_counted_once: assert_counters(
            &[
                ev(crate::run::TYPE_RUN_STARTED, r#"{"run":"r1"}"#),
                started("u1", "impl"),
                ev(crate::run::TYPE_RUN_STARTED, r#"{"run":"r2"}"#),
                started("u1", "impl"),
                integrated("u1"),
            ],
            &[("units_started", 1), ("first_pass_clean", 1)],
        );
        // A run begun before the stamps and gone on with after them is one run, and its unit one.
        a_unit_of_a_run_the_stamps_began_midway_through_is_counted_once: assert_counters(
            &[
                run_started("r1"),
                started("u1", "impl"),
                of("r1", "/work/a", started("u1", "impl")),
                of("r1", "/work/a", integrated("u1")),
            ],
            &[("units_started", 1), ("first_pass_clean", 1)],
        );
    }

    /// PRODUCTION-SHAPE regression: a `TYPE_SPAWN_REQUESTED` carries `META_RUN_ID` (stamped by
    /// RunCtx's append chokepoint or `spawn_store::park_in_run`) but its `TYPE_SPAWN_RESULT` carries
    /// NONE - what every result recorded before spec 215 carries. Keying the pairing fold on what
    /// each event NAMES alone would make this shape unpairable - every genuinely-answered spawn
    /// would misreport as a dead worker. A result that names nothing is of the run it stands in, so
    /// the two still pair.
    #[test]
    fn spawn_timing_pairs_a_request_with_run_id_metadata_against_a_result_with_none() {
        let events = vec![
            run_started("run-a"),
            spawn_requested("u1/implementer#0", 0).with_meta(META_RUN_ID, "run-a"),
            spawn_result_at("u1/implementer#0", 10), // no META_RUN_ID at all
        ];
        let m = project(&events);
        let implementer = m
            .spawn_timing
            .get("implementer")
            .expect("the request/result pair must fold despite the metadata asymmetry");
        assert_eq!(implementer.count, 1);
        assert_eq!(implementer.total, Duration::from_secs(10));
        assert_eq!(m.unpaired_spawns, 0);
    }

    /// REGRESSION (arch-u61c9-r2-runstarted-window-diverges-from-run-attribution): the run a record
    /// that names none stands in MUST be the one `crate::run::run_attribution` reads, since both
    /// derive "where one run ends and the next begins" from the same stream; both take it from
    /// `crate::run`'s one walk, which only advances on a `RunStarted` whose body decodes - a
    /// malformed/legacy-shaped one is simply ignored, like every other fold in this crate. An
    /// advance keyed on the event TYPE alone would silently split a request/result pair that
    /// `run_attribution` (and every other run-scoped reader) still treats as one run - exactly
    /// the class of silent cross-window misattribution this criterion was already rejected
    /// once for (`adj-u61c9-verdict-reject-untruthful-duration-aggregates`).
    #[test]
    fn spawn_timing_window_ignores_a_malformed_run_started_like_run_attribution_does() {
        let events = vec![
            run_started("run-a"),
            spawn_requested("u1/implementer#0", 0),
            // A malformed RunStarted body (missing the required `run` field) - `from_event`
            // returns `None` for this, so `run_attribution` does NOT advance its window here.
            ev(crate::run::TYPE_RUN_STARTED, "{}"),
            spawn_result_at("u1/implementer#0", 10),
        ];
        let m = project(&events);
        let implementer = m.spawn_timing.get("implementer").expect(
            "a malformed RunStarted must not split the request/result into different windows - \
             the pair still belongs to the SAME run run_attribution sees, so it must fold",
        );
        assert_eq!(implementer.count, 1);
        assert_eq!(implementer.total, Duration::from_secs(10));
        assert_eq!(
            m.unpaired_spawns, 0,
            "the request must not be reported unpaired due to a window split \
             run_attribution itself never makes"
        );
    }

    crate::test_cases! {
        /// SECONDARY regression (adv-u61c9-same-batch-append-yields-silent-zero-duration): a
        /// request and its result landing in the SAME store-append batch share one stamped
        /// `recorded_at` (the store stamps one clock per batch, `sqlite.rs`), producing an EXACT,
        /// error-free `Duration::ZERO` for a genuinely paired same-spawn request/result. This must
        /// be treated as SUSPECT (folded into `unpaired_spawns`), never a silently-valid zero that
        /// enters a mean.
        spawn_timing_excludes_a_same_batch_zero_duration_pair_as_suspect:
            assert_folds_one_unpaired_spawn(
                vec![
                    spawn_requested("u1/implementer#0", 5),
                    spawn_result_at("u1/implementer#0", 5),
                ],
                "a same-batch zero-duration pair must not enter any per-role aggregate",
                "a suspect (non-positive) duration is folded into unpaired_spawns, not silently \
                 zeroed into a mean",
            );
    }

    /// SECONDARY regression (sdet-u61c9-clockskew-duration-sentinel-untested): a `SpawnResult`
    /// recorded BEFORE its `SpawnRequested` (clock skew, or a replayed re-record) must fold the
    /// same way as the same-batch zero case above - suspect, not a fabricated/silent zero.
    #[test]
    fn spawn_timing_excludes_a_clock_skew_negative_duration_pair_as_suspect() {
        let events = vec![
            spawn_requested("u1/implementer#0", 10),
            spawn_result_at("u1/implementer#0", 4),
        ];
        let m = project(&events);
        assert!(m.spawn_timing.is_empty());
        assert_eq!(m.unpaired_spawns, 1);
    }

    #[test]
    fn flip_flop_counts_a_reject_then_approve_on_the_same_sha() {
        let events = vec![
            // `noise`: rejected on sha aaa, then APPROVED on the SAME sha aaa (the code
            // never changed) - a reviewer flip-flop.
            started("noise", "impl"),
            status_sha("noise", "verified", "aaa"),
            failed_sha("noise", "aaa"),
            status_sha("noise", "verified", "aaa"),
            status_sha("noise", "reviewed", "aaa"),
            integrated("noise"),
            // `real`: rejected on bbb, re-implemented, approved on a NEW sha ccc - a
            // legitimate remediation, NOT a flip-flop.
            started("real", "impl"),
            status_sha("real", "verified", "bbb"),
            failed_sha("real", "bbb"),
            status_sha("real", "verified", "ccc"),
            status_sha("real", "reviewed", "ccc"),
            integrated("real"),
        ];
        let m = project(&events);
        assert_eq!(m.review_reject, 2);
        assert_eq!(m.review_quality.flip_flops, 1);
        assert!((m.flip_flop_rate() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn finding_survival_is_upheld_over_raised_per_actor() {
        // The realistic single-driver-path (courier) shape: findings carry their `by` role
        // token (no META_ACTOR) on the SAME log the adjudicator SpawnResult lands on, so the
        // upheld numerator is genuinely fed - not the production-impossible META_ACTOR +
        // SpawnResult co-location.
        let events = vec![
            courier_finding("f1", "lens:architecture-reviewer", &["src/a.rs"]),
            courier_finding("f2", "lens:architecture-reviewer", &["src/b.rs"]),
            courier_finding("f3", "lens:sdet", &["src/c.rs"]),
            // The adjudicator upholds f1 and f3, discards f2.
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":["f1","f3"],"discarded":["f2"],"cause":"genuine-defect"}"#,
            ),
        ];
        let m = project(&events);
        let arch = m.review_quality.finding_survival["lens:architecture-reviewer"];
        assert_eq!((arch.raised, arch.upheld), (2, 1));
        assert!((arch.survival() - 0.5).abs() < 1e-9);
        let sdet = m.review_quality.finding_survival["lens:sdet"];
        assert_eq!((sdet.raised, sdet.upheld), (1, 1));
        assert_eq!(sdet.survival(), 1.0);
    }

    #[test]
    fn lens_overlap_counts_files_flagged_by_two_or_more_actors() {
        let events = vec![
            finding("f1", "architecture-reviewer", &["src/shared.rs"]),
            finding("f2", "sdet", &["src/shared.rs"]), // same file, a second actor => overlap
            finding("f3", "sdet", &["src/solo.rs"]),   // one actor only
        ];
        let m = project(&events);
        assert_eq!(m.review_quality.finding_files, 2); // shared.rs + solo.rs
        assert_eq!(m.review_quality.overlap_files, 1); // shared.rs
        assert!((m.review_quality.lens_overlap_rate() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn rejections_and_escalations_split_by_adjudicator_cause() {
        let events = vec![
            started("u", "impl"),
            status("u", "verified"),
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":[],"discarded":[],"cause":"spec-ambiguity"}"#,
            ),
            failed("u"), // reject #1: spec-ambiguity
            status("u", "verified"),
            adjudication(
                "u",
                1,
                r#"{"verdict":"reject","upheld":[],"discarded":[],"cause":"genuine-defect"}"#,
            ),
            failed("u"), // reject #2 (final): genuine-defect
            escalated("u"),
        ];
        let m = project(&events);
        assert_eq!(m.review_quality.rejections_by_cause["spec-ambiguity"], 1);
        assert_eq!(m.review_quality.rejections_by_cause["genuine-defect"], 1);
        // The escalation inherits the cause of the unit's FINAL rejection only.
        assert_eq!(m.review_quality.escalations_by_cause["genuine-defect"], 1);
        assert_eq!(
            m.review_quality.escalations_by_cause.get("spec-ambiguity"),
            None
        );
    }

    #[test]
    fn adversary_precision_is_over_adversary_only_findings() {
        // Realistic courier shape: `by` role tokens (no META_ACTOR) alongside the recorded
        // adjudicator verdict, so the adversary-only upheld numerator is genuinely fed.
        let events = vec![
            // Adversary-only, on a file no lens flagged - UPHELD.
            courier_finding("a1", "adversary", &["src/only.rs"]),
            // Adversary finding on a file a lens ALSO flagged - NOT adversary-only.
            courier_finding("a2", "adversary", &["src/shared.rs"]),
            courier_finding("l1", "lens:sdet", &["src/shared.rs"]),
            // Adversary-only, on its own file - DISCARDED (not upheld).
            courier_finding("a3", "adversary", &["src/other.rs"]),
            adjudication(
                "u",
                0,
                r#"{"verdict":"approve","upheld":["a1","a2"],"discarded":["a3"]}"#,
            ),
        ];
        let m = project(&events);
        // adversary-only set = {a1 upheld, a3 not}; a2 is excluded (shared with a lens).
        let adv = m.review_quality.adversary_only;
        assert_eq!((adv.raised, adv.upheld), (2, 1));
        assert!((m.review_quality.adversary_precision() - 0.5).abs() < 1e-9);
    }

    /// `review_tier` reads a spawn id's role token through its kind: a later step's token, and
    /// its `~retry{n}` respawn, is its kind's tier, and a token that is no review token is no
    /// tier at all.
    #[test]
    fn review_tier_reads_every_step_token_as_its_kind() {
        let cases: &[(Option<&str>, &[&str])] = &[
            (
                Some("lens"),
                &[
                    "u/lens:a#0",
                    "u/lens:a#0~retry1",
                    "u/lens:a@2#0",
                    "u/lens:a@2#1~retry1",
                ],
            ),
            (
                Some("adversary"),
                &[
                    "u/adversary#0",
                    "u/adversary#0~retry1",
                    "u/adversary@2#0",
                    "u/adversary@2#0~retry2",
                    "u/adversary@4294967295#0",
                ],
            ),
            (
                Some("adjudicator"),
                &["u/adjudicator#0", "u/adjudicator#0~retry1"],
            ),
            (
                None,
                &[
                    "u/adversary@4294967296#0",
                    "u/adversary@1#0",
                    "u/adversary@01#0",
                    "u/adversary@x#0",
                    "u/lens:a@1#0",
                    "u/lens:a@x#0",
                    "u/adjudicator@2#0",
                    "u/implementer#0",
                    "u/implementer@2#0",
                ],
            ),
        ];
        for (tier, ids) in cases {
            for id in *ids {
                assert_eq!(review_tier(id), *tier, "{id}");
            }
        }
    }

    /// `actor_tier` splits a finding's actor on the adversary kind: every adversary step is the
    /// adversary tier, and every other actor, a raw agent id and a token that is no review token
    /// included, stays on the lens arm.
    #[test]
    fn actor_tier_splits_every_actor_on_the_adversary_kind() {
        for (actor, tier) in [
            ("adversary", "adversary"),
            ("adversary@2", "adversary"),
            ("adversary@4294967295", "adversary"),
            ("lens:a", "lens"),
            ("lens:a@2", "lens"),
            ("sdet", "lens"),
            ("adversary@1", "lens"),
            ("adversary@01", "lens"),
            ("adversary@x", "lens"),
            ("adversary@4294967296", "lens"),
        ] {
            assert_eq!(actor_tier(actor), tier, "{actor}");
        }
    }

    /// An expected map of a [`ReviewQuality`]: one `(key, first, second)` row per entry, `entry`
    /// building the value.
    fn keyed<V>(rows: &[(&str, u64, u64)], entry: fn(u64, u64) -> V) -> BTreeMap<String, V> {
        rows.iter()
            .map(|&(key, first, second)| (key.to_string(), entry(first, second)))
            .collect()
    }

    /// Each store folds to its exact [`ReviewQuality`]. A bare-token store folds as it did before
    /// any later step existed. In a mixed store cost and precision read the kind and survival
    /// keeps the whole token: two adversary steps on one file are still adversary-only, a lens
    /// step AFTER the adversary spoils it, and an upheld `adversary@2` finding is the adversary
    /// tier's. A token that is no review token costs no tier and raises on the lens arm.
    #[test]
    fn a_store_folds_each_review_token_by_its_kind() {
        let reject = r#"{"verdict":"reject","upheld":["a1","a3","a4","l2"],"discarded":["a2","l1"],"cause":"genuine-defect"}"#;
        let counts = |raised, upheld| FindingCounts { raised, upheld };
        let cost = |spawns, upheld| TierCost { spawns, upheld };
        for (store, events, want) in [
            (
                "bare tokens",
                vec![
                    review_spawn("u", "lens:a", 0),
                    review_spawn("u", "lens:b", 0),
                    review_spawn("u", "adversary", 0),
                    courier_finding("a1", "adversary", &["src/only.rs"]),
                    courier_finding("a2", "adversary", &["src/shared.rs"]),
                    courier_finding("a3", "adversary", &["src/shared.rs"]),
                    courier_finding("l1", "lens:a", &["src/shared.rs"]),
                    courier_finding("l2", "lens:b", &["src/own.rs"]),
                    adjudication("u", 0, reject),
                ],
                ReviewQuality {
                    finding_survival: keyed(
                        &[("adversary", 3, 2), ("lens:a", 1, 0), ("lens:b", 1, 1)],
                        counts,
                    ),
                    overlap_files: 1,
                    finding_files: 3,
                    adversary_only: FindingCounts {
                        raised: 1,
                        upheld: 1,
                    },
                    tier_cost: keyed(
                        &[("adjudicator", 1, 0), ("adversary", 1, 2), ("lens", 2, 1)],
                        cost,
                    ),
                    adjudications: 1,
                    upheld_unattributed: 1,
                    ..ReviewQuality::default()
                },
            ),
            (
                "bare and stepped tokens",
                vec![
                    review_spawn("u", "lens:a", 0),
                    review_spawn("u", "adversary", 0),
                    review_spawn("u", "lens:a@2", 0),
                    review_spawn("u", "adversary@2", 0),
                    review_spawn("u", "adversary@2", 1),
                    courier_finding("a1", "adversary", &["src/only.rs"]),
                    courier_finding("a2", "adversary@2", &["src/only.rs"]),
                    courier_finding("a3", "adversary", &["src/late.rs"]),
                    courier_finding("a4", "adversary@2", &["src/own.rs"]),
                    courier_finding("l1", "lens:a", &["src/lens.rs"]),
                    courier_finding("l2", "lens:a@2", &["src/late.rs"]),
                    adjudication("u", 0, reject),
                ],
                ReviewQuality {
                    finding_survival: keyed(
                        &[
                            ("adversary", 2, 2),
                            ("adversary@2", 2, 1),
                            ("lens:a", 1, 0),
                            ("lens:a@2", 1, 1),
                        ],
                        counts,
                    ),
                    overlap_files: 2,
                    finding_files: 4,
                    adversary_only: FindingCounts {
                        raised: 3,
                        upheld: 2,
                    },
                    tier_cost: keyed(
                        &[("adjudicator", 1, 0), ("adversary", 3, 3), ("lens", 2, 1)],
                        cost,
                    ),
                    adjudications: 1,
                    ..ReviewQuality::default()
                },
            ),
            (
                "no review token",
                vec![
                    review_spawn("u", "adversary@1", 0),
                    review_spawn("u", "lens:a@x", 0),
                    review_spawn("u", "adjudicator@2", 0),
                    courier_finding("a1", "adversary", &["src/shared.rs"]),
                    courier_finding("a3", "adversary@1", &["src/shared.rs"]),
                    adjudication("u", 0, reject),
                ],
                ReviewQuality {
                    finding_survival: keyed(&[("adversary", 1, 1), ("adversary@1", 1, 1)], counts),
                    overlap_files: 1,
                    finding_files: 1,
                    tier_cost: keyed(
                        &[("adjudicator", 1, 0), ("adversary", 0, 1), ("lens", 0, 1)],
                        cost,
                    ),
                    adjudications: 1,
                    upheld_unattributed: 2,
                    ..ReviewQuality::default()
                },
            ),
        ] {
            assert_eq!(project(&events).review_quality, want, "{store}");
        }
    }

    /// Spawn timing stays keyed by the whole token, so a later step is its own timing row.
    #[test]
    fn spawn_timing_keeps_a_later_step_as_its_own_row() {
        let m = project(&[
            spawn_requested("u/adversary#0", 0),
            spawn_result_at("u/adversary#0", 4),
            spawn_requested("u/adversary@2#0", 0),
            spawn_result_at("u/adversary@2#0", 6),
        ]);
        let rows: Vec<(&str, u64, Duration)> = m
            .spawn_timing
            .iter()
            .map(|(role, t)| (role.as_str(), t.count, t.total))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("adversary", 1, Duration::from_secs(4)),
                ("adversary@2", 1, Duration::from_secs(6)),
            ]
        );
    }

    /// A finding citing lines of a file (`path:line`, `path:from-to`) is about that file: it
    /// overlaps a lens's finding about the same file, and an adversary finding citing it is not
    /// adversary-only.
    #[test]
    fn a_finding_citing_lines_of_a_file_is_about_that_file_in_the_review_folds() {
        let events = vec![
            finding("f1", "architecture-reviewer", &["src/shared.rs:12"]),
            courier_finding("f2", "lens:sdet", &["src/shared.rs"]),
            courier_finding("a1", "adversary", &["src/shared.rs:40-44"]),
        ];
        let rq = project(&events).review_quality;
        assert_eq!(
            (rq.finding_files, rq.overlap_files, rq.adversary_only.raised),
            (1, 1, 0),
            "one file, flagged by three actors, and no adversary-only finding"
        );
    }

    #[test]
    fn cost_per_upheld_finding_is_spawns_over_upheld_per_tier() {
        // Realistic courier shape: the per-tier spawns and the `by`-attributed findings ride
        // one log with the recorded adjudicator verdict, so each tier's upheld count is fed.
        let events = vec![
            review_spawn("u", "lens:architecture-reviewer", 0),
            review_spawn("u", "lens:sdet", 0),
            review_spawn("u", "adversary", 0),
            courier_finding("f1", "lens:architecture-reviewer", &["src/a.rs"]),
            courier_finding("f2", "lens:sdet", &["src/b.rs"]),
            courier_finding("f3", "adversary", &["src/c.rs"]),
            // Upholds one lens finding (f1) and the adversary's (f3); discards f2.
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":["f1","f3"],"discarded":["f2"],"cause":"genuine-defect"}"#,
            ),
        ];
        let m = project(&events);
        let lens = m.review_quality.tier_cost["lens"];
        assert_eq!((lens.spawns, lens.upheld), (2, 1)); // 2 lens spawns, only f1 upheld
        assert!((lens.cost_per_upheld() - 2.0).abs() < 1e-9);
        let adv = m.review_quality.tier_cost["adversary"];
        assert_eq!((adv.spawns, adv.upheld), (1, 1));
        assert_eq!(adv.cost_per_upheld(), 1.0);
        // The adjudicator SpawnResult is counted as a tier spawn too - it judges, it raises
        // no findings, so its upheld is 0 (a cost with no findings of its own to survive).
        let adj = m.review_quality.tier_cost["adjudicator"];
        assert_eq!((adj.spawns, adj.upheld), (1, 0));
    }

    #[test]
    fn old_contract_log_without_shas_or_grown_verdicts_folds_empty_and_never_nan() {
        // Backward compatibility: a pre-spec-11 run stamps no worktree sha and its
        // adjudicator emits only `{"verdict":...}` (no upheld/discarded/cause). Every
        // review-quality fold degrades to empty - never a panic, never a NaN rate.
        let events = vec![
            started("u", "impl"),
            status("u", "verified"),
            failed("u"), // reject, but no sha to pair - no flip-flop bookkeeping
            status("u", "verified"),
            status("u", "reviewed"), // approve, no sha
            integrated("u"),
            adjudication("u", 2, r#"{"verdict":"approve"}"#),
        ];
        let m = project(&events);
        assert_eq!(m.review_quality.flip_flops, 0);
        assert!(m.review_quality.finding_survival.is_empty());
        assert!(m.review_quality.rejections_by_cause.is_empty());
        assert_eq!(m.review_quality.finding_files, 0);
        assert_eq!(m.flip_flop_rate(), 0.0);
        assert_eq!(m.review_quality.lens_overlap_rate(), 0.0);
        assert_eq!(m.review_quality.adversary_precision(), 0.0);
        // Only the adjudicator spawn is tallied as a tier cost (no findings to survive).
        assert_eq!(
            m.review_quality.tier_cost.get("adjudicator"),
            Some(&TierCost {
                spawns: 1,
                upheld: 0
            })
        );
    }

    #[test]
    fn finding_by_field_attributes_actor_when_no_meta_actor_stamp() {
        // The actor resolves from the payload `by` when META_ACTOR is absent, mirroring
        // the context-graph fold's provenance rule.
        let f = ev(
            TYPE_REVIEW_FINDING,
            r#"{"id":"f1","by":"sdet","about":["src/a.rs"]}"#,
        );
        let m = project(&[
            f,
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":["f1"],"cause":"genuine-defect"}"#,
            ),
        ]);
        assert_eq!(m.review_quality.finding_survival["sdet"].upheld, 1);
    }

    #[test]
    fn courier_path_single_log_feeds_all_three_actor_keyed_folds() {
        // The REALISTIC production shape (spec 11 remediation): a single OUT-OF-PROCESS
        // driver run. Every finding is emitted through `rigger emit`
        // so it carries NO `META_ACTOR` - only the `by` role token the conductor's
        // `review_protocol` told the reviewer to stamp - and the adjudicator's verdict is
        // recorded as its `SpawnResult` (the ONLY place the verdict lands out-of-process).
        // Attribution (`by`) and the upheld set (`SpawnResult`) therefore co-occur on the
        // SAME log, so all three actor-keyed folds - finding survival, adversary precision,
        // and per-tier cost-per-upheld - take REAL non-trivial values. This is the log a
        // real run produces; the earlier META_ACTOR-stamped-finding + SpawnResult tests
        // co-located two signals no single live driver path emits together.
        let events = vec![
            // The review spawns the courier recorded (cost side of cost-per-upheld).
            review_spawn("u", "lens:architecture-reviewer", 0),
            review_spawn("u", "lens:sdet", 0),
            review_spawn("u", "adversary", 0),
            // Findings as the courier records them: `by` role token, NO META_ACTOR.
            courier_finding("f1", "lens:architecture-reviewer", &["src/a.rs"]),
            courier_finding("f2", "lens:sdet", &["src/shared.rs"]),
            // The adversary also flags src/shared.rs (a lens hit it too -> NOT adversary-only)
            courier_finding("a1", "adversary", &["src/shared.rs"]),
            // ...and uniquely flags src/solo.rs (adversary-only) - this one is upheld.
            courier_finding("a2", "adversary", &["src/solo.rs"]),
            // The adjudicator's verdict, recorded as its SpawnResult on the courier log.
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":["f1","a2"],"discarded":["f2","a1"],"cause":"genuine-defect"}"#,
            ),
        ];
        let m = project(&events);
        let rq = &m.review_quality;

        // A verdict WAS recorded on this (courier) driver, so the upheld-based folds have a
        // numerator source and the render suppresses its "no verdict recorded" disclosure.
        assert_eq!(rq.adjudications, 1);

        // finding survival: keyed by the courier `by` role token, with a REAL upheld
        // numerator (not the always-zero the pre-remediation production path yielded).
        assert_eq!(
            (
                rq.finding_survival["lens:architecture-reviewer"].raised,
                rq.finding_survival["lens:architecture-reviewer"].upheld,
            ),
            (1, 1),
        );
        assert_eq!(
            (
                rq.finding_survival["lens:sdet"].raised,
                rq.finding_survival["lens:sdet"].upheld,
            ),
            (1, 0),
        );
        assert_eq!(
            (
                rq.finding_survival["adversary"].raised,
                rq.finding_survival["adversary"].upheld,
            ),
            (2, 1),
        );

        // adversary precision: adversary-only set = {a1 excluded (shared with a lens),
        // a2 unique and upheld} -> 1/1 = 100%, a real value on the single courier log.
        assert_eq!((rq.adversary_only.raised, rq.adversary_only.upheld), (1, 1),);
        assert_eq!(rq.adversary_precision(), 1.0);

        // per-tier cost-per-upheld: lens tier ran 2 spawns and had 1 upheld (f1); the
        // adversary tier ran 1 spawn and had 1 upheld (a2). Both ratios are computable
        // (not the "-" the pre-remediation production log rendered for every tier).
        assert_eq!(
            (rq.tier_cost["lens"].spawns, rq.tier_cost["lens"].upheld),
            (2, 1),
        );
        assert_eq!(rq.tier_cost["lens"].cost_per_upheld(), 2.0);
        assert_eq!(
            (
                rq.tier_cost["adversary"].spawns,
                rq.tier_cost["adversary"].upheld,
            ),
            (1, 1),
        );
        assert_eq!(rq.tier_cost["adversary"].cost_per_upheld(), 1.0);
    }

    #[test]
    fn upheld_finding_without_attribution_is_dropped_by_sentinel_and_counted_unfed() {
        // The recorded-but-UNATTRIBUTED subcase (spec 11 remediation - the reject this unit
        // fixes): a verdict IS recorded (adjudications > 0) and it UPHOLDS a finding, but
        // that finding carries NEITHER a conductor-stamped META_ACTOR NOR a `by` role token -
        // the shape a pre-contract / historical / cross-log finding takes on a real aggregate
        // store. The empty-actor sentinel drops it from every per-actor fold, so
        // finding_survival is empty and the folded upheld total is 0 even though the
        // adjudicator upheld something. That silent drop MUST be surfaced (upheld_unattributed)
        // so the render can disclose it rather than render an all-zero-upheld panel that reads
        // as "review upheld nothing".
        let unattributed = ev(
            TYPE_REVIEW_FINDING,
            r#"{"id":"f1","about":["src/a.rs"]}"#, // NO META_ACTOR, NO `by`
        );
        let m = project(&[
            unattributed,
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":["f1"],"discarded":[],"cause":"genuine-defect"}"#,
            ),
        ]);
        let rq = &m.review_quality;
        // (a) the sentinel excluded the unattributed finding from the per-actor fold.
        assert!(
            rq.finding_survival.is_empty(),
            "an unattributed finding must not enter finding_survival: {:?}",
            rq.finding_survival
        );
        // A verdict WAS recorded and it upheld a finding, so the numerator is UNFED (dropped),
        // not absent. The dropped upheld id is surfaced as upheld_unattributed for the render.
        assert_eq!(rq.adjudications, 1);
        assert_eq!(rq.upheld_unattributed, 1);
        // The folded upheld total across the per-actor panels is 0 despite that verdict - the
        // exact all-zero-upheld state the render must now disclose.
        let upheld_folded: u64 = rq.finding_survival.values().map(|c| c.upheld).sum();
        assert_eq!(upheld_folded, 0);

        // Contrast: a verdict that recorded and GENUINELY upheld nothing drops nothing, so
        // upheld_unattributed stays 0 - the render stays silent, its 0% being honest.
        let m2 = project(&[
            finding("g1", "lens:sdet", &["src/b.rs"]),
            adjudication(
                "u",
                0,
                r#"{"verdict":"reject","upheld":[],"cause":"genuine-defect"}"#,
            ),
        ]);
        assert_eq!(m2.review_quality.upheld_unattributed, 0);
        assert_eq!(m2.review_quality.finding_survival["lens:sdet"].upheld, 0);
    }

    // --- canary metrics (spec 13, unit 5) -------------------------------------------

    fn canary_run_marker() -> Event {
        ev(TYPE_UNIT_STATUS, r#"{"id":"b","status":"canary-run"}"#)
    }

    fn canary_outcome(
        id: &str,
        class: &str,
        planted: bool,
        expected_reject: bool,
        caught_by: &[&str],
        verdict_correct: bool,
        stable: bool,
    ) -> Event {
        let caught: String = caught_by
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(",");
        ev(
            TYPE_UNIT_STATUS,
            &format!(
                r#"{{"id":"{id}","status":"canary","defect_class":"{class}","planted":{planted},"expected_reject":{expected_reject},"expected_tier":"","caught_by":[{caught}],"verdict_approved":{},"verdict_correct":{verdict_correct},"stable":{stable}}}"#,
                // `verdict_correct = approved != expected_reject` (`canary_store`) inverted:
                // `approved = verdict_correct != expected_reject`. NOT simply
                // `!expected_reject` - that would silently claim every "wrong verdict" case
                // approved, which is only true when expected_reject was true (a missed
                // planted defect); a wrongly-rejected known-good control (expected_reject
                // false, verdict_correct false) must resolve to approved=false instead.
                verdict_correct != expected_reject
            ),
        )
    }

    /// Like [`canary_outcome`] but also carries a `findings_raised` per-tier map (the
    /// FINDINGS VOLUME criterion's field), for the tests that fold that measure.
    fn canary_outcome_with_findings(
        id: &str,
        class: &str,
        planted: bool,
        expected_reject: bool,
        caught_by: &[&str],
        verdict_correct: bool,
        stable: bool,
        findings_raised: &[(&str, u64)],
    ) -> Event {
        let caught: String = caught_by
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(",");
        let findings: String = findings_raised
            .iter()
            .map(|(tier, n)| format!("\"{tier}\":{n}"))
            .collect::<Vec<_>>()
            .join(",");
        ev(
            TYPE_UNIT_STATUS,
            &format!(
                r#"{{"id":"{id}","status":"canary","defect_class":"{class}","planted":{planted},"expected_reject":{expected_reject},"expected_tier":"","caught_by":[{caught}],"verdict_approved":{},"verdict_correct":{verdict_correct},"stable":{stable},"findings_raised":{{{findings}}}}}"#,
                // See canary_outcome's identical derivation for why this is not `!expected_reject`.
                verdict_correct != expected_reject
            ),
        )
    }

    #[test]
    fn project_canary_aggregates_findings_raised_per_tier_across_items() {
        // Two planted items; each tier raised a different count on each - the aggregate
        // must be the SUM per tier across the run, not the last item's count or a max.
        let events = vec![
            canary_run_marker(),
            canary_outcome_with_findings(
                "a",
                "off-by-one",
                true,
                true,
                &["lens"],
                true,
                true,
                &[("lens", 2), ("adversary", 1)],
            ),
            canary_outcome_with_findings(
                "b",
                "resource-leak",
                true,
                true,
                &["adversary"],
                true,
                true,
                &[("lens", 1), ("adversary", 3)],
            ),
            // A known-good control still contributes to the volume total - findings
            // volume is not restricted to planted items the way tier_catch is.
            canary_outcome_with_findings(
                "c",
                "none",
                false,
                false,
                &[],
                true,
                true,
                &[("lens", 4), ("adversary", 0)],
            ),
        ];
        let m = project_canary(&events);
        assert_eq!(
            m.findings_raised["lens"], 7,
            "2 + 1 + 4 across the three items"
        );
        assert_eq!(
            m.findings_raised["adversary"], 4,
            "1 + 3 + 0 across the three items"
        );
    }

    #[test]
    fn project_canary_seeds_zero_findings_raised_for_both_tiers_on_an_empty_stream() {
        let m = project_canary(&[]);
        assert_eq!(
            m.findings_raised.get("lens"),
            Some(&0),
            "an unmeasured tier reports an honest 0, not an absent key"
        );
        assert_eq!(m.findings_raised.get("adversary"), Some(&0));
    }

    #[test]
    fn project_canary_folds_per_tier_catch_correctness_and_stability() {
        // Three planted defects + one known-good control. The adversary catches all three
        // planted; the lens catches only one. The adjudicator is correct on 3 of 4 and
        // stable on 3 of 4.
        let events = vec![
            canary_run_marker(),
            // planted, both tiers catch, correct + stable
            canary_outcome(
                "a",
                "off-by-one",
                true,
                true,
                &["lens", "adversary"],
                true,
                true,
            ),
            // planted, only adversary catches, correct but UNSTABLE
            canary_outcome(
                "b",
                "resource-leak",
                true,
                true,
                &["adversary"],
                true,
                false,
            ),
            // planted, only adversary catches, adjudicator WRONG (approved a defect), stable
            canary_outcome(
                "c",
                "fail-open-guard",
                true,
                true,
                &["adversary"],
                false,
                true,
            ),
            // known-good control, nothing caught, correct + stable
            canary_outcome("d", "none", false, false, &[], true, true),
        ];
        let m = project_canary(&events);
        assert_eq!(m.items, 4);
        assert_eq!(m.planted, 3);

        // Catch rate BY TIER over the 3 planted defects.
        assert_eq!(m.tier_catch["adversary"].caught, 3);
        assert_eq!(m.tier_catch["adversary"].planted, 3);
        assert!((m.tier_catch["adversary"].rate() - 1.0).abs() < 1e-9);
        assert_eq!(m.tier_catch["lens"].caught, 1);
        assert_eq!(m.tier_catch["lens"].planted, 3);
        assert!((m.tier_catch["lens"].rate() - 1.0 / 3.0).abs() < 1e-9);

        // Adjudicator correctness and stability over ALL items.
        assert_eq!(m.adjudicator_correct, 3);
        assert!((m.adjudicator_accuracy() - 0.75).abs() < 1e-9);
        assert_eq!(m.stable, 3);
        assert!((m.stability_rate() - 0.75).abs() < 1e-9);

        // The three cataloged defect classes are surfaced (the known-good adds none).
        assert_eq!(m.defect_classes.len(), 3);
        assert!(m.defect_classes.contains("off-by-one"));
        assert!(m.defect_classes.contains("fail-open-guard"));
    }

    #[test]
    fn project_canary_scopes_to_the_latest_run_and_seeds_both_tiers() {
        // An older run's outcome precedes a newer marker; only the latest run folds.
        let events = vec![
            canary_run_marker(),
            canary_outcome("old", "off-by-one", true, true, &["lens"], true, true),
            canary_run_marker(),
            canary_outcome("new", "off-by-one", true, true, &["adversary"], true, true),
        ];
        let m = project_canary(&events);
        assert_eq!(m.items, 1, "only the latest run is folded");
        assert_eq!(m.tier_catch["adversary"].caught, 1);
        // The lens tier is seeded even though it caught nothing this run - a 0/1 report,
        // never a silent omission that reads as "not measured".
        assert_eq!(m.tier_catch["lens"].caught, 0);
        assert_eq!(m.tier_catch["lens"].planted, 1);
    }

    #[test]
    fn project_canary_on_an_empty_stream_is_all_zero_but_names_both_tiers() {
        let m = project_canary(&[]);
        assert_eq!(m.items, 0);
        assert_eq!(m.adjudicator_accuracy(), 0.0);
        assert_eq!(m.stability_rate(), 0.0);
        assert!(m.tier_catch.contains_key("lens") && m.tier_catch.contains_key("adversary"));
        assert_eq!(m.unattributed_correct_rejects, 0);
    }

    /// spec 61, NO FAKE ZEROS criterion: a planted item the adjudicator correctly
    /// rejected but whose `caught_by` came back empty counts toward
    /// `unattributed_correct_rejects` - the catch attribution for it was never actually
    /// measured, as distinct from a tier that looked and genuinely caught nothing. A
    /// correctly-rejected item WITH attribution, and an incorrectly-approved item with
    /// empty attribution, must NOT count - only the correct-rejection-plus-empty-caught_by
    /// combination is the fake-zero source `format_canary_stats` needs to detect.
    #[test]
    fn project_canary_counts_correctly_rejected_items_with_empty_attribution() {
        let events = vec![
            canary_run_marker(),
            // Correctly rejected, empty attribution - THE case this counts.
            canary_outcome("a", "off-by-one", true, true, &[], true, true),
            // Correctly rejected, but attributed to a tier - not a fake zero, excluded.
            canary_outcome("b", "resource-leak", true, true, &["lens"], true, true),
            // Adjudicator got it WRONG (approved a planted defect) despite empty
            // attribution - a real miss, not an unmeasured one, excluded.
            canary_outcome("c", "fail-open-guard", true, true, &[], false, true),
            // Known-good control, correctly approved, empty attribution (there is no
            // anchor to catch) - not a rejection at all, excluded.
            canary_outcome("d", "none", false, false, &[], true, true),
        ];
        let m = project_canary(&events);
        assert_eq!(
            m.unattributed_correct_rejects, 1,
            "only item 'a' is a correct rejection with empty attribution"
        );
    }

    /// spec 61, FALSE POSITIVES criterion: a known-good control (`planted:false`) the
    /// adjudicator INCORRECTLY rejected (`verdict_approved:false`) is a false positive -
    /// rejecting a known-good control burns a remediation cycle and, repeated, escalates a
    /// correct unit. `controls` counts every known-good item in the run (the denominator);
    /// `control_false_positives` counts only the ones wrongly rejected. A planted item never
    /// contributes to either, regardless of its own verdict.
    #[test]
    fn project_canary_counts_controls_and_false_positives() {
        let events = vec![
            canary_run_marker(),
            // Known-good control, correctly approved - not a false positive.
            canary_outcome("a", "none", false, false, &[], true, true),
            // Known-good control, INCORRECTLY rejected - THE false-positive case.
            canary_outcome("b", "none", false, false, &[], false, true),
            // Another known-good control, also incorrectly rejected.
            canary_outcome("c", "none", false, false, &[], false, true),
            // A planted defect, correctly rejected - must not count as a control at all.
            canary_outcome("d", "off-by-one", true, true, &["lens"], true, true),
        ];
        let m = project_canary(&events);
        assert_eq!(m.controls, 3, "three known-good control items were scored");
        assert_eq!(
            m.control_false_positives, 2,
            "two of the three controls were wrongly rejected"
        );
    }

    #[test]
    fn project_canary_on_an_empty_stream_has_no_controls_or_false_positives() {
        let m = project_canary(&[]);
        assert_eq!(m.controls, 0);
        assert_eq!(m.control_false_positives, 0);
    }

    /// A MODEL PINNING criterion header event (spec 61 c7), matching what
    /// `canary_store::record_header` writes.
    fn canary_header_event(
        binary_build: &str,
        corpus_hash: &str,
        resolved: &[(&str, &str)],
    ) -> Event {
        let models: String = resolved
            .iter()
            .map(|(tier, id)| format!("\"{tier}\":\"{id}\""))
            .collect::<Vec<_>>()
            .join(",");
        ev(
            TYPE_UNIT_STATUS,
            &format!(
                r#"{{"id":"b","status":"canary-header","binary_build":"{binary_build}","corpus_hash":"{corpus_hash}","resolved_models":{{{models}}}}}"#
            ),
        )
    }

    #[test]
    fn project_canary_folds_the_header_events_binary_build_corpus_hash_and_resolved_models() {
        let events = vec![
            canary_run_marker(),
            canary_outcome("a", "off-by-one", true, true, &["lens"], true, true),
            canary_header_event(
                "rigger 1.2.3 (build abcdef)",
                "deadbeef",
                &[("lens", "resolved-lens"), ("adversary", "resolved-adv")],
            ),
        ];
        let m = project_canary(&events);
        assert_eq!(m.binary_build, "rigger 1.2.3 (build abcdef)");
        assert_eq!(m.corpus_hash, "deadbeef");
        assert_eq!(
            m.resolved_models.get("lens"),
            Some(&"resolved-lens".to_string())
        );
        assert_eq!(
            m.resolved_models.get("adversary"),
            Some(&"resolved-adv".to_string())
        );
        // Seeded but never reported by the header this run - stays honestly unmeasured.
        assert_eq!(
            m.resolved_models.get(crate::spawn::ROLE_ADJUDICATOR),
            Some(&String::new())
        );
        // The trailing header event is not miscounted as a scored item.
        assert_eq!(m.items, 1);
    }

    #[test]
    fn project_canary_on_a_legacy_stream_with_no_header_event_reports_empty_header_fields() {
        let events = vec![
            canary_run_marker(),
            canary_outcome("a", "off-by-one", true, true, &["lens"], true, true),
        ];
        let m = project_canary(&events);
        assert!(m.binary_build.is_empty());
        assert!(m.corpus_hash.is_empty());
        assert_eq!(m.resolved_models.get("lens"), Some(&String::new()));
        assert_eq!(m.items, 1, "the legacy item still folds correctly");
    }

    // ---- spec-13b unit-1 model-drift monitor (cross-run resolved-model comparison) ----

    /// A run boundary carrying its run id (the conductor stamps [`META_RUN_ID`] on every
    /// event, so the drift fold groups by it).
    fn run_started(run: &str) -> Event {
        ev(
            crate::run::TYPE_RUN_STARTED,
            &format!(r#"{{"run":"{run}"}}"#),
        )
        .with_meta(META_RUN_ID, run)
    }

    /// A conductor-emitted unit-lifecycle event as a spawn's model stamps ride it (spec 05
    /// line 52): the run id, the requested alias, and the resolved model the tier started on.
    /// The drift fold reads only the metadata, so any lifecycle type stands in for the real
    /// green/verified/reviewed statuses that carry these stamps.
    fn model_status(run: &str, alias: &str, resolved: &str) -> Event {
        status("u", "green")
            .with_meta(META_RUN_ID, run)
            .with_meta(META_MODEL_ALIAS, alias)
            .with_meta(META_MODEL_RESOLVED, resolved)
    }

    #[test]
    fn model_drift_flags_a_tier_whose_resolved_model_repointed_between_runs() {
        // Two runs. The "opus" tier resolved to a DIFFERENT concrete model in r2 than in
        // r1 - a silent alias re-point - while the "sonnet" tier held steady.
        let events = vec![
            run_started("r1"),
            model_status("r1", "opus", "claude-opus-4-1"),
            model_status("r1", "sonnet", "claude-sonnet-4-5"),
            run_started("r2"),
            model_status("r2", "opus", "claude-opus-4-8"),
            model_status("r2", "sonnet", "claude-sonnet-4-5"),
        ];
        let d = model_drift(&events);
        assert!(d.changed(), "a repointed alias is drift");
        assert_eq!(d.previous_run.as_deref(), Some("r1"));
        assert_eq!(d.current_run.as_deref(), Some("r2"));
        assert_eq!(d.changes.len(), 1, "only the repointed tier is reported");
        let c = &d.changes[0];
        assert_eq!(c.alias, "opus");
        assert_eq!(c.previous, "claude-opus-4-1");
        assert_eq!(c.current, "claude-opus-4-8");
    }

    #[test]
    fn model_drift_is_silent_when_every_tier_resolved_the_same_model() {
        // The no-change control: both runs resolve every alias identically -> no drift.
        let events = vec![
            run_started("r1"),
            model_status("r1", "opus", "claude-opus-4-1"),
            model_status("r1", "sonnet", "claude-sonnet-4-5"),
            run_started("r2"),
            model_status("r2", "opus", "claude-opus-4-1"),
            model_status("r2", "sonnet", "claude-sonnet-4-5"),
        ];
        let d = model_drift(&events);
        assert!(!d.changed(), "identical resolved models are not drift");
        assert!(d.changes.is_empty());
    }

    #[test]
    fn model_drift_needs_a_prior_run_and_a_shared_tier() {
        // A first run alone has no baseline to compare against.
        let one = vec![
            run_started("r1"),
            model_status("r1", "opus", "claude-opus-4-1"),
        ];
        assert!(!model_drift(&one).changed(), "one run cannot drift");
        // A tier only the current run recorded (no prior baseline for that alias) is a NEW
        // tier, not a re-point - so it is not drift.
        let novel = vec![
            run_started("r1"),
            model_status("r1", "opus", "claude-opus-4-1"),
            run_started("r2"),
            model_status("r2", "haiku", "claude-haiku-4-5"),
        ];
        assert!(
            !model_drift(&novel).changed(),
            "a tier with no prior-run baseline is not a re-point"
        );
    }

    #[test]
    fn model_drift_compares_against_the_most_recent_prior_run_that_stamped_a_model() {
        // A run that recorded NO resolved model (e.g. a workflow-driver run) is transparent to
        // the comparison: r3's "opus" is measured against r1's, skipping the empty r2, so a
        // real re-point across the two model-bearing runs is still caught.
        let events = vec![
            run_started("r1"),
            model_status("r1", "opus", "claude-opus-4-1"),
            run_started("r2"), // a run that stamped no resolved model at all
            run_started("r3"),
            model_status("r3", "opus", "claude-opus-4-8"),
        ];
        let d = model_drift(&events);
        assert!(
            d.changed(),
            "the empty run is skipped, the re-point is caught"
        );
        assert_eq!(d.previous_run.as_deref(), Some("r1"));
        assert_eq!(d.current_run.as_deref(), Some("r3"));
        assert_eq!(d.changes.len(), 1);
        assert_eq!(d.changes[0].alias, "opus");
    }

    // --- Spec 61, DRIFT SEVERITY: a resolved-id change differing only in its trailing
    // `-YYYYMMDD` date suffix is SNAPSHOT drift (same model, a fresher build); a change in
    // the id's base is a real MODEL change. ---

    fn change(previous: &str, current: &str) -> ModelChange {
        ModelChange {
            alias: "lens".to_string(),
            previous: previous.to_string(),
            current: current.to_string(),
        }
    }

    #[test]
    fn model_change_is_snapshot_drift_when_only_the_date_suffix_differs() {
        assert!(
            change("claude-sonnet-4-5-20250929", "claude-sonnet-4-5-20260210").is_snapshot_drift(),
            "same base, a newer dated snapshot, is snapshot drift"
        );
    }

    #[test]
    fn model_change_is_not_snapshot_drift_when_the_base_differs() {
        assert!(
            !change("claude-opus-4-1", "claude-opus-4-8").is_snapshot_drift(),
            "a differing base (no date suffix on either side) is a real model change"
        );
        assert!(
            !change("claude-opus-4-1-20250929", "claude-sonnet-4-5-20250929").is_snapshot_drift(),
            "a differing base with the SAME date suffix is still a real model change, not \
             snapshot drift"
        );
    }

    #[test]
    fn model_change_treats_a_non_date_shaped_trailing_segment_as_part_of_the_base() {
        // "v41"/"v42" are 3 characters, not 8 digits - not a date suffix - so the whole id is
        // the base and this is correctly a base (model) change, not a snapshot bump that
        // merely happens to look like a version bump.
        assert!(!change("model-v41", "model-v42").is_snapshot_drift());
    }

    #[test]
    fn model_drift_snapshot_only_is_true_iff_every_change_is_a_date_suffix_bump() {
        let mut all_snapshot = ModelDrift {
            previous_run: Some("r1".to_string()),
            current_run: Some("r2".to_string()),
            changes: vec![change(
                "claude-sonnet-4-5-20250929",
                "claude-sonnet-4-5-20260210",
            )],
        };
        assert!(all_snapshot.snapshot_only());

        // A second, base-differing change mixed in makes the WHOLE drift a real model
        // change - one re-pointed tier is enough to warrant the panel.
        all_snapshot
            .changes
            .push(change("claude-opus-4-1", "claude-opus-4-8"));
        assert!(
            !all_snapshot.snapshot_only(),
            "any base-differing change disqualifies snapshot-only"
        );

        assert!(
            !ModelDrift::default().snapshot_only(),
            "no drift at all is not snapshot-only drift"
        );
    }

    fn prog(id: &str, activity: &str) -> Event {
        let ap = crate::progress::AgentProgress {
            id: id.to_string(),
            activity: activity.to_string(),
            revision: None,
        };
        Event::new(
            crate::progress::TYPE_AGENT_PROGRESS,
            serde_json::to_vec(&ap).unwrap(),
        )
    }

    #[test]
    fn grep_fallbacks_counts_only_the_grep_fallback_lines_in_the_progress_slice() {
        // Spec 58, criterion 4: `grep-fallback:` progress lines are the recorded graph-coverage
        // gaps; the metric counts exactly those over the run's progress slice. The count reads
        // the SEPARATE progress store (never the run-stream fold), so it takes the slice the
        // caller already scoped to the run. Ordinary progress narration and non-AgentProgress
        // events do not count; a leading space before the prefix still counts.
        let slice = vec![
            prog(
                "u1/implementer#0",
                "grep-fallback: no --show for effective_max_retries",
            ),
            prog("u1/implementer#0", "cargo build green"), // ordinary narration - not a fallback
            prog(
                "u2/implementer#0",
                "  grep-fallback: quoting Blocker body, graph gave structure only",
            ),
            // A non-AgentProgress event on the slice is ignored (defensive; the store is typed).
            ev("SomethingElse", r#"{"id":"x"}"#),
            prog("u2/adversary#0", "grep-fallbacked earlier"), // no colon prefix - not a fallback
        ];
        assert_eq!(
            grep_fallbacks(&slice),
            2,
            "exactly the two `grep-fallback:` lines are counted"
        );
        assert_eq!(
            grep_fallbacks(&[]),
            0,
            "an empty progress slice counts zero fallbacks"
        );
    }
}
