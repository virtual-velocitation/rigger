//! The conductor executes a workflow: it walks the stage DAG in dependency order,
//! runs each stage's agent through the AgentDriver interface and its gates through the
//! gate::Runner interface, advances units under the safety rails, and emits the event
//! stream that both the ledger and the context graph project from. It is the
//! top-level use case; it depends only on interfaces and domain, never on an adapter.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::budget::{self, BuildBudget};
use crate::config::{AgentDef, Config, LaterRounds, RegenerateRule, ReviewStep, Stage};
use crate::config_store;
use crate::contextgraph::{self, Graph, OpenGraph, RecordFold};
#[cfg(test)]
use crate::eventstore::Direction;
use crate::eventstore::{Appended, Event, EventStore, Position};
use crate::failure::{self, Signal};
use crate::gate::{self, Gate};
use crate::grounder::{BlastRadius, Grounder, StampedRadius};
use crate::hooks;
use crate::ledger::{self, RequiredItem, RunState};
use crate::liveness;
use crate::playbooks::fnv1a_64;
use crate::prompt_surface::*;
use crate::run::fault_text;
use crate::safety;
use crate::spawn::{
    self, review_step_role, spawn_id, spawn_retry_id, speculation_group_id, ReviewKind,
    ROLE_ADJUDICATOR, ROLE_ADVERSARY, ROLE_IMPLEMENTER, ROLE_SDET_AUTHOR,
};
#[cfg(test)]
use crate::spawn_store;
use crate::verdict_mac::{VerdictFields, VerdictKey};
use crate::worktree::{self, CommitLine, FileDiff, Worktree};
use rigger_domain::code_view::AdvanceCodeStore;
pub use rigger_domain::review::verdict_approves;
pub use rigger_domain::review::VERDICT_APPROVE;
use rigger_domain::review::{
    adjudicator_roster, emitted_verdict_approves, glob_matches, has_verdict_line, review_roster,
    route_review_tier, run_notes, step_adjudicator, step_ordinal, step_roster, verdict_compensates,
    RunNote, TierRouting,
};
#[cfg(test)]
use rigger_domain::review::{path_is_high_risk, TIER_FULL, TIER_LIGHT};
use rigger_domain::wave::{
    baseline_units, coverage_gap, criterion_remainder, criterion_stable_id, critique_gate_name,
    fan_out_lenses, first_stage_named, inherited_shape, is_check_in, is_fan_out,
    is_fan_out_template, is_producer, wave_ready,
};
pub use rigger_domain::wave::{blast_radius_conflicts, normalize_ws, ungated_fan_out_templates};
// The agent-host interface, moved inward to `rigger-domain` (workspace split) so the driver adapters
// implement it without naming the conductor; re-exported so every `conductor::` path holds.
pub use rigger_domain::agent::{
    classify_failure, no_result_error, parked_spawn, spawn_request, store_fault,
    strip_failure_marker, AgentDriver, AgentFailure, AgentResult, Error, HelperCopy, SpawnHost,
    SpawnOpts, TreeDuty, STORE_FAULT_MARKER, TYPE_UNIT_PROPOSED,
};
use rigger_domain::agent::{
    in_producer_output, HostModel, EMIT_REFUSED_MARKER, INTERRUPTED_MARKER, PARKED_MARKER,
};
use rigger_domain::gate_channel::{GateChannel, GateReply, GateRequest, GATE_SOCKET_ENV};
use rigger_domain::prompt_surface::{debug_escaped, fill};
use rigger_domain::run_at::{RunAt, RunAtMap};
#[cfg(test)]
use rigger_domain::wave::{ready_stages, unit_slug};

/// The run's event stream name. Defined in [`crate::run`] (spec 93, criterion 1) rather
/// than here: `run.rs` is a `core` module and needs this constant, while `conductor` is
/// `store`-gated (the impure orchestration use case) and excluded from `core`.
/// Re-exported so this module's own ~150 call sites are unaffected.
pub use crate::run::STREAM;

/// Gate-autonomy ratchet events: a gate's trust moving up or down. The strings live in the
/// ledger as the single source and these are re-exports.
pub const TYPE_GATE_PROMOTED: &str = ledger::TYPE_GATE_PROMOTED;
pub const TYPE_GATE_DEMOTED: &str = ledger::TYPE_GATE_DEMOTED;
/// A refused proposal (anti-fragmentation, section 8): a proposed unit with no spec
/// criterion, or a same-id refine whose text resolves to a criterion its unit does not serve.
/// A re-export of `ledger::TYPE_SCOPE_CREEP`, the single source of the string.
pub const TYPE_SCOPE_CREEP: &str = ledger::TYPE_SCOPE_CREEP;
/// The run is halting because the plan left a spec criterion uncovered - the
/// coverage gap is a spec defect, not something to silently deviate around (§4.4). A re-export
/// of `ledger::TYPE_SPEC_DEFECT`, the single source of the string.
pub const TYPE_SPEC_DEFECT: &str = ledger::TYPE_SPEC_DEFECT;
/// A Manual-autonomy gate pauses its unit awaiting human review (§4.3). The ledger folds
/// it into `RunState::manual_review` (the action-needed inbox), so the string lives there
/// as the single source and this is a re-export. Kept in sync with
/// `ledger::TYPE_MANUAL_REVIEW`.
pub const TYPE_MANUAL_REVIEW: &str = ledger::TYPE_MANUAL_REVIEW;
/// A deferred gate FAILED when it ran at the run's phase boundary (§4.3). Surfaced
/// truthfully: the ledger folds it (`RunState::deferred_gate_failed`) so the run is
/// never reported fully done with a red deferred gate. Kept in sync with
/// `ledger::TYPE_DEFERRED_GATE_FAILED`.
pub const TYPE_DEFERRED_GATE_FAILED: &str = ledger::TYPE_DEFERRED_GATE_FAILED;

pub use crate::metrics::TYPE_BLAST_RADIUS_COMPUTED;

/// The metadata key carrying an event's deterministic REPLAY KEY (spec 04, criterion 4),
/// RE-EXPORTED from [`crate::ingest`], which owns it: that module builds the
/// `<prefix>/<file>@<hash>#<i>` content key and parses it back to the identity and generation
/// both this conductor's sink and a cold `rigger graph build` record under, so the name lives
/// beside the key authority and this module borrows it rather than the other way round. One constant, one
/// spelling, no direction of dependency from the key authority up into its orchestrator.
///
/// What it buys HERE: a resumed run re-executes [`run`] over recorded history in a fresh
/// conductor process; an event stamped with a replay key is appended AT MOST ONCE across those
/// re-runs, so replay appends no duplicate unit-lifecycle event or gate verdict. The key is a pure
/// function of the run structure (the unit id, a phase or gate token, and the remediation
/// attempt), never wall clock or randomness, so two conductor processes compute the identical key
/// for the identical event and the second recognizes the first's as a replay. Folds and projections
/// ignore it (like [`contextgraph::META_ACTOR`]); only [`RunCtx::emit_keyed`] and the gate-verdict
/// replay read it.
pub use crate::ingest::META_REPLAY_KEY;

pub use crate::metrics::META_MODEL_ALIAS;

pub use crate::metrics::META_MODEL_RESOLVED;

/// The metadata key carrying the SPAWN ID that emitted an event (spec 18, unit 3) - the
/// deterministic `{unit}/{role}#{attempt}` (see [`spawn_retry_id`](crate::spawn::spawn_retry_id)),
/// distinct from the shared ROLE token [`contextgraph::META_ACTOR`] stamps (two concurrent
/// sibling adjudicators carry the SAME actor, so the actor cannot tell their emits apart).
/// The per-spawn `emit` callback in [`run_reviewer`](RunCtx::run_reviewer) stamps it, so an
/// approve-shaped verdict a GATING spawn hands through that callback is attributable to
/// THAT spawn EXACTLY - the correlation the store-sourced
/// verdict-channel-mismatch backstop needs to exclude a CONCURRENT sibling's approve under
/// the `run_wave` fan-out. Audit metadata on events that already exist, never a new event
/// type (spec 18's Global constraints); folds and projections ignore it, exactly like
/// [`META_MODEL_ALIAS`] and [`contextgraph::META_ACTOR`]. An out-of-process emit is stamped
/// too, so EVERY driver names its emitting spawn at RECORD time and the same one identity
/// check attributes the emit on all three: the cli callback stamps it in-process (above);
/// the spawn-bound MCP server (`rigger mcp --spawn <id>`) stamps it with its bound id; and the
/// `rigger emit --spawn <id>` courier stamps it with the id its flag names. Attribution is by this
/// identity stamp alone - an UNSTAMPED emit is never attributed, so the backstop FAILS SAFE
/// to the ordinary reject - and the ambiguous position-window logic is retired entirely (see
/// [`gating_spawn_emitted_approve`](RunCtx::gating_spawn_emitted_approve)).
pub use crate::spawn::META_SPAWN;

pub use crate::metrics::META_WORKTREE_SHA;

/// The metadata key carrying a gate verdict's INPUT DIGEST (spec 12, unit 1): the content
/// address of the gate run, [`input_digest`]`(command, commit-sha)` over the gate command
/// and the HEAD commit the gate ran on (its tree AND its history). Every inline
/// [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT) a unit's worktree gate records carries
/// it, so a later gate whose command + commit digest matches a prior GREEN verdict is
/// answered as a logged cache-hit instead of re-running the command. It is audit metadata
/// on an event that already exists - no new event type (spec 12's Global constraints) - so
/// folds and projections ignore it. Empty (and so omitted) when there is no commit to address
/// (a repo-less / worktree-less gate run), which simply disables content-addressing there.
pub const META_INPUT_DIGEST: &str = "input_digest";

/// The metadata key a content-addressed CACHE-HIT verdict carries (spec 12, unit 1): the
/// LOG POSITION of the prior GREEN [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT) whose
/// matching [`META_INPUT_DIGEST`] answered this gate. A cache-hit is a logged, annotated
/// verdict citing its source - provenance, not a silent shortcut - so an auditor can walk
/// from the hit to the exact green it reused. Present ONLY on cache-hit verdicts; a
/// freshly-run gate's verdict omits it.
pub const META_CACHE_HIT: &str = "cache_hit_of";

/// The metadata key carrying a [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT)'s MAC under the
/// live driver's [`VerdictKey`] (signed verdicts): hex HMAC-SHA256 over the row's
/// [`VerdictFields`](crate::verdict_mac::VerdictFields). A pass counts only when it verifies
/// ([`verdict_verifies`]); a row without one, or with one another key made, proves nothing.
pub const META_VERDICT_MAC: &str = "verdict_mac";

/// The metadata key naming the unit a gate verdict gates (signed verdicts): the unit whose stage
/// ran it, the unit whose worktree asked `rigger gate <id>`, or empty for a deferred gate.
pub const META_GATE_UNIT: &str = "gate_unit";

/// The metadata key naming the commit a gate verdict gated (signed verdicts); empty when the gate
/// had no tree to address.
pub const META_GATE_COMMIT: &str = "gate_commit";

/// The metadata key carrying the SHA-256 of the command a gate verdict ran (signed verdicts).
pub const META_COMMAND_DIGEST: &str = "command_digest";

/// The replay-key infix of a verdict the driver records for a `rigger gate <id>` request:
/// `{unit}/gate-verb:{gate}@{sha}#{n}` ([`gate_verb_key`]). It carries no `/gate:` substring, so
/// neither [`unit_of_gate_key`] nor any reader of a unit's own gate runs mistakes it for one.
const GATE_VERB_INFIX: &str = "/gate-verb:";

/// The replay-key infix of a settle record ([`settle_record`]): `{scope}/gates-settled:{hash}`.
const GATES_SETTLED_INFIX: &str = "/gates-settled:";

/// The metadata key naming the integrating commit(s) a COMPENSATION reverted (spec 12,
/// unit 4): a comma-separated list of the reverted commit shas, stamped on the `UnitFailed`
/// event that re-enters a compensated unit into remediation. This is the `UnitCompensated`
/// record - it rides the EXISTING `UnitFailed` vocabulary as metadata (no new event type,
/// spec 12's Global constraints), naming exactly which integrating commits were rolled back
/// so the rollback is self-provenanced and a resumed run re-reads them (and so never
/// re-reverts a commit already compensated - the replay-idempotency guard). Present ONLY on
/// a compensation's `UnitFailed`; an ordinary remediation `UnitFailed` omits it.
pub const META_COMPENSATED: &str = "compensated_commits";

/// The metadata key carrying the CONTRADICTION a compensation fed back (spec 12, unit 4):
/// the reason a later unit's review proved the integrated unit wrong (the adjudicator's
/// verdict output), stamped on the same `UnitFailed` event so the re-entered unit's next
/// attempt is prompted with the specific contradiction rather than blindly restarting, and
/// so a resumed run recovers the feedback from the log. Rides existing vocabulary as
/// metadata - no new event type.
pub const META_CONTRADICTION: &str = "contradiction";

/// The metadata key naming a DURABLE compensation-QUEUED mark's target (spec 12, unit 4):
/// the already-integrated unit a review named for rollback, stamped the MOMENT the trigger
/// fires - BEFORE the post-wave drain reverts anything - so the reverse gear's INTENT is
/// evented, not held only in the in-memory queue. A crash between the naming review and the
/// drain would otherwise silently drop the rollback (the target stays folded Integrated and
/// the queue dies with the process); with this mark a resume re-derives the still-pending
/// compensation and re-drives the drain. Rides the existing `UnitStatus` vocabulary as a
/// fold-neutral marker (no new event type), paired at run start against the DRAINED
/// [`META_COMPENSATED`] record so a completed compensation is never re-queued. Present ONLY
/// on a compensation-queued mark; ordinary `UnitStatus` events omit it.
pub const META_COMPENSATE_TARGET: &str = "compensate_target";

/// The `UnitStatus.status` token a durable compensation-QUEUED mark carries (spec 12,
/// unit 4). It is deliberately NOT a [`ledger::Status`] variant, so the ledger fold
/// ([`ledger::State::apply`]) leaves the target's status untouched (`Status::parse` returns
/// `None`) and the metrics fold ignores it (its `match` has no arm for it): the mark records
/// the compensation INTENT for crash-resume recovery WITHOUT prematurely folding the target
/// out of `Integrated` (it must stay integrated until the drain actually reverts it). The
/// real re-derivation signal is [`META_COMPENSATE_TARGET`], not this string.
const STATUS_COMPENSATION_QUEUED: &str = "compensation-queued";

/// The `UnitStatus.status` token recording ADOPTION PROVENANCE durably (spec 88 round 4,
/// operator correction
/// `op-u88c2-round-4-adoption-keys-corrected-escalated-baselines-are-always-candidates`
/// item 3): [`RunCtx::adopt_prior_criterion_branch`] stamps this the MOMENT it decides to
/// adopt - BEFORE the git side effect ([`Worktree::create_branch_at`]) that actually seeds
/// the adopting unit's branch, which itself happens BEFORE the eventual `UnitStarted` that
/// would otherwise be the only place this decision is recorded. This closes the crash
/// window: whichever of the two writes below it a process dies before, a resumed call
/// finds this mark already durable and reads the SAME decision back
/// ([`recorded_adoption`]) instead of silently losing it (re-deciding fresh could, in a
/// pathological case, compute a different answer if intervening log state changed - once
/// decided, the decision is log-state-authoritative). Rides the existing `UnitStatus`
/// vocabulary as a fold-neutral marker (no new event type), exactly like
/// [`STATUS_COMPENSATION_QUEUED`]: deliberately NOT a [`ledger::Status`] variant, so
/// `Status::parse` returns `None` and both the ledger and metrics folds ignore it.
const STATUS_ADOPTION_RECORDED: &str = "adoption-recorded";

/// The `UnitStatus.status` token recording a QUARANTINE durably (spec 88 round 7, closing
/// `adv-u88c2-r6-quarantine-orphans-the-criterions-own-future-adoption`):
/// [`RunCtx::adopt_prior_criterion_branch`]'s quarantine path (spec 88 round 6) moves a
/// FOREIGN occupant of a unit's canonical branch that carries commits HEAD lacks aside
/// rather than destroying it (Operator rule, spec 88 Goal: "a unit's reviewed history is
/// never discarded by the harness"; an occupant whose tip HEAD already holds discards
/// nothing, so it is deleted with no ref and no mark), but
/// round 6 left that move entirely unrecorded - the deleted canonical name then reads as
/// "never existed" to a LATER, genuine retry of the exact `(unit, criterion_id, spec)`
/// identity the quarantined content was itself started under, even though
/// [`prior_criterion_unit`] still (correctly) names the same bare unit id for it. This mark
/// is stamped the MOMENT the quarantine's git side effect runs, keyed on the QUARANTINED
/// content's own identity (never the unit that TRIGGERED the collision), so
/// [`quarantined_branch`] can resolve a later retry to the real ref instead of the deleted
/// name. Rides the existing `UnitStatus` vocabulary (no new event type), exactly like
/// [`STATUS_ADOPTION_RECORDED`]: deliberately NOT a [`ledger::Status`] variant, so
/// `Status::parse` returns `None` and both the ledger and metrics folds ignore it.
const STATUS_BRANCH_QUARANTINED: &str = "branch-quarantined";

/// The metadata key naming a first-green-wins speculation GROUP (spec 13, unit 3) on the
/// events its candidates emit: the winner's `UnitIntegrated`, every cancelled candidate's
/// `UnitStatus`, and each candidate's green/verified status carry it. It is audit metadata
/// on the EXISTING vocabulary (no new event type), so folds and projections ignore it - the
/// group / winner / losers are recoverable from the log by reading it back. Its value is the
/// deterministic [`spawn::speculation_group_id`].
pub const META_SPEC_GROUP: &str = "speculation_group";

/// The metadata key naming a speculation group's WINNING candidate (spec 13, unit 3) on the
/// winner's `UnitIntegrated`: the deterministic implementer spawn id
/// ([`spawn::spawn_id`]`(unit, `[`ROLE_IMPLEMENTER`]`, lane)`) of the candidate that passed
/// its gates AND the adjudicator first and integrated.
pub const META_SPEC_WINNER: &str = "speculation_winner";

/// The metadata key naming a speculation group's CANCELLED candidates (spec 13, unit 3) on
/// the winner's `UnitIntegrated`: a comma-separated list of the losing candidates'
/// implementer spawn ids - every parked candidate the winner displaced.
pub const META_SPEC_LOSERS: &str = "speculation_losers";

/// The metadata key on a speculation group's `UnitEscalated` carrying why the group escalated,
/// one line: the escalation lesson's reason when a lane lost on its work, else the outage every
/// lane lost to, which teaches no lesson and records no failure.
pub const META_ESCALATION_REASON: &str = "escalation_reason";

/// The `UnitStatus.status` token a CANCELLED speculation candidate carries (spec 13, unit 3).
/// Like [`STATUS_COMPENSATION_QUEUED`] it is deliberately NOT a [`ledger::Status`] variant, so
/// the ledger fold leaves the unit's real status (driven by the WINNER's lifecycle) untouched
/// and the metrics fold ignores it: a cancelled candidate is a recorded fact about the losing
/// lane, never the unit's terminal state.
const STATUS_SPECULATION_CANCELLED: &str = "speculation-cancelled";

pub use crate::metrics::STATUS_SPECULATION_REJECTED;

/// The `UnitStatus.status` token a review-tier ROUTING marker carries (spec 03
/// "adaptive review depth", spec 13 unit 4 "risk-tiered review depth"). Like
/// [`STATUS_COMPENSATION_QUEUED`] it is deliberately NOT a [`ledger::Status`] variant,
/// so the ledger fold leaves the unit's status untouched (`Status::parse` returns
/// `None`) and the metrics fold ignores it - the marker exists ONLY to LOG which tier a
/// unit's review was routed to, with the inputs that decided it, riding the existing
/// `UnitStatus` vocabulary so no new event type is added (spec 13 global constraint).
const STATUS_REVIEW_TIER: &str = "review-tier";
/// The `UnitStatus.status` token a durable REVIEW-ROUND-START mark carries (spec 103,
/// criterion 6, round 3, closing
/// sdet-u103c6-r3-round-start-sha-live-not-log-derived-across-a-park): [`RunCtx::
/// review_round_start_sha`] stamps this the FIRST time [`RunCtx::review_unit`] is entered
/// for a given `(unit, attempt)` - `attempt` already lane-keyed on the speculation path,
/// exactly like the `verified`/`green` keys it shares the format with - carrying the sha
/// `dir` holds at THAT moment, in [`META_WORKTREE_SHA`], before any tier has run. A LATER
/// re-entry for the SAME `(unit, attempt)` - a resumed step after a tier parked, or a
/// same-call sibling park in a concurrent chunk that leaves the whole round unresolved -
/// finds this mark already durable and reads the stamped sha back
/// ([`recorded_review_round_start_sha`]) instead of re-deriving it live from `dir`, which
/// may by then carry an EARLIER tier's own committed residue: `guard_review_round_tree_
/// on_tier_err` deliberately skips restoring that residue while ANY tier is still parked
/// (an in-flight park has not resolved yet, so it could not have left new residue to
/// guard against - see that function's own doc comment), so a live re-read would silently
/// adopt the residue as the round's own new baseline the moment a later entry recomputed
/// it. Like [`STATUS_ADOPTION_RECORDED`] this is deliberately NOT a [`ledger::Status`]
/// variant, so `Status::parse` returns `None` and both the ledger and metrics folds
/// ignore it - the mark exists purely as log-derived ground truth for this one read.
const STATUS_REVIEW_ROUND_START: &str = "review-round-start";

/// The `UnitStatus` token of a SPAWN SESSION mark: spawn [`META_SPAWN`] of the unit, at the
/// mark's `attempt` and in its `dir`, ran as the Claude Code session [`META_SESSION_ID`] names (continuing
/// [`META_RESUMED_FROM`] when it was resumed). A later attempt or review round of the same
/// role on the same unit reads it back ([`recorded_session`]) and continues that session
/// instead of starting a cold one, so the record is log-carried: a driver relaunched by
/// adoption continues the same sessions. Like [`STATUS_REVIEW_ROUND_START`] it is deliberately
/// NOT a [`ledger::Status`] variant, so the ledger and metrics folds ignore it.
const STATUS_SPAWN_SESSION: &str = "spawn-session";

/// The metadata key a [`STATUS_SPAWN_SESSION`] mark carries the spawn's session id under.
const META_SESSION_ID: &str = "session_id";

/// The metadata key a [`STATUS_SPAWN_SESSION`] mark carries the session the spawn was ASKED to
/// continue under ([`SpawnOpts::resumed_from`]); absent on a spawn asked for a fresh session.
/// Beside [`META_SESSION_ID`] it records a host's fallback in the log: on a spawn the host
/// launched, a requested session it did not run as, with no relaunch behind it
/// ([`META_RESUMED_FROM`] absent), is a resume the host could not honour (its transcript was
/// gone), so the spawn ran fresh; a relaunch runs as a fork under a minted id, which is no
/// fallback.
const META_RESUME_REQUESTED: &str = "resume_requested";

/// The metadata key a [`STATUS_SPAWN_SESSION`] mark carries the session the spawn's last launch
/// CONTINUED ([`AgentResult::resumed_from`]): the one it resumed, which it ran as, or the session
/// of the interrupted launch a relaunch forked into the [`META_SESSION_ID`] it ran as. Absent on a
/// fresh launch no relaunch followed, including the fresh fallback a host takes when the session
/// it was asked to resume is gone, and on a spawn the headless host answers from the run log,
/// which continues no session.
const META_RESUMED_FROM: &str = "resumed_from";

/// The replay key for a durable [`STATUS_REVIEW_ROUND_START`] mark, keyed by the exact
/// `(unit, attempt)` coordinate [`RunCtx::review_unit`] entered under - `attempt` is
/// already the candidate's `lane` on the speculation path, mirroring the `{unit}/
/// verified#{attempt}` / `{unit}/green#{lane}` key format those share (a given unit runs
/// EITHER the single-lane OR the speculation path, never both, so the two attempt
/// namespaces never collide in practice).
fn review_round_start_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/review-round-start#{attempt}")
}

/// The replay key of the `reviewed` status an approve records for `unit` at `attempt` (a
/// speculation winner's at its lane, a review gate's at its own attempt).
fn reviewed_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/reviewed#{attempt}")
}

/// The replay key of the [`STATUS_REVIEW_TIER`] mark a depth policy's routing records for `unit`
/// at `attempt` ([`RunCtx::log_review_tier`]).
fn review_tier_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/review-tier#{attempt}")
}

/// The event of `run` logged under the replay key `key`, if any: a keyed emit appends once, so
/// there is at most one.
fn logged_under<'a>(run: &'a [Event], key: &str) -> Option<&'a Event> {
    run.iter()
        .find(|e| e.meta.get(META_REPLAY_KEY).is_some_and(|k| k == key))
}

/// The replay key of the `UnitFailed` a review reject records for `unit` at its failing
/// `attempt` (the review stage's and the plan-critique gate's), so a replay re-reaching the
/// recorded reject appends no duplicate; the plan-critique spec-defect stop
/// ([`spec_defect_stop`]) reads each reject back by it.
fn failed_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/failed#{attempt}")
}

/// The replay key of the `verified` status `unit` records once its gates at `attempt` pass (a
/// speculation winner's at its lane), which [`RunCtx::attempt_gates_started`] reads back for an
/// attempt whose gate selection ran no gate.
fn verified_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/verified#{attempt}")
}

/// The replay key of the lesson a plan-critique `gate`'s spec-defect stop records for its reject
/// at `attempt` (spec 112, criterion 5): the first of the stop's three records.
fn spec_defect_lesson_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect-lesson#{attempt}")
}

/// The replay key of the `SpecDefect` a plan-critique `gate`'s spec-defect stop records for its
/// reject at `attempt` (spec 112, criterion 5): the second of the stop's three records.
fn spec_defect_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect#{attempt}")
}

/// The replay key of the gate's `UnitEscalated` a plan-critique `gate`'s spec-defect stop records
/// for its reject at `attempt` (spec 112, criterion 5): the last of the stop's three records and
/// its completion key, which [`spec_defect_stop`] reads to tell a completed stop from one a
/// crash interrupted.
fn spec_defect_escalated_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect-escalated#{attempt}")
}

/// Which gate-keyed record a [`gate_key`] names - each kind keys apart from the others at the
/// SAME `(unit, attempt, gate)` coordinate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GateKey {
    /// A gate's verdict, keyed by the `(unit, attempt, gate)` coordinate the gate ran under -
    /// so a step re-reaching an already-run gate REPLAYS its recorded verdict instead of
    /// re-running the command (spec 04, criterion 4). Distinct attempts are distinct gate
    /// runs (a re-implementation must re-gate), so only re-reaching the SAME attempt's gate
    /// is a replay. Format `{unit}/gate:{gate}#{attempt}`.
    Verdict,
    /// A blast-radius SKIP verdict (spec 12, unit 3), DISTINCT from the gate-RUN key. The
    /// skip is a logged provenance record ("the inner loop did not run this gate because its
    /// `inputs:` miss the blast radius"), NOT a gate outcome: keying it apart means
    /// [`cached`] over `gate_verdicts` never treats a skip as a recorded verdict, so the
    /// exhaustive integrate pass still RUNS the skipped gate. The `gate-skip:` infix contains
    /// no `/gate:` substring, so [`unit_of_gate_key`] never mis-parses it. Keyed so a resumed
    /// run re-emits the skip exactly once.
    Skip,
    /// A POST-MERGE re-gate verdict (spec 12, unit 5), DISTINCT from the pre-merge gate-RUN
    /// key at the SAME `(unit, attempt)`. Keying the post-merge re-gate apart is what lets it
    /// re-verify the MERGED tree instead of REPLAYING the pre-merge isolation green via the
    /// content-blind exact-key replay - the merged tree runs (or content-cache-hits) under
    /// its own key. The `postmerge-gate:` infix carries no `/gate:` substring, so
    /// [`unit_of_gate_key`] never mis-parses it as a pre-merge gate key (it neither pollutes
    /// unit-4's attempt high-water scan nor seeds the cache with a unit). Keyed so a resumed
    /// run re-emits the post-merge verdict exactly once.
    PostMergeVerdict,
    /// A POST-MERGE skip record: the post-merge re-gate did not run a gate because its
    /// definition declares `post_merge: false`. DISTINCT from [`GateKey::Skip`] at the same
    /// `(unit, attempt)`, so neither skip shadows the other under the once-per-key guard, and
    /// from [`GateKey::PostMergeVerdict`], so [`cached`] over `gate_verdicts` never reads it as a
    /// verdict. The `postmerge-gate-skip:` infix carries no `/gate:` substring, so
    /// [`unit_of_gate_key`] never mis-parses it. Keyed so a resumed run re-emits the skip
    /// exactly once.
    PostMergeSkip,
}

/// The replay key for the [`GateKey`] record of `gate` run by `unit` at `attempt`, under the
/// infra rerun ordinal `retry` (F3): `{unit}/{infix}:{gate}#{attempt}`, suffixed `~retry{n}`
/// exactly as a spawn id is ([`spawn::with_retry`]) once an infrastructure failure has rerun the
/// stage at the same attempt - so the rerun gates afresh instead of replaying the infra red the
/// earlier ordinal recorded. Ordinal 0 adds nothing: every key an infra-free attempt mints is
/// unchanged.
fn gate_key(kind: GateKey, unit: &str, attempt: u32, retry: u32, gate: &str) -> String {
    let infix = match kind {
        GateKey::Verdict => "gate",
        GateKey::Skip => "gate-skip",
        GateKey::PostMergeVerdict => "postmerge-gate",
        GateKey::PostMergeSkip => "postmerge-gate-skip",
    };
    spawn::with_retry(format!("{unit}/{infix}:{gate}#{attempt}"), retry)
}

/// The replay key of the `n`th verdict the driver records for a `rigger gate <id>` request to run
/// `gate` on commit `sha` in `unit`'s worktree: `{unit}/gate-verb:{gate}@{sha}#{n}`.
fn gate_verb_key(unit: &str, gate: &str, sha: &str, n: u32) -> String {
    format!("{unit}{GATE_VERB_INFIX}{gate}@{sha}#{n}")
}

/// The re-verify key of the `n`th fresh run of the gate recorded under `key` (signed verdicts):
/// `~reverify{n}` before the attempt tail (`u/gate:g~reverify1#0`), or appended to a key with none
/// (`deferred/gate:g~reverify1`). It keeps the gate key's grammar, so [`unit_of_gate_key`] and the
/// attempt read see the same unit and attempt, while the replay-key guard sees a new key.
fn reverify_key(key: &str, n: u32) -> String {
    match key.rfind('#') {
        Some(at) => format!("{}~reverify{n}{}", &key[..at], &key[at..]),
        None => format!("{key}~reverify{n}"),
    }
}

/// The replay key for a durable compensation-QUEUED mark (spec 12, unit 4), keyed by the
/// `(triggering unit, target, triggering attempt)` coordinate so the SAME review naming the
/// SAME target at the SAME attempt re-appends the mark exactly once on a resumed run
/// ([`emit_keyed_meta`](RunCtx::emit_keyed_meta)'s guard). The `compensate-queued:` infix
/// carries no `/gate:` substring, so [`unit_of_gate_key`] never mis-parses it as a gate key.
fn compensation_queued_key(triggerer: &str, target: &str, attempt: u32) -> String {
    format!("{triggerer}/compensate-queued:{target}#{attempt}")
}

/// The replay key for a durable [`STATUS_ADOPTION_RECORDED`] mark (spec 88 round 4,
/// rescoped round 5), keyed by the FULL `(unit, criterion_id, spec)` identity the
/// decision was made under - NEVER the bare unit id alone. Round 4 keyed this on the bare
/// id, reasoning the decision is made "at most once per unit ever" - false:
/// `criterion_stable_id` and a planner slug both carry no cross-run, cross-spec
/// uniqueness guarantee (nothing enforces one - a slug can be, and empirically is,
/// reused across two entirely unrelated specs/criteria), so a bare-id key let a later,
/// wholly unrelated unit reusing the same literal id replay an earlier unit's decision
/// forever (arch-u88c2-r4-recorded-adoption-bare-id-crosses-specs,
/// adv-u88c2-r4-independently-live-reproduced-bare-id-collision). This mirrors the exact
/// identity scheme [`prior_criterion_unit`] already uses for its own integrated-exclusion
/// set. The `adopted-from:` infix carries no `/gate:` substring, so [`unit_of_gate_key`]
/// never mis-parses it as a gate key.
fn adoption_provenance_key(unit: &str, criterion_id: &str, spec: &str) -> String {
    format!("{unit}/{criterion_id}/{spec}/adopted-from")
}

/// The replay key for a durable [`STATUS_BRANCH_QUARANTINED`] mark (spec 88 round 7),
/// keyed on the QUARANTINED content's own `(unit, criterion_id, spec)` identity - the
/// `(criterion_id, spec)` [`branch_owner`] proved the foreign occupant actually belongs
/// to, never the colliding unit's own `st.criterion_id`/spec (those are unrelated by
/// construction - that is exactly what "foreign" means). For a stage that serves no
/// criterion the owner's criterion id is empty too, and the spec alone sets the two apart
/// ([`branch_is_foreign`]). Mirrors
/// [`adoption_provenance_key`]'s identical scoping rationale: a planner slug carries no
/// cross-run uniqueness guarantee, so the quarantine record must resolve by the content's
/// real identity, never the bare id alone. The `quarantined:` infix carries no `/gate:`
/// substring, so [`unit_of_gate_key`] never mis-parses it as a gate key.
fn quarantine_record_key(unit: &str, criterion_id: &str, spec: &str) -> String {
    format!("{unit}/{criterion_id}/{spec}/quarantined")
}

/// Whether a gate RUNS during the blast-radius-narrowed inner loop (spec 12, unit 3): a
/// gate with no `inputs:` globs is UNSCOPED (it verifies the whole tree, so it can never be
/// safely narrowed away) and always runs; a gate WITH `inputs:` runs iff at least one glob
/// matches at least one file in the unit's `blast_radius` - otherwise the unit touches
/// nothing this gate checks, so the inner loop skips it (the exhaustive integrate pass still
/// runs it, preserving R6 even when grounding under-approximates).
fn gate_intersects_radius(inputs: &[String], blast_radius: &[String]) -> bool {
    if inputs.is_empty() {
        return true;
    }
    inputs
        .iter()
        .any(|pat| blast_radius.iter().any(|f| glob_matches(pat, f)))
}

/// The producing UNIT of a gate-verdict replay key (`{unit}/gate:{gate}#{attempt}`), used
/// when seeding the content-address cache from prior GREEN verdicts so the cache value
/// carries which unit earned the green (provenance the cache-hit evidence cites). A deferred
/// key (`deferred/gate:{gate}`) yields `"deferred"`; a key with no
/// `/gate:` marker yields `None`. Pure string parse - the single place the key's unit
/// segment is recovered.
///
/// Also the one authority `rigger replay` reuses to re-scope the candidate "gate runs"
/// column to the gates the re-drive actually reaches: it recovers the STAGE a seeded
/// gate verdict ran under so the composition root can ask whether the candidate config
/// still declares that gate (a post-merge or skip key carries no `/gate:` infix, so it
/// yields `None` and is left as recorded).
pub fn unit_of_gate_key(key: &str) -> Option<&str> {
    key.split_once("/gate:").map(|(unit, _)| unit)
}

/// The ATTEMPT ordinal a gate-run key ran under, recovered from the
/// `{unit}/gate:{gate}#{attempt}~retry{n}` grammar [`gate_key`] mints. Distinct attempts are
/// distinct gate runs (a re-implementation re-gates), so the gate-outcome read
/// ([`recorded_gate_outcome`]) and the attempt high-water ([`RunCtx::gate_verdict_high_water`])
/// read it to tell attempts apart. The run segment AFTER `/gate:` (never the whole key) is read
/// by [`spawn::attempt_of`], the one owner of the `#{attempt}~retry{n}` tail, so neither a `#` in
/// the unit portion nor an infra rerun's retry ordinal is mis-read as the attempt. A key with no
/// `/gate:` infix (a skip or post-merge key) or no `#` yields `None`.
fn gate_key_attempt(key: &str) -> Option<u32> {
    let (_, run) = key.split_once("/gate:")?;
    run.contains('#').then(|| spawn::attempt_of(run))
}

/// The content address of a gate run (spec 12, unit 1): a stable digest over the gate
/// `command` and the `commit_sha` it ran on. A verdict may be replayed only when every input
/// the gate reads is unchanged, and a gate reads more than the tree: red-before-green walks the
/// unit's commit history and the content gates diff from the run-branch ref. The HEAD commit
/// addresses the tree AND that history, so the same commit (the integrate door's re-check, a
/// fast-forward landing's post-merge gates) replays, while an identical tree reached through
/// different commits re-runs. The verbatim commit sha is kept so two different commits never
/// collide, while the command is folded to a compact FNV-1a hash (the same fixed-seed stable
/// hash the rest of the crate uses for content oracles: identical bytes -> identical hash
/// across processes, machines, and builds, unlike `DefaultHasher`), so the address is
/// replay-deterministic. Empty `commit_sha` (no worktree to address) yields an empty digest,
/// which the caller reads as "addressing disabled here".
fn input_digest(command: &str, commit_sha: &str) -> String {
    if commit_sha.is_empty() {
        return String::new();
    }
    // The collision-sensitive input (the commit) rides verbatim, so the 64-bit hash covers only
    // the short, config-authored command string.
    let hash = fnv1a_64(command.as_bytes());
    format!("{hash:016x}:{commit_sha}")
}

/// The commit a gate digest addresses - the `commit_sha` [`input_digest`] folded in after the
/// command hash - or `None` for an empty or malformed digest. The one parse of the address, so
/// a reader asking "which gates ran on this commit" ([`gate_evidence_block`]) never re-spells
/// the digest's layout.
fn digest_address(digest: &str) -> Option<&str> {
    digest.split_once(':').map(|(_, commit)| commit)
}

/// The payload of a `GateVerdict` event, for seeding the gate-verdict replay cache and
/// for the ratchet's evidence. `gate` and `evidence` default so a legacy verdict without
/// them decodes.
#[derive(Deserialize)]
struct GateVerdictData {
    #[serde(default)]
    gate: String,
    pass: bool,
    #[serde(default)]
    evidence: String,
    /// The event ids a settle record cites ([`settle_record`]); empty on every other verdict.
    #[serde(default)]
    settled: Vec<String>,
}

/// The `(input digest, earning unit)` a GateVerdict offers the content cache, or `None` when it
/// offers nothing: a red, a verdict with no digest, and any verdict whose MAC does not verify under
/// the live driver's `key` ([`verdict_verifies`]). Only a pass this driver process recorded - its
/// own gate run, or a `rigger gate <id>` request it answered - answers a gate; a row anything else
/// appended, or an earlier driver process signed, is not a gate run this driver can vouch for. The
/// earner is the verdict's [`META_GATE_UNIT`]. The one admission rule the mid-run join and this
/// process's own records ([`GreenDigests`]) share.
fn cacheable_green<'e>(key: &VerdictKey, e: &'e Event) -> Option<(&'e str, &'e str)> {
    if e.type_ != contextgraph::TYPE_GATE_VERDICT {
        return None;
    }
    let digest = e.meta.get(META_INPUT_DIGEST).filter(|d| !d.is_empty())?;
    if !serde_json::from_slice::<GateVerdictData>(&e.data)
        .ok()?
        .pass
        || !verdict_verifies(key, e)
    {
        return None;
    }
    let unit = e.meta.get(META_GATE_UNIT).map_or("", String::as_str);
    Some((digest, unit))
}

/// A gate verdict as the driver signs and records it (signed verdicts): the fields its payload
/// and its metadata carry. [`event`](Self::event) builds the row with its MAC under the live key.
#[derive(Clone, Copy)]
struct VerdictRow<'a> {
    replay_key: &'a str,
    unit: &'a str,
    gate: &'a str,
    pass: bool,
    flaky: bool,
    evidence: &'a str,
    command: &'a str,
    commit: &'a str,
}

impl VerdictRow<'_> {
    /// The row for run `run_id`, addressed by the [`input_digest`] of its command over its commit,
    /// signed under `key`: a row as the driver would record it, for tests.
    #[cfg(test)]
    fn event(&self, key: &VerdictKey, run_id: &str) -> Event {
        self.event_addressed(key, run_id, &input_digest(self.command, self.commit))
    }

    /// The row for run `run_id` under input digest `digest` (empty when the gate addresses no
    /// tree, or changed the one it ran on), signed under `key`.
    fn event_addressed(&self, key: &VerdictKey, run_id: &str, digest: &str) -> Event {
        let command_digest = crate::verdict_mac::command_digest(self.command);
        let mac = key.sign(&VerdictFields {
            replay_key: self.replay_key,
            run: run_id,
            unit: self.unit,
            gate: self.gate,
            command_digest: &command_digest,
            commit: self.commit,
            pass: self.pass,
            input_digest: digest,
        });
        let mut ev = Event::new(
            contextgraph::TYPE_GATE_VERDICT,
            serde_json::to_vec(&json!({
                "gate": self.gate, "pass": self.pass, "flaky": self.flaky, "evidence": self.evidence
            }))
            .unwrap_or_default(),
        )
        .with_meta(META_REPLAY_KEY, self.replay_key)
        .with_meta(META_GATE_UNIT, self.unit)
        .with_meta(META_GATE_COMMIT, self.commit)
        .with_meta(META_COMMAND_DIGEST, command_digest)
        .with_meta(META_VERDICT_MAC, mac);
        if !digest.is_empty() {
            ev = ev.with_meta(META_INPUT_DIGEST, digest);
        }
        if !run_id.is_empty() {
            ev = ev.with_meta(crate::run::META_RUN_ID, run_id);
        }
        ev
    }
}

/// Whether `e` is a gate verdict whose [`META_VERDICT_MAC`] verifies under `key` over the fields
/// the row carries: recorded by the driver process that holds `key`, and unchanged since.
fn verdict_verifies(key: &VerdictKey, e: &Event) -> bool {
    if e.type_ != contextgraph::TYPE_GATE_VERDICT {
        return false;
    }
    let (Some(mac), Ok(data)) = (
        e.meta.get(META_VERDICT_MAC),
        serde_json::from_slice::<GateVerdictData>(&e.data),
    ) else {
        return false;
    };
    let meta = |k: &str| e.meta.get(k).map_or("", String::as_str);
    key.verifies(
        &VerdictFields {
            replay_key: meta(META_REPLAY_KEY),
            run: meta(crate::run::META_RUN_ID),
            unit: meta(META_GATE_UNIT),
            gate: &data.gate,
            command_digest: meta(META_COMMAND_DIGEST),
            commit: meta(META_GATE_COMMIT),
            pass: data.pass,
            input_digest: meta(META_INPUT_DIGEST),
        },
        mac,
    )
}

/// The settle record of a gate battery `scope` (a unit, or `deferred`) completed (signed
/// verdicts): a skipped GateVerdict citing the event `ids` of the verdict rows the battery acted
/// on or wrote. A pass a settle record cites is history: a later process re-reaching its key
/// replays it as recorded, under any key, while a pass no settle record cites is the frontier and
/// counts only when its MAC verifies under the live key. A record cites the rows recorded BEFORE
/// it ([`SettledRows`]), so a row appended later under a cited id is not settled. Keyed by the
/// cited ids, so one battery's record is appended once.
fn settle_record(scope: &str, ids: &[String]) -> Event {
    let hash = fnv1a_64(ids.join("\n").as_bytes());
    Event::new(
        contextgraph::TYPE_GATE_VERDICT,
        serde_json::to_vec(&json!({
            "gate": "",
            "pass": true,
            "skipped": true,
            "settled": ids,
            "evidence": format!("settled: a completed gate battery acted on {} verdict row(s)", ids.len()),
        }))
        .unwrap_or_default(),
    )
    .with_meta(
        META_REPLAY_KEY,
        format!("{scope}{GATES_SETTLED_INFIX}{hash:016x}"),
    )
}

/// Whether `e` is a settle record ([`settle_record`]): a gate verdict row that records no gate
/// run, only which passes a completed gate battery acted on.
pub fn is_settle_record(e: &Event) -> bool {
    e.type_ == contextgraph::TYPE_GATE_VERDICT
        && e.meta
            .get(META_REPLAY_KEY)
            .is_some_and(|k| k.contains(GATES_SETTLED_INFIX))
}

/// Whether `e` is a gate verdict row of a gate run, skip or request, not a settle record.
#[cfg(test)]
fn is_gate_verdict_row(e: &Event) -> bool {
    e.type_ == contextgraph::TYPE_GATE_VERDICT && !is_settle_record(e)
}

/// The log positions of the gate verdict rows a settle record cites ([`settle_record`]), resolved
/// in log order: each cited id names the latest verdict row with that id recorded before the
/// settle record.
fn settled_positions(events: &[Event]) -> HashSet<u64> {
    let mut latest: HashMap<&str, u64> = HashMap::new();
    let mut settled = HashSet::new();
    for e in events
        .iter()
        .filter(|e| e.type_ == contextgraph::TYPE_GATE_VERDICT)
    {
        let Ok(data) = serde_json::from_slice::<GateVerdictData>(&e.data) else {
            continue;
        };
        if data.settled.is_empty() {
            latest.insert(e.id.as_str(), e.position);
            continue;
        }
        settled.extend(data.settled.iter().filter_map(|id| latest.get(id.as_str())));
    }
    settled
}

/// The content-address cache (spec 12, unit 1): `input_digest -> (position, unit)` of each green
/// gate verdict [`cacheable_green`] admits, and how far into the run stream it has read.
///
/// It starts empty at run start, past the run's prior events: a pass an earlier process recorded
/// carries a MAC under a key that process alone held, so it seeds nothing. It is extended two
/// ways: by the greens this process records ([`record`](Self::record)), and by
/// [`join`](Self::join), which reads the GateVerdicts appended to the stream since its last read
/// before the driver looks a digest up, admitting only those whose MAC verifies under the live key.
///
/// Only greens enter (a red always re-proves), and the EARLIEST green for a digest wins
/// (insert-if-absent in ascending position), so a cache-hit re-emit under the same digest cites the
/// original green, never a chain of hits. The stored `unit` is the green's earner, carried as
/// provenance in the cache-hit evidence.
struct GreenDigests {
    map: Mutex<HashMap<String, (u64, String)>>,
    /// The stream revision the next [`join`](Self::join) reads from: one past the last event the
    /// cache has seen. Held across the read and the inserts, so two units joining at once read
    /// each event once.
    joined_to: Mutex<crate::eventstore::Revision>,
}

impl GreenDigests {
    /// An empty cache joined up to the last of `prior`, the run's events read at run start.
    fn after(prior: &[Event]) -> Self {
        GreenDigests {
            map: Mutex::new(HashMap::new()),
            joined_to: Mutex::new(prior.last().map_or(0, |e| e.revision + 1)),
        }
    }

    /// Insert every green of `events` [`cacheable_green`] admits under `key`, keeping an earlier
    /// green.
    fn admit(&self, key: &VerdictKey, events: &[Event]) {
        for e in events {
            if let Some((digest, unit)) = cacheable_green(key, e) {
                self.record(digest, e.position, unit);
            }
        }
    }

    /// Record the green at `position` earned by `unit` under `digest`, unless an earlier green
    /// already holds it.
    fn record(&self, digest: &str, position: u64, unit: &str) {
        self.map
            .lock()
            .unwrap()
            .entry(digest.to_string())
            .or_insert((position, unit.to_string()));
    }

    /// Read the GateVerdicts appended to `store`'s run stream since the last join and admit them.
    fn join(&self, store: &dyn EventStore, key: &VerdictKey) -> Result<(), Error> {
        let mut joined_to = self.joined_to.lock().unwrap();
        let fresh = store
            .read_stream_typed(
                STREAM,
                *joined_to,
                crate::eventstore::TypeSelection::Only(&[contextgraph::TYPE_GATE_VERDICT]),
            )
            .map_err(infra_fault)?;
        if let Some(last) = fresh.last() {
            *joined_to = last.revision + 1;
        }
        self.admit(key, &fresh);
        Ok(())
    }
}

/// The build environment every gate and spawn of `cfg` carries: the workflow's declared
/// `build.env`, checked by [`gate::BuildEnv::declared`], with `run_base` as
/// [`crate::spawn::RUN_BASE_ENV`] (empty adds nothing). The one resolution [`RunCtx::build_env`]
/// and [`GateInputs::resolve`] share, so every gate and every spawn of a run carries the same
/// declaration and run base, and [`RunCtx::reviewer_has_build_cache`] reads with no run base;
/// its `Err` is the declaration's refusal.
fn build_env_of(cfg: &Config, run_base: &str) -> Result<gate::BuildEnv, Error> {
    Ok(gate::BuildEnv::declared(&cfg.workflow.build)
        .map_err(Error)?
        .with_var(crate::spawn::RUN_BASE_ENV, run_base))
}

/// The machine-wide build budget of `cfg` (spec 65): `build.max_concurrent` slots in the OS-wide
/// [`budget::default_slot_dir`]. The one resolution [`RunCtx::build_budget`] and [`gate_once`]
/// share.
fn build_budget_of(cfg: &Config) -> BuildBudget {
    BuildBudget::new(
        cfg.workflow.build.max_concurrent,
        budget::default_slot_dir(),
    )
}

/// The build environment a spawn at `dir` carries: `build_env` resolved at `dir`'s `cache`
/// sibling ([`worktree::unit_sibling`]), or at no cache when `dir` has none - a review-only
/// worktree, `re_plan`'s planner's empty dir, a canary's. The ONE derivation both
/// [`RunCtx::spawn_env`] and [`reviewer_carries_build_cache`] read, so a reviewer's prompt names
/// a build cache exactly when its environment carries one.
fn spawn_site(build_env: &gate::BuildEnv, dir: &str, cache: &str) -> gate::SiteEnv {
    build_env.at(&crate::worktree::unit_sibling(dir, cache).unwrap_or_default())
}

/// Whether a reviewer spawned at `dir` under `build_env` carries the unit's review cache in its
/// environment ([`spawn_site`] over [`worktree::UNIT_REVIEW_CACHE_PREFIX`] answers a site
/// cache), the condition under which its prompt carries [`REVIEWER_BUILD_CACHE`]
/// ([`reviewer_discipline`]): the one predicate every review prompt's flag is read from, the
/// live loop's and the canary's.
pub(crate) fn reviewer_carries_build_cache(build_env: &gate::BuildEnv, dir: &str) -> bool {
    !spawn_site(build_env, dir, crate::worktree::UNIT_REVIEW_CACHE_PREFIX)
        .cache
        .is_empty()
}

/// The shared gate build cache's DIR and guard-lock PATH for the project at `repo` (spec 77
/// criterion 5), both derived from one `scratch_root_from_env(repo, workdir)` call. The one
/// resolution [`RunCtx::shared_build_cache_paths`] and [`gate_once`] share.
fn shared_build_cache_paths_of(cfg: &Config, repo: &str) -> (String, String) {
    let scratch = crate::worktree::scratch_root_from_env(repo, &cfg.workflow.defaults.workdir);
    let dir = format!("{scratch}/{}", crate::worktree::SHARED_BUILD_CACHE_NAME);
    let guard = crate::worktree::shared_build_cache_guard_path(&scratch);
    (dir, guard)
}

/// The run's `$RIGGER_RUN_BASE` over `events`, the current run's slice: the run branch's tip
/// when the run started, or empty for a run that recorded none.
fn run_base_of(events: &[Event]) -> String {
    crate::run::current_run_base_tip(events).unwrap_or_default()
}

/// Everything a gate run at a worktree reads besides its command: the build cache, gate scratch
/// root, shared-cache pair, store fence, build environment and budget it is handed. Resolved by
/// [`GateInputs::resolve`], the one derivation the driver's
/// inline gates ([`RunCtx::run_gates_at`]) and `rigger gate <id>` ([`gate_once`]) both use, so
/// an agent's own run of a gate builds where, and under what, the driver's run would.
struct GateInputs {
    target: String,
    gate_scratch: String,
    build_cache_dir: String,
    build_cache_guard: String,
    store_fence: String,
    build_env: gate::BuildEnv,
    budget: BuildBudget,
}

impl GateInputs {
    /// The inputs of a gate run at `dir` for the project at `repo` under `cfg`, `run_base` the
    /// run's `$RIGGER_RUN_BASE`. `postmerge_unit_dir` is the unit worktree path a post-merge
    /// re-gate borrows its cache and scratch root from, `None` for every other run.
    fn resolve(
        cfg: &Config,
        repo: &str,
        dir: &str,
        postmerge_unit_dir: Option<&str>,
        run_base: &str,
    ) -> Result<Self, Error> {
        // Per-unit build cache (Gap 19): a gate running INSIDE a unit's worktree builds over
        // a unit-keyed build cache that is the SIBLING of that worktree, so concurrent
        // units' divergent trees never poison one shared incremental cache - a compile error a
        // gate surfaces is then always this unit's own. Derived as the sibling of the ACTUAL
        // worktree `dir` the gate runs in (the single source it shares with the reclamation in
        // `Worktree::remove`, so the cache the gate builds is exactly the one that is
        // reclaimed): a `rigger-wt-<slug>` unit worktree -> `cargo-target-<slug>`.
        // A `rigger-review-*` review worktree or the worktree-less path (`dir` "", e.g. an
        // `isolation: none` agent or a repo-less run) has no per-unit tree to isolate, so
        // `unit_cache_sibling` returns None and the gate builds over the shared gate cache.
        //
        // EXCEPT the POST-MERGE re-gate (spec 12, unit 5 / spec 103, criterion 7): it runs in
        // its OWN throwaway `rigger-postmerge-<slug>-<attempt>` worktree (never the repo, and
        // never the unit's own `rigger-wt-<slug>` dir, which the merge already landed out of),
        // whose basename is no `rigger-wt-<slug>` either, so the plain sibling derivation below
        // yields nothing there - yet the merged tree it certifies is still THIS unit's, and (a)
        // a gate there that needs the unit's gate scratch root must be handed it (a gate that
        // refuses an empty root would block the integration of a green unit) and (b) the
        // re-gate should build into the SAME warm cache the pre-merge gates already populated,
        // not a cold shared one. Both fall back to `postmerge_unit_dir`, the path the unit's OWN
        // worktree occupies, shared by `target` and `gate_scratch` below.
        let target = crate::worktree::unit_cache_sibling(dir)
            .or_else(|| postmerge_unit_dir.and_then(crate::worktree::unit_cache_sibling))
            .unwrap_or_default();
        // The unit's gate scratch root (spec 113, THE GATE SCRATCH ROOT IS HANDED
        // GENERICALLY): the `rigger-gate-<slug>` sibling of the SAME `dir`, the SAME sibling
        // shape as `target` immediately above, handed to every gate as `RIGGER_GATE_SCRATCH`.
        // rigger never creates it; a gate that uses it does. Empty for a standalone review
        // worktree or a worktree-less run, so the runner removes the variable there. Shares
        // `postmerge_unit_dir`'s fallback with `target` for the post-merge re-gate.
        let gate_scratch =
            crate::worktree::unit_sibling(dir, crate::worktree::UNIT_GATE_SCRATCH_PREFIX)
                .or_else(|| {
                    postmerge_unit_dir.and_then(|d| {
                        crate::worktree::unit_sibling(d, crate::worktree::UNIT_GATE_SCRATCH_PREFIX)
                    })
                })
                .unwrap_or_default();
        // The shared gate build cache's guard path (spec 77 criterion 5, BOUNDED SHARED
        // CACHE), on the SAME signal as `target` above: a non-empty `target` means this
        // gate builds into its OWN per-unit `cargo-target-<slug>` cache, never at risk from
        // `rigger reset --build-cache` (which only ever touches the bare shared cache), so
        // it takes no lock at all - mirroring `target_dir`'s own "empty means off"
        // convention exactly. An empty `target` (a unit-less run, or a review worktree)
        // means this gate builds over the shared cache, so it must hold the SAME guard
        // every OTHER shared-cache build holds AND resolve `{build_cache}` to the SAME dir that
        // guard protects (see `shared_build_cache_paths_of`).
        let (build_cache_dir, build_cache_guard) = if target.is_empty() {
            shared_build_cache_paths_of(cfg, repo)
        } else {
            (String::new(), String::new())
        };
        // The gate store fence's caller-injected signal (spec 70 criterion 3): a standalone
        // review worktree (`rigger-review-*`) owns no per-unit build cache above (`target` is
        // ""), yet its EXHAUSTIVE gate pass still runs real store-opening commands inside a real
        // scratch-root worktree that must never walk up into the repo's live run stream. Derived
        // HERE, alongside `target` (the analogous unit-worktree signal, same `dir`-sibling
        // shape), and threaded through as a plain injected value, so every module
        // `gate::Runner::run` reaches is a value the CALLER computed, never one the adapter
        // derives by reaching into a sibling domain module itself (`conductor` ->
        // `{gate, worktree}`, never `gate` -> `worktree`). A unit worktree (non-empty `target`)
        // or the worktree-less path both yield None here and the empty default.
        let store_fence = crate::worktree::review_fence_sibling(dir).unwrap_or_default();
        Ok(GateInputs {
            target,
            gate_scratch,
            build_cache_dir,
            build_cache_guard,
            store_fence,
            // The ONE build-environment authority, carrying `$RIGGER_RUN_BASE`: the SAME
            // declaration every gate command receives resolved at its site cache
            // (`gate::ExecRunner::run`) and every spawn's environment is built from.
            build_env: build_env_of(cfg, run_base)?,
            // The machine-wide build budget (spec 65), threaded to every gate this resolves for.
            budget: build_budget_of(cfg),
        })
    }
}

/// The failure taxonomy's reading of a red gate's `evidence` (spec 10, unit 2): the FIRST
/// matching rule's class, rerun limit and backoff, or a plain `product` defect with no rerun when
/// no rule matches. The one classification a gate's in-place reruns ([`run_gate_with_taxonomy`])
/// and the stage's infra verdict ([`GateOutcome::fail`]) read, live or replayed.
fn classify_gate_failure(
    taxonomy: &failure::Taxonomy,
    evidence: &str,
) -> (failure::FailureClass, u32, failure::Backoff) {
    match taxonomy.classify(&Signal::from_output(evidence.to_string())) {
        Some(rule) => (rule.class, rule.limit, rule.backoff.clone()),
        // No rule matched: a plain product defect (no rerun) - today's behavior.
        None => (
            failure::FailureClass::Product,
            0,
            failure::Backoff::default(),
        ),
    }
}

/// Run one gate through `runner` at `dir` with `inputs` and fold the failure taxonomy's
/// three-way outcome (spec 10, unit 2).
///
/// A gate that passes on its first run is a clean pass. A gate that FAILS is classified by the
/// taxonomy (a gate site supplies the captured output; exit-status and signal matchers simply
/// never match here). A `product` failure - the shipped default for any unrecognised gate output -
/// fails immediately and demotes, exactly as a gate failure did before this taxonomy. A `flaky` or
/// `infra` failure is rerun up to the matched rule's `limit` with its `backoff`: the FIRST rerun
/// that passes makes the outcome MIXED - a `FlakyVerdict` pass-with-warning that never demotes -
/// while a failure that stays red across every rerun is a believed-real failure that demotes
/// (`flaky`) or holds the ratchet (`infra`).
///
/// Returns `(recorded_pass, flaky_annotation, ratchet_effect, evidence, note)`, the note being
/// the first non-empty [`gate::GateResult::note`] across the runs, which the caller records
/// beside the evidence and never classifies; or the
/// [`gate::ProbeFault`] of a failed guard probe on the first run or on any rerun, which ends the
/// gate there with no outcome and no further rerun (spec 121 criterion 19). The one gate run the
/// driver ([`RunCtx::run_gates_at`]) and `rigger gate <id>` ([`gate_once`]) share.
fn run_gate_with_taxonomy(
    runner: &dyn gate::Runner,
    taxonomy: &failure::Taxonomy,
    g: &Gate,
    dir: &str,
    inputs: &GateInputs,
) -> Result<(bool, bool, GateRatchet, String, String), gate::ProbeFault> {
    let run = || {
        runner.run(
            g,
            dir,
            &inputs.target,
            &inputs.gate_scratch,
            &inputs.build_cache_dir,
            &inputs.build_cache_guard,
            &inputs.store_fence,
            &inputs.build_env,
            &inputs.budget,
        )
    };
    let res = run()?;
    let mut note = res.note;
    if res.pass {
        return Ok((true, false, GateRatchet::CleanPass, res.evidence, note));
    }
    // Classify the failure. `FailureClass` is Copy and `Backoff` cheap to clone, so we
    // hold no borrow of the taxonomy across the rerun loop below.
    let (class, limit, backoff) = classify_gate_failure(taxonomy, &res.evidence);
    let first_evidence = res.evidence;
    if !class.reruns() || limit == 0 {
        // A failure that is never rerun (a `product` defect, or a rerunnable class
        // authored with a zero/omitted limit): believed real on its first run. Its
        // demote-vs-hold is the SAME persistent-failure decision as the rerun
        // exhaustion below and the deferred gate - an authored `infra` rule with its
        // limit omitted (serde default 0) HOLDS the ratchet here exactly as it does
        // at the deferred site, never demotes by gate SITE. Routed through the single
        // demote-vs-hold authority so the three gate sites cannot drift.
        return Ok((
            false,
            false,
            GateRatchet::for_persistent_failure(class),
            first_evidence,
            note,
        ));
    }
    for n in 0..limit {
        let delay = backoff.delay(n);
        if !delay.is_zero() {
            // The only wall-clock wait in the loop; a zero-backoff rule (and every
            // test) never reaches it. There is no injected clock seam in `Deps`, so a
            // configured backoff sleeps this unit's own thread - it delays only this
            // unit's gate, never the wider wave.
            std::thread::sleep(delay);
        }
        let rerun = run()?;
        if note.is_empty() {
            note = rerun.note;
        }
        if rerun.pass {
            // MIXED: the gate failed then passed - a FlakyVerdict pass-with-warning.
            let evidence = format!(
                "flaky: gate {:?} failed then passed on rerun {}/{}; first failure:\n{first_evidence}",
                g.id,
                n + 1,
                limit,
            );
            return Ok((true, true, GateRatchet::FlakyPass, evidence, note));
        }
    }
    // Stayed red across every rerun: a believed-real failure. A `flaky` class demotes
    // (it was thought intermittent but consistently fails); an `infra` class holds the
    // ratchet - an outage must not cost the gate its earned autonomy. Same single
    // demote-vs-hold authority as the early-return above and the deferred gate.
    let ratchet = GateRatchet::for_persistent_failure(class);
    Ok((false, false, ratchet, first_evidence, note))
}

/// What one run of a declared gate on a committed tree found ([`gate_once`]).
#[derive(Debug)]
pub struct GateVerbRun {
    /// The gate's id.
    pub gate: String,
    /// The gate's command.
    pub command: String,
    /// Whether the gate passed (a flaky pass included).
    pub pass: bool,
    /// Whether the pass came only on a rerun.
    pub flaky: bool,
    /// The gate's compact evidence: its output tail.
    pub evidence: String,
    /// The commit the gate ran on.
    pub commit: String,
    /// The run's input digest; empty when the tree changed while the gate ran, which is a
    /// non-pass that addresses no commit.
    pub digest: String,
}

/// The reason a gate run that changed the tree it gated is not a pass ([`changed_refusal`]).
const WORKTREE_CHANGED: &str = "the worktree changed while the gate ran";

/// Why a run of gate `gate_id` that changed the tree it gated addresses no commit:
/// [`WORKTREE_CHANGED`], the `changed` paths ([`named_paths`]), and how to gate it again; when
/// the paths cannot be read, that they could not be and why, with no advice to commit. The one
/// refusal the driver's gates ([`GateStart::refusal`]) and `rigger gate <id>`
/// ([`worktree_changed`]) give.
fn changed_refusal(gate_id: &str, changed: Result<Vec<String>, String>) -> String {
    let changed = match changed {
        Ok(paths) => named_paths(&paths),
        Err(e) => {
            return format!(
                "the gate's changed paths could not be read ({e}), so its result addresses no \
                 commit. To gate it: run `rigger gate {gate_id}` again once git can read the \
                 worktree"
            )
        }
    };
    format!(
        "{WORKTREE_CHANGED}, so its result addresses no commit; changed: {changed}. To \
         gate it: commit changes you made; add files the gate writes to .gitignore; then \
         run `rigger gate {gate_id}` again"
    )
}

/// Why the run of gate `gate_id` that began on `dir`'s clean `commit` addresses no commit, when
/// it moved HEAD or left any uncommitted path, so `rigger gate <id>`'s verdict addresses exactly
/// the commit it ran on ([`gate_once`], [`changed_refusal`]); `None` otherwise.
fn worktree_changed(dir: &str, commit: &str, gate_id: &str) -> Option<String> {
    if crate::worktree::head_sha_of(dir) == commit && !tree_is_dirty(dir) {
        return None;
    }
    let changed = crate::worktree::paths_changed_since(dir, commit).map_err(|e| e.to_string());
    Some(changed_refusal(gate_id, changed))
}

/// The tree one of the driver's gate runs began on ([`RunCtx::run_gates_at`]): its HEAD, empty
/// with no worktree, and the tracked changes no commit records ([`tracked_changes`]), or why they
/// are unreadable. Read before each gate, so each is judged on what it changed.
///
/// [`tracked_changes`]: crate::worktree::tracked_changes
struct GateStart {
    head: String,
    changes: Result<Vec<(String, String)>, String>,
}

impl GateStart {
    /// The tree at `dir` now.
    fn read(dir: &str) -> Self {
        GateStart {
            head: crate::worktree::head_sha_of(dir),
            changes: crate::worktree::tracked_changes(dir).map_err(|e| e.to_string()),
        }
    }

    /// The commit a result begun on this tree addresses: its HEAD when no tracked change sits on
    /// it, else none, so a result no commit records is never cached ([`input_digest`]).
    fn commit(&self) -> &str {
        match &self.changes {
            Ok(changes) if changes.is_empty() => &self.head,
            _ => "",
        }
    }

    /// What the record of a run begun on this tree says when the run has a commit to address yet
    /// addresses none ([`Self::commit`]): one clause ending `"; "`, else empty.
    fn unaddressed(&self) -> String {
        if self.head.is_empty() {
            return String::new();
        }
        let why = match &self.changes {
            Ok(changes) if changes.is_empty() => return String::new(),
            Ok(changes) => {
                let paths: Vec<String> = changes.iter().map(|(_, path)| path.clone()).collect();
                format!("on uncommitted tracked changes ({})", named_paths(&paths))
            }
            Err(e) => format!("on tracked changes that are unreadable ({e})"),
        };
        format!("the gate began {why}, so its result addresses no commit and is not cached; ")
    }

    /// Why the run of gate `gate_id` that began on this tree addresses no commit, when it left
    /// tracked changes at `dir` that were not there when it began, with HEAD where it was:
    /// [`changed_refusal`] naming only those. `None` otherwise. The drive's own paths own the
    /// other changes: a gate's commit (a regeneration), untracked residue (the review's residue
    /// check) and a deleted worktree (its restore); and a tree whose changes were unreadable when
    /// the run began gives nothing to judge it against, so its result addresses no commit
    /// ([`Self::unaddressed`]). A tree git cannot read after the run is no change of the unit's
    /// but the conductor's git step failing, so it is that step's halt ([`git_step`]).
    fn refusal(&self, dir: &str, gate_id: &str) -> Result<Option<String>, Error> {
        let Ok(before) = &self.changes else {
            return Ok(None);
        };
        if self.head.is_empty() || crate::worktree::head_sha_of(dir) != self.head {
            return Ok(None);
        }
        let made: Vec<String> = git_step(crate::worktree::tracked_changes(dir))?
            .into_iter()
            .filter(|change| !before.contains(change))
            .map(|(_, path)| path)
            .collect();
        Ok((!made.is_empty()).then(|| changed_refusal(gate_id, Ok(made))))
    }
}

/// How many changed paths a [`WORKTREE_CHANGED`] refusal names before it counts the rest.
const NAMED_PATHS: usize = 10;

/// `paths` as a refusal names them: the first [`NAMED_PATHS`], comma-separated, and a count of
/// the rest.
fn named_paths(paths: &[String]) -> String {
    let named = paths[..paths.len().min(NAMED_PATHS)].join(", ");
    match paths.len().saturating_sub(NAMED_PATHS) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

/// Whether `dir` holds changes no commit records; an unreadable status counts as dirty.
fn tree_is_dirty(dir: &str) -> bool {
    crate::worktree::path_is_dirty(dir).unwrap_or(true)
}

/// Run the declared gate `gate_id` once on `dir`'s committed tree, through the gate run and the
/// input resolution the driver uses ([`run_gate_with_taxonomy`] over [`GateInputs::resolve`]),
/// with `run_base` as the run's `$RIGGER_RUN_BASE`. Records nothing and moves no ratchet. The tree
/// must be clean and committed, since only a commit addresses what ran. A gate that changed the
/// tree while it ran (left changes, or committed them) is a non-pass whatever it reported, with
/// no digest: its evidence starts with [`WORKTREE_CHANGED`], names the changed paths
/// ([`named_paths`]), and tells the caller to commit the changes it made and ignore the files the
/// gate writes before it runs the gate again.
///
/// Refuses, running nothing, an undeclared gate (naming the declared ones), a dirty tree and a tree
/// with no commit; a failed guard probe is returned as its error.
fn gate_once(
    cfg: &Config,
    runner: &dyn gate::Runner,
    taxonomy: &failure::Taxonomy,
    repo: &str,
    dir: &str,
    gate_id: &str,
    run_base: &str,
) -> Result<GateVerbRun, Error> {
    let Some(gc) = cfg.workflow.gates.get(gate_id) else {
        let declared: Vec<&str> = cfg.workflow.gates.keys().map(String::as_str).collect();
        return Err(Error(format!(
            "gate: no gate {gate_id:?} is declared in the workflow; the declared gates are: {}",
            declared.join(", ")
        )));
    };
    if tree_is_dirty(dir) {
        return Err(Error(format!(
            "gate: {dir} has uncommitted changes; commit them, then run `rigger gate {gate_id}`, \
             so the verdict addresses the commit the driver gates"
        )));
    }
    let commit = crate::worktree::head_sha_of(dir);
    if commit.is_empty() {
        return Err(Error(format!("gate: {dir} has no commit to gate")));
    }
    let inputs = GateInputs::resolve(cfg, repo, dir, None, run_base)?;
    let g = Gate {
        id: gate_id.to_string(),
        run: gc.run.clone(),
        kind: gate::parse::<gate::Kind>(&gc.kind),
        autonomy: gate::Autonomy::Manual,
        history: Vec::new(),
    };
    let (pass, flaky, _ratchet, evidence, note) =
        run_gate_with_taxonomy(runner, taxonomy, &g, dir, &inputs)
            .map_err(|fault| without_halt_markers(probe_fault_halt(fault)))?;
    // A result addresses the commit only if the gate left it as it found it: otherwise no one can
    // say which tree it describes, so it fails closed.
    if let Some(refusal) = worktree_changed(dir, &commit, gate_id) {
        return Ok(GateVerbRun {
            gate: gate_id.to_string(),
            command: gc.run.clone(),
            pass: false,
            flaky: false,
            evidence: format!("{refusal}\n{note}{evidence}"),
            commit,
            digest: String::new(),
        });
    }
    let digest = input_digest(&gc.run, &commit);
    Ok(GateVerbRun {
        gate: gate_id.to_string(),
        command: gc.run.clone(),
        pass,
        flaky,
        evidence: format!("{note}{evidence}"),
        commit,
        digest,
    })
}

/// `rigger gate <id>` with no driver serving the project: run the declared gate once on `dir`'s
/// committed tree ([`gate_once`]) under the current run's base on `store`, for information only.
/// Nothing is recorded: a verdict counts only when the driver ran the gate and signed it.
pub fn run_gate_for_information(
    cfg: &Config,
    store: &dyn EventStore,
    runner: &dyn gate::Runner,
    repo: &str,
    dir: &str,
    gate_id: &str,
) -> Result<GateVerbRun, Error> {
    let (events, _) = crate::run::read::read_current_run(store, STREAM)?;
    let taxonomy = cfg
        .workflow
        .failure_taxonomy()
        .map_err(|e| Error(e.to_string()))?;
    gate_once(
        cfg,
        runner,
        &taxonomy,
        repo,
        dir,
        gate_id,
        &run_base_of(&events),
    )
}

/// `unit`'s own gate-RUN verdicts in log order, each as its event, its replay key and its
/// decoded payload: every [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT) whose replay key
/// [`unit_of_gate_key`] resolves to `unit`. A skip, a post-merge re-gate and a deferred phase
/// gate key under other infixes, so none of them is mistaken for the unit's own gate run. The
/// one selection behind [`recorded_gate_outcome`] and [`gate_evidence_block`].
fn unit_gate_runs<'a>(
    events: &'a [Event],
    unit: &'a str,
) -> impl Iterator<Item = (&'a Event, &'a str, GateVerdictData)> + 'a {
    events.iter().filter_map(move |e| {
        if e.type_ != contextgraph::TYPE_GATE_VERDICT {
            return None;
        }
        let key = e.meta.get(META_REPLAY_KEY)?;
        if unit_of_gate_key(key) != Some(unit) {
            return None;
        }
        let data = serde_json::from_slice::<GateVerdictData>(&e.data).ok()?;
        Some((e, key.as_str(), data))
    })
}

/// THE GATES GRADE, THE REVIEWERS JUDGE THE RESIDUE: the block every review tier's prompt
/// carries naming what the deterministic gates already proved on the exact commit it judges -
/// `commit`, the [`digest_address`] of each gate's [`META_INPUT_DIGEST`], the same
/// [`worktree::head_sha_of`] `run_gates_at` addresses its gates by - so a reviewer reads what the
/// log shows green on that commit instead of re-running it. The block states the evidence only:
/// the rule against re-running a gate is the working-discipline body's `## When you review`
/// section, never a second copy here. One line per gate, in the
/// order the gates ran, carrying its verdict, its input digest and its recorded evidence lines;
/// a gate recorded more than once on this commit (an infra rerun, a cache hit) shows its latest
/// verdict. Empty - and so claiming nothing - when there is no commit (a worktree-less review)
/// or no gate of `unit` ran on it.
fn gate_evidence_block(events: &[Event], unit: &str, commit: &str) -> String {
    if commit.is_empty() {
        return String::new();
    }
    let mut rows: Vec<(String, bool, String, String)> = Vec::new();
    for (e, _, v) in unit_gate_runs(events, unit) {
        let Some(digest) = e.meta.get(META_INPUT_DIGEST) else {
            continue;
        };
        if digest_address(digest) != Some(commit) {
            continue;
        }
        let row = (v.gate, v.pass, digest.clone(), v.evidence);
        match rows.iter_mut().find(|r| r.0 == row.0) {
            Some(slot) => *slot = row,
            None => rows.push(row),
        }
    }
    if rows.is_empty() {
        return String::new();
    }
    let mut b = fill(GATE_EVIDENCE_HEADER, &[("commit", commit)]);
    for (gate, pass, digest, evidence) in rows {
        let verdict = if pass { "PASS" } else { "FAIL" };
        b.push_str(&fill(
            GATE_EVIDENCE_ROW,
            &[("gate", &gate), ("verdict", verdict), ("digest", &digest)],
        ));
        for line in evidence.lines() {
            b.push_str(&format!("    {line}\n"));
        }
    }
    b
}

/// The CURRENT gate outcome for `unit` as RECORDED in the event stream: `Some(true)` if the
/// unit's latest gate run PASSED, `Some(false)` if it FAILED, and `None` if the unit has no
/// recorded gate verdict yet (its gates have not run). This is the single authority for a
/// unit's gate outcome - the recorded [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT) keyed to
/// its gate RUN (`{unit}/gate:{gate}#{attempt}`, recovered via [`unit_of_gate_key`]) - so a
/// read-model (the dash run-tree spine, spec 30 c3) reads the REAL gate outcome instead of
/// INFERRING it from `ledger::Status`. Status conflates a genuine gate failure (`Red`) with a
/// review REJECT (`Failed` = reject-recurrence, whose gates PASSED) and a pre-gate lifecycle
/// position (`Grounding`, gates not yet run), so inferring the gate outcome from it fabricates
/// gate failures that never happened.
///
/// Only gate-RUN verdicts contribute: a legacy per-file artifact verdict (older logs hold one per
/// file and gate of each landing) carries no replay key, a blast-radius SKIP is keyed under
/// `gate-skip:`, a post-merge re-gate under
/// `postmerge-gate:`, and a deferred phase gate under `deferred/gate:` - none of which
/// [`unit_of_gate_key`] resolves to `unit` - so none is mistaken for the unit's own gate run.
///
/// The unit's outcome is the AND across its LATEST attempt's per-gate verdicts, NOT the last
/// verdict by log position. `run_gates` runs the implement battery [fmt, clippy, build, test,
/// style] in order with NO break on failure, emitting a verdict PER gate at the same
/// `(unit, attempt)` coordinate, so a real `test` failure is followed by `style` passing LAST.
/// A last-write-wins-by-unit fold would return that trailing `style=true` and MASK the failure
/// (rendering `passed` for a unit whose gates failed); aggregating as any-gate-failed (a single
/// `false` at the latest attempt => `Some(false)`) mirrors the `GateOutcome` AND `run_gates`
/// itself computes. Restricting to the LATEST attempt (distinct attempts are distinct gate runs,
/// keyed by `#{attempt}` via `gate_key_attempt`) keeps a unit that re-gated GREEN after an
/// earlier red reading `passed`: the prior attempt's red does not carry over. Within an attempt
/// the LATEST infra rerun ordinal (`~retry{n}`, F3) is the gate run in force the same way: the
/// red an infrastructure fault left at ordinal 0 does not outlive the green its rerun recorded.
/// Within one gate key the latest verdict by log position wins (the same last-write-wins the
/// replay cache reads).
pub fn recorded_gate_outcome(events: &[Event], unit: &str) -> Option<bool> {
    // Fold this unit's gate-run verdicts into a per-(attempt, rerun ordinal), per-gate-key map in
    // ONE pass over events. Keying the inner map by the full gate-run key keeps distinct gates
    // distinct while letting a re-emit of the SAME key overwrite (last-write-wins by log
    // position); the outer `BTreeMap` keeps the gate runs ordered so the latest is `next_back`.
    let mut by_attempt: std::collections::BTreeMap<
        (u32, u32),
        std::collections::BTreeMap<&str, bool>,
    > = std::collections::BTreeMap::new();
    for (_, key, v) in unit_gate_runs(events, unit) {
        let Some(attempt) = gate_key_attempt(key) else {
            continue;
        };
        by_attempt
            .entry((attempt, spawn::retry_of(key)))
            .or_default()
            .insert(key, v.pass);
    }
    // The latest gate run's outcome is the AND across its gates: any failing gate => `Some(false)`.
    let (_, latest) = by_attempt.iter().next_back()?;
    Some(latest.values().all(|&pass| pass))
}

/// The replay key for a DEFERRED gate's phase-boundary verdict. A deferred gate runs
/// once per run (not per unit/attempt), so the first step to reach the phase boundary
/// runs it and every later re-step replays it.
fn deferred_gate_verdict_key(gate: &str) -> String {
    format!("deferred/gate:{gate}")
}

/// The replay key for a deferred gate's DeferredGateFailed event. The failure is a
/// SEPARATE append from the GateVerdict, and the deferred replay guard keys off the
/// verdict while [`ledger::RunState::done`] folds the FAILURE - so a crash
/// between the two appends would leave the recorded verdict replayed but the failure
/// lost, reporting a finished run with a red deferred gate (finding
/// adv-deferred-failed-lost-on-crash). Keying the failure lets the step after the crash
/// re-surface it from the replayed verdict exactly once, healing the gap idempotently.
fn deferred_gate_failed_key(gate: &str) -> String {
    format!("deferred/failed:{gate}")
}

/// The `commit` value a standalone review-only stage records when it reaches its
/// DAG-terminal state (item 7). A review stage integrates NO code artifact, so
/// rather than fabricating an integration with an empty commit hash - which reads
/// as a dropped/missing value - it records this EXPLICIT marker, truthfully saying
/// "this stage reviewed; it produced no artifact to commit".
pub const REVIEW_ONLY_NO_ARTIFACT: &str = "(review-only: no integrated artifact)";

/// The deterministic-id role token for a plan-critique planner RE-SPAWN (Unit 1, spec
/// 10). Distinct from [`ROLE_IMPLEMENTER`] (which the plan stage's first-wave spawn
/// uses), so a re-plan spawn id (`plan/replan#<critique-attempt>`) never collides with
/// the planner's original `plan/implementer#0` and a replay driver parks/replays each
/// re-plan independently.
const ROLE_REPLAN: &str = "replan";

/// The result of running a stage's gates: whether they all passed, and the compact
/// evidence of any that failed (carried into the next attempt's prompt, item 3 /
/// spec 02).
struct GateOutcome {
    pass: bool,
    evidence: Vec<String>,
    /// The gates failed and EVERY failing gate's persistent class is `infra` (F3): the red is
    /// an outage, not the author's code, so the stage reruns uncharged
    /// ([`CAUSE_INFRA_GATE`]). One product or flaky red among them makes the outcome a plain
    /// gate failure. False on a pass.
    infra: bool,
}

impl GateOutcome {
    /// The outcome of a pass that has not yet run a gate: green until a gate fails.
    fn green() -> Self {
        GateOutcome {
            pass: true,
            evidence: Vec::new(),
            infra: false,
        }
    }

    /// Fold one failing gate in: the outcome is red, its `"{gate}: {evidence}"` line joins the
    /// evidence, and it stays infra only while every red so far is of the `infra` class.
    fn fail(&mut self, gid: &str, evidence: &str, class: failure::FailureClass) {
        self.infra = (self.pass || self.infra) && class == failure::FailureClass::Infra;
        self.pass = false;
        self.evidence.push(format!("{gid}: {evidence}"));
    }

    /// The cause wire a red outcome stamps (spec 69, criterion 3): [`CAUSE_INFRA_GATE`] for an
    /// all-infra red, else the first failing gate's `gate:<name>`.
    fn cause(&self) -> String {
        if self.infra {
            CAUSE_INFRA_GATE.to_string()
        } else {
            gate_failure_cause(&self.evidence)
        }
    }
}

/// Which gates a [`run_gates`](RunCtx::run_gates) pass runs (spec 12, unit 3).
///
/// - [`GateSelection::Narrowed`] is the implement/remediate INNER LOOP: a gate whose
///   `inputs:` globs do NOT intersect the unit's grounded blast radius is SKIPPED and
///   logged (never silent), so a remediation iteration re-verifies only what its change
///   could have touched. A gate with no `inputs:` is unscoped and always runs.
/// - [`GateSelection::Exhaustive`] is the INTEGRATE step: the FULL gate library runs, so
///   "done" is asserted against the exhaustive suite (R6). Nothing is skipped. Cheap via
///   unit-1's content cache - the gates the inner loop already ran replay from the log,
///   so only the gates it SKIPPED actually run here.
/// - [`GateSelection::PostMerge`] is the POST-MERGE re-gate (spec 12, unit 5): the FULL
///   library runs against the MERGED run-branch tree, keyed apart (`{unit}/postmerge-gate:`)
///   from the pre-merge `{unit}/gate:` verdict so it never REPLAYS the isolation green but
///   still consults unit-1's CONTENT cache - a merge that changed nothing a gate reads is a
///   near-free cache-hit, while an unpredicted merge break misses and RUNS on the merged
///   tree. Skips only a gate the project declares `post_merge: false` (a gate judging the
///   unit's own diff, which the landed tree no longer differs from) and logs that skip; every
///   other gate runs, as in `Exhaustive`.
enum GateSelection<'a> {
    Narrowed(&'a [String]),
    Exhaustive,
    PostMerge,
}

/// The result of integrating a unit ([`RunCtx::integrate_and_emit`]): the merge commit
/// that landed (empty for a read-only / no-change unit).
#[derive(Default)]
struct Integration {
    commit: String,
    /// The post-merge re-gate went RED (spec 12, unit 5): the merge was ROLLED BACK (nothing
    /// landed, no `UnitIntegrated`) and this carries the merge-break gate evidence, so the
    /// caller falls to remediation exactly like a pre-merge gate failure. `None` on a clean
    /// integration (or a read-only / no-change unit).
    blocked: Option<Vec<String>>,
}

/// What a producer (`plan`) stage's worktree held when it reached its DAG-terminal
/// integration point ([`RunCtx::integrate_plan_commits`], spec 88 criterion 4 - PLAN
/// AMENDMENTS LAND). A `produces` stage writes no code, but its agent MAY commit a spec
/// amendment directly with its own git access - an approved fix to the very spec it is
/// decomposing - and unlike an ordinary unit, nothing else ever merges that worktree
/// into the run branch, so without resolving it here a committed amendment reaches no
/// branch (Goal item 4: the b6a471c amendment).
#[derive(Debug)]
enum PlanCommitOutcome {
    /// No commit exists on the worktree beyond the run branch's current HEAD: the
    /// historical review-only path, byte-for-byte unchanged. Per operator ruling
    /// `op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent` item
    /// (2), this is reachable ONLY when the intent itself (`commits_since_base`) is
    /// empty - never as a fallback for a non-empty intent this call could not
    /// confirm (that case is [`Self::Landed`] with whatever subset patch-id
    /// recovery could confirm, which - absent an internal bug - is always all of
    /// it).
    None,
    /// Every commit touched ONLY the stage's output ([`SpawnHost::producer_output`]) and landed
    /// on the run branch cleanly: the shas AS THEY LANDED (see
    /// [`worktree::CherryPickOutcome::Picked`]), oldest-first.
    Landed(Vec<String>),
    /// A commit touched a path outside the stage's output - the offending paths (sorted,
    /// deduplicated) named in the failure fed back to the planner.
    OutOfScope(Vec<String>),
    /// The session ended with work in the stage's output no commit records, which no landing
    /// carries: [`worktree::own_commits_refusals`]'s lines, the same its `Stop` hook holds the
    /// session on, and [`worktree::tree_status`], both fed back to the planner, whose retry finds
    /// the work still in the same tree. Work outside the output alone never lands and is no
    /// refusal.
    Uncommitted {
        refusals: Vec<String>,
        status: String,
    },
    /// The cherry-pick conflicted with a concurrent operator commit in the stage's output and
    /// was aborted; the run branch is untouched. Carries the conflict detail.
    Conflict(String),
}

/// Bound on implementer respawns [`RunCtx::integrate_and_emit`]'s conflict-resolution loop
/// makes to resolve ONE integration merge conflict (spec 88, criterion 1) before treating
/// it as a genuine remediation failure rather than a free re-park: mirrors
/// [`REVIEWER_RESPAWN_BOUND`]'s identical role for a degenerate reviewer result - bounded so
/// a conflict a real agent truly cannot resolve still converges through ordinary
/// remediation instead of spinning.
const CONFLICT_RESOLVE_BOUND: u32 = 3;

/// The implementer retry id a unit's stage run under infra retry `ordinal` spawns as (F3): 0 on
/// the stage's first run, and on every rerun a multiple of `CONFLICT_RESOLVE_BOUND + 1` - past
/// the `~retry1..=CONFLICT_RESOLVE_BOUND` ids the same attempt's integration spawns its
/// conflict-resolution rounds under ([`RunCtx::spawn_conflict_resolution_implementer`]) - so a
/// rerun's recorded result is never replayed as a conflict resolution's.
fn implementer_retry(ordinal: u32) -> u32 {
    ordinal * (CONFLICT_RESOLVE_BOUND + 1)
}

/// The remediation prompt for a merge-conflict re-park (spec 88, criterion 1): lists ONLY
/// the conflicting SOURCE paths a real edit must resolve - never a full re-implementation
/// prompt, and never a registered regenerable path also in conflict (the conductor
/// regenerates those itself, in a follow-up commit, after this one lands). The unit's name sits
/// quoted in the text, escaped as [`debug_escaped`] escapes it.
fn conflict_resolution_prompt(unit: &str, conflicting: &[String]) -> String {
    let paths = conflicting
        .iter()
        .map(|p| format!("- {p}"))
        .collect::<Vec<_>>()
        .join("\n");
    fill(
        CONFLICT_RESOLUTION,
        &[("unit", &debug_escaped(unit)), ("paths", &paths)],
    )
}

/// The ratchet effect of a single gate run, resolved by the failure taxonomy's three-way
/// outcome (spec 10, unit 2). `record_gate` maps each to a promote / demote / hold.
enum GateRatchet {
    /// A gate that passed on its first run: feeds the promotion ratchet normally.
    CleanPass,
    /// A gate that FAILED then PASSED on a rerun (a flaky/infra mixed result): a
    /// pass-with-warning that never demotes and never promotes.
    FlakyPass,
    /// A believed-real failure (a `product` gate, or a `flaky` gate that stayed red
    /// across every rerun): demotes the ratchet exactly as a gate failure did before.
    FailDemote,
    /// A persistent `infra` failure: it must NOT demote the ratchet (an outage must not cost
    /// the gate its earned autonomy), and in a unit's implement lifecycle it charges no
    /// remediation attempt (the stage reruns uncharged, F3).
    FailNoDemote,
}

impl GateRatchet {
    /// The demote-vs-hold authority for a believed-real (persistent) gate failure: the
    /// SINGLE place every gate site folds its demote-vs-hold decision through, so one
    /// fault earns one demotion policy regardless of gate SITE. A class that demotes on
    /// persistent failure (`product`, `flaky`) demotes the ratchet exactly as a gate
    /// failure did before this taxonomy; an `infra` fault HOLDS it (`FailNoDemote`) - an
    /// outage must never cost a gate its earned autonomy. The inline early-return
    /// (a no-rerun or zero-limit class), the inline rerun-exhaustion fall-through, and
    /// the single-run deferred gate all resolve their persistent failure through THIS
    /// function, so the three sites are structurally unable to drift.
    fn for_persistent_failure(class: failure::FailureClass) -> GateRatchet {
        if class.demotes_on_persistent_failure() {
            GateRatchet::FailDemote
        } else {
            GateRatchet::FailNoDemote
        }
    }
}

/// The outcome of a unit's three-tier review: whether the adjudicator approved, and
/// its verdict reasoning (the adjudicator's raw output). On approval the reason is
/// folded into the unit's `reviewed` evidence (item 4); on a reject it is threaded
/// into the next attempt's prompt (item 5).
struct ReviewOutcome {
    approved: bool,
    reason: String,
    /// The ALREADY-INTEGRATED unit this review named as the defect source (spec 12, unit
    /// 4): a later unit's review can prove a prior integrated unit wrong (the adjudicator's
    /// `compensate` field), which the run loop rolls back and re-enters. Parsed
    /// INDEPENDENTLY of `approved` - a review may approve the current unit yet still name an
    /// integrated unit as the real defect source. `None` when the verdict names no target.
    compensate: Option<String>,
    /// The adjudicator's RESOLVED model id (spec 05 line 52), captured ONLY when `review_unit`
    /// DEFERS the `reviewed` status emit (speculation, `defer_reviewed`): the winning candidate
    /// re-emits the deferred `reviewed` keyed by its lane, so it must carry the same resolved id
    /// the inline single-lane emit would have. Empty when the emit was not deferred, or no
    /// adjudicator rendered the verdict (an empty/adjudicator-less panel approves trivially and
    /// emits no `reviewed`, exactly like the single-lane path).
    adj_resolved: String,
    /// THE sha `review_unit`'s own round judged (spec 103, criterion 6) - captured ONLY
    /// when the `reviewed` status emit is DEFERRED (speculation, `defer_reviewed`), same
    /// scope as `adj_resolved` above. The winning candidate's deferred `reviewed#{lane}`
    /// stamp (`emit_speculation_winner_status`) reads this instead of a live
    /// `worktree::head_sha_of(dir)` taken after the exhaustive gate run (and, on the merge
    /// path, after `integrate_and_emit`'s own `catch_up_owed_regeneration`) - either of
    /// which can have moved `dir`'s tip past the sha the round actually reviewed, the same
    /// live-re-read bug class criterion 6 already closed for the single-lane stamp. Empty
    /// when the emit was not deferred, or no adjudicator rendered the verdict.
    round_start_sha: String,
    /// A reject's REQUIRED list: the items the next attempt must fix and the next review
    /// round holds it to. Empty on an approve.
    required: Vec<RequiredItem>,
    /// What a reject chooses the unit's agents to run at from the next attempt on. Empty on an
    /// approve, a converged reject's included.
    run_at: RunAtMap,
}

impl ReviewOutcome {
    /// The one constructor: a bare `approved` verdict carrying `reason`, with no rollback, no
    /// adjudicator resolution, no round-start sha, no REQUIRED list and no choice.
    fn verdict(approved: bool, reason: String) -> Self {
        ReviewOutcome {
            approved,
            reason,
            compensate: None,
            adj_resolved: String::new(),
            round_start_sha: String::new(),
            required: Vec::new(),
            run_at: RunAtMap::default(),
        }
    }
    fn approved(reason: String) -> Self {
        Self::verdict(true, reason)
    }
    fn rejected(reason: String) -> Self {
        Self::verdict(false, reason)
    }
}

/// A queued post-integration ROLLBACK (spec 12, unit 4): a later unit's review named
/// `target` - an ALREADY-INTEGRATED unit - as the defect source, so the run loop must
/// revert its integrating commit(s) on the run branch, record the compensation, and
/// re-enter it into remediation with `reason` (the contradiction) as feedback. Queued
/// during a wave at a (possibly concurrent) review site and DRAINED by the single-threaded
/// run loop after the wave, so the git revert and the scheduler-set mutation never race a
/// concurrent integration - the same discipline the integrate lock gives the forward door.
struct Compensation {
    target: String,
    reason: String,
}

/// One parked-and-recorded first-green-wins speculation candidate (spec 13, unit 3) awaiting
/// evaluation: its `attempt` (the group's [`speculation_lane_base`] plus its lane, which its
/// spawns, gates, statuses and review key under, while its worktree and branch stay keyed by
/// the lane), the isolated `wt` it committed into, that worktree's `dir`, and the
/// `resolved_model` the worker reported (empty on a live driver that does not learn it). Held
/// only inside [`RunCtx::run_speculation`] between the parallel-spawn phase and the
/// winner-selection phase.
struct SpecCandidate {
    attempt: u32,
    wt: Worktree,
    dir: String,
    resolved_model: String,
}

/// What a speculation group's losing lanes failed with, gathered in lane order: each red gate's
/// evidence, each review's rejection and each refusal git made of a lane's work, with where that
/// lane's tree is kept, and the first loss's cause. A group with no winner records it as the
/// unit's failure; a lane that wins drops the keeps. A loss to infrastructure
/// ([`is_infra_cause`]) is left out, as the single lane charges an outage no `UnitFailed`.
///
/// A group writes its lanes' failures only once its outcome is known, so one loss is one
/// failure: a lane whose merge broke post-merge is held in `breaks`, written as its own
/// `UnitFailed` when a later lane wins, and carried in the group's one record when none does.
/// For the same reason a lane Phase A lost to git refusing its work keeps its tree and branch in
/// `left` until that outcome: a win or the escalation tail removes them, and a park or a hold
/// leaves them for the re-entry, which meets the same refusal in the same tree. `keep_fault` is
/// the first keep of a refused lane git could not make ([`RunCtx::lane_refused`]): the group
/// races on, and holds the run on it only when no lane wins.
#[derive(Default)]
struct LostLanes {
    cause: Option<String>,
    failure: PriorFailure,
    breaks: Vec<LaneBreak>,
    left: Vec<Worktree>,
    keep_fault: Option<Error>,
}

/// A speculation lane whose merge broke post-merge: its attempt, the re-gate's evidence and the
/// lane worktree's sha, read after that worktree was re-asserted.
struct LaneBreak {
    attempt: u32,
    evidence: Vec<String>,
    sha: String,
}

impl LostLanes {
    /// A lane at `attempt` whose merge broke post-merge with `evidence`, its worktree at `sha`.
    fn post_merge(&mut self, attempt: u32, evidence: Vec<String>, sha: String) {
        self.gates(CAUSE_INTEGRATE_CONFLICT.to_string(), evidence.clone());
        self.breaks.push(LaneBreak {
            attempt,
            evidence,
            sha,
        });
    }

    /// The worktree sha of the first lane whose merge broke post-merge, if one did.
    fn break_sha(&self) -> Option<String> {
        self.breaks.first().map(|b| b.sha.clone())
    }

    /// A lane lost on red gates (narrowed, exhaustive or post-merge) with `evidence`.
    fn gates(&mut self, cause: String, evidence: Vec<String>) {
        if is_infra_cause(&cause) {
            return;
        }
        self.cause.get_or_insert(cause);
        self.failure.gate_evidence.extend(evidence);
    }

    /// A lane lost on its review's rejection `reason`.
    fn review(&mut self, cause: String, reason: &str) {
        if is_infra_cause(&cause) {
            return;
        }
        self.cause.get_or_insert(cause);
        push_paragraph(&mut self.failure.review_reason, reason);
    }

    /// A lane lost on git refusing a content step on its own work (`e`, a [`refused_unit_work`]
    /// error), cause [`CAUSE_GIT_REFUSED`], its tree kept as `kept`: git's refusal joins the
    /// failure's refusal, so a re-entered lane's prompt carries it on its own line, and the keep
    /// joins the failure's keeps.
    fn refused(&mut self, e: &Error, kept: Vec<ledger::Kept>) {
        self.cause
            .get_or_insert_with(|| CAUSE_GIT_REFUSED.to_string());
        push_paragraph(&mut self.failure.refusal, &refusal_text(e));
        self.failure.kept.extend(kept);
    }

    /// Where the trees of the lanes git refused are kept, in lane order.
    fn kept(&self) -> &[ledger::Kept] {
        &self.failure.kept
    }

    /// Why a group of `width` lanes with no winner escalated, one line: the gathered failure's
    /// [`PriorFailure::escalation_reason`] when a lane lost on its work, else that every lane
    /// crashed or lost to infrastructure, which judged no lane's work.
    fn escalation_reason(&self, width: u32) -> String {
        if self.cause.is_some() {
            self.failure.escalation_reason()
        } else {
            format!(
                "all {width} speculation candidates crashed or lost to infrastructure, which says \
                 nothing of their work"
            )
        }
    }

    /// The first loss's cause and the gathered failure, or none when no lane lost on its gates,
    /// review or a refusal other than to infrastructure.
    fn failure(self) -> Option<(String, PriorFailure)> {
        self.cause.map(|cause| (cause, self.failure))
    }
}

/// `text` appended to `into` as its own paragraph, a blank line after what `into` held.
fn push_paragraph(into: &mut String, text: &str) {
    if !into.is_empty() {
        into.push_str("\n\n");
    }
    into.push_str(text);
}

/// What a speculation lane's error means for its group: the ONE decision point Phase A's lanes
/// and Phase B's integrate door take ([`RunCtx::lane_error`]). A refused or failed lane is a
/// lost candidate, so the group ends only when no candidate survives; a fault no lane made ends
/// the drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaneError {
    /// A driver's park ([`is_parked`]): the lane is collected and the group unwinds once every
    /// lane has been asked.
    Parked,
    /// A fault of the run's infrastructure ([`INFRA_MARKER`]), a store read failing before a
    /// launch of the lane's, its sdet author's crash among them ([`is_store_fault`]), or git not
    /// answering a step ([`GIT_STEP_MARKER`]): the
    /// drive ends on it, after the lane's cleanup, and the run is held for the orchestrator with
    /// no attempt charged.
    Fault,
    /// Git refused a content step on the lane's own work ([`refused_unit_work`]): a lost
    /// candidate whose refusal the group's failure carries ([`LostLanes::refused`]).
    Refused,
    /// Anything else (a crashed or silent author, a refused record): a lost candidate, with no
    /// feedback for its author.
    Failed,
}

impl LaneError {
    /// The class of a lane's error `e`.
    fn of(e: &Error) -> Self {
        if is_parked(e) {
            Self::Parked
        } else if is_store_fault(e)
            || [INFRA_MARKER, GIT_STEP_MARKER]
                .iter()
                .any(|m| carries_marker(e, m))
        {
            Self::Fault
        } else if refused_unit_work(e) {
            Self::Refused
        } else {
            Self::Failed
        }
    }
}

/// The index in the run slice `events` of `unit`'s RE-ENTRY BOUNDARY, the later in log order of
/// its latest `UnitResumed` (an operator's grant after its escalation) and its latest
/// compensating `UnitFailed` ([`META_COMPENSATED`]), or `None` when the slice holds neither.
/// These are the only two re-entries of a speculation group after its winner, and each adds one,
/// so the boundary tells one group of the unit from the next: [`speculation_lane_base`] numbers
/// a re-entered group's lanes past it, and [`speculation_key`] keys the group's records by it.
fn re_entry_boundary(events: &[Event], unit: &str) -> Option<usize> {
    let names = |e: &Event, field: &str| {
        serde_json::from_slice::<Value>(&e.data)
            .is_ok_and(|v| v.get(field).and_then(Value::as_str) == Some(unit))
    };
    events.iter().rposition(|e| {
        (e.type_ == ledger::TYPE_UNIT_RESUMED && names(e, "unit"))
            || (e.type_ == ledger::TYPE_UNIT_FAILED
                && e.meta.contains_key(META_COMPENSATED)
                && names(e, "id"))
    })
}

/// The record a speculation group writes when none of its lanes wins, keyed at its lane base.
const SPECULATION_LOST: &str = "speculation-lost";
/// The record a winning speculation group writes for each earlier lane whose merge broke
/// post-merge, keyed at that lane's attempt.
const SPECULATION_BREAK: &str = "speculation-break";

/// The replay key of `unit`'s speculation `record` ([`SPECULATION_LOST`] or
/// [`SPECULATION_BREAK`]) at `n`, for the group entered at `entry`: the log position of the
/// unit's [`re_entry_boundary`] when the group opened, `none` when there was none. The attempt
/// alone repeats across groups under a driver that records no spawn request, whose lanes number
/// from 0 again past a boundary; the entry does not, so a crash-resume of one group, which adds
/// no boundary, records once, and a later group records its own.
fn speculation_key(unit: &str, record: &str, entry: Option<Position>, n: u32) -> String {
    let entry = entry.map_or_else(|| "none".to_string(), |at| at.to_string());
    format!("{unit}/{record}#{entry}#{n}")
}

/// The attempt a speculation group of `unit` numbers its lane 0 at, read from the run slice
/// `events` at the group's start. With no [`re_entry_boundary`] the base is 0; past one it is
/// one past the highest attempt over the spawn ids of the unit the run requested before it, so
/// a re-entered lane never asks for an id a host would answer from the log, and a crash-resume
/// of a parked group, which adds no boundary, keeps its ids. A crashed lane's request counts.
fn speculation_lane_base(events: &[Event], unit: &str) -> u32 {
    let Some(boundary) = re_entry_boundary(events, unit) else {
        return 0;
    };
    spawn::recorded_lenient(&events[..boundary])
        .keys()
        .filter(|id| spawn::unit_of(id) == Some(unit))
        .map(|id| spawn::attempt_of(id) + 1)
        .max()
        .unwrap_or(0)
}

/// Whether `unit`'s latest `UnitEscalated` in the run slice `events` escalated a speculation
/// group ([`META_SPEC_GROUP`]): a group with no winner deletes every lane branch, the canonical
/// unit branch among them, and re-enters on fresh lane worktrees, so a resume of it needs no
/// branch to re-park on.
pub fn escalated_as_speculation_group(events: &[Event], unit: &str) -> bool {
    events
        .iter()
        .rev()
        .find(|e| {
            e.type_ == ledger::TYPE_UNIT_ESCALATED
                && serde_json::from_slice::<Value>(&e.data)
                    .is_ok_and(|v| v.get("id").and_then(Value::as_str) == Some(unit))
        })
        .is_some_and(|e| e.meta.contains_key(META_SPEC_GROUP))
}

/// The compensations STILL PENDING at run start (spec 12, unit 4): a durable
/// compensation-QUEUED mark ([`META_COMPENSATE_TARGET`], stamped the moment a review named
/// the target) that has NOT yet been DRAINED (no matching `UnitFailed` + [`META_COMPENSATED`]
/// for that target). A crash between the naming review and the drain leaves the mark
/// un-completed, so a resume re-derives it here, re-seeds the queue, and the next drain
/// re-drives the rollback - the reverse gear's intent survives the process that queued it.
///
/// Paired per target by COUNT in log order: the first N queued marks for a target are
/// consumed by its N drained records, and only the surplus (queued but never drained) is
/// re-emitted as pending. So a fully-drained compensation is never re-queued (idempotent
/// over the log), while a re-integrated-then-re-condemned unit's SECOND queue (one mark, no
/// second drain yet) correctly stays pending. The in-process path emits both a mark AND its
/// drain, so within one run every mark is balanced and this returns nothing for it.
fn pending_compensations_from_log(prior_events: &[Event]) -> Vec<Compensation> {
    // Queue marks in log order, then how many drains each target already has.
    let mut marks: Vec<(String, String)> = Vec::new();
    let mut drained: HashMap<String, usize> = HashMap::new();
    for e in prior_events {
        if let Some(target) = e.meta.get(META_COMPENSATE_TARGET) {
            let reason = e.meta.get(META_CONTRADICTION).cloned().unwrap_or_default();
            marks.push((target.clone(), reason));
        } else if e.type_ == ledger::TYPE_UNIT_FAILED && e.meta.contains_key(META_COMPENSATED) {
            if let Ok(v) = serde_json::from_slice::<Value>(&e.data) {
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    *drained.entry(id.to_string()).or_default() += 1;
                }
            }
        }
    }
    // Consume the first `drained[target]` marks per target; the rest are still pending.
    let mut consumed: HashMap<String, usize> = HashMap::new();
    let mut pending = Vec::new();
    for (target, reason) in marks {
        let done = drained.get(&target).copied().unwrap_or(0);
        let seen = consumed.entry(target.clone()).or_default();
        if *seen < done {
            *seen += 1;
        } else {
            pending.push(Compensation { target, reason });
        }
    }
    pending
}

/// The status token stamped on a `TYPE_UNIT_STATUS` event that durably records which
/// regenerable paths (spec 88, criterion 1) an integrate-conflict resolution round has
/// PLACEHOLDER-staged (`Worktree::accept_incoming`) before parking the implementer for
/// the SOURCE side of a mixed conflict - never a real lifecycle status, so
/// `ledger::Status::parse` returns `None` for it and folding it is a no-op on
/// `Unit.status` (mirrors `STATUS_COMPENSATION_QUEUED`, spec 12 unit 4's identical
/// "ride the existing UnitStatus vocabulary, no new event type" seam - the ONE new
/// event type this spec's budget allows is criterion 3's `UnitResumed`, not this).
///
/// Round 2 fix for adv-u88c1r1-crash-resume-permanently-skips-regeneration: the
/// moment `accept_incoming` stages a regenerable path, the tree looks entirely clean
/// to git (nothing unmerged) as soon as the implementer's OWN commit finalizes the
/// merge - so a crash between that commit and the follow-up REAL regeneration commit
/// is, on resume, indistinguishable from "nothing was ever conflicted" by reading
/// worktree state alone. Which paths still owe a real regeneration must therefore be
/// readable from the LOG.
const STATUS_INTEGRATE_CONFLICT_REGEN: &str = "integrate-conflict-regenerate-pending";

/// Round 4 TABLE row 1's after-record status: the outcome of a
/// [`RunCtx::record_merge_attempt`]-bracketed [`Worktree::merge_into_worktree`] call - clean
/// (ready to land) or conflicted (with the conflicting path list). Fold-neutral like its
/// siblings below - none of these is a real lifecycle status, so `ledger::Status::parse`
/// returns `None` for every one and folding is a no-op on `Unit.status`; all ride the
/// existing `TYPE_UNIT_STATUS` vocabulary, no new event type.
const STATUS_INTEGRATE_MERGE_ATTEMPT: &str = "integrate-merge-attempt";
/// A landing found the run branch moved after the worktree merge (spec 88's integrate
/// rows, one more): the pass is recorded and repeated against the new tip.
const STATUS_INTEGRATE_TIP_MOVED: &str = "integrate-tip-moved";
/// How many landing passes may find the tip moved before the stage fails loud - the run
/// branch moving under every pass is a sibling storm or an operator loop, not progress.
const TIP_MOVED_PASS_BOUND: u32 = 8;
/// See [`STATUS_INTEGRATE_MERGE_ATTEMPT`] - this is its paired after-record's status.
const STATUS_INTEGRATE_MERGE_OUTCOME: &str = "integrate-merge-outcome";
/// Round 4 TABLE row 2's after-record status: `paths` finished placeholder-staging via
/// `Worktree::accept_incoming`, bracketing [`STATUS_INTEGRATE_CONFLICT_REGEN`]'s before-record.
const STATUS_INTEGRATE_PLACEHOLDER_STAGED: &str = "integrate-conflict-placeholder-staged";
/// Round 4 TABLE row 3's after-record status: the real regeneration commit's sha, bracketing
/// [`STATUS_INTEGRATE_CONFLICT_REGEN`]'s before-record.
const STATUS_INTEGRATE_REGENERATE_COMMIT: &str = "integrate-conflict-regenerate-commit";
/// Round 4 TABLE row 4's before-record status: the landing intent (unit tip, run tip) about
/// to be merged via `Worktree::land`.
const STATUS_INTEGRATE_LANDING_INTENT: &str = "integrate-landing-intent";
/// See [`STATUS_INTEGRATE_LANDING_INTENT`] - this is its paired after-record's status (the
/// landed sha).
const STATUS_INTEGRATE_LANDED: &str = "integrate-landed";

/// Re-derive, per unit+attempt, the FULL set of regenerable paths an integrate-conflict
/// resolution has placeholder-staged so far in the CURRENT (not-yet-integrated) merge
/// episode: the union of every [`STATUS_INTEGRATE_CONFLICT_REGEN`] marker recorded for
/// that unit+attempt, in the order first seen. A unit that never conflicted, or whose
/// conflict was confined to regenerable paths alone (resolved inline with no spawn, so
/// no crash window ever separates staging from real regeneration), contributes nothing.
/// Keyed by `(unit, attempt)` - never by unit alone - so an entirely separate LATER
/// remediation attempt for the same unit id never inherits a stale, already-abandoned
/// episode's pending paths (a fresh attempt starts this fold empty).
fn conflict_regenerate_pending_from_log(prior_events: &[Event]) -> HashMap<String, Vec<String>> {
    let mut pending: HashMap<String, Vec<String>> = HashMap::new();
    for e in prior_events {
        if e.type_ != ledger::TYPE_UNIT_STATUS {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&e.data) else {
            continue;
        };
        if v.get("status").and_then(Value::as_str) != Some(STATUS_INTEGRATE_CONFLICT_REGEN) {
            continue;
        }
        let Some(id) = v.get("id").and_then(Value::as_str) else {
            continue;
        };
        let attempt = v.get("attempt").and_then(Value::as_u64).unwrap_or(0);
        let Some(paths) = v
            .get("evidence")
            .and_then(|ev| ev.get("regenerate"))
            .and_then(Value::as_str)
        else {
            continue;
        };
        let entry = pending
            .entry(conflict_regenerate_key(id, attempt as u32))
            .or_default();
        for p in paths.split(',').filter(|s| !s.is_empty()) {
            if !entry.iter().any(|q| q == p) {
                entry.push(p.to_string());
            }
        }
    }
    pending
}

/// The [`RunCtx::conflict_regenerate_pending`] map key for `unit`'s conflict-resolution
/// episode at `attempt` - shared by the log fold above and every live reader/writer so
/// the two can never drift onto different key shapes.
fn conflict_regenerate_key(unit: &str, attempt: u32) -> String {
    format!("{unit}#{attempt}")
}

/// The live value `key` maps to in one of [`RunCtx`]'s lock-guarded, string-keyed caches or
/// ledgers (a gate-verdict replay key, a content digest, or a
/// [`conflict_regenerate_key`]), cloned out so the lock is never held past the lookup.
fn cached<V: Clone>(map: &Mutex<HashMap<String, V>>, key: &str) -> Option<V> {
    map.lock().unwrap().get(key).cloned()
}

/// A recorded gate verdict as the exact-key replay reads it (signed verdicts): its outcome, the
/// row it came from, and whether the live driver can vouch for it.
#[derive(Clone, Debug)]
struct RecordedVerdict {
    pass: bool,
    evidence: String,
    /// The row's event id, which a settle record cites.
    id: String,
    /// The row's log position.
    position: u64,
    /// Whether the row's MAC verifies under the live key ([`verdict_verifies`]).
    verified: bool,
    /// The commit the row says its gate ran on; empty when it ran on no tree.
    commit: String,
}

impl RecordedVerdict {
    /// The recorded verdict row `e`, decoded as `v`, checked against `key`.
    fn of(key: &VerdictKey, e: &Event, v: GateVerdictData) -> Self {
        RecordedVerdict {
            pass: v.pass,
            evidence: v.evidence,
            id: e.id.clone(),
            position: e.position,
            verified: verdict_verifies(key, e),
            commit: e.meta.get(META_GATE_COMMIT).cloned().unwrap_or_default(),
        }
    }
}

/// How the exact-key replay answers a gate a verdict is already recorded for (signed verdicts).
enum Recorded {
    /// Act on the recorded verdict as recorded: a red, a pass a settle record cites, or a pass the
    /// live key verifies on the commit the gate would run on now.
    Act(RecordedVerdict),
    /// The recorded pass proves nothing to this driver: run the gate again under `key`, the next
    /// re-verify key, with evidence opening with `why`.
    Rerun { key: String, why: String },
}

/// The guard [`RunCtx::live_unit`] returns: while it lives, its worktree is one a `rigger gate
/// <id>` request may gate; dropping it withdraws the worktree.
struct LiveUnit<'c> {
    live: &'c Mutex<HashMap<std::path::PathBuf, String>>,
    path: std::path::PathBuf,
}

impl Drop for LiveUnit<'_> {
    fn drop(&mut self) {
        self.live.lock().unwrap().remove(&self.path);
    }
}

/// `dir` resolved through its symlinks, so a request names a worktree the way the driver does; a
/// path that does not resolve is kept as given.
fn canonical_dir(dir: &str) -> std::path::PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| std::path::PathBuf::from(dir))
}

/// Clear the LIVE (in-process) entry for `unit`'s `attempt` from a per-`(unit, attempt)`
/// crash-resume ledger once its episode has closed (the durable log record is never
/// retracted; only this process's live view forgets it).
fn clear_attempt<V>(ledger: &Mutex<HashMap<String, V>>, unit: &str, attempt: u32) {
    ledger
        .lock()
        .unwrap()
        .remove(&conflict_regenerate_key(unit, attempt));
}

/// The common parse-and-match prefix every spec 88 criterion 1 round 4 TABLE row fold
/// shares: a `TYPE_UNIT_STATUS` marker whose own `status` field, `(unit, attempt)` key
/// ([`conflict_regenerate_key`]), and `pass` (recovered from the event's own `replay_key`
/// meta - never a second evidence field, so a fold and the live writer that wrote it can
/// never drift onto two different sources for the same number) this hands back alongside
/// the event's full parsed JSON body, for the caller to pull its own row-specific fields
/// (typically `evidence`) from. Factored out so [`landings_from_log`] reads every row through ONE JSON walk.
fn integrate_row(e: &Event) -> Option<(String, String, u32, Value)> {
    if e.type_ != ledger::TYPE_UNIT_STATUS {
        return None;
    }
    let v: Value = serde_json::from_slice(&e.data).ok()?;
    let status = v.get("status").and_then(Value::as_str)?.to_string();
    let id = v.get("id").and_then(Value::as_str)?;
    let attempt = v.get("attempt").and_then(Value::as_u64).unwrap_or(0) as u32;
    let key = conflict_regenerate_key(id, attempt);
    let pass = e
        .meta
        .get("replay_key")
        .and_then(|k| k.rsplit_once('~'))
        .and_then(|(_, p)| p.parse::<u32>().ok())
        .unwrap_or(0);
    Some((key, status, pass, v))
}

/// Re-derive [`RunCtx::pending_landing`] and [`RunCtx::landed`] from the integrate rows of
/// `prior_events`, in ONE fold over them.
///
/// PENDING: per `(unit, attempt)` ([`conflict_regenerate_key`]'s shape), the `(pass, unit_tip,
/// run_tip)` of the LATEST [`STATUS_INTEGRATE_LANDING_INTENT`] (row 4's before-record) not yet
/// matched by a [`STATUS_INTEGRATE_LANDED`] (its after-record) - round 4's own fix for the SAME
/// class of gap [`conflict_regenerate_pending_from_log`] closes for row 3: `Worktree::land` can
/// fast-forward the run branch to exactly the unit's own tip, so a crash between that real
/// mutation and its durable after-record leaves BOTH `integrate_and_emit`'s own
/// `changed_since_base` (its very first read) and a fresh `merge_into_worktree` call reporting a
/// genuine "nothing new" on resume - indistinguishable, from git state alone, from a stage that
/// never had anything to land at all. `run_tip` (the OLDER base this landing merged FROM) is
/// carried so a resumed `integrate_and_emit` can recompute the files this landing touched via
/// [`Worktree::diff_names`] (merge-base mode) against it, since the CURRENT base has already
/// absorbed them.
///
/// LANDED (spec 103, criterion 3 - RE-GATE WHAT LANDED): per `(unit, attempt)`, the `(pass,
/// sha, pre_merge)` of the LATEST durably-recorded `integrate-landed` row - the pending map's own
/// after-record, kept here too because the moment it closes a pending landing-intent, the
/// pending map stops seeing that landing at all. A resumed
/// [`integrate_and_emit`](RunCtx::integrate_and_emit) call whose `files` read empty and whose
/// `pending_landing` lookup found nothing PENDING still cannot tell "genuinely nothing to land"
/// apart from "landed for real, but the post-merge re-gate that must follow never completed"
/// from git state alone - this map is the one durable fact that can: a unit with an entry here
/// landed something real and must still be re-gated on resume; a unit with none here never
/// landed anything at all. Never removed once inserted (unlike the pending map) - there is no
/// "un-landing" event, and a later attempt keys its own landing under a different `attempt`,
/// never retracting an earlier one's row.
fn landings_from_log(prior_events: &[Event]) -> (Landings, Landings) {
    let mut pending = Landings::new();
    let mut landed = Landings::new();
    for e in prior_events {
        let Some((key, status, pass, v)) = integrate_row(e) else {
            continue;
        };
        if status == STATUS_INTEGRATE_LANDING_INTENT {
            if let Some((unit_tip, run_tip)) = evidence_pair(&v, "unit_tip", "run_tip") {
                pending.insert(key, (pass, unit_tip, run_tip));
            }
        } else if status == STATUS_INTEGRATE_LANDED {
            pending.remove(&key);
            // Older logs recorded this row before `pre_merge` rode along in its evidence
            // (spec 103, criterion 3) - such a row cannot be resolved by this fold, so it
            // is skipped rather than guessed; a unit whose ONLY landed row predates the fix
            // keeps taking the true no-op short circuit it always did, no regression.
            if let Some((sha, pre_merge)) = evidence_pair(&v, "sha", "pre_merge") {
                landed.insert(key, (pass, sha, pre_merge));
            }
        }
    }
    (pending, landed)
}

/// Per `(unit, attempt)` key, a landing's `(pass, sha-a, sha-b)` - the shape both
/// [`landings_from_log`] maps share.
type Landings = HashMap<String, (u32, String, String)>;

/// The string fields `a` and `b` of an integrate row's `evidence` object, or `None` when the
/// row carries no evidence or either field is absent (an older row, skipped rather than
/// guessed).
fn evidence_pair(v: &Value, a: &str, b: &str) -> Option<(String, String)> {
    let evidence = v.get("evidence")?;
    let a = evidence.get(a).and_then(Value::as_str)?;
    let b = evidence.get(b).and_then(Value::as_str)?;
    Some((a.to_string(), b.to_string()))
}

/// Re-derive [`RunCtx::integrate_attempted`]: the `(unit, attempt)` keys for which `prior_events`
/// carries at least one spec 88 criterion 1 round 4 TABLE marker (any of the seven
/// `STATUS_INTEGRATE_*` tokens) - durable proof that `Worktree::merge_into_worktree` was
/// genuinely invoked for that unit's episode, so its branch's work is never the "lost" case
/// `resume_phase`'s `branch_has_work` guard exists to catch, however git state itself now
/// reads (see [`RunCtx::integrate_attempted`]'s own doc for the crash window this closes).
/// Reuses [`conflict_regenerate_key`]'s exact key shape (never a second, parallel one) even
/// though this fold tracks a different fact.
fn integrate_attempted_from_log(prior_events: &[Event]) -> HashSet<String> {
    const MARKERS: [&str; 7] = [
        STATUS_INTEGRATE_MERGE_ATTEMPT,
        STATUS_INTEGRATE_MERGE_OUTCOME,
        STATUS_INTEGRATE_PLACEHOLDER_STAGED,
        STATUS_INTEGRATE_CONFLICT_REGEN,
        STATUS_INTEGRATE_REGENERATE_COMMIT,
        STATUS_INTEGRATE_LANDING_INTENT,
        STATUS_INTEGRATE_LANDED,
    ];
    let mut attempted = HashSet::new();
    for e in prior_events {
        if e.type_ != ledger::TYPE_UNIT_STATUS {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&e.data) else {
            continue;
        };
        let Some(status) = v.get("status").and_then(Value::as_str) else {
            continue;
        };
        if !MARKERS.contains(&status) {
            continue;
        }
        let Some(id) = v.get("id").and_then(Value::as_str) else {
            continue;
        };
        let attempt = v.get("attempt").and_then(Value::as_u64).unwrap_or(0);
        attempted.insert(conflict_regenerate_key(id, attempt as u32));
    }
    attempted
}

/// The proof, carried into [`RunCtx::integrate_and_emit`], that a unit's three-tier
/// review EXPLICITLY APPROVED it (and its gates passed) - the ONLY thing that may
/// merge a unit onto the integration branch.
///
/// This is the fail-closed guard at the merge seam. Integration must run ONLY on an
/// explicit `approve`; on a review reject, on escalation, and on a gate failure
/// NOTHING merges and the unit's work stays on its own branch (`rigger/u/<id>`) for a
/// human. Before, that invariant lived ONLY in where `integrate_and_emit` was CALLED
/// (inside an `if review.approved` arm) - implicit, and a refactor that moved or added
/// a call site could silently merge rejected/escalated code, which is exactly the
/// real-run bug (an escalated unit's `feat(...)` commit landed on the run branch and
/// broke the suite). Making the approval an explicit, unforgeable VALUE the caller must
/// hand to `integrate_and_emit` converts the invariant from "trust the call site" into
/// a precondition the merge seam itself enforces: there is no way to construct one
/// except [`Self::approved`], so no path can merge without a real approve in hand.
#[derive(Clone, Copy)]
struct IntegrationApproval(());

impl IntegrationApproval {
    /// The unit's review explicitly APPROVED it and its gates passed - the work may
    /// merge. The ONLY constructor, so an `IntegrationApproval` value cannot exist
    /// without a real approve, and no rejected/escalated path can fabricate one.
    fn approved() -> Self {
        IntegrationApproval(())
    }
}

/// The attempt a unit's single-lane drive is on, kept current by `run_single_stage` so
/// `run_stage` charges a content step's refusal to it ([`RunCtx::charge_refused_work`]): the
/// attempts failed before it, and the REQUIRED list it owes, which stays open until a review
/// round rules on it, as a red gate carries it.
#[derive(Default)]
struct OpenAttempt {
    attempts: u32,
    required: Vec<RequiredItem>,
}

/// The specifics of a unit's previous failed attempt, threaded into the next
/// attempt's prompt (spec 02, targeted remediation). Empty on the first attempt.
#[derive(Clone, Default)]
struct PriorFailure {
    /// The compact PASS/FAIL evidence of each gate that failed last attempt.
    gate_evidence: Vec<String>,
    /// Git's message when git refused a step on the unit's own work last attempt, which no gate
    /// or review judged ([`RunCtx::charge_refused_work`]).
    refusal: String,
    /// The adjudicator's rejection reasoning (its raw output) when review rejected.
    review_reason: String,
    /// The REQUIRED list: the review items the next attempt must fix. It stays open across a
    /// failure no review round ruled on (a crash, a red gate), until the next round judges it.
    required: Vec<RequiredItem>,
    /// A later unit's review proved this unit's ALREADY-INTEGRATED change wrong (spec 12,
    /// unit 4): the contradiction reason, threaded into the RE-ENTERED unit's next prompt so
    /// it fixes the specific defect its (now reverted) integrating commit introduced, rather
    /// than blindly re-implementing. Empty except on a compensation re-entry.
    contradiction: String,
    /// The sha of the `wip(<unit>): tree of halted spawn <id>` commit `run_single_stage`
    /// made, on entry, to capture a PRIOR incarnation's uncommitted, abandoned edit (spec
    /// 89, criterion 1: A HALT NEVER DISCARDS A TREE). Empty except on the one re-entry
    /// that found the freshly adopted worktree genuinely dirty.
    halted_commit: String,
    /// Where the tree of the attempt that spent the unit's retry bound with work outside a
    /// commit is kept ([`RunCtx::kept_at_the_bound`]): work git refused a step on
    /// ([`RunCtx::charge_refused_work`]) or a plan its planner left uncommitted. The escalation
    /// lesson names each, and the attempt's `UnitFailed` records each ([`ledger::Unit::keeps`]),
    /// so the unit's integration removes it by its commit; no prompt carries it.
    kept: Vec<ledger::Kept>,
}

impl PriorFailure {
    /// The failure `u`'s latest `UnitFailed` recorded (gap 61): its gate evidence, refusal,
    /// review reason and REQUIRED list, exactly as [`Self::failed_body`] wrote them. A unit re-entering the implementer
    /// stage in a LATER process than the one that saw the failure - an operator's `rigger
    /// resume-unit` grant, or any step that picks up a mid-remediation unit - is prompted from
    /// these, so its block is the one the in-process retry built from the same facts.
    fn logged(u: &ledger::Unit) -> PriorFailure {
        PriorFailure {
            gate_evidence: u.gate_evidence.clone(),
            refusal: u.refusal.clone(),
            review_reason: u.review_reason.clone(),
            required: u.required.clone(),
            contradiction: String::new(),
            halted_commit: String::new(),
            kept: Vec::new(),
        }
    }

    /// The `UnitFailed` body recording that `unit`'s attempt failed with `cause`, leaving
    /// `attempts` used of the `max_retries` it escalates at ([`RunCtx::max_retries_for`] on its
    /// own stage): this failure's gate evidence, refusal and review reason ride on it, so the next
    /// attempt's prompt is rebuilt from the log ([`Self::logged`]) by whichever process
    /// re-enters the unit, and the bound rides on it so an operator surface holding only the
    /// log and the run's defaults shows the bound the unit escalates at, and the trees kept for
    /// it ride on it so its integration removes them ([`ledger::Unit::keeps`]). The one body
    /// every `UnitFailed` writes, whichever path failed; [`RunCtx::charge_failed_attempt`] adds
    /// the choice its reject stated.
    fn failed_body(&self, unit: &str, attempts: u32, max_retries: u32, cause: &str) -> Value {
        json!({
            "id": unit,
            "attempts": attempts,
            "max_retries": max_retries,
            "cause": cause,
            "gate_evidence": self.gate_evidence,
            "refusal": self.refusal,
            "review_reason": self.review_reason,
            "required": self.required,
            "kept": self.kept,
        })
    }

    fn is_empty(&self) -> bool {
        self.gate_evidence.is_empty()
            && self.refusal.trim().is_empty()
            && self.review_reason.trim().is_empty()
            && self.required.is_empty()
            && self.contradiction.trim().is_empty()
            && self.halted_commit.trim().is_empty()
            && self.kept.is_empty()
    }

    /// A one-line summary of the failure, for the escalation lesson (spec 02: the
    /// escalation lesson must carry the concrete reason, not a generic placeholder).
    fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if !self.gate_evidence.is_empty() {
            parts.push(format!("gates failed: {}", self.gate_evidence.join(" | ")));
        }
        if !self.refusal.trim().is_empty() {
            parts.push(format!("git refused: {}", self.refusal.trim()));
        }
        if !self.review_reason.trim().is_empty() {
            parts.push(format!("review rejected: {}", self.review_reason.trim()));
        }
        if !self.contradiction.trim().is_empty() {
            parts.push(format!("compensated: {}", self.contradiction.trim()));
        }
        if !self.halted_commit.trim().is_empty() {
            parts.push(format!(
                "recovered a halted spawn's tree as commit {}",
                self.halted_commit.trim()
            ));
        }
        if !self.kept.is_empty() {
            let kept: Vec<String> = self
                .kept
                .iter()
                .map(|k| format!("commit {} on {}", k.commit, k.reference))
                .collect();
            let trees = if kept.len() == 1 {
                "the tree it left is"
            } else {
                "the trees it left are"
            };
            parts.push(format!(
                "{trees} kept as {}, off the unit's branch",
                kept.join(", ")
            ));
        }
        parts.join("; ")
    }

    /// Why a unit escalated on this failure, for its escalation lesson (spec 02: the concrete
    /// reason, never a generic placeholder when one is available): the [`summary`](Self::summary),
    /// or that its gates or review would not pass when the failure names nothing.
    fn escalation_reason(&self) -> String {
        if self.is_empty() {
            "its gates or review would not pass".to_string()
        } else {
            self.summary()
        }
    }

    /// The first-class, clearly-delimited prior-failure block prepended to a retry
    /// prompt. Empty when there is no prior failure, so the first attempt's prompt is
    /// byte-identical to the historical prompt. A REQUIRED pattern item's line names its shape
    /// and asks unit `unit`'s attempt `attempt` to record its audit under [`audit_id`]; how that
    /// audit is done and bounded is the `working-discipline` built-in's, never this line's.
    fn block(&self, unit: &str, attempt: u32) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut b = String::new();
        if !self.halted_commit.trim().is_empty() {
            // Spec 89, criterion 1: "the re-park prompt names that commit and says
            // 'finish and report; do not start over'" - verbatim, so the agent reads
            // an unambiguous instruction rather than inferring one from the sha alone.
            b.push_str(&fill(
                PRIOR_HALTED,
                &[("commit", self.halted_commit.trim())],
            ));
        }
        if !self.refusal.trim().is_empty() {
            // No check judged work git refused, so its line stands outside the retry header.
            b.push_str(&fill(PRIOR_REFUSED, &[("refusal", self.refusal.trim())]));
        }
        if !self.gate_evidence.is_empty()
            || !self.review_reason.trim().is_empty()
            || !self.required.is_empty()
            || !self.contradiction.trim().is_empty()
        {
            b.push_str(PRIOR_RETRY_HEADER);
        }
        for ev in &self.gate_evidence {
            b.push_str(&fill(PRIOR_GATE, &[("evidence", ev)]));
        }
        if !self.review_reason.trim().is_empty() {
            b.push_str(&fill(
                PRIOR_REVIEW,
                &[("reason", self.review_reason.trim())],
            ));
        }
        if !self.required.is_empty() {
            let audit = audit_id(unit, attempt);
            b.push_str(PRIOR_REQUIRED_LEAD);
            b.push_str(&required_lines(
                &self.required,
                &fill(PRIOR_PATTERN, &[("audit", &audit)]),
            ));
        }
        if !self.contradiction.trim().is_empty() {
            // Compensation re-entry (spec 12, unit 4): a later unit's work proved this
            // unit's integrated change wrong, so your integrating commit was REVERTED off
            // the run branch. Fix the specific contradiction, do not blindly restart.
            b.push_str(&fill(
                PRIOR_CONTRADICTION,
                &[("contradiction", self.contradiction.trim())],
            ));
        }
        b.push('\n');
        b
    }
}

/// Commit unit `unit`'s worktree `wt` as its attempt `attempts + 1` checkpoint: the commit an
/// attempt's edits land in whether it reached its gates (§3.2: they measure exactly the
/// committed artifact) or the emit guard refused a record it printed, so a failed attempt's
/// `UnitFailed` carries that sha either way and an escalation's teardown keeps the edits on the
/// unit's branch. A no-op on the worktree-less path (`None`). Never called for a producer, whose
/// tree lands only the commits its agent makes.
fn checkpoint_attempt(wt: Option<&Worktree>, unit: &str, attempts: u32) -> Result<(), Error> {
    if let Some(w) = wt {
        git_step(w.commit_checkpoint(&format!("rigger: {unit} attempt {}", attempts + 1)))?;
    }
    Ok(())
}

/// How a unit ENTERS its lifecycle on this run (resume-continuity). A unit that ran
/// in a prior window CONTINUES from its recorded phase - its deterministic branch is
/// the durable checkpoint carrying the committed work - instead of restarting from
/// implement, so progress accumulates across capped windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResumePhase {
    /// No reusable prior work: the branch is missing/empty, or the unit's last
    /// recorded status is below `green` (it never got an implementation committed).
    /// Run the FULL lifecycle (implement -> gates -> three-tier review -> integrate) -
    /// the historical behavior.
    Fresh,
    /// The unit was implemented in a prior window (last status >= green/verified) and
    /// its branch carries committed work, but it was NOT yet approved+merged. SKIP the
    /// implementer spawn, recreate the worktree from the unit's branch, and continue
    /// the lifecycle from gates + the three-tier review on the committed code.
    Implemented,
    /// The unit was APPROVED in a prior window and its branch carries committed work,
    /// but the merge was interrupted (no UnitIntegrated): its adjudicator approved (last
    /// status `reviewed`), or its stage carries no review and its log records an
    /// integrate attempt at its current attempt (last status `green`/`verified`, since
    /// an empty panel's trivial approve records no `reviewed`). SKIP both implement and
    /// review and go straight to integrate - the work was approved, only the merge did
    /// not land.
    Reviewed,
}

/// Whether `e` is a driver PARK signal (see [`parked_spawn`]) rather than a real spawn
/// failure. Robust to the conductor's own `format!("... {}", e.0)` wrapping at the
/// review spawn sites, since the marker survives as a substring.
pub fn is_parked(e: &Error) -> bool {
    carries_marker(e, PARKED_MARKER)
}

/// Whether `e` carries the host's [`INTERRUPTED_MARKER`]: a launch the host closed `interrupted`,
/// which the held-run decorator relaunches on the mark alone.
pub(crate) fn is_interrupted(e: &Error) -> bool {
    carries_marker(e, INTERRUPTED_MARKER)
}

/// Whether `e` carries [`STORE_FAULT_MARKER`]: a store read that failed before the spawn
/// launched, an infra fault the held-run decorator records no result for and the conflict
/// resolver retries as a [`spawn_crash`] on the mark alone.
pub(crate) fn is_store_fault(e: &Error) -> bool {
    carries_marker(e, STORE_FAULT_MARKER)
}

/// Whether `e` carries the sentinel `marker` ([`PARKED_MARKER`],
/// [`DEGENERATE_MARKER`], [`MISMATCH_MARKER`], [`PLAN_LANDING_MARKER`],
/// [`LAND_REFUSED_MARKER`], [`PROBE_FAULT_MARKER`] or [`GIT_STEP_MARKER`], each a halt's signal,
/// [`EMIT_REFUSED_MARKER`], the emit guard's
/// refusal of a record the spawn emitted, [`INTERRUPTED_MARKER`], the host's interrupted
/// close, or [`STORE_FAULT_MARKER`], a store read failing before the launch) rather than a plain
/// spawn or stage failure. Robust to
/// the conductor's own `format!("... {}", e.0)` wrapping at every call site, since each marker
/// survives as a substring.
fn carries_marker(e: &Error, marker: &str) -> bool {
    e.0.contains(marker)
}

/// The error `message` travels as, marked with the sentinel `marker` that [`carries_marker`]
/// reads back: the one spelling [`spawn_crash`] and [`probe_fault_halt`] build their errors
/// with.
fn marked(marker: &str, message: impl std::fmt::Display) -> Error {
    Error(format!("{marker}{message}"))
}

/// The refusal a spawn re-run after the emit guard refused a record it emitted is told: the
/// refusal its previous run's error named, kept by [`RefusedRecord::reruns`] and filled after the
/// role's prompt into [`REFUSED_RECORD_NOTE`] by [`RefusedRecord::task`], so the author reads why
/// its record did not land. Empty until a refusal, and set once: a second refusal reaches the
/// role's own failure handling instead of a further re-run.
#[derive(Default)]
struct RefusedRecord(Option<String>);

impl RefusedRecord {
    /// Whether the spawn that failed with `e` re-runs once: `e` is the emit guard's refusal
    /// ([`EMIT_REFUSED_MARKER`]), none came before it in this spawn's runs, and `retry_left` says
    /// the caller's retry window holds an id for the re-run. A `true` keeps the refusal for the
    /// re-run's prompt.
    fn reruns(&mut self, e: &Error, retry_left: bool) -> bool {
        let rerun = self.0.is_none() && retry_left && carries_marker(e, EMIT_REFUSED_MARKER);
        if rerun {
            self.0 = Some(strip_failure_marker(e).trim_end_matches('.').to_string());
        }
        rerun
    }

    /// `prompt`, followed by the refusal note ([`REFUSED_RECORD_NOTE`]) once a refusal is kept.
    fn task<'p>(&self, prompt: &'p str) -> std::borrow::Cow<'p, str> {
        match &self.0 {
            Some(refusal) => fill(
                REFUSED_RECORD_NOTE,
                &[("prompt", prompt), ("refusal", refusal)],
            )
            .into(),
            None => prompt.into(),
        }
    }
}

/// Run `spawn` at the first id of `retries`, and once more at the next when the emit guard
/// refused a record it emitted ([`RefusedRecord::reruns`]), handing each run the note its
/// prompt carries. Every other outcome, and a refusal past that one re-run or past the window,
/// returns as the spawn gave it, still marked, to the caller's own failure handling.
fn rerun_once_on_refusal<T>(
    retries: std::ops::RangeInclusive<u32>,
    mut spawn: impl FnMut(u32, &RefusedRecord) -> Result<T, Error>,
) -> Result<T, Error> {
    let (mut retry, last) = (*retries.start(), *retries.end());
    let mut refused = RefusedRecord::default();
    loop {
        match spawn(retry, &refused) {
            Err(e) if refused.reruns(&e, retry < last) => retry += 1,
            outcome => return outcome,
        }
    }
}

/// Which LOUD spawn-level signal [`spawn_halt`] constructs for a refused or faulted
/// spawn of `tier` (the refused review tier, or `"planner"`/`"implementer"`) and `agent`
/// in `stage`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpawnHalt {
    /// The LOUD-HALT error a GATING spawn returns when its result carries NO verdict line
    /// yet it emitted an approve-shaped verdict via `rigger_emit` during the spawn (spec 18,
    /// unit 3). This BACKSTOPS a persona that passed the static lint (spec 18, unit 1) but
    /// still returned no result-channel verdict: the integration gate reads ONLY the result
    /// channel ([`verdict_approves`]), so folding this empty verdict as a reject would
    /// remediate a unit the reviewer actually APPROVED, until it escalated - the silent
    /// stall this unit exists to make loud. Instead the run HARD-ERRORS with the
    /// SPEC-pinned result-channel fix, naming the dead gate (`tier`/`agent`/`stage`).
    ///
    /// The diagnostic use of events (the emitted approve EXPLAINS the empty verdict) while
    /// the result channel still DECIDES: the message is raised only when both hold. It
    /// carries [`MISMATCH_MARKER`] so the wave/gate route it through the no-lesson arm, and
    /// like the degenerate halt it charges the unit NO remediation attempt (no `UnitFailed`,
    /// no `UnitEscalated`) - the fault is the persona, not the unit under review.
    VerdictChannelMismatch,
}

/// Construct the [`SpawnHalt`] signal `kind` for `agent`'s `tier` spawn in `stage`.
fn spawn_halt(kind: SpawnHalt, stage: &str, tier: &str, agent: &str) -> Error {
    match kind {
        SpawnHalt::VerdictChannelMismatch => Error(format!(
            "{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?} returned NO verdict line on its result \
             output, yet emitted an approve-shaped verdict via rigger_emit during the spawn: the gate \
             reads the result channel, not emitted events; end your output with the verdict line (e.g. \
             {{\"verdict\":\"approve\"}}). The run halts and the unit is NOT charged a remediation \
             attempt - a gating persona that records its verdict only as an emitted event is a \
             configuration fault, not a reject. Fix the {agent:?} persona to end its output with the \
             verdict line, then re-run."
        )),
    }
}

/// Whether `e` is a park (a driver's unrecorded frontier, [`is_parked`]) OR the emit guard's
/// refusal of a record the spawn emitted ([`EMIT_REFUSED_MARKER`]), as opposed to any other spawn
/// failure: both are what the SDET author's spawn site surfaces and the held-run decorator hands
/// to the conductor unchanged with no result recorded, and two of the three errors the conflict
/// resolver propagates where any other spends its round (the third, a store fault, as a
/// [`spawn_crash`]). One predicate, so every such site reads the disjunct from ONE place.
pub(crate) fn is_parked_or_refused(e: &Error) -> bool {
    is_parked(e) || carries_marker(e, EMIT_REFUSED_MARKER)
}

/// The number of times a reviewer whose result is DEGENERATE (empty or whitespace-only)
/// is respawned before the run halts (Gap 18, spec 07). A degenerate reviewer result is
/// an INFRASTRUCTURE fault, not a verdict, so the conductor respawns the SAME reviewer
/// under a fresh deterministic id ([`spawn_retry_id`]); bounded here so a persistently
/// broken reviewer agent/driver cannot loop the conductor forever. The reviewer runs at
/// most `1 + REVIEWER_RESPAWN_BOUND` times (its original spawn plus this many respawns)
/// in one review round, after which [`degenerate_reviewer`] halts the run, or, when a spawn
/// of the round recorded an error, the round reruns under the F3 infra retry
/// ([`SPAWN_CRASH_MARKER`]). A reviewer, sdet author or re-planner whose
/// record the emit guard refused re-runs once inside the same window
/// ([`rerun_once_on_refusal`]).
const REVIEWER_RESPAWN_BOUND: u32 = 2;

/// The reviewer retry ids one review round spans: the round a unit's stage runs under infra
/// retry `ordinal` (F3; 0 for its first run) owns the `1 + REVIEWER_RESPAWN_BOUND` retry ids
/// after every earlier round's, so an infra rerun's reviewers are fresh spawns that never
/// replay the verdicts of the round the outage spoiled, while each round keeps its own
/// degenerate/error respawns.
fn review_retry_window(ordinal: u32) -> std::ops::RangeInclusive<u32> {
    let first = ordinal * (REVIEWER_RESPAWN_BOUND + 1);
    first..=first + REVIEWER_RESPAWN_BOUND
}

/// One ReviewFinding a review round recorded: the step `role` whose spawn recorded it, its `id`
/// and its rendered [`finding_line`].
struct RoundFinding {
    role: String,
    id: String,
    line: String,
}

/// The ReviewFindings `run` holds for unit `unit`'s review round `attempt`, in the order first
/// recorded: each one a review step's spawn of that unit at that attempt stamped with its
/// [`META_SPAWN`], under any retry id and any infra rerun of the round. A role that re-records
/// an id keeps its first place with its latest text. A finding with no spawn stamp names no
/// round, so it is never listed.
fn round_findings(run: &[Event], unit: &str, attempt: u32) -> Vec<RoundFinding> {
    let mut found: Vec<RoundFinding> = Vec::new();
    for e in run
        .iter()
        .filter(|e| e.type_ == contextgraph::TYPE_REVIEW_FINDING)
    {
        let Some(spawn_id) = e.meta.get(META_SPAWN) else {
            continue;
        };
        let role = spawn::spawn_role(spawn_id);
        if spawn::unit_of(spawn_id) != Some(unit)
            || spawn::attempt_of(spawn_id) != attempt
            || spawn::review_step_of(role).is_none()
        {
            continue;
        }
        let body: Value = serde_json::from_slice(&e.data).unwrap_or(Value::Null);
        let field = |k: &str| body.get(k).and_then(Value::as_str).unwrap_or("");
        let id = field("id");
        let line = finding_line(id, finding_author(e, &body), field("summary"));
        match found.iter_mut().find(|f| f.role == role && f.id == id) {
            Some(f) => f.line = line,
            None => found.push(RoundFinding {
                role: role.to_string(),
                id: id.to_string(),
                line,
            }),
        }
    }
    found
}

/// Who recorded the ReviewFinding `e`, whose payload is `body`: the role token its
/// [`contextgraph::META_ACTOR`] stamp names, else the `by` its payload names; empty when it
/// names neither.
fn finding_author<'a>(e: &'a Event, body: &'a Value) -> &'a str {
    e.meta
        .get(contextgraph::META_ACTOR)
        .map(String::as_str)
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| body.get("by").and_then(Value::as_str).unwrap_or(""))
}

/// The members of `unit`'s review round `attempt` that recorded a ReviewFinding with no
/// [`META_SPAWN`] stamp ([`finding_author`]), which [`round_findings`] cannot place in a round:
/// each logged after the round's [`STATUS_REVIEW_ROUND_START`] mark, or anywhere in `run` when
/// the round has none, as a review that is not a unit's has none. Not every emit path stamps
/// its spawn (an out-of-process emit without its spawn id, an operator's own), so such a
/// finding may be the round's, and [`round_findings_block`] never calls its author silent.
fn unstamped_round_authors(run: &[Event], unit: &str, attempt: u32) -> BTreeSet<String> {
    let start = run
        .iter()
        .position(|e| {
            unit_status_marks(std::slice::from_ref(e), unit, &[STATUS_REVIEW_ROUND_START])
                .any(|(_, at, _)| at == u64::from(attempt))
        })
        .unwrap_or(0);
    run[start..]
        .iter()
        .filter(|e| {
            e.type_ == contextgraph::TYPE_REVIEW_FINDING && !e.meta.contains_key(META_SPAWN)
        })
        .filter_map(|e| {
            let body: Value = serde_json::from_slice(&e.data).unwrap_or(Value::Null);
            Some(finding_author(e, &body).to_string()).filter(|by| !by.is_empty())
        })
        .collect()
}

/// The block a review spawn's task closes on over its round's `findings`: for a unit's
/// adjudicator (`all`) every one under [`ROUND_FINDINGS_ALL`], whatever file it names, which
/// the graph slice of its prompt may leave out, then a [`ROUND_NO_FINDING`] row for each role
/// of its `roster` that recorded none, so a silent reviewer reads as one - never for a role
/// `unstamped` names ([`unstamped_round_authors`]), whose finding may be the round's; for any
/// other step's `role` the ones it recorded itself under [`ROUND_FINDINGS_YOURS`], so a
/// reviewer re-driven within its round knows what it already recorded. Empty when there is
/// none to list.
fn round_findings_block(
    findings: &[RoundFinding],
    role: &str,
    all: bool,
    roster: &[String],
    unstamped: &BTreeSet<String>,
) -> String {
    let mut lines: String = findings
        .iter()
        .filter(|f| all || f.role == role)
        .map(|f| f.line.as_str())
        .collect();
    if all {
        for silent in roster.iter().filter(|member| {
            !findings.iter().any(|f| &f.role == *member) && !unstamped.contains(*member)
        }) {
            lines.push_str(&fill(ROUND_NO_FINDING, &[("role", silent)]));
        }
    }
    if lines.is_empty() {
        String::new()
    } else if all {
        format!("{ROUND_FINDINGS_ALL}{lines}")
    } else {
        format!("{ROUND_FINDINGS_YOURS}{lines}")
    }
}

/// What a review-tier spawn's stdout carries, which decides when
/// [`RunCtx::reviewer_result_is_degenerate`] reads its result as degenerate.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReviewerOutput {
    /// Findings go to the graph and stdout is discarded: a lens or the adversary.
    Findings,
    /// Stdout is the gating verdict: an adjudicator.
    Verdict,
    /// Stdout is the gating verdict of a later review round ([`ReviewRound`]), whose reject
    /// must name the items it requires fixed.
    RoundVerdict,
}

/// The sentinel a degenerate-reviewer HALT (Gap 18, spec 07) embeds in its error so
/// [`run_wave`](RunCtx::run_wave) recognizes it through its own error wrapping and routes
/// it through its halt arm over [`HALT_MARKERS`] - like [`PARKED_MARKER`] it uses control
/// characters no real error text carries. That arm
/// propagates the loud halt but emits NO per-unit lesson: a lesson there would misattribute
/// the OPERATOR's broken reviewer to the unit under review (finding adv-u2gap18-halt-lesson-
/// misattribution). The marker is STRIPPED before it surfaces ([`without_halt_markers`]), so
/// the operator's halt message stays clean.
const DEGENERATE_MARKER: &str = "\u{1}rigger:reviewer-degenerate\u{1}";

/// Construct the LOUD-HALT error the review path returns when a reviewer's original spawn
/// and all [`REVIEWER_RESPAWN_BOUND`] respawns each returned a degenerate result (Gap 18,
/// spec 07). It NAMES the dead reviewer - `tier` (lens/adversary/adjudicator), `agent`,
/// and the `stage` - so the operator sees WHICH spawn is failing, and names the REAL,
/// working recovery.
///
/// It carries the [`DEGENERATE_MARKER`] sentinel so [`run_wave`](RunCtx::run_wave) routes
/// it through the dedicated no-lesson arm ([`carries_marker`] (with [`DEGENERATE_MARKER`])) rather than the
/// generic wave-failure arm (which would emit a misattributing per-unit lesson). It still
/// PROPAGATES OUT of `run` (`run_wave` sets it as the wave's error), so a dead reviewer
/// HALTS the run loudly rather than escalating the unit. The respawn loop lives inside ONE
/// review attempt and never touches the unit's remediation counter, so halting here does
/// NOT charge the unit an attempt (no `UnitFailed`, no `UnitEscalated`).
///
/// RECOVERY (the honest one, not the dead "just re-run"): reviewer spawn results are
/// LAST-WRITE-WINS ([`spawn::result_of`] - a corrected re-record supersedes an earlier
/// one), so the operator recovers by re-driving the reviewer and recording a SUBSTANTIVE
/// result for one of its deterministic retry ids with `rigger result --supersede` (a plain
/// record refuses to replace the result of a spawn that already ended); the loop then
/// replays that non-degenerate result and folds normally. Re-running WITHOUT a corrected result just
/// replays the recorded empties and halts here again - which is why the message names the
/// re-record, not a bare re-run.
fn degenerate_reviewer(
    stage: &str,
    tier: &str,
    agent: &str,
    role: &str,
    attempt: u32,
    ordinal: u32,
) -> Error {
    let latest = spawn_retry_id(stage, role, attempt, *review_retry_window(ordinal).end());
    Error(fault_text(
        format!(
            "{DEGENERATE_MARKER}stage {stage:?} {tier} {agent:?} returned empty/whitespace-only \
             output on all {} spawns (its original spawn plus {REVIEWER_RESPAWN_BOUND} respawns): \
             a degenerate reviewer result is an infrastructure failure, not a verdict - the run \
             halts and the unit is NOT charged a remediation attempt.",
            REVIEWER_RESPAWN_BOUND + 1
        ),
        format!(
            "Recover by re-driving the reviewer and recording a SUBSTANTIVE result for one of its \
             spawn ids over the empty one with `--supersede` (results are last-write-wins, and a \
             plain record refuses to replace an ended spawn's result), e.g. `rigger result \
             {latest:?} --supersede <substantive output>`; then re-run. Re-running WITHOUT a \
             corrected result replays the recorded empties and halts here again."
        ),
    ))
}

/// The most of a verdict-less reviewer's output [`output_tail`] carries as evidence.
const OUTPUT_TAIL_CHARS: usize = 600;

/// The last [`OUTPUT_TAIL_CHARS`] characters of `output`, trimmed - the evidence a
/// verdict-less fault names, since a reviewer's final words say what it was waiting on.
fn output_tail(output: &str) -> String {
    let trimmed = output.trim();
    let skip = trimmed.chars().count().saturating_sub(OUTPUT_TAIL_CHARS);
    trimmed.chars().skip(skip).collect()
}

/// The fault [`run_reviewer`](RunCtx::run_reviewer) says through [`Deps::log`] when the
/// GATING spawn `id` (`agent`'s `tier` in `stage`) exits with no verdict line and its review is
/// re-driven: what happened, that the unit is charged nothing, and the output's tail.
fn no_verdict_line(stage: &str, tier: &str, agent: &str, id: &str, output: &str) -> String {
    format!(
        "stage {stage:?} {tier} {agent:?}: the reviewer exited with no verdict line on spawn \
         {id:?} - an infrastructure fault on the spawn, not a reject; the review is re-driven \
         once as a fresh attempt and the unit is charged nothing. Its output ended: {}",
        output_tail(output)
    )
}

/// Construct the LOUD-HALT error the review path returns when a GATING spawn `id` exits with
/// no verdict line and its review has no re-drive left: a verdict-less result already re-drove
/// this round's review once, or the round has no retry id left. It carries
/// [`MISMATCH_MARKER`], so it halts through the same no-lesson arm as
/// [`SpawnHalt::VerdictChannelMismatch`] - the run stops, the unit is charged no attempt - and
/// it names the reviewer, then the spawn, the recovery and the output's tail.
fn verdictless_reviewer(stage: &str, tier: &str, agent: &str, id: &str, output: &str) -> Error {
    Error(fault_text(
        format!(
            "{MISMATCH_MARKER}stage {stage:?} {tier} {agent:?}: the reviewer exited with no \
             verdict line and its review has no re-drive left (a verdict-less result re-drives \
             the review once). A verdict-less result is an infrastructure fault on the spawn, not \
             a reject: the run halts and the unit is NOT charged a remediation attempt. A reviewer \
             ends this way when its session closes while work it started is still running."
        ),
        format!(
            "Its spawn was {id:?}: recover by recording the reviewer's verdict for it with \
             `rigger result {id:?} --supersede <output ending in the verdict line>`, then re-run. \
             Its output ended: {}",
            output_tail(output)
        ),
    ))
}

/// The sentinel a runtime verdict-channel-mismatch HALT (spec 18, unit 3) - or a gating
/// reviewer's second verdict-less result ([`verdictless_reviewer`]) - embeds in its
/// error so [`run_wave`](RunCtx::run_wave) recognizes it through its own error wrapping and
/// routes it through its halt arm over [`HALT_MARKERS`] - like [`DEGENERATE_MARKER`] it uses
/// control characters no real error text carries. That arm propagates the loud halt but emits
/// NO per-unit lesson: the fault is the OPERATOR's gating persona (it records its verdict only
/// as an event), not the unit under review, so a lesson there would misattribute it. The marker
/// is STRIPPED before the message surfaces ([`without_halt_markers`]), so the operator's fix
/// stays clean.
const MISMATCH_MARKER: &str = "\u{1}rigger:verdict-channel-mismatch\u{1}";

/// The sentinel a hard PLAN-STAGE-COMMIT-LANDING failure
/// ([`RunCtx::integrate_plan_commits`], spec 88 criterion 4) embeds in its error so
/// [`run_wave`](RunCtx::run_wave) recognizes it through its own error wrapping and
/// routes it through a DEDICATED arm - like [`DEGENERATE_MARKER`] and
/// [`MISMATCH_MARKER`] it uses control characters no real error text carries.
/// `integrate_plan_commits` performs GIT PLUMBING directly (it is not a spawn): every
/// hard Err it can produce - a `record_plan_intent`/`record_plan_landed` store-append
/// failure, a `find_landed_by_patch_id`/`patch_id_of` subprocess failure, an
/// unresolvable leftover cherry-pick state, or any other git-level surprise - is a
/// CONDUCTOR-SIDE infrastructure fault around landing the producer's own commits,
/// never a defect in the unit's own code or tests (adv-u88c4-r7-plan-commit-errors-
/// still-carry-no-infra-fault-marker - the SAME structural gap named at round 2
/// (adv-u88c4-crash-resume-halts-the-whole-run-not-just-the-stage) and round 4
/// (adv-u88c4-r4-cherry-pick-in-progress-marker-survives-a-crash-mid-skip-loop),
/// never closed by three successive git-level-only fixes to the TRIGGER while the
/// missing marker itself went unaddressed). Routed exactly like the degenerate-
/// reviewer and verdict-channel-mismatch halts: the dedicated arm propagates the
/// loud halt but emits NO per-unit lesson (a lesson there would misattribute a
/// conductor/git-plumbing fault to the producer unit under review) and charges the
/// unit no remediation attempt (no `UnitFailed`, no `UnitEscalated`).
const PLAN_LANDING_MARKER: &str = "\u{1}rigger:plan-landing-failed\u{1}";

/// Wrap `e` - any hard Err out of [`RunCtx::integrate_plan_commits`]'s own body -
/// with the [`PLAN_LANDING_MARKER`] naming `unit`, so [`carries_marker`] (with [`PLAN_LANDING_MARKER`])
/// recognizes it through the conductor's own error wrapping (the `?` at its one
/// call site, conductor.rs `run_single_stage`). Wrapping ONCE at this single
/// boundary - rather than annotating each of the function's several internal `?`
/// sites individually - is what guarantees every current AND future internal
/// failure path carries the marker, with no site left un-wrapped by omission.
fn plan_landing_failed(unit: &str, e: Error) -> Error {
    Error(fault_text(
        format!(
            "{PLAN_LANDING_MARKER}unit {unit:?}: landing its plan-stage commits onto the run \
             branch failed"
        ),
        e.0,
    ))
}

/// The sentinel a LAND-REFUSED-FOR-LOCAL-CHANGES failure ([`RunCtx::land_refused`], spec 103
/// criterion 8: A REFUSED LANDING NAMES ITS PATHS) embeds in its error so
/// [`run_wave`](RunCtx::run_wave) recognizes it through its own error wrapping and routes it
/// through a DEDICATED arm - like [`DEGENERATE_MARKER`], [`MISMATCH_MARKER`] and
/// [`PLAN_LANDING_MARKER`] it uses control characters no real error text carries.
/// `Worktree::land`'s `LandOutcome::Blocked` means `git merge --ff-only` in the RUN
/// checkout refused because local content (untracked, or a tracked file dirtied but never
/// committed) sits at one of the landed paths - a CONDUCTOR-SIDE fault around the run
/// checkout's own local state, never a defect in the unit's own code: its branch is
/// untouched and still fast-forwardable the moment the blocking paths are cleared. Routed
/// exactly like the other conductor-side infra faults: the dedicated arm propagates the loud
/// halt but emits NO per-unit lesson of its own (the specific, path-naming lesson is already
/// recorded by [`RunCtx::land_refused`] itself, before this marker is even minted) and
/// charges the unit no remediation attempt (no `UnitFailed`, no `UnitEscalated`). The drive it
/// ends holds the run for the orchestrator ([`held_on_a_fault`]).
const LAND_REFUSED_MARKER: &str = "\u{1}rigger:land-refused\u{1}";

/// The halt [`RunCtx::land_refused`] returns once its lesson is recorded: `unit`'s landing was
/// refused for the local changes at `paths`, marked with [`LAND_REFUSED_MARKER`].
fn landing_refused(unit: &str, paths: &[String]) -> Error {
    Error(format!(
        "{LAND_REFUSED_MARKER}unit {unit:?}: landing refused for local changes at {}",
        paths.join(", ")
    ))
}

/// The sentinel a FAILED GUARD PROBE embeds in its error (spec 121 criterion 19): a gate's
/// requested shared-cache guard failed its probe, or no slot of its build budget can ever be
/// locked, so the runner returned a [`gate::ProbeFault`] and ran nothing. A local filesystem answer that no wait and no rerun
/// changes, only the operator's fix, so it is a halt over [`HALT_MARKERS`], never the F3
/// infra rerun and never the self-retrying hold: the hold it leaves is the conductor's fault hold,
/// which no probe ends ([`held_on_a_fault`]).
const PROBE_FAULT_MARKER: &str = "\u{1}rigger:probe-fault\u{1}";

/// The error a gate runner's [`gate::ProbeFault`] travels as: its text, which names the path,
/// the OS error and the operator's fix, marked with [`PROBE_FAULT_MARKER`].
fn probe_fault_halt(fault: gate::ProbeFault) -> Error {
    marked(PROBE_FAULT_MARKER, fault)
}

/// The sentinel a CONDUCTOR FAULT in a git step embeds in its error ([`git_step`]): a lifecycle
/// step on a unit's worktree or branch failed (git refused or could not answer it), or git did
/// not answer a content step at all (it could not start, a signal ended it, it died), so the
/// stage cannot go on. The conductor or a person caused it, the unit cannot fix it, and no
/// further attempt changes it, so it is a halt over [`HALT_MARKERS`]: no lesson names the unit,
/// it is charged no attempt, and the run is held ([`held_on_a_fault`]).
const GIT_STEP_MARKER: &str = "\u{1}rigger:git-step\u{1}";

/// THE CONDUCTOR'S GIT STEP: `step`, the result of a fallible git step the conductor takes on a
/// unit's branch or worktree, or on the run branch it lands one on, classed by what caused its
/// failure. A worktree result reaches a conductor error only through here: the agent interface's
/// `Error` has no conversion from either worktree error, so a step taken outside this helper does
/// not compile. A teardown that discards its result (`let _ =`) takes no step that can halt.
///
/// A LIFECYCLE step answers a plain [`worktree::Error`], and every failure of one is a conductor
/// fault, marked with [`GIT_STEP_MARKER`]: making, re-asserting and discarding a worktree
/// ([`Worktree::create`], [`Worktree::ensure_present`], [`Worktree::discard`]); reading a
/// branch, its tip, its ancestry or its work ([`worktree::branch_present`],
/// [`worktree::branch_tip`], [`worktree::in_history`], [`Worktree::branch_has_work`]); seeding, rolling back and deleting a branch
/// ([`Worktree::create_branch_at`], [`Worktree::reset_branch_to`],
/// [`Worktree::restore_reviewed_sha`], [`Worktree::delete_branch`]); reading what a unit changed
/// ([`Worktree::changed_files`], [`Worktree::changed_since_base`],
/// [`Worktree::committed_since_base`], [`Worktree::commits_since_base`],
/// [`Worktree::files_touched_by_commit`],
/// [`Worktree::diff_names`], [`Worktree::find_landed_by_patch_id`]); reading the tracked changes
/// a driver gate left ([`worktree::tracked_changes`], [`GateStart::refusal`]); and the run
/// branch's own
/// moves through [`RunCtx::moving_the_run_branch`] ([`Worktree::land`],
/// [`Worktree::revert_on_base`], [`Worktree::reset_to`]).
///
/// A CONTENT step answers a [`worktree::StepError`]: the checkpoint commit
/// ([`Worktree::commit_checkpoint`]), the merge of the run branch into the unit's worktree
/// ([`Worktree::merge_into_worktree`], [`Worktree::accept_incoming`]) and a plan-stage landing's
/// cherry-pick ([`Worktree::cherry_pick_onto_run_branch`]). Its [`StepError::Refused`] is the
/// unit's own work in the way - a hook refusing the commit, a merge refused over the tree's
/// changes, conflict-marker text, a cherry-pick left in progress - and travels as the stage's
/// failure marked with [`CONTENT_REFUSAL_MARKER`]: a unit's stage charges it to the attempt it
/// ended ([`RunCtx::charge_refused_work`]), a plan landing's halt carries it, and every other
/// stage, and a step on the operator's regenerable paths ([`on_regenerable_paths`]), records it
/// as the base does (a lesson naming the unit from the wave's generic arm); the drive it ends
/// holds the run for the orchestrator ([`held_on_a_fault`]). Its
/// [`StepError::Unanswered`] is git not answering, a conductor fault like any lifecycle failure.
///
/// [`StepError::Refused`]: worktree::StepError::Refused
/// [`StepError::Unanswered`]: worktree::StepError::Unanswered
fn git_step<T, E: Into<worktree::StepError>>(step: Result<T, E>) -> Result<T, Error> {
    step.map_err(|e| match e.into() {
        worktree::StepError::Unanswered(fault) => marked(GIT_STEP_MARKER, fault),
        refused => marked(CONTENT_REFUSAL_MARKER, refused),
    })
}

/// The branch the checkout at `repo` holds, `None` for a repo-less run or a detached HEAD; a
/// HEAD git cannot read is a git step's halt ([`git_step`]).
fn checkout_branch(repo: &str) -> Result<Option<String>, Error> {
    if repo.is_empty() {
        return Ok(None);
    }
    git_step(worktree::current_branch(repo))
}

/// The sentinel a CONTENT STEP'S REFUSAL embeds in its error ([`git_step`]): git refused a step
/// the unit's own work stands in (a checkpoint commit, the merge of the run branch into its
/// worktree), or rigger's own guard refused it before git ran. A unit's stage that ends on it,
/// with no halt marker beside it, is charged the attempt it ended and retried
/// ([`RunCtx::charge_refused_work`]); no reader sees it ([`without_halt_markers`]).
const CONTENT_REFUSAL_MARKER: &str = "\u{1}rigger:content-refusal\u{1}";

/// The sentinel the error of a unit charged for a content step's refusal carries
/// ([`RunCtx::charge_refused_work`]): the drive it ends holds the run on
/// [`UNIT_WORK_REFUSED`](rigger_domain::agent::UNIT_WORK_REFUSED), whose release retries the
/// unit ([`held_on_a_fault`]).
const UNIT_RETRY_MARKER: &str = "\u{1}rigger:unit-retry\u{1}";

/// `text` without the [`CONTENT_REFUSAL_MARKER`] and the [`UNIT_RETRY_MARKER`]: what a lesson
/// and the operator read.
fn without_refusal_markers(text: &str) -> String {
    text.replace(CONTENT_REFUSAL_MARKER, "")
        .replace(UNIT_RETRY_MARKER, "")
}

/// A content step on the operator's REGENERABLE paths (`workflow.regenerate`): the placeholder
/// resolution of a conflicted one ([`Worktree::accept_incoming`]) and the commit of the
/// regenerated tree. Each handles the operator's generated output by the conductor's own rule,
/// a catch-up commit even after the unit's work has landed, so another attempt of the unit
/// cannot change what refused it: its refusal is no attempt of the unit's, and holds the run
/// uncharged, its lesson kept.
fn on_regenerable_paths<T>(step: Result<T, Error>) -> Result<T, Error> {
    step.map_err(|e| Error(without_refusal_markers(&e.0)))
}

/// Whether `e` is a content step's refusal of a unit's own work and nothing else: it carries the
/// [`CONTENT_REFUSAL_MARKER`] and no halt wraps it (a plan landing's, which holds the run
/// uncharged).
fn refused_unit_work(e: &Error) -> bool {
    carries_marker(e, CONTENT_REFUSAL_MARKER) && !HALT_MARKERS.iter().any(|m| carries_marker(e, m))
}

/// Git's refusal `e` ([`refused_unit_work`]) as a failure record carries it: every marker
/// stripped, so the next prompt reads git's own words.
fn refusal_text(e: &Error) -> String {
    without_halt_markers(Error(strip_failure_marker(e))).0
}

/// The halt sentinels [`run_wave`](RunCtx::run_wave) routes through its ONE no-lesson halt arm:
/// each marks an infrastructure or configuration fault that halts the step loudly, with the
/// marker stripped from the operator's message, while charging the unit no attempt (no
/// `UnitFailed`, no `UnitEscalated`) and recording no per-unit lesson that would misattribute
/// the fault to the unit. A new halt joins this list; it never grows an arm of its own.
const HALT_MARKERS: [&str; 8] = [
    DEGENERATE_MARKER,
    MISMATCH_MARKER,
    PLAN_LANDING_MARKER,
    LAND_REFUSED_MARKER,
    INFRA_MARKER,
    PROBE_FAULT_MARKER,
    GIT_STEP_MARKER,
    SPAWN_CRASH_MARKER,
];

/// `e` with every [`HALT_MARKERS`] sentinel stripped, and the refusal markers a halt can wrap
/// ([`without_refusal_markers`]): the operator's message a halt reaches `conductor::run`'s caller
/// with, from the wave's halt arm, the deferred gates and the run's fault hold
/// ([`held_on_a_fault`]) alike.
fn without_halt_markers(e: Error) -> Error {
    Error(without_refusal_markers(
        &HALT_MARKERS.iter().fold(e.0, |msg, m| msg.replace(m, "")),
    ))
}

/// The sentinel an INFRA HALT embeds in its error so [`run_wave`](RunCtx::run_wave) routes it
/// through its halt arm over [`HALT_MARKERS`]: a fault of the infrastructure the unit's stage
/// runs on, which no attempt of the unit caused, so the step halts loudly with no lesson naming
/// the unit and no attempt charged. A unit's stage that failed on infrastructure more times
/// than the taxonomy's infra limit allows ([`failure::Taxonomy::infra_limit`], F3) carries it,
/// and so does every [`infra_fault`].
const INFRA_MARKER: &str = "\u{1}rigger:infra-halt\u{1}";

/// `fault` as an infra halt ([`INFRA_MARKER`]): the isolation guard refusing a reviewer's or a
/// conflict resolver's working directory, the run branch moving under every landing pass, or
/// the store failing a read or a write of the run, or holding a record of it the run cannot
/// read. Its text, the marker stripped, is the text the fault had unmarked, so the run's fault
/// hold reads the same detail.
fn infra_fault(fault: impl std::fmt::Display) -> Error {
    marked(INFRA_MARKER, fault)
}

/// The [`infra_fault`] an append of the run's keyed events returns when it wrote `lost` fewer of
/// them than the `handed` it was handed ([`RunCtx::emit_keyed_together`]).
fn keyed_events_lost(lost: usize, handed: usize) -> Error {
    infra_fault(fault_text(
        format!("an append of this run's keyed events on {STREAM:?} recorded only some of them"),
        format!("{lost} of the {handed} it was handed were not recorded"),
    ))
}

/// The sentinel a sdet-author or review-tier spawn crash embeds in its error: a spawn error that
/// is no park and no refused record (and, for the sdet-author, its opts
/// guard's error too), or a review round whose window ends with a recorded spawn error among its
/// spawns ([`RunCtx::run_reviewer`]). The single lane ([`RunCtx::run_single_stage`]) reads it through
/// [`infra_crash`] as an outage of the unit's stage and reruns the stage uncharged under the F3
/// infra retry ([`CAUSE_INFRA_SPAWN`]), as it does an implementer crash. A conflict-resolver round
/// a store fault ended before its launch returns it too, and the single lane's integrate doors
/// ([`RunCtx::integrate_under_infra_retry`]) rerun the merge under the same retry. A speculation
/// candidate's sdet-author crash loses the lane ([`LaneError::Failed`]), as a crashed author's
/// does, unless a store fault ended it before its launch, whose mark the crash keeps
/// ([`spawn_crash_of`]), so the drive ends on it, held ([`LaneError::Fault`]). Every other caller
/// (a standalone review stage, the plan-critique gate) has no infra retry, so the crash reaches
/// the wave or the run as a halt over [`HALT_MARKERS`]: an outage of the spawn, never the unit's
/// work, so no lesson names the unit, and the marker is stripped from the operator's message.
const SPAWN_CRASH_MARKER: &str = "\u{1}rigger:spawn-crashed\u{1}";

/// The error a sdet-author or review-tier spawn crash returns: `message` marked with
/// [`SPAWN_CRASH_MARKER`], every halt marker inside it stripped, so a crash's text (the F3
/// evidence the single lane records, an operator's message) carries none: the sdet-author's
/// crash may wrap its opts guard's [`infra_fault`].
fn spawn_crash(message: String) -> Error {
    marked(SPAWN_CRASH_MARKER, without_halt_markers(Error(message)).0)
}

/// The stage error `who`'s spawn error `e` in stage `stage` reads as, its failure class stripped:
/// the sdet author's, a review tier's or the conflict resolver's. The stage and `who` are its
/// first line, the error's own words (an exit status, a signal, a stream's last words) below.
fn spawn_failed(stage: &str, who: &str, e: &Error) -> String {
    fault_text(
        format!("stage {stage:?} {who} failed"),
        strip_failure_marker(e),
    )
}

/// The [`spawn_crash`] `who`'s spawn error `e` in stage `stage` returns ([`spawn_failed`]): the
/// sdet author's or the conflict resolver's. One a store fault ended before its launch
/// ([`is_store_fault`]) keeps that mark ahead of the crash's, so a caller with no infra retry,
/// a speculation lane, holds the run on it as the fault no lane made it is.
fn spawn_crash_of(stage: &str, who: &str, e: &Error) -> Error {
    let crash = spawn_crash(spawn_failed(stage, who, e));
    if is_store_fault(e) {
        store_fault(crash)
    } else {
        crash
    }
}

/// A sdet seam or review result split for the single lane: `Ok(Err(crash))` when it carries the
/// [`SPAWN_CRASH_MARKER`], `crash` its message with that marker and a store fault's
/// ([`spawn_crash_of`]) stripped so the F3 evidence names it, and every other result as it was.
fn infra_crash<T>(r: Result<T, Error>) -> Result<Result<T, String>, Error> {
    match r {
        Err(e) if carries_marker(&e, SPAWN_CRASH_MARKER) => Ok(Err(strip_failure_marker(&Error(
            e.0.replace(SPAWN_CRASH_MARKER, ""),
        )))),
        r => r.map(Ok),
    }
}

/// The `UnitStatus` token of an infra RERUN mark (F3): a unit's stage failed on
/// infrastructure at `(attempt, ordinal)` and was not charged. Keyed by [`infra_mark_key`].
/// Like [`STATUS_REVIEW_ROUND_START`] it is deliberately NOT a [`ledger::Status`] variant, so
/// the ledger fold keeps the unit's lifecycle status and only merges the mark's evidence;
/// the count of these marks at the unit's attempt is the next rerun's retry ordinal
/// ([`InfraRetries::recorded`]).
const STATUS_INFRA_RETRY: &str = "infra-retry";

/// The `UnitStatus` token of an INFRA HALT mark (F3): the infra rerun at `(attempt, ordinal)`
/// reached the taxonomy's infra limit and the step halted. Not a [`ledger::Status`] variant,
/// exactly like [`STATUS_INFRA_RETRY`].
const STATUS_INFRA_HALT: &str = "infra-halt";

/// The replay key of an infra mark ([`STATUS_INFRA_RETRY`] / [`STATUS_INFRA_HALT`]) for the
/// stage run of `unit` at `attempt` under retry `ordinal`, so a re-step re-appends it once.
fn infra_mark_key(unit: &str, status: &str, attempt: u32, ordinal: u32) -> String {
    format!("{unit}/{status}#{attempt}~{ordinal}")
}

/// The halt error a unit's stage returns once its infra reruns reach the taxonomy's infra
/// limit (F3): it carries [`INFRA_MARKER`] for [`run_wave`](RunCtx::run_wave)'s halt arm and,
/// once the marker is stripped, reads `infra: ` and the unit, the cause and the attempt, the
/// last outage's `evidence` below.
fn infra_halt(unit: &str, attempt: u32, cause: &str, evidence: &str) -> Error {
    Error(fault_text(
        format!(
            "{INFRA_MARKER}infra: unit {unit:?} failed on infrastructure ({cause}) at attempt \
             {attempt} past the failure taxonomy's infra limit, so the step halts and the unit is \
             charged no attempt; fix the outage and re-run - the unit resumes at the same attempt \
             with a fresh bound"
        ),
        evidence,
    ))
}

/// The halt error a unit's stage returns once its infra reruns reach the taxonomy's infra limit
/// on an author's missed handover ([`CAUSE_INFRA_HANDOVER`]): [`infra_halt`]'s shape, naming the
/// handover, how many `misses` the bound counted, and what the infra-retry marks hold to tell a
/// refused tool call from a session that stopped or printed a last line of its own.
fn handover_halt(unit: &str, attempt: u32, misses: u32, evidence: &str) -> Error {
    let times = if misses == 1 { "time" } else { "times" };
    Error(fault_text(
        format!(
            "{INFRA_MARKER}infra: unit {unit:?}'s author session ended without its hand-over line \
             ({AUTHOR_HANDOVER_LINE}) at attempt {attempt}, past the failure taxonomy's infra \
             limit, so the step halts and the unit is charged no attempt"
        ),
        format!(
            "It ended so {misses} {times}. Each infra-retry mark records the session's last line \
             and its permission denials: denials mean a tool call the session needed was refused, \
             so grant it; none mean the session stopped early or printed a last line of its own, \
             so check the author persona asks for no final line. Then re-run: the unit resumes at \
             the same attempt with a fresh bound.\n{evidence}"
        ),
    ))
}

/// A unit's infra reruns at one attempt (F3), folded from its [`STATUS_INFRA_RETRY`] and
/// [`STATUS_INFRA_HALT`] marks so a later conductor process over the run resumes the same counts -
/// log-carried, never process state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InfraRetries {
    /// The retry ordinal the stage's next run carries: one per infra rerun already recorded
    /// at this attempt. It picks the implementer's retry id ([`implementer_retry`]), the gate
    /// keys' suffix ([`gate_key`]) and the reviewers' retry window ([`review_retry_window`]),
    /// so a rerun is fresh work that never replays the run the outage spoiled.
    ordinal: u32,
    /// The infra reruns recorded since this attempt's latest infra halt: the count the
    /// taxonomy's infra limit bounds. A halt resets it, so a relaunch after the outage gets a
    /// fresh bound while the ordinal keeps counting past every spoiled run.
    since_halt: u32,
    /// The reruns since this attempt's latest infra halt that an author's missed handover
    /// caused (marks naming the missed spawn, [`META_SPAWN`]): the count a handover halt
    /// ([`handover_halt`]) names.
    misses: u32,
}

impl InfraRetries {
    /// The reruns and halts `unit` recorded at `attempt` in `events` (this run's log), folded
    /// in log order.
    fn recorded(events: &[Event], unit: &str, attempt: u32) -> Self {
        unit_status_marks(events, unit, &[STATUS_INFRA_RETRY, STATUS_INFRA_HALT])
            .filter(|(_, at, _)| *at == u64::from(attempt))
            .fold(Self::default(), |infra, (status, _, e)| {
                infra.after(status, e.meta.contains_key(META_SPAWN))
            })
    }

    /// The state after one more infra mark of `status`, `missed` when it records an author's
    /// missed handover: a rerun ([`STATUS_INFRA_RETRY`]) advances both counts and, when
    /// `missed`, the misses; a halt ([`STATUS_INFRA_HALT`]) restarts the bound and the misses
    /// and keeps the ordinal. The one transition the log fold and the live rerun both apply, so
    /// the two can never disagree on the next ordinal.
    fn after(self, status: &str, missed: bool) -> Self {
        if status == STATUS_INFRA_RETRY {
            InfraRetries {
                ordinal: self.ordinal + 1,
                since_halt: self.since_halt + 1,
                misses: self.misses + u32::from(missed),
            }
        } else {
            InfraRetries {
                since_halt: 0,
                misses: 0,
                ..self
            }
        }
    }

    /// Whether the infra failure of the run at this state halts rather than reruns: the
    /// reruns recorded since the latest halt reached the taxonomy's infra `limit`.
    fn exhausted(self, limit: u32) -> bool {
        self.since_halt >= limit
    }
}

/// The conductor's injected interfaces.
pub struct Deps<'a> {
    pub store: &'a dyn EventStore,
    pub driver: &'a dyn AgentDriver,
    pub gates: &'a dyn gate::Runner,
    /// A git repo to isolate each agent in via a throwaway worktree; empty
    /// disables isolation (the agent runs in the current directory).
    pub repo: String,
    /// The branch the run integrates onto, named by the command that anchored the run and
    /// checked it out at [`Deps::repo`]; None for a run with no repo. Every move of the run
    /// branch first checks the checkout still holds it ([`RunCtx::moving_the_run_branch`]), so a
    /// run over a repo that names none moves nothing.
    pub run_branch: Option<String>,
    /// Grounds each agent before it runs; None grounds nothing.
    pub grounder: Option<&'a dyn Grounder>,
    /// The record graph the run folds its events into; None folds nothing.
    pub graph: Option<&'a dyn RecordFold>,
    /// Opens the context graph each grounding read reads, once per read so it follows the code
    /// store as merges advance it; a read that also grounds reads the one head it opens in both.
    /// None reads nothing.
    pub context: Option<&'a dyn OpenGraph>,
    /// The spec's acceptance criteria; when non-empty the coverage gate refuses a
    /// run unless every criterion is covered by a stage.
    pub criteria: Vec<String>,
    /// Where the run says what the operator must hear that is not an event: a fold into the
    /// wired graph it could not make. The composition root wires it to stderr.
    pub log: &'a (dyn Fn(&str) + Sync),
    /// THE ONE EMIT GUARD every emit surface runs: judges an event an agent's spawn emits, built
    /// with its stamps, against the store BEFORE it is appended, answering why it refuses one;
    /// its home's doc is the one list of what it refuses. Injected because
    /// its home, the graph adapter's `contextgraph::check_emit`, is a crate the conductor may not
    /// name (the dependency direction the boundary audit enforces): the composition root binds it.
    pub check_emit: &'a EmitGuard,
    /// The host values every spawn of the run carries, filled by the command that built these
    /// deps as [`SpawnHost`]'s doc states, and only read here.
    pub spawn_host: SpawnHost,
    /// The project's code store, advanced to the landed tip right after every landed merge;
    /// None advances nothing. Injected because the store is an adapter the conductor may not
    /// name: the composition root binds it to the run's operator checkout.
    pub code_store: Option<&'a dyn AdvanceCodeStore>,
}

/// The emit guard's shape ([`Deps::check_emit`]): the store an event would land in, the stream,
/// and the event as built with its stamps, answering why it is refused.
pub type EmitGuard = dyn Fn(&dyn EventStore, &str, &Event) -> Result<(), String> + Sync;

impl<'a> Deps<'a> {
    /// The store every event the run appends goes through: [`Deps::store`], folding each append
    /// into [`Deps::graph`] after it is on the log and saying through [`Deps::log`] a fold it could
    /// not make - the one folding store every other writer of a verb uses too.
    fn folding(
        &self,
    ) -> crate::ingest::FoldingStore<
        'a,
        impl Fn() -> Result<&'a dyn RecordFold, contextgraph::Error> + Send + Sync + 'a,
    > {
        crate::ingest::folding_into(self.store, self.graph, self.log)
    }
}

#[derive(Deserialize)]
struct UnitProposed {
    id: String,
    #[serde(default)]
    agent: String,
    #[serde(default)]
    needs: Vec<String>,
    /// The spec criterion the proposed unit serves. The planner emits it as
    /// `criterion` (the `render_plan_protocol` shape); `coverage` is accepted as an alias so a
    /// hand-authored proposal using the stage `coverage` vocabulary still maps.
    #[serde(default, alias = "criterion")]
    coverage: String,
    #[serde(default)]
    gates: Vec<String>,
    /// The STABLE id of the baseline criterion this proposal serves (spec 18 §3.3),
    /// echoed from the id `render_plan_protocol` shows next to each criterion. The criteria are
    /// displayed as `- [<id>] <text>`, so the surrounding display brackets are stripped
    /// ([`normalize_criterion_id`]) before matching - a compliant echo resolves whether
    /// or not it kept the brackets. When it matches a baseline's
    /// [`Stage::criterion_id`](crate::config::Stage::criterion_id), `harvest_proposed`
    /// resolves the proposal to that criterion and supersedes its baseline even when
    /// `coverage` was PARAPHRASED. Empty for a hand-authored proposal or a genuinely-new
    /// sub-unit that maps to no criterion (which then still runs, but records a visible
    /// `unmatched-proposal` signal).
    #[serde(default)]
    criterion_id: String,
    /// The identity of the PLANNING EPISODE that emitted this proposal (spec 72,
    /// PLAN-EPISODE IDENTITY - the load-bearing decision): one planner pass (an initial
    /// plan or a plan-critique reject's re-plan) is one episode, and this is additive
    /// and `serde(default)` so every pre-existing logged `UnitProposed` (which never
    /// carried it) deserializes to the empty string - the LEGACY episode a later unit
    /// gives back-compat meaning to. Two proposals sharing one non-empty value are
    /// SIBLINGS (from the same planning pass, e.g. a real split across two criteria, or
    /// two units both citing the same criterion); a proposal whose episode is LATER (by
    /// the log order of the episodes' first events - `harvest_proposed` derives the
    /// order, this field carries only the raw identity) supersedes an EARLIER episode's
    /// owner of the same criterion. A conforming value is anything log-unique per
    /// planner pass; where it is computed is free (the planner spawn's own deterministic
    /// id is the natural choice) - that it is PERSISTED ON THE EVENT is not.
    #[serde(default)]
    episode: String,
    /// What the planner chose the unit's agents to run at, read by [`RunAt::read_map`]. Kept as
    /// raw JSON so a malformed choice never costs its proposal.
    #[serde(default)]
    run_at: Value,
}

/// Who a choice is by ([`RunAt::by`]) when the proposal stating it carries no spawn stamp.
const PROPOSAL_CHOOSER: &str = "proposal";

/// The replayable TRAJECTORY of a completed run (spec 13, unit 2 - trajectory replay/eval):
/// the events recording what the WORLD did during the run - each agent's recorded
/// [`SpawnResult`](spawn::TYPE_SPAWN_RESULT) (the OUTPUT the [`ReplayDriver`] answers a
/// spawn from) and each gate's recorded [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT)
/// (the pass/fail [`run_gates`](RunCtx::run_gates) replays) - and NOTHING the conductor
/// DERIVES from the config (unit lifecycle, review routing, escalation, decisions).
///
/// Re-driving exactly these under a CANDIDATE config in an isolated namespace lets the
/// conductor re-derive the run's SHAPE (which stages, which review tier, which gates it
/// reaches) over the SAME agent behaviour and gate outcomes - so a config
/// edit's effect on first-pass yield / escalation / review is measurable against the
/// recorded baseline without re-running a live campaign. A spawn the candidate config
/// introduces that the trajectory never recorded simply parks (no answer to replay), so
/// the re-drive honestly stops where the recorded behaviour runs out rather than
/// fabricating one.
///
/// Each event is cloned with its run-scoping [`crate::run::META_RUN_ID`] stamp stripped:
/// the caller seeds these AFTER a fresh `RunStarted` for the candidate criteria, so run
/// scoping is by that boundary's POSITION ([`crate::run::current_run`]) and a stale
/// foreign run id on a seeded input would only mislead a reader. Every other stamp is
/// preserved - crucially the gate-verdict replay key ([`META_REPLAY_KEY`]) so the re-drive
/// REPLAYS the recorded verdict rather than re-running the gate command. Order is
/// preserved (the stream is already in append order).
pub fn replay_trajectory(baseline: &[Event]) -> Vec<Event> {
    baseline
        .iter()
        .filter(|e| {
            e.type_ == spawn::TYPE_SPAWN_RESULT || e.type_ == contextgraph::TYPE_GATE_VERDICT
        })
        .map(|e| {
            let mut e = e.clone();
            e.meta.remove(crate::run::META_RUN_ID);
            e
        })
        .collect()
}

/// Run executes the workflow and returns the final run state, projected from the
/// events it emitted. Independent stages run concurrently in waves. It signs the gate verdicts it
/// records under a key it makes now and serves no gate requests ([`run_serving`]).
pub fn run(cfg: &Config, deps: &Deps) -> Result<RunState, Error> {
    run_serving(cfg, deps, VerdictKey::generate()?, None)
}

/// [`run`] signing every gate verdict it records under `verdict_key`, the key this driver process
/// made when it started (signed verdicts), and, when `channel` is given, answering each
/// `rigger gate <id>` request it carries for as long as the run drives, spawns included
/// ([`RunCtx::answer_gate_request`]). The channel is closed when the run returns, however it
/// returns. A run that ends on any error but a park after its workflow validates, a fault
/// beginning or adopting the run included, holds the run first ([`held_on_a_fault`]), for the
/// orchestrator to resolve.
pub fn run_serving(
    cfg: &Config,
    deps: &Deps,
    verdict_key: VerdictKey,
    channel: Option<&dyn GateChannel>,
) -> Result<RunState, Error> {
    validate_acyclic(&cfg.workflow.stages)?;

    // Run scoping (spec 06, unit 1 - Gap 11). Begin the run - or adopt the one already
    // in flight for these criteria - BEFORE reading any prior state, so the boundary is
    // in the log and every fold below scopes to it. A fresh campaign mints a new
    // `RunStarted`; a resume/idle/replay over the same criteria adopts the existing run
    // and appends nothing. The run id then rides every event this process emits. A minted
    // boundary is folded like every other event the run appends. A store fault that stops the
    // run's start is held like a fault of its drive.
    crate::run_store::ensure_started(&deps.folding(), &deps.criteria)
        .map_err(Error::from)
        .and_then(|run_id| drive(cfg, deps, verdict_key, channel, run_id))
        .map_err(|e| held_on_a_fault(deps, e))
}

/// THE CONDUCTOR'S FAULT HOLD: hold the run on `e`, a fault of the conductor's own that ended the
/// run's start or its drive, before the run returns it ([`crate::run_store::hold_on_a_fault`], the fault's
/// text with its class marker stripped): for the orchestrator first, for a person when the same
/// fault recurs after a release in the same run. `rigger status` and `rigger watch` name it with
/// whoever resolves it, no probe ends it, and `rigger release` continues the run. It is the one home of every error a begun run's drive returns: each
/// [`HALT_MARKERS`] halt (a plan landing, a verdict-channel mismatch, a degenerate reviewer, an
/// outage past the infra limit, a failed guard probe, a failed git step, a refused landing) and
/// every other, a content step git refused included, but a park ([`is_parked`]), whatever parked
/// a spawn left its own hold standing: a drive that ends on an error and is neither held nor
/// relaunched reaches nobody. A unit charged for git refusing its own work
/// ([`UNIT_RETRY_MARKER`]) is held on [`UNIT_WORK_REFUSED`](rigger_domain::agent::UNIT_WORK_REFUSED)
/// instead, whose release retries it. A hold it cannot write is said through [`Deps::log`] in
/// one line: the run stopped, and its hold could not be recorded. Either way it returns the text
/// it holds: `e` with every [`HALT_MARKERS`] sentinel stripped ([`without_halt_markers`]) and its
/// class marker after them ([`strip_failure_marker`]), so neither the hold nor the operator's
/// message carries one, whichever path the halt reached here by.
fn held_on_a_fault(deps: &Deps, e: Error) -> Error {
    if is_parked(&e) {
        return e;
    }
    let retries_a_unit = carries_marker(&e, UNIT_RETRY_MARKER);
    let e = without_halt_markers(e);
    let fault = strip_failure_marker(&e);
    let held = if retries_a_unit {
        crate::run_store::hold_on_refused_unit_work(&deps.folding(), &fault)
    } else {
        crate::run_store::hold_on_a_fault(&deps.folding(), &fault)
    };
    if let Err(write) = held {
        (deps.log)(&format!(
            "rigger run: the run stopped, and its hold could not be recorded ({write}). \
             The fault: {fault}"
        ));
    }
    Error(fault)
}

/// [`run_serving`]'s drive of `run_id`, the run it began or adopted: the resume by replay, the
/// waves, the deferred gates and the run's settled state.
fn drive(
    cfg: &Config,
    deps: &Deps,
    verdict_key: VerdictKey,
    channel: Option<&dyn GateChannel>,
    run_id: String,
) -> Result<RunState, Error> {
    // Resume by replay (§4.2): seed integrated/terminal from the existing log so a
    // crashed or re-run conductor skips work that already landed instead of
    // re-spawning every agent from scratch. Only the CURRENT run's slice is folded
    // (`crate::run::current_run`): a prior run's non-terminal residue sits before this
    // run's `RunStarted` and so can never seed ready work (the Gap 11 zombie fix), while
    // its decisions/findings stay visible as memory through the whole-stream graph.
    let (prior_events, _) = crate::run::read::read_current_run(deps.store, STREAM)?;
    let prior_events = prior_events.as_slice();
    let prior = ledger::project(prior_events).map_err(|e| Error(e.to_string()))?;
    // Replay idempotency (spec 04, criterion 4): seed the replay-key set from the prior
    // log's [`META_REPLAY_KEY`] metadata so a step re-running the conductor over recorded
    // history re-appends none of the keyed unit-lifecycle events it already emitted, and
    // re-reaching an already-run gate replays its recorded verdict.
    //
    // The set holds RUN-SCOPED keys only: unit lifecycle, gate verdicts, breaker trips - every
    // key whose recurrence is a property of THIS run. It is seeded from the current run's slice,
    // so a prior run's residue can never suppress this run's own keyed emit (the Gap 11 zombie
    // boundary). Perception is never seeded (spec 107): the type test comes first
    // ([`crate::replay_keys::ReplayKeys::seeded`]), so neither a derived event's key nor a ledger
    // entry's enters the set even if it looks like a lifecycle key, and the ingest sink asks no
    // key set what to record - it asks the store and the graph for each batch
    // ([`crate::ingest::entry_of_batch`]). `prior_events` is the read of the run this function
    // already took - no extra store round-trip.
    let replayed_keys = crate::replay_keys::ReplayKeys::seeded(prior_events);
    // Gate-verdict replay cache (finding arch-gate-verdict-redundant-scan): seed the
    // key -> (pass, evidence) map ONCE here from the same prior log, so re-reaching an
    // already-run inline/deferred gate replays its verdict via an O(1) map lookup rather
    // than re-scanning the whole stream per gate per step. Only keyed GateVerdict events
    // (the gate runs) carry a replay key; the legacy per-file artifact verdicts older logs
    // hold do not, so they never seed a gate-run key.
    // Each entry notes whether its MAC verifies under this process's key, so a frontier pass an
    // earlier process recorded is told from one this process can vouch for (signed verdicts).
    let gate_verdicts: HashMap<String, RecordedVerdict> = prior_events
        .iter()
        .filter(|e| e.type_ == contextgraph::TYPE_GATE_VERDICT)
        .filter_map(|e| {
            let key = e.meta.get(META_REPLAY_KEY)?.clone();
            let v: GateVerdictData = serde_json::from_slice(&e.data).ok()?;
            v.settled
                .is_empty()
                .then(|| (key, RecordedVerdict::of(&verdict_key, e, v)))
        })
        .collect();
    // Content-address cache (spec 12, unit 1): `input_digest -> (position, unit)` of the greens
    // this process can vouch for, so a fresh gate whose command + commit-sha digest matches is
    // answered as a logged cache-hit citing that position. It starts empty: a prior process's
    // green is signed under a key this process never held (signed verdicts). It joins what the
    // stream gains after this read before each lookup ([`GreenDigests::join`]).
    let green_digests = GreenDigests::after(prior_events);
    // Compensation replay state (spec 12, unit 4): the integrating commits a PRIOR step
    // already reverted (so a resume never re-reverts them - the reverse gear is
    // replay-deterministic over the log) and the contradiction fed back to each re-entered
    // unit (so its resumed first attempt is still prompted with the specific contradiction).
    // Both recovered from the `UnitFailed` events a compensation stamped: [`META_COMPENSATED`]
    // names the reverted commits, [`META_CONTRADICTION`] the reason. An already-re-integrated
    // unit is terminal and never reads its feedback, so seeding the last one per unit is safe.
    let mut compensated_commits: HashSet<String> = HashSet::new();
    let mut compensation_feedback: HashMap<String, String> = HashMap::new();
    for e in prior_events
        .iter()
        .filter(|e| e.type_ == ledger::TYPE_UNIT_FAILED)
    {
        if let Some(list) = e.meta.get(META_COMPENSATED) {
            for c in list.split(',').filter(|s| !s.is_empty()) {
                compensated_commits.insert(c.to_string());
            }
        }
        if let Some(reason) = e.meta.get(META_CONTRADICTION) {
            if let Ok(v) = serde_json::from_slice::<Value>(&e.data) {
                if let Some(id) = v.get("id").and_then(Value::as_str) {
                    compensation_feedback.insert(id.to_string(), reason.clone());
                }
            }
        }
    }
    // Crash-resume recovery of the reverse gear (spec 12, unit 4): re-derive any compensation
    // that was durably QUEUED (a review named the target) but never DRAINED (its rollback did
    // not complete) in a prior window, so a resume re-drives it. Empty on a fresh run and on a
    // resume of a fully-drained run. Seeds the in-memory queue below; the pre-loop drain then
    // reverts them before the first wave re-schedules the re-entered units.
    let pending_compensations = pending_compensations_from_log(prior_events);
    // Crash-resume recovery of the integrate-conflict regenerate ledger (spec 88, criterion
    // 1 round 2): re-derive which regenerable paths any in-progress conflict episode has
    // already placeholder-staged, so a resumed process still regenerates them for real even
    // though the worktree alone (after the implementer's own commit finalized the merge) now
    // looks entirely clean. Empty on a fresh run and on a resume with no such episode pending.
    let conflict_regenerate_pending = conflict_regenerate_pending_from_log(prior_events);
    // Round 4 fix (`RunCtx::integrate_attempted`'s own doc): durable proof a unit's integrate
    // door was already reached in a prior window, so a Reviewed unit whose branch now reads
    // `tip == base` (already fast-forward-landed, not merely never-committed) still resumes at
    // the integrate door instead of restarting from implement.
    let integrate_attempted = integrate_attempted_from_log(prior_events);
    // Round 4 fix (`RunCtx::pending_landing`'s own doc): a landing-intent durably recorded
    // with no matching landed record yet - `Worktree::land` may have already fast-forwarded
    // the run branch onto the unit's own tip before this process crashed.
    // Spec 103, criterion 3 (RE-GATE WHAT LANDED): every durably-recorded landing, kept
    // even after `pending_landing` stops tracking it, so a resumed call can still tell a
    // real, already-landed merge apart from a unit that never landed anything at all.
    let (pending_landing, landed) = landings_from_log(prior_events);

    // The RunCtx is created BEFORE the coverage check so a coverage gap can be
    // flagged as a spec defect through the event log (item 2 / §4.4) instead of
    // returning a bare error with no audit trail. It carries the per-unit prior
    // status (resume-continuity): a non-integrated unit that ran in a prior window
    // CONTINUES from its recorded phase (skip re-implement when its code already
    // exists on its branch, skip re-review when already approved) rather than
    // restarting from implement.
    let prior_status: HashMap<String, ledger::Status> = prior
        .units
        .values()
        .map(|u| (u.id.clone(), u.status))
        .collect();
    // A unit that FAILED in a prior window (but did not escalate) carries its folded
    // attempt count here, so a resumed run CONTINUES its bounded remediation from that
    // count rather than restarting at 0 - attempts accumulate across windows and the
    // unit escalates at the configured `max_retries` bound TOTAL, not per-window forever.
    let prior_attempts: HashMap<String, u32> = prior
        .units
        .values()
        .filter(|u| u.attempts > 0)
        .map(|u| (u.id.clone(), u.attempts))
        .collect();
    // Spec 88, criterion 3 (ESCALATION RESUMES): seed the per-unit remediation-bound
    // override from the prior log's folded `UnitResumed` grants, mirroring
    // `prior_attempts`' own seeding - both are run-start snapshots of the SAME fold.
    let prior_resume_bound: HashMap<String, u32> = prior
        .units
        .values()
        .filter(|u| u.resume_bound > 0)
        .map(|u| (u.id.clone(), u.resume_bound))
        .collect();
    // Gap 61: each unit's latest failure specifics from the SAME fold, so a unit this
    // process re-enters is prompted with the failure the log recorded, not a blank.
    let prior_failure: HashMap<String, PriorFailure> = prior
        .units
        .values()
        .map(|u| (u.id.clone(), PriorFailure::logged(u)))
        .collect();
    // Each unit's recorded keeps from the SAME fold, so the unit's landing removes them.
    let prior_keeps: HashMap<String, Vec<ledger::Kept>> = prior
        .units
        .values()
        .filter(|u| !u.keeps.is_empty())
        .map(|u| (u.id.clone(), u.keeps.clone()))
        .collect();
    // What each unit's rejects chose from the SAME fold, so a unit this process re-enters runs
    // at the choice the log recorded.
    let rechosen: HashMap<String, RunAtMap> = prior
        .units
        .values()
        .map(|u| (u.id.clone(), u.run_at.clone()))
        .collect();
    let ctx = RunCtx {
        cfg,
        deps,
        run_id,
        gate_tracker: Mutex::new(HashMap::new()),
        integrate_mu: Mutex::new(()),
        parked: std::sync::atomic::AtomicBool::new(false),
        manual_review: std::sync::atomic::AtomicBool::new(false),
        prior_status,
        prior_attempts,
        prior_resume_bound,
        prior_failure,
        prior_keeps,
        replayed_keys,
        gate_verdicts: Mutex::new(gate_verdicts),
        green_digests,
        verdict_key,
        gate_address: channel.and_then(GateChannel::address),
        run_base: run_base_of(prior_events),
        settled: Mutex::new(settled_positions(prior_events)),
        live_units: Mutex::new(HashMap::new()),
        compensations: Mutex::new(pending_compensations),
        compensation_feedback: Mutex::new(compensation_feedback),
        rechosen: Mutex::new(rechosen),
        compensation_attempts: Mutex::new(HashMap::new()),
        compensated_commits: Mutex::new(compensated_commits),
        conflict_regenerate_pending: Mutex::new(conflict_regenerate_pending),
        integrate_attempted,
        pending_landing: Mutex::new(pending_landing),
        landed: Mutex::new(landed),
        // The failure taxonomy is built ONCE here from the same validated config the run
        // loads (its regexes were compiled and classes checked at `Config::validate`), so
        // every gate-failure classification this run makes reads one rule set.
        taxonomy: cfg
            .workflow
            .failure_taxonomy()
            .map_err(|e| Error(e.to_string()))?,
    };

    serving(&ctx, channel, || -> Result<RunState, Error> {
        let mut stages = cfg.workflow.stages.clone();
        let mut proposed: HashSet<String> = HashSet::new();
        let mut integrated: HashSet<String> = prior
            .units
            .values()
            .filter(|u| u.status == ledger::Status::Integrated)
            .map(|u| u.id.clone())
            .collect();
        let mut terminal: HashSet<String> = prior
            .units
            .values()
            .filter(|u| prior.is_terminal(&u.id))
            .map(|u| u.id.clone())
            .collect();
        // The wave-width bound's occupancy (spec 102, criterion 1): every unit that has
        // STARTED (it appears in the prior projection - a `UnitStarted` is already in the
        // log) but has not reached a terminal state is still occupying a slot. Seeded here,
        // from the SAME log-derived `prior` projection `integrated`/`terminal` already use,
        // so a resumed process after a crash counts a spawn still in flight instead of
        // starting from a false-empty process-local counter - see `run_wave`'s own doc
        // comment for the admission rule this seeds.
        let mut in_flight: HashSet<String> = prior
            .units
            .values()
            .filter(|u| !prior.is_terminal(&u.id))
            .map(|u| u.id.clone())
            .collect();

        // Deterministic decomposition baseline (§3.2): when the run is spec-driven
        // (`deps.criteria` non-empty), the conductor itself creates ONE implement unit per
        // acceptance criterion from the fan-out implement TEMPLATE, BEFORE any agent runs.
        // The template is a template, not a unit, so it is removed and the per-criterion
        // units replace it; each unit carries the criterion text as its `coverage`, so it
        // grounds on the real criterion and its UnitStarted records the real
        // spec_criterion - not the template's label, and never the `coverage: required`
        // bug. Each baseline unit `needs` the planner when one exists, so the planner runs
        // FIRST and refines this baseline (splitting a criterion, adding a sub-unit) via
        // UnitProposed. With no fan-out template the run synthesizes no baseline units and
        // falls back to the historical shape. The no-spec (empty criteria) path is
        // untouched: no template expansion, the workflow's own stages run as authored.
        // fanout_criteria (spec 91, criterion 1, rule 1; round 2 fix for
        // adj-u91c1-verdict-reject/arch-u91c1-fanout-members-orphans-a-superseded-baseline):
        // snapshot, at the exact moment the template is consumed, which CRITERION IDS
        // `baseline_units` synthesized units FOR - never the unit ids themselves. `stages`
        // entries are never pruned on integration (only the template above, and a
        // superseded owner below), and `harvest_proposed`'s supersede fold always stamps
        // the SAME criterion_id onto whichever unit replaces an owner (conductor.rs:10547
        // `criterion_id: resolved_criterion_id`) - so a criterion id always names EXACTLY
        // ONE live `stages` entry, whoever currently owns it. `ready_stages` resolves a
        // later stage's `needs: [<template name>]` by walking `stages` LIVE for each
        // criterion id's CURRENT owner and checking that unit's integration - never a
        // frozen unit-id set. A frozen unit-id snapshot (the round-1 shape) permanently
        // orphaned the needs edge the instant a planner supersede swapped which unit id
        // owned a criterion, because the old id could never appear in `integrated` again
        // and the snapshot was never patched; resolving by criterion id against the live
        // map sidesteps the staleness entirely - there is nothing to keep in sync.
        let mut fanout_criteria: HashMap<String, HashSet<String>> = HashMap::new();
        // The fan-out template's OWN gate list, captured at the exact moment it is consumed
        // (spec 103, criterion 2 - NO UNGATED FAN-OUT UNIT): the template stage itself is
        // removed from `stages` right below and never reappears, so this is the only point
        // that ever holds it. `assert_no_ungated_fanout_unit` reads it, keyed by template
        // name exactly like `fanout_criteria`, to tell "this template declared no gates" (a
        // legitimate authored ungated workflow) apart from "inheritance dropped the gates
        // this template declared" (the invariant violation).
        let mut fanout_template_gates: HashMap<String, Vec<String>> = HashMap::new();
        if !deps.criteria.is_empty() {
            if let Some(template_name) = first_stage_named(&stages, is_fan_out_template) {
                let template = stages.remove(&template_name).expect("template just found");
                let producer = first_stage_named(&stages, is_producer);
                let units = baseline_units(&template, &deps.criteria, producer.as_deref());
                fanout_criteria.insert(
                    template_name.clone(),
                    units
                        .iter()
                        .map(|(_, st)| st.criterion_id.clone())
                        .collect(),
                );
                fanout_template_gates.insert(template_name, template.gates.clone());
                for (name, unit) in units {
                    stages.entry(name).or_insert(unit);
                }
            }
        }

        // Branch-GC on resume (spec 38, criterion 1): reclaim the per-unit branch AND any
        // lingering worktree of every unit the PRIOR log already marks Integrated. A unit
        // integrated in an earlier window is seeded into `integrated` above and never
        // re-enters `run_stage`, so the in-window
        // post-integrate teardown never fires for it and its `rigger/u/<unit>` branch (and
        // a worktree a killed step left checked out on it) would otherwise accumulate
        // forever. This is the REPLAY half of the one branch-GC rule (integrated => no
        // branch, no worktree); the FRESH half is `run_stage`'s remove-then-delete when a
        // unit integrates in THIS window. Both drive the same ordered teardown (worktree
        // first, then the idempotent branch delete), so re-reaching this on a further
        // resume, with both already gone, re-reaches the same end state. An escalated (or
        // otherwise un-integrated) unit is NOT in the BRANCH/WORKTREE set, so its branch is
        // retained as evidence.
        //
        // `prior_events` (spec 83, criterion 1: THE FENCE) is passed through unchanged - it is
        // already the current-run-scoped slice (`crate::run::current_run` over the whole
        // stream) that `spawn_fence` reads. See `gc_integrated_branches`'s own doc comment for
        // why this reclaim authority consults the fence.
        ctx.gc_integrated_branches(&prior, prior_events);

        // Resume-safe dedup (the duplication fix, order-independent): fold any
        // ALREADY-EMITTED UnitProposed events from a PRIOR window and apply the
        // planner-supersedes-baseline dedup BEFORE the first wave can schedule anything.
        //
        // On a RESUME run the `plan` stage is already integrated (seeded into `integrated`
        // above), so its baselines are immediately ready - and `run_wave` would otherwise
        // run them in the FIRST iteration, BEFORE the bottom-of-loop `harvest_proposed`
        // folds the prior planner's proposals and supersedes the matching baselines. That
        // races a baseline to run as a DUPLICATE alongside the planner's unit for the same
        // criterion. Harvesting here, before any `run_wave`, makes the supersede hold on
        // resume regardless of scheduling order: a baseline whose criterion a prior
        // planner unit already cited is removed before it can be scheduled.
        //
        // On a FRESH run there are no UnitProposed events yet, so this is a no-op the first
        // time (the planner has not run); its proposals are harvested by the per-iteration
        // `harvest_proposed` below exactly as before. The `integrated`/`terminal` guards in
        // `harvest_proposed` keep a baseline whose work ended in a prior window in the DAG.
        ctx.harvest_proposed(&mut stages, &mut proposed, &mut integrated, &mut terminal)?;

        // Coverage gate (§3.2, §8). A planner (`produces`) stage DEFERS coverage to
        // after planning: it has no units yet, so we run the planning wave + harvest
        // the proposed units FIRST, then check coverage against the extended DAG.
        // A run with no planner checks coverage up front, before any agent runs.
        // The adversarial plan-critique gate (Unit 1, spec 10) releases the fan-out. A
        // workflow with no gate leaves it released, so the wave loop runs exactly as before.
        let mut fan_out_released = true;
        let mut gate_stopped = false;
        if has_producer(&stages) {
            // The plan-critique gate (if wired) is driven SYNCHRONOUSLY below, never through a
            // wave, so exclude it from the planning wave's ready set: on a resume where `plan`
            // already integrated, `ready_stages` would otherwise surface the gate (it needs
            // plan) and `run_wave` would run it through the wrong path (`run_single_stage`).
            let gate = critique_gate_name(&stages);
            let frontier = Frontier {
                critique_gate: gate.as_deref(),
                fanout_criteria: &fanout_criteria,
                fanout_template_gates: &fanout_template_gates,
            };
            let ready = frontier.ready(&stages, &integrated, &terminal);
            if !ready.is_empty() {
                frontier.check(&stages, &ready)?;
                // No frontier for the wave itself: the units a `plan` landing makes ready are
                // harvested and critiqued below before any of them may start.
                ctx.run_wave(
                    &stages,
                    &ready,
                    None,
                    &mut integrated,
                    &mut terminal,
                    &mut in_flight,
                )?;
                ctx.harvest_proposed(&mut stages, &mut proposed, &mut integrated, &mut terminal)?;
            }
            // If the workflow wires a plan-critique stage, review the PROPOSED DAG with its
            // adversary + adjudicator BEFORE any implementer runs. A reject loops the planner
            // (bounded by the remediation depth); only an approve releases the fan-out. This
            // runs synchronously here - not as a main-loop stage - because its reject re-runs
            // the PLANNER, a coupling the per-stage scheduler does not express. A park or a
            // halt from its reviewer or re-plan spawns is routed exactly like a wave's.
            if let Some(gate) = gate {
                // Resume short-circuit: a gate that already RESOLVED in a prior step must not
                // re-run (it would re-spawn its reviewers and re-emit UnitIntegrated). An
                // integrated gate released the fan-out; a terminal-but-not-integrated gate
                // escalated and holds it. Both states are seeded from the log at run start.
                if integrated.contains(&gate) {
                    fan_out_released = true;
                } else if terminal.contains(&gate) {
                    fan_out_released = false;
                } else {
                    let plan = first_stage_named(&stages, is_producer)
                        .expect("a critique gate is detected only when a producer exists");
                    match ctx.run_plan_critique_gate(
                        &gate,
                        &plan,
                        &mut stages,
                        &mut proposed,
                        &mut integrated,
                        &mut terminal,
                    ) {
                        Ok(end) => {
                            fan_out_released = end == GateEnd::Released;
                            gate_stopped = end == GateEnd::Stopped;
                        }
                        // A parked reviewer/re-plan spawn (a driver left it unrecorded) ends
                        // this pass cleanly; a later pass over the same log replays the
                        // recorded result and re-reaches the gate.
                        Err(e) if is_parked(&e) => {
                            ctx.parked.store(true, Ordering::SeqCst);
                            fan_out_released = false;
                        }
                        // Any other error propagates and ends the step: a halt - a degenerate
                        // gate reviewer, a verdict-less or mismatched gate adjudicator, a gate
                        // reviewer's crash ([`SPAWN_CRASH_MARKER`]), which has no infra retry
                        // here - keeps its marker, which the run's fault hold strips
                        // ([`held_on_a_fault`]).
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        // A plan-critique gate that stopped on a spec defect in this step (spec 112, criterion 5)
        // ends the step with its halt here, before the coverage check: the held DAG may leave a
        // criterion uncovered, and the stop's records already carry the amend route.
        if gate_stopped {
            return settle_run_state(&ctx);
        }
        ctx.check_coverage_or_flag(&stages, &deps.criteria)?;

        // The wave loop runs only once the plan-critique gate released the fan-out (or the
        // workflow wires no gate, so it stayed released). A held gate leaves the frontier
        // unscheduled; the run reports the gate's escalation/park, never a fan-out over an
        // unapproved decomposition.
        if fan_out_released {
            // The critique gate belongs to the producer prelude EXCLUSIVELY: it must never
            // enter a main wave. Without this filter, a gate left verified-but-not-integrated
            // by an interrupted prior step satisfies ready_stages (needs plan, not terminal)
            // and run_wave drives it through run_single_stage's standalone-review path, whose
            // lenses have no worktree - the empty-cwd isolation refusal that killed the first
            // adopted spec-10 run (lesson-plan-critique-996e0010).
            let gate = critique_gate_name(&stages);
            // Crash-resume of the reverse gear (spec 12, unit 4): drain any compensation the
            // prior window durably QUEUED but never completed (re-derived into the queue at run
            // start) BEFORE the first `wave_ready` - the per-wave drain below runs only AFTER a
            // wave, but a resume whose units are all already terminal schedules no wave, so
            // without this the seeded rollback would never re-drive. On a fresh run (or a resume
            // with nothing pending) the queue is empty and this is a no-op.
            ctx.drain_compensations(&stages, &mut integrated, &mut terminal)?;
            let frontier = Frontier {
                critique_gate: gate.as_deref(),
                fanout_criteria: &fanout_criteria,
                fanout_template_gates: &fanout_template_gates,
            };
            loop {
                let ready = frontier.ready(&stages, &integrated, &terminal);
                if ready.is_empty() {
                    break;
                }
                frontier.check(&stages, &ready)?;
                // A wave that admits nothing is a fixpoint for this process: every slot is held
                // by a unit still in flight off-process, and nothing below can free one, so the
                // step ends and a later step offers the refused stages again.
                if !ctx.run_wave(
                    &stages,
                    &ready,
                    Some(&frontier),
                    &mut integrated,
                    &mut terminal,
                    &mut in_flight,
                )? {
                    break;
                }
                ctx.harvest_proposed(&mut stages, &mut proposed, &mut integrated, &mut terminal)?;
                // Post-integration compensation (spec 12, unit 4): a review this wave may have
                // proven a PRIOR integrated unit wrong. Drain the queued rollbacks now, between
                // waves (single-threaded), reverting the condemned unit's integrating commit(s)
                // on the run branch and re-entering it into remediation - so the next
                // `wave_ready` re-schedules it. The forward door stays untouched; this is its
                // evented reverse gear.
                ctx.drain_compensations(&stages, &mut integrated, &mut terminal)?;
            }
        }

        // Phase boundary (§4.3): the wave loop has converged - every ready unit reached a
        // terminal state and integrated on its INLINE gates. Now run the workflow's
        // deferred gates ONCE, here, at the run's end, rather than per unit inline. Each
        // deferred gate runs a single time; a failing one is surfaced truthfully (a
        // DeferredGateFailed event + the run reported not-fully-done).
        //
        // The tree is FINAL - a deferred verdict measures the fully-assembled tree, not a
        // partial one - exactly when NO unit is in a TRANSIENT pending state: none PARKED
        // (a driver's unrecorded frontier a later step drains and integrates), none
        // MANUAL-REVIEW-PAUSED (awaiting a human who will approve+integrate it on a later
        // step). Recording a run-scoped deferred verdict against either partial tree would
        // lock that result in forever - every later step replays it and the assembled tree is
        // never validated (findings adv-deferred-replay-locks-partial-tree,
        // adv-confirm-converged-nonpark-partial-tree). When the tree is not yet final the
        // deferred gate is DEFERRED to the step that drains the last pending unit.
        //
        // We do NOT additionally require every unit to be integrated/terminal. A unit that
        // ESCALATES is terminal-forever-yet-never-integrated, and `ready_stages` gates its
        // dependents on INTEGRATED deps, so those dependents never schedule and never enter
        // `terminal` - `stages.keys().all(terminal.contains)` would then stay false FOREVER
        // and permanently SUPPRESS the whole-tree deferred gate (e.g. a security scan) for
        // any workflow that escalates one unit but still assembles+delivers the rest
        // (finding adv-converged-escalated-dep-suppresses-deferred). Once nothing is
        // transiently pending, every remaining unit is settled - integrated, escalated,
        // verified-but-does-not-integrate, or blocked-forever behind such a unit - so the
        // as-assembled tree IS final and the deferred gate runs against it, once.
        let converged =
            !ctx.parked.load(Ordering::SeqCst) && !ctx.manual_review.load(Ordering::SeqCst);
        ctx.run_deferred_gates(&stages, converged)?;

        settle_run_state(&ctx)
    })
}

/// Run `drive` while `ctx` answers the gate requests `channel` carries on a thread beside it, then
/// close the channel and wait for that thread; with no channel, just run `drive`. The channel is
/// closed from a guard, so an error or a panic in `drive` still ends the serving thread.
fn serving<T>(ctx: &RunCtx, channel: Option<&dyn GateChannel>, drive: impl FnOnce() -> T) -> T {
    let Some(channel) = channel else {
        return drive();
    };
    struct Closing<'c>(&'c dyn GateChannel);
    impl Drop for Closing<'_> {
        fn drop(&mut self) {
            self.0.close();
        }
    }
    std::thread::scope(|s| {
        let answer = |request: GateRequest| ctx.answer_gate_request(request);
        let served = s.spawn(move || channel.serve(&answer));
        let out = {
            let _closing = Closing(channel);
            drive()
        };
        match served.join() {
            Ok(Err(e)) => (ctx.deps.log)(&format!("rigger: the gate request channel failed: {e}")),
            Ok(Ok(())) => {}
            Err(panic) => std::panic::resume_unwind(panic),
        }
        out
    })
}

/// The caller-visible [`RunState`] a `run()` call returns (its normal end, and a plan-critique
/// gate's spec-defect stop, which returns before the coverage check - spec 112, criterion 5):
/// this run's slice projected, stamped with whether the pass parked.
fn settle_run_state(ctx: &RunCtx) -> Result<RunState, Error> {
    let (current_events, _) = crate::run::read::read_current_run(ctx.deps.store, STREAM)?;
    // Project the caller-visible run state from ONLY this run's slice (Gap 11, unit 1).
    let mut rs = ledger::project(&current_events).map_err(|e| Error(e.to_string()))?;
    rs.parked = ctx.parked.load(Ordering::SeqCst);
    Ok(rs)
}

/// Whether the workflow has a planner stage that produces a DAG at runtime, which
/// defers the coverage gate until after planning (§3.2).
fn has_producer(stages: &BTreeMap<String, Stage>) -> bool {
    stages.values().any(|st| !st.produces.is_empty())
}

/// A SPEC DEFECT STOPS THE RUN AT PLAN-CRITIQUE (spec 112, criterion 5): the stop predicate, one
/// pure function over the current run slice `run`, `s` the attempt the plan-critique gate `gate`'s
/// next round would run and `plan` the gate's producer. It holds - answering the stopping reject's
/// adjudication, whose upheld ids the stop names - when the gate's rejects at attempts `s - 2` and
/// `s - 1` (each the `UnitFailed` under its [`failed_key`]) both carry a review reason whose
/// parsed verdict is a spec ambiguity ([`spawn::Adjudication::is_spec_ambiguity`]), the re-plan
/// `spawn_id(plan, replan, s - 1)` between them is recorded, the re-plan at `s` is not, and no
/// event carries the stop's completion key ([`spec_defect_escalated_key`] at `s - 1`). A re-plan
/// is recorded by its `SpawnRequested` or `SpawnResult` (the headless host records both, the
/// replay driver at least the request) or by an event it emitted, stamped with its id as
/// [`META_SPAWN`] (the cli driver records no spawn event), under its own id or the
/// `~retry` id it re-ran as after a refused record ([`RunCtx::re_plan`]). So a first
/// `spec-ambiguity` reject re-plans as before, and the stop fires on one that follows a re-plan
/// which did not clear the previous one.
fn spec_defect_stop(run: &[Event], gate: &str, plan: &str, s: u32) -> Option<spawn::Adjudication> {
    let earlier = s.checked_sub(2)?;
    let stopping = s - 1;
    let spec_ambiguity = |k: u32| {
        logged_under(run, &failed_key(gate, k))
            .and_then(Event::decode::<Value>)
            .and_then(|v| spawn::Adjudication::parse(v.get("review_reason")?.as_str()?))
            .filter(spawn::Adjudication::is_spec_ambiguity)
    };
    let re_planned = |attempt: u32| {
        review_retry_window(0).any(|retry| {
            let id = spawn_retry_id(plan, ROLE_REPLAN, attempt, retry);
            spawn::is_recorded(run, &id)
                || matches!(spawn::result_of(run, &id), Ok(Some(_)))
                || run.iter().any(|e| e.meta.get(META_SPAWN) == Some(&id))
        })
    };
    spec_ambiguity(earlier)?;
    let adjudication = spec_ambiguity(stopping)?;
    let completed = logged_under(run, &spec_defect_escalated_key(gate, stopping)).is_some();
    (re_planned(stopping) && !re_planned(s) && !completed).then_some(adjudication)
}

/// How one plan-critique gate call ended: it released the fan-out (an adjudicator approve), held
/// it (an escalation), or stopped the run on a spec defect (spec 112, criterion 5), whose step
/// then halts before the coverage check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GateEnd {
    Released,
    Held,
    Stopped,
}

/// The halt a spec-defect stop reports (spec 112, criterion 5): the amend route, the run's spec as
/// recorded (`the spec` when it recorded none), the stopping reject's upheld finding ids (`none
/// upheld` when it upheld none), then the relaunch route (*Relaunch*: critique the amended spec,
/// then start the run again, which begins a new run since a stopped run is never adopted by
/// spec). The one home of the text: the stop's records, the step's halt and every needs-you
/// surface read it from the stop's escalation.
fn spec_defect_halt(spec: &str, upheld: &[String]) -> String {
    let spec = if spec.is_empty() { "the spec" } else { spec };
    let upheld = if upheld.is_empty() {
        "none upheld".to_string()
    } else {
        upheld.join(", ")
    };
    format!(
        "amend the spec and relaunch: plan-critique found a spec defect in {spec} ({upheld}); \
         critique the amended spec, then start the run again"
    )
}

struct RunCtx<'a> {
    cfg: &'a Config,
    deps: &'a Deps<'a>,
    /// The id of the current run (spec 06, unit 1): the fresh id minted by
    /// [`crate::run_store::ensure_started`] when this run began, or the adopted id of the run
    /// in flight. Every event this process appends through [`append_and_fold`](RunCtx::append_and_fold)
    /// carries it in [`crate::run::META_RUN_ID`] metadata, and it is threaded onto each
    /// spawn (via [`SpawnOpts::run_id`]) so a parked request is attributable to its run.
    /// Empty only in the pure-helper test context, where nothing is appended.
    run_id: String,
    gate_tracker: Mutex<HashMap<String, Gate>>,
    integrate_mu: Mutex<()>,
    /// Set the moment any in-flight spawn PARKS (its driver hit an unrecorded frontier,
    /// [`is_parked`]). A parked wave loop empties with units still un-integrated, so the run
    /// has NOT genuinely converged: a later step over the same log will drain the park and
    /// integrate more units. The phase boundary consults this so the DEFERRED gate is held until
    /// the step that fully assembles the tree - never recording a verdict against the
    /// partial/base tree a parked frontier leaves behind (adv-deferred-replay-locks-partial-tree).
    parked: std::sync::atomic::AtomicBool,
    /// Set the moment a stage PAUSES for human review (§4.3, its effective autonomy is
    /// Manual): the unit emitted ManualReview and returned pending WITHOUT parking, so
    /// it is terminal-inserted but not integrated - and its autonomy does not change
    /// across steps, so the run can never legitimately converge while it waits. The
    /// tree is therefore NOT final: a human has yet to approve, and the unit's work is
    /// missing from the assembled tree. The phase boundary consults this so a DEFERRED
    /// gate is HELD rather than recorded against the partial/base tree the paused unit
    /// leaves behind - a run-scoped verdict recorded now would lock that partial-tree
    /// result in forever (findings rf-converged-ignores-budget-refusal /
    /// adv-confirm-converged-nonpark-partial-tree).
    manual_review: std::sync::atomic::AtomicBool,
    /// Each unit's LAST recorded status from the folded prior log (resume-continuity):
    /// a non-integrated, non-terminal unit that ran in a prior window has a status
    /// here (green/verified/reviewed/...), which `run_single_stage` uses to CONTINUE
    /// the unit from where it stopped rather than restart from implement. A unit
    /// absent from the map (a fresh unit this run, or one with no prior progress) runs
    /// the full lifecycle. Integrated/terminal units are skipped before they ever
    /// reach the lifecycle, so their presence here is harmless.
    prior_status: HashMap<String, ledger::Status>,
    /// Each unit's folded remediation attempt count from the prior log (resume of a
    /// mid-remediation `Failed` unit). A unit that FAILED but did not yet ESCALATE
    /// across one window must continue its bounded remediation from the recorded
    /// count - NOT restart at 0 - so attempts ACCUMULATE across windows and the unit
    /// escalates at the configured `max_retries` bound TOTAL, instead of doing a fresh
    /// `max_retries` every window forever. `run_single_stage` seeds its `attempts` loop variable from this
    /// map (keyed by unit id); a unit absent from it starts at 0 (a fresh unit, or one
    /// that never failed). Integrated/escalated units are terminal and skipped before
    /// the lifecycle, so their presence here is harmless.
    prior_attempts: HashMap<String, u32>,
    /// Each unit's folded remediation-bound OVERRIDE from the prior log's latest
    /// `UnitResumed` (spec 88, criterion 3: ESCALATION RESUMES) - the attempt count
    /// at the moment of that resume PLUS its granted attempts
    /// ([`ledger::Unit::resume_bound`]). A unit absent from this map (never
    /// operator-resumed) has no override and reads the plain bound
    /// ([`stage_max_retries`](crate::blocker::stage_max_retries)).
    /// [`max_retries_for`](RunCtx::max_retries_for)
    /// is the sole reader; it is the per-unit bound `safety::remediate` uses in place
    /// of the global one, so a granted unit gets EXACTLY the extra attempts an
    /// operator's `rigger resume-unit` command gave it before it can re-escalate -
    /// never zero (the bug a bare status revert without this override would produce,
    /// since the global bound is already spent) and never unbounded.
    prior_resume_bound: HashMap<String, u32>,
    /// Each unit's latest failed attempt's specifics from the prior log (gap 61), read off
    /// the fold by [`PriorFailure::logged`] - a run-start snapshot of the SAME fold
    /// `prior_attempts` is. [`logged_prior_failure`](RunCtx::logged_prior_failure) is the
    /// sole reader.
    prior_failure: HashMap<String, PriorFailure>,
    /// Each unit's kept trees from the prior log ([`ledger::Unit::keeps`]), a run-start snapshot
    /// of the SAME fold `prior_failure` is. [`recorded_keeps`](RunCtx::recorded_keeps) is the
    /// sole reader.
    prior_keeps: HashMap<String, Vec<ledger::Kept>>,
    /// The `(unit, attempt)` keys ([`conflict_regenerate_key`]'s shape) for which the prior
    /// log durably recorded at least one spec 88 criterion 1 round 4 TABLE marker (round 4's
    /// own fix, `resume_phase`'s sole reader): [`Worktree::branch_has_work`]'s `tip == base`
    /// check alone cannot distinguish "this branch never carried committed work" (the ONLY
    /// case `resume_phase`'s own doc comment names: "the prior worktree's commits were
    /// lost") from "this branch's work already fast-forward-landed into base" (GAP 9's row-4
    /// after-record fixture: a crash between `Worktree::land` and the durable
    /// `UnitIntegrated`/[`STATUS_INTEGRATE_LANDED`] record leaves EXACTLY this git state) -
    /// both make `tip == base` true. A unit routed to `Reviewed` whose log already shows a
    /// genuine integrate attempt is never the lost-branch case, so `resume_phase` trusts THIS
    /// durable evidence over `branch_has_work`'s git-state-only answer, exactly the principle
    /// the whole round 4 table exists to establish. It is also what routes a unit whose
    /// stage carries no review to `Reviewed`: an empty panel's trivial approve records no
    /// `reviewed`, so an integrate attempt at the unit's current attempt is the log's proof
    /// that its approval reached the merge. Seeded once from `prior_events` at run start
    /// ([`integrate_attempted_from_log`]), mirroring [`RunCtx::conflict_regenerate_pending`]'s
    /// own seeded-once-at-start pattern - never mutated afterward. Sufficient because
    /// `resume_phase` for a given unit is only ever consulted BEFORE this process's own first
    /// integrate attempt for it; a unit this same process later re-parks back to `Reviewed`
    /// re-enters through a FRESH `run()` call next step, which re-seeds from the by-then-
    /// updated log exactly like every other `prior_*` field.
    integrate_attempted: HashSet<String>,
    /// The set of REPLAY KEYS a keyed lifecycle emit may be suppressed against (spec 04,
    /// criterion 4): every NON-perception key, seeded at run start from THIS run's slice of the
    /// prior log's [`META_REPLAY_KEY`] metadata and extended as this process emits, so membership
    /// means "already emitted in THIS run". A key, once inserted, is never removed.
    /// [`emit_keyed`](RunCtx::emit_keyed) consults it so a pass re-running the conductor over
    /// recorded history appends each keyed unit-lifecycle event AT MOST ONCE - the log stays free
    /// of duplicate UnitStarted/green/verified/reviewed/ManualReview events no matter how many
    /// conductor passes replay it. It holds no key of perception (spec 107): the ingest sink
    /// ([`emit_keyed_batch`](RunCtx::emit_keyed_batch)) neither reads nor extends it.
    replayed_keys: crate::replay_keys::ReplayKeys,
    /// The recorded gate verdicts keyed by their replay key -> [`RecordedVerdict`], seeded
    /// ONCE at run start from the prior log's `GateVerdict` events and extended as this
    /// process records new verdicts. [`cached`] over [`gate_verdicts`](RunCtx::gate_verdicts)
    /// consults this map instead of re-reading and re-scanning the whole append-only
    /// stream on every inline/deferred gate of every step (finding
    /// arch-gate-verdict-redundant-scan): gate-verdict replay is O(1) per lookup, seeded
    /// from the same `prior_events` read that already seeded `replayed_keys`.
    gate_verdicts: Mutex<HashMap<String, RecordedVerdict>>,
    /// The content-address cache ([`GreenDigests`]), consulted at the ONE run_gates hit-site so
    /// a gate whose `(command, commit-sha)` digest matches a prior green is answered as a logged
    /// cache-hit citing that green's position instead of re-running the command.
    green_digests: GreenDigests,
    /// This driver process's verdict key (signed verdicts): every gate verdict it records is
    /// signed under it, and a recorded pass counts at the frontier only when its MAC verifies under
    /// it. Held only here, in memory; it reaches no row, file, argument or child.
    verdict_key: VerdictKey,
    /// The absolute address of the gate channel this run serves, handed to every spawn as
    /// [`GATE_SOCKET_ENV`] ([`spawn_env`](Self::spawn_env)); `None` when it serves none.
    gate_address: Option<String>,
    /// The run's `$RIGGER_RUN_BASE` ([`run_base_of`]), folded once from the run read this
    /// context is built over; [`run_base_env`](Self::run_base_env) hands it out.
    run_base: String,
    /// The log positions of the gate verdict rows a settle record cites ([`settled_positions`]),
    /// seeded at run start and extended as this process settles a battery: passes that are history.
    settled: Mutex<HashSet<u64>>,
    /// The unit worktrees this run is driving right now, canonical path -> unit: the only trees a
    /// `rigger gate <id>` request may gate ([`answer_gate_request`](RunCtx::answer_gate_request)).
    live_units: Mutex<HashMap<std::path::PathBuf, String>>,
    /// The queued post-integration compensations (spec 12, unit 4): each is an
    /// already-integrated unit a later unit's review named as the defect source. A review
    /// site (inside a possibly-concurrent wave) PUSHES here; the single-threaded run loop
    /// DRAINS it after the wave via [`drain_compensations`](RunCtx::drain_compensations),
    /// reverting the unit's integrating commit(s) on the run branch and re-entering it into
    /// remediation. Queue-then-drain keeps the git revert and the scheduler-set mutation off
    /// the concurrent path, exactly as the integrate lock serializes the forward door.
    compensations: Mutex<Vec<Compensation>>,
    /// The contradiction fed back to each RE-ENTERED unit (spec 12, unit 4): unit id -> the
    /// reason a later unit's review proved it wrong. Seeded at run start from the prior log's
    /// compensation marks (so a resumed re-entry is still prompted with the contradiction)
    /// and set live when a compensation drains. `run_single_stage` reads it once to seed the
    /// re-entered unit's first-attempt prompt; an already-re-integrated (terminal) unit never
    /// reads it, so a stale entry is harmless.
    compensation_feedback: Mutex<HashMap<String, String>>,
    /// What each unit's rejects chose its agents to run at: unit id -> the `run_at` of each of
    /// its `UnitFailed`s laid over the ones before it ([`RunAtMap::lay_over`]). Seeded at run
    /// start from [`ledger::Unit::run_at`] and laid over live by its one writer,
    /// [`charge_failed_attempt`](RunCtx::charge_failed_attempt). Nothing clears an entry, a
    /// compensation, a resume grant and an approval included, so a choice stands until a later
    /// reject restates it; [`choice_in_force`](RunCtx::choice_in_force) is its one reader.
    rechosen: Mutex<HashMap<String, RunAtMap>>,
    /// The attempt counter a compensated unit RE-ENTERS at (spec 12, unit 4): unit id -> the
    /// attempt its LAST compensation stamped. A compensation drain writes it (the same count
    /// its `UnitFailed` records) and `run_single_stage` reads it (via
    /// [`effective_attempts`](RunCtx::effective_attempts)) so an IN-RUN re-entry advances the
    /// attempt exactly as a resume's folded `UnitFailed(attempts:N)` would - without it the
    /// re-implemented tree would gate under the CONDEMNED pass's attempt key and REPLAY its
    /// stale verdict (a content-blind false green) instead of re-gating, and repeated in-run
    /// compensation would never accumulate toward escalation. Empty on a run with no
    /// compensation; `prior_attempts` (the immutable run-start snapshot) covers the resume
    /// case, and `effective_attempts` takes the max of the two.
    compensation_attempts: Mutex<HashMap<String, u32>>,
    /// The integrating commits already REVERTED by a compensation (spec 12, unit 4): the
    /// replay-idempotency guard. Seeded at run start from the prior log's [`META_COMPENSATED`]
    /// marks and extended as this process reverts, so a resumed run (or a re-reached
    /// review) never applies the same git revert twice - the reverse gear is deterministic
    /// over the log exactly like the forward integrate.
    compensated_commits: Mutex<HashSet<String>>,
    /// Regenerable paths an integrate-conflict resolution has PLACEHOLDER-staged so far,
    /// per `(unit, attempt)` (spec 88 c1 round 2: adv-u88c1r1-crash-resume-permanently-
    /// skips-regeneration). Seeded ONCE at run start from the prior log's
    /// [`STATUS_INTEGRATE_CONFLICT_REGEN`] markers ([`conflict_regenerate_pending_from_log`])
    /// and extended live as this process stages more. Read at the top of
    /// [`integrate_and_emit`](RunCtx::integrate_and_emit) - BEFORE `Worktree::merge_into_worktree`
    /// is even called - so a resumed process whose worktree already looks entirely clean (the
    /// implementer's commit landed pre-crash, placeholder content included) still knows a
    /// real regeneration is owed, never trusting live git state alone to answer that.
    conflict_regenerate_pending: Mutex<HashMap<String, Vec<String>>>,
    /// Row 4's own crash-resume ledger (round 4 fix, mirrors
    /// [`conflict_regenerate_pending`](RunCtx::conflict_regenerate_pending) exactly): per
    /// `(unit, attempt)`, the `(pass, unit_tip, run_tip)` of the latest durably-recorded
    /// `integrate-landing-intent` not yet matched by an `integrate-landed`. Seeded ONCE at run
    /// start from the prior log ([`landings_from_log`]) and only ever REMOVED (never
    /// added to) live, the moment [`RunCtx::record_landed`] closes it out. Read at the very
    /// TOP of [`integrate_and_emit`](RunCtx::integrate_and_emit), BEFORE trusting
    /// `Worktree::changed_since_base`'s "nothing new" answer as "there was never anything to
    /// land": `Worktree::land` can fast-forward the run branch to exactly the unit's own tip,
    /// so a crash between that real mutation and its durable after-record leaves git state
    /// alone unable to tell that apart from a stage that genuinely never had anything to
    /// contribute. `run_tip` lets the resumed call recompute the actual touched-files set via
    /// [`Worktree::diff_names`] (merge-base mode) against the OLDER base this landing merged from.
    pending_landing: Mutex<HashMap<String, (u32, String, String)>>,
    /// Every durably-recorded `integrate-landed` row (spec 103, criterion 3 - RE-GATE WHAT
    /// LANDED), per `(unit, attempt)`: `(pass, sha, pre_merge)`. Seeded at run start from
    /// the prior log ([`landings_from_log`]) and kept in step live by
    /// [`RunCtx::record_landed`], so it always holds what a fresh process would fold from the
    /// same log; never removed - unlike [`pending_landing`](RunCtx::pending_landing), which
    /// stops tracking a landing the instant it closes. Consulted at the TOP of
    /// [`integrate_and_emit`](RunCtx::integrate_and_emit) exactly when the `pending_landing` lookup
    /// finds nothing pending and nothing is owed: that combination alone cannot distinguish
    /// "never landed anything" from "landed for real, crashed before the post-merge re-gate
    /// that must follow it ever ran" - this map is the durable fact that can, so a real
    /// merge's re-gate still runs on resume instead of the unit silently reaching
    /// `UnitIntegrated` ungated. Also the fallback [`RunCtx::landed_at`] reads when the merge
    /// loop's last pass landed nothing new.
    landed: Mutex<HashMap<String, (u32, String, String)>>,
    /// The declarative failure taxonomy (spec 10, unit 2): the SINGLE authority the
    /// conductor folds its gate-failure classification from, built once from
    /// `defaults.failure_rules` (or the shipped spec-07-preserving default when none are
    /// authored). `run_gates` classifies a gate failure through it to decide the
    /// three-way outcome (rerun a flaky/infra failure, annotate a mixed rerun flaky and
    /// never demote, fail a product failure exactly as before).
    taxonomy: failure::Taxonomy,
}

#[cfg(test)]
impl<'a> RunCtx<'a> {
    /// A bare RunCtx for unit-testing pure helpers (e.g. the cwd-isolation guard) that
    /// only read `cfg`/`deps` - no prior log, no spawns. Not for driving a run.
    fn for_test(cfg: &'a Config, deps: &'a Deps<'a>) -> Self {
        RunCtx {
            cfg,
            deps,
            // The pure-helper tests append nothing that needs run scoping; an empty run
            // id makes `append_and_fold` stamp no run-id metadata.
            run_id: String::new(),
            gate_tracker: Mutex::new(HashMap::new()),
            integrate_mu: Mutex::new(()),
            parked: std::sync::atomic::AtomicBool::new(false),
            manual_review: std::sync::atomic::AtomicBool::new(false),
            prior_status: HashMap::new(),
            prior_attempts: HashMap::new(),
            prior_resume_bound: HashMap::new(),
            prior_failure: HashMap::new(),
            prior_keeps: HashMap::new(),
            replayed_keys: crate::replay_keys::ReplayKeys::seeded(&[]),
            gate_verdicts: Mutex::new(HashMap::new()),
            green_digests: GreenDigests::after(&[]),
            verdict_key: VerdictKey::from_bytes(b"run-ctx-test-key"),
            gate_address: None,
            run_base: crate::run::read::read_current_run(deps.store, STREAM)
                .map(|(events, _)| run_base_of(&events))
                .unwrap_or_default(),
            settled: Mutex::new(HashSet::new()),
            live_units: Mutex::new(HashMap::new()),
            compensations: Mutex::new(Vec::new()),
            compensation_feedback: Mutex::new(HashMap::new()),
            rechosen: Mutex::new(HashMap::new()),
            compensation_attempts: Mutex::new(HashMap::new()),
            compensated_commits: Mutex::new(HashSet::new()),
            conflict_regenerate_pending: Mutex::new(HashMap::new()),
            integrate_attempted: HashSet::new(),
            pending_landing: Mutex::new(HashMap::new()),
            landed: Mutex::new(HashMap::new()),
            // The pure-helper test context builds no gates through the taxonomy; the
            // shipped default is a harmless placeholder. The gate-behavior tests drive the
            // full `run`, which builds the taxonomy from the config under test.
            taxonomy: failure::Taxonomy::default(),
        }
    }
}

/// An event of `type_` carrying `payload`, with each `(key, value)` of `meta` whose value is
/// non-empty stamped in its metadata: the one build [`RunCtx::emit_meta`],
/// [`RunCtx::emit_agent`] and the replay-keyed [`RunCtx::keyed_event`] share.
fn event_with_meta(type_: &str, payload: Value, meta: &[(&str, &str)]) -> Result<Event, Error> {
    let mut ev = Event::new(type_, serde_json::to_vec(&payload)?);
    for (k, v) in meta {
        if !v.is_empty() {
            ev = ev.with_meta(*k, *v);
        }
    }
    Ok(ev)
}

/// The `UnitStarted` body of stage `st` as unit `name`, the one shape every start records - the
/// full lifecycle's ([`RunCtx::start_and_run_stage`]) and a landed unit's
/// ([`RunCtx::land_if_landed`]) alike - so the ledger, status and the dash read both one way.
/// `branch` is the unit's checkpoint branch (empty for a landed unit, which has none) and
/// `adopted_from` the earlier attempt whose branch it continues, as `(unit, tip, spec)`.
fn unit_started_payload(
    name: &str,
    st: &Stage,
    branch: &str,
    adopted_from: Option<&(String, String, String)>,
) -> Value {
    json!({
        "id": name,
        "unit": name,
        "spec_criterion": st.coverage,
        "criterion": st.coverage,
        "criterion_id": st.criterion_id,
        "agent": st.agent,
        "needs": st.needs,
        "branch": branch,
        "adopted_from": adopted_from
            .map(|(unit, tip, spec)| json!({"unit": unit, "tip": tip, "spec": spec})),
    })
}

impl RunCtx<'_> {
    /// The host values every spawn of this run carries: the deps' resolved
    /// [`Deps::spawn_host`], read and never resolved here.
    fn spawn_host(&self) -> SpawnHost {
        self.deps.spawn_host.clone()
    }

    /// The definition the run checkout holds now, hashed exactly as a launch of this run hashes
    /// it ([`config_store::definition_hash`] over the project the config was loaded from, folding
    /// the helper copies the checkout holds), or None where there is no checkout or no on-disk
    /// project to hash, or a file of it cannot be read: a move then re-pins nothing and the next
    /// launch decides on what it reads.
    fn checkout_definition(&self) -> Option<String> {
        if self.deps.repo.is_empty() || self.cfg.dir.is_empty() || self.run_id.is_empty() {
            return None;
        }
        let helpers = hooks::resolved_helpers(Path::new(&self.deps.repo)).ok()?;
        config_store::definition_hash(&self.cfg.dir, &helpers).ok()
    }

    /// Run `move_branch`, a move of the run branch the checkout holds, and re-pin the run to the
    /// definition the move left there when the move changed a definition that matched the pin
    /// ([`crate::run_store::record_definition_move`]): a run's own landing is never definition
    /// drift to a relaunch, while an edit from outside the run still is. Called with
    /// `integrate_mu` held, so no other move lands between the two hashes. A crash between the
    /// move and the re-pin leaves the move unpinned, and that relaunch halts on drift as before.
    /// The move is a git step ([`git_step`]), classed as that step is. Over a repo, a checkout
    /// that does not hold [`Deps::run_branch`], a detached HEAD or a run naming no branch
    /// included, refuses the move before it runs, as a git step's halt.
    fn moving_the_run_branch<T, E: Into<worktree::StepError>>(
        &self,
        move_branch: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, Error> {
        let repo = &self.deps.repo;
        let run = self.deps.run_branch.as_deref();
        let on = checkout_branch(repo)?;
        if !repo.is_empty() && (on.is_none() || on.as_deref() != run) {
            let on = on.map_or("a detached HEAD".to_string(), |b| format!("branch {b}"));
            let not_run = run.map_or("and the run names no branch of its own".to_string(), |b| {
                format!("not the run's branch {b}")
            });
            return git_step(Err::<T, _>(worktree::Error(format!(
                "refusing to move the run branch: the checkout at {repo} holds {on}, {not_run}"
            ))));
        }
        let before = self.checkout_definition();
        let moved = git_step(move_branch())?;
        if let (Some(before), Some(after)) = (before, self.checkout_definition()) {
            if crate::run_store::record_definition_move(
                &self.deps.folding(),
                &self.run_id,
                &before,
                &after,
            )
            .map_err(infra_fault)?
            {
                (self.deps.log)(&format!(
                    "rigger: the run landed a definition change; re-pinned run {} from {before} \
                     to {after}",
                    self.run_id
                ));
            }
        }
        Ok(moved)
    }

    fn emit(&self, type_: &str, payload: Value) -> Result<(), Error> {
        self.emit_with_actor("", type_, payload)
    }

    /// The conductor's event-mutation authority for every event but a ledger entry: append one
    /// already-built event to the run stream and fold it into the live graph (so later agents
    /// read it). Both emit paths - the actor-tagged [`emit_with_actor`](RunCtx::emit_with_actor)
    /// and the replay-keyed [`emit_keyed`](RunCtx::emit_keyed) - route through here, so the
    /// expected-revision handling, the position stamp, and the post-append graph fold
    /// live in ONE place and can never silently diverge (finding
    /// arch-emit-keyed-dup-authority). The one other path is the ingest sink's
    /// ([`emit_keyed_batch`](RunCtx::emit_keyed_batch)): a ledger entry folds only with its batch,
    /// so the sink appends and folds it through the folding store's ledger form, stamped by the
    /// same [`stamped`](RunCtx::stamped) and its lost fold said by the same folding store.
    fn append_and_fold(&self, ev: Event) -> Result<u64, Error> {
        // A single event is the one-event case of the batched authority, so run-id stamping, the
        // append, and the graph fold live in exactly ONE place (finding arch-emit-keyed-dup-authority
        // stays closed - no event but a ledger entry has a second append+fold path to drift). The returned position is the
        // appended log position a caller may CITE later (the content-address cache's green-verdict
        // provenance, spec 12 unit 1); the un-citing emit wrappers discard it.
        //
        // A batch may legitimately place nothing; ONE run-lifecycle event may not - no
        // content-identity policy reaches its type - so the absence is asked of
        // [`crate::eventstore::Appended::one`], the same authority every other single-event
        // append in the codebase asks, and surfaces as the lost write it is.
        let what = format!("the {} of this run on {STREAM:?}", ev.type_);
        self.append_and_fold_batch(std::slice::from_ref(&ev))?
            .one(&what)
            .map_err(infra_fault)
    }

    /// The conductor's batched event-mutation authority: append a whole slice of already-built
    /// events to the run stream in ONE append and fold them into the live graph in ONE batched
    /// fold, at the transaction cadence [`RecordFold::apply_batch`] states - spec 49's batched
    /// fold, rather than one fold per event, since the measured cold-build throughput was
    /// transaction-cadence bound. Run-id stamping is
    /// [`stamped`](RunCtx::stamped) (spec 06, unit 1), which this and the ingest sink's ledger
    /// entry both go through, and the batched append-and-fold + position assignment is
    /// the shared [`crate::ingest::FoldingStore`]'s, whose fold is the one a cold `rigger graph
    /// build` also uses, so a run's event and a cold build's batch can never fold differently.
    /// [`append_and_fold`](RunCtx::append_and_fold) is the one-event case; returns the store's own
    /// report - one slot per event handed in, `None` where nothing was written (an empty batch, or
    /// a store that recognised every event as already recorded) - never a fabricated `0`.
    fn append_and_fold_batch(&self, events: &[Event]) -> Result<Appended, Error> {
        if events.is_empty() {
            return Ok(Appended::default());
        }
        // Stamp the run id on every event (spec 06, unit 1) through the one stamp every event this
        // run appends takes - here and at the ingest sink's ledger entry - so
        // unit/status/gate-verdict/spec-defect events are all attributable to their run. Skipped only when the run id is empty (the pure-helper test context, which
        // appends nothing meaningful).
        let stamped: Vec<Event> = events.iter().map(|e| self.stamped(e)).collect();
        // The events are on the log whatever became of the fold; a fold into a wired graph that
        // it could not make is said through the injected log, never swallowed. A run wired to no
        // graph - an offline replay's isolated re-drive - folds nothing by design and has nothing
        // to say. Both are the one folding store's, which every other writer of a verb uses too.
        self.deps
            .folding()
            .append(STREAM, crate::eventstore::ExpectedRevision::Any, &stamped)
            .map_err(infra_fault)
    }

    /// `event` as this run appends it: stamped with the run id, or as it is when the run id is
    /// empty. The one stamp every append of the run carries, a ledger entry's included.
    fn stamped(&self, event: &Event) -> Event {
        if self.run_id.is_empty() {
            return event.clone();
        }
        event
            .clone()
            .with_meta(crate::run::META_RUN_ID, &self.run_id)
    }

    /// Emit an event, optionally stamping the acting agent in its metadata (the
    /// DECIDED-edge source), appending to the log and folding it into the live
    /// graph so later agents can read it.
    fn emit_with_actor(&self, actor: &str, type_: &str, payload: Value) -> Result<(), Error> {
        let mut ev = Event::new(type_, serde_json::to_vec(&payload)?);
        if !actor.is_empty() {
            ev = ev.with_meta(contextgraph::META_ACTOR, actor);
        }
        self.append_and_fold(ev).map(|_| ())
    }

    /// [`emit`](RunCtx::emit) plus arbitrary EXTRA metadata (each `(key, value)` pair
    /// with a non-empty value; empties omitted, exactly as
    /// [`emit_keyed_meta`](RunCtx::emit_keyed_meta) omits them). Unlike `emit_keyed_meta`
    /// this appends UNCONDITIONALLY - it carries no replay key - so it is only for events
    /// that are already emitted at most once per reach (the review-reject `UnitFailed`,
    /// which the per-unit loop appends once per failing attempt). It exists so that
    /// [`META_WORKTREE_SHA`] can ride an un-keyed lifecycle event without a second event
    /// type, the same way `emit_keyed_meta` rides the model stamps on the keyed ones.
    fn emit_meta(&self, type_: &str, payload: Value, extra: &[(&str, &str)]) -> Result<(), Error> {
        self.append_and_fold(event_with_meta(type_, payload, extra)?)
            .map(|_| ())
    }

    /// THE AGENT EMIT: an event an agent's spawn emits through the driver's in-process emit
    /// callback - built like [`emit_meta`](RunCtx::emit_meta) with the spawn's `stamps`,
    /// then judged by the one emit guard every emit surface runs ([`Deps::check_emit`]) before it
    /// is appended. A record the guard refuses lands nothing, and the refusal is the callback's
    /// error, so it is the spawn's, marked with [`EMIT_REFUSED_MARKER`]: the implementer's
    /// attempt is charged with it, and every other author's spawn re-runs once told why
    /// ([`rerun_once_on_refusal`]); neither is rerun as infra. A store fault appending it reaches the spawn as its text alone, its
    /// [`infra_fault`] marker stripped: the agent and the driver read the store's words, and the
    /// spawn's failure is handled as the driver's own error.
    fn emit_agent(
        &self,
        type_: &str,
        payload: Value,
        stamps: &[(&str, &str)],
    ) -> Result<(), Error> {
        let ev = event_with_meta(type_, payload, stamps)?;
        (self.deps.check_emit)(self.deps.store, STREAM, &ev)
            .map_err(|refusal| Error(format!("{EMIT_REFUSED_MARKER}{refusal}")))?;
        self.append_and_fold(ev)
            .map(|_| ())
            .map_err(without_halt_markers)
    }

    /// Emit an event IDEMPOTENTLY under a deterministic replay `key` (spec 04, criterion
    /// 4): if the key was already recorded in the log (a prior step emitted it) or has
    /// already been emitted this process, the event is a REPLAY and the append is
    /// skipped. Otherwise it is appended - with the key stamped in [`META_REPLAY_KEY`]
    /// metadata so a later step recognizes the replay - and folded into the live graph,
    /// exactly like [`emit`](RunCtx::emit).
    ///
    /// This is how a step re-running the conductor over recorded history re-emits no
    /// duplicate unit-lifecycle event: UnitStarted, the green/verified/reviewed
    /// statuses, and the manual-review pause all flow through here, keyed by unit +
    /// phase (+ remediation attempt where an event legitimately recurs per attempt).
    fn emit_keyed(&self, key: &str, type_: &str, payload: Value) -> Result<(), Error> {
        self.emit_keyed_meta(key, type_, payload, &[])
    }

    /// [`emit_keyed`](RunCtx::emit_keyed) plus arbitrary EXTRA metadata stamped alongside
    /// the replay key (each `(key, value)` pair with a non-empty value; empties are
    /// omitted so the wire stays clean, exactly as [`emit_with_actor`](RunCtx::emit_with_actor)
    /// omits an empty actor). This is how a spawn's requested [`META_MODEL_ALIAS`] and
    /// worker-reported [`META_MODEL_RESOLVED`] ride the unit-lifecycle events the conductor
    /// emits for that spawn (spec 05 line 52) without a second event type: the model is
    /// audit metadata on an event that already exists, so folds/projections ignore it just
    /// like the replay key. The dedup guarantee is unchanged - a replayed key still appends
    /// nothing, so the extra metadata never manufactures a duplicate.
    fn emit_keyed_meta(
        &self,
        key: &str,
        type_: &str,
        payload: Value,
        extra: &[(&str, &str)],
    ) -> Result<(), Error> {
        match self.keyed_event(key, type_, payload, extra)? {
            Some(ev) => self.append_and_fold(ev).map(|_| ()),
            None => Ok(()),
        }
    }

    /// The event [`emit_keyed_meta`](RunCtx::emit_keyed_meta) appends under replay `key`:
    /// `payload` as `type_`, with `extra` and the key stamped in its metadata - or `None` when
    /// the key is a replay. A first call CLAIMS the key, so its caller appends what it returns.
    fn keyed_event(
        &self,
        key: &str,
        type_: &str,
        payload: Value,
        extra: &[(&str, &str)],
    ) -> Result<Option<Event>, Error> {
        // A first insert means this key is new work; a repeat means the log already
        // carries it (seeded at run start) or this process already emitted it - a
        // replay, so append nothing. Holding the lock only around the set guard lets
        // concurrent units in a wave append their own keyed events in parallel.
        if !self.replayed_keys.insert(key) {
            return Ok(None);
        }
        Ok(Some(
            event_with_meta(type_, payload, extra)?.with_meta(META_REPLAY_KEY, key),
        ))
    }

    /// Several `(key, type, payload)` replay-keyed events appended TOGETHER, in one append, so
    /// a crash never records some of them without the rest. Each is built by
    /// [`keyed_event`](RunCtx::keyed_event), so a replayed key adds nothing, and an append that
    /// wrote fewer events than it was handed is the lost write it is.
    fn emit_keyed_together(&self, events: Vec<(String, &str, Value)>) -> Result<(), Error> {
        let mut fresh = Vec::new();
        for (key, type_, payload) in events {
            fresh.extend(self.keyed_event(&key, type_, payload, &[])?);
        }
        let written = self.append_and_fold_batch(&fresh)?.written();
        if written != fresh.len() {
            return Err(keyed_events_lost(fresh.len() - written, fresh.len()));
        }
        Ok(())
    }

    /// The requested model ALIAS stage `st` spawns an agent with for `attempt` - what
    /// [`AgentDef::model_for_attempt`](crate::config::AgentDef::model_for_attempt) resolves
    /// for the agent [`stage_agent`](Self::stage_agent) gives - or empty when the stage names
    /// no agent (a producer/review-only stage) or the agent is unknown. A spawn's driver runs
    /// the SAME resolution on the same agent, so the alias stamped onto the spawn's unit events
    /// via [`META_MODEL_ALIAS`] (spec 05 line 52) names the model a spawn of that attempt
    /// launches on.
    fn agent_model(&self, st: &Stage, agent_id: &str, attempt: u32) -> String {
        self.stage_agent(st, "agent", agent_id, attempt)
            .map(|a| a.model_for_attempt(attempt))
            .unwrap_or_default()
    }

    /// The highest attempt at which `unit` has a recorded gate verdict in the LIVE
    /// [`gate_verdicts`](RunCtx::gate_verdicts) cache (spec 12, unit 4). The cache is keyed by
    /// [`gate_key`] (`{unit}/gate:{gate}#{attempt}`), seeded once at run start from the
    /// prior log and extended by [`emit_gate_verdict`](RunCtx::emit_gate_verdict) as this
    /// process runs gates, so unlike the immutable `prior_attempts` snapshot it reflects an
    /// IN-RUN unit's true attempt reach. Recovers the `{unit}` segment via [`unit_of_gate_key`]
    /// (which matches only the `/gate:` gate-RUN infix, so a `/gate-skip:` provenance key or a
    /// `deferred/gate:` key never contributes) and the attempt via [`gate_key_attempt`] (which
    /// sees through an infra rerun's `~retry{n}` suffix); returns the max over the unit's keys, or
    /// `None` when it has recorded no gate verdict yet.
    fn gate_verdict_high_water(&self, unit: &str) -> Option<u32> {
        self.gate_verdicts
            .lock()
            .unwrap()
            .keys()
            .filter(|k| unit_of_gate_key(k) == Some(unit))
            .filter_map(|k| gate_key_attempt(k))
            .max()
    }

    /// Whether `unit`'s gates already started at `attempt`, read from existing records only
    /// (op-105-sdet-seam-joins-the-infra-retry): a gate verdict at this attempt
    /// ([`gate_verdict_high_water`](RunCtx::gate_verdict_high_water), every `~retry{n}` rerun
    /// included), or this attempt's [`verified_key`] stamp replayed or emitted, which a
    /// gate-free selection records with no verdict. Gates start only once the sdet seam has
    /// returned, so a re-entered attempt (an adopting relaunch, an F3 review rerun) for which this
    /// holds never re-runs the seam over a tip its gates, `verified` and review-round start all
    /// replay from the log.
    fn attempt_gates_started(&self, unit: &str, attempt: u32) -> bool {
        self.gate_verdict_high_water(unit) == Some(attempt)
            || self.replayed_keys.contains(&verified_key(unit, attempt))
    }

    /// Drain the queued post-integration COMPENSATIONS (spec 12, unit 4), single-threaded
    /// after a wave: for each ALREADY-INTEGRATED unit a later unit's review named as the
    /// defect source, REVERT its integrating commit(s) on the run branch in reverse
    /// integration order, RECORD the compensation as `UnitFailed` metadata (existing
    /// vocabulary, no new event type), and RE-ENTER it into remediation - dropping it from
    /// the integrated/terminal sets so the next wave re-schedules it, and seeding the
    /// contradiction as its next-attempt feedback. This is the one-way integrate door's
    /// principled, evented reverse gear.
    ///
    /// Idempotent over the log: a commit already recorded as compensated (seeded at run
    /// start / stamped here) is never reverted twice, so a resumed run - or a re-reached
    /// review - applies no second git revert and the run branch stays deterministic. A
    /// named unit that never integrated (a typo, or one already superseded) is a no-op: there
    /// is nothing to revert.
    fn drain_compensations(
        &self,
        stages: &BTreeMap<String, Stage>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<(), Error> {
        let queued: Vec<Compensation> = std::mem::take(&mut *self.compensations.lock().unwrap());
        for comp in queued {
            // Only an integrated unit can be rolled back; anything else has no integrating
            // commit on the run branch to revert.
            if !integrated.contains(&comp.target) {
                continue;
            }
            let commits = self.commits_to_compensate(&comp.target);
            if commits.is_empty() {
                continue;
            }
            // Revert each commit newest-first UNDER the integrate lock, so the rollback is
            // serialized with any concurrent forward integration exactly as a merge is.
            let reverted = {
                let _lock = self.integrate_mu.lock().unwrap();
                let mut done: Vec<String> = Vec::new();
                for commit in &commits {
                    self.moving_the_run_branch(|| {
                        Worktree::revert_on_base(
                            &self.deps.repo,
                            commit,
                            &format!("rigger: compensate {} (revert {commit})", comp.target),
                        )
                    })?;
                    done.push(commit.clone());
                }
                done
            };
            {
                let mut set = self.compensated_commits.lock().unwrap();
                for c in &reverted {
                    set.insert(c.clone());
                }
            }
            // Record the compensation AND re-enter remediation on the EXISTING `UnitFailed`
            // vocabulary (no new event type): the reverted commits + the contradiction ride
            // as metadata for provenance and replay recovery. Un-keyed, appended once per
            // drained compensation (the `compensated_commits` guard bounds re-reaches).
            let compensated = reverted.join(",");
            let contradiction = comp.reason.trim();
            // ADVANCE the attempt counter (spec 12, unit 4): one past the unit's HIGH-WATER
            // attempt (`effective_attempts` = the max of its resume-folded `prior_attempts`, any
            // live earlier compensation this run, AND the highest attempt at which it recorded a
            // live gate verdict - the attempts its OWN prior in-run remediation already consumed),
            // so the re-entered unit re-implements and re-gates under a FRESH attempt key rather
            // than replaying the CONDEMNED pass's verdict, and repeated compensation accumulates
            // toward escalation. Recorded LIVE in `compensation_attempts` so the in-process
            // re-entry (`effective_attempts`) reads it, matching the durable `UnitFailed(attempts:N)`
            // a resume would fold from the same high-water mark.
            let attempts = self.effective_attempts(&comp.target) + 1;
            self.compensation_attempts
                .lock()
                .unwrap()
                .insert(comp.target.clone(), attempts);
            // The bound the re-entered unit escalates at: its own stage's, as its next attempt
            // reads it (an integrated unit is in the DAG; the run's defaults otherwise).
            let max_retries = self.max_retries_for(
                &comp.target,
                stages.get(&comp.target).unwrap_or(&Stage::default()),
            );
            self.emit_meta(
                ledger::TYPE_UNIT_FAILED,
                // spec 69, criterion 3 (the cause wire): a compensation revert is a
                // LATER unit's review proving this one wrong - a deferred reject. It
                // carries no gate evidence or review reason of its own: the
                // contradiction rides as metadata, which a resume recovers it from.
                PriorFailure::default().failed_body(
                    &comp.target,
                    attempts,
                    max_retries,
                    CAUSE_REJECT,
                ),
                &[
                    (META_COMPENSATED, &compensated),
                    (META_CONTRADICTION, contradiction),
                ],
            )?;
            self.compensation_feedback
                .lock()
                .unwrap()
                .insert(comp.target.clone(), comp.reason.clone());
            // Re-enter the unit into remediation: drop the integrated/terminal marks so the
            // next wave re-schedules it fresh (its branch was deleted on its integrate, so
            // it re-implements off the now-reverted run branch).
            integrated.remove(&comp.target);
            terminal.remove(&comp.target);
        }
        Ok(())
    }

    /// The current run this step folds ([`crate::run::read::read_current_run`], spec 101): its
    /// own events from its boundary - never the whole log. The one read every run-scoped fold of
    /// this context takes.
    fn read_current_run(&self) -> Result<Vec<Event>, Error> {
        crate::run::read::read_current_run(self.deps.store, STREAM)
            .map(|(events, _)| events)
            .map_err(infra_fault)
    }

    /// The missed handover of author spawn `id`'s `result`, naming the author `who`, when it did
    /// not hand its work over ([`author_handed_over`]), read against the request the current
    /// run recorded for `id`, if any: the ONE handover check the implementer, the test author
    /// and each speculation lane take. The miss carries the result's last line and the
    /// permission denials the run's recorded result for `id` counts, when one was recorded. A
    /// result with no session, or one ending on the hand-over line, reads no log; a would-be miss
    /// reads only the run's spawn requests and results.
    fn handover_miss(
        &self,
        who: &str,
        id: &str,
        result: &AgentResult,
    ) -> Result<Option<HandoverMiss>, Error> {
        if author_handed_over(result, None) {
            return Ok(None);
        }
        let events = crate::run::read::read_current_run_typed(
            self.deps.store,
            STREAM,
            &[
                crate::run::TYPE_RUN_STARTED,
                spawn::TYPE_SPAWN_REQUESTED,
                spawn::TYPE_SPAWN_RESULT,
            ],
        )
        .map_err(infra_fault)?;
        let recorded = spawn::recorded_request_lenient(&events, id);
        if author_handed_over(result, recorded.as_ref().map(|req| req.prompt.as_str())) {
            return Ok(None);
        }
        // A result body that cannot be read leaves the count unknown: the miss is the finding,
        // the count only its context.
        let denials = spawn::result_of(&events, id)
            .ok()
            .flatten()
            .and_then(|res| {
                res.meta
                    .get(spawn::META_PERMISSION_DENIALS)
                    .and_then(Value::as_u64)
            });
        Ok(Some(HandoverMiss {
            who: who.to_string(),
            id: id.to_string(),
            last_line: bounded_last_line(&result.output),
            denials,
        }))
    }

    /// The integrating commit(s) of `unit` to REVERT for a compensation (spec 12, unit 4):
    /// the REAL git commits its `UnitIntegrated` events recorded in THIS run, in REVERSE
    /// integration order (newest first, so reverting the newest never conflicts with an
    /// older commit it sits on top of), excluding empty / review-only-marker commits and any
    /// commit already compensated (the replay-idempotency guard). An ordinary unit that
    /// integrated once yields exactly one commit; a plan-stage producer (spec 88, criterion
    /// 4) can yield SEVERAL from that one integration (its `shas` field carries every
    /// commit it landed, not only the newest `commit`) - every one of them is reverted, in
    /// the same reverse order. The reverse order is the general contract for a unit that
    /// integrated more than once across compensation cycles, or landed more than one
    /// commit in a single integration.
    fn commits_to_compensate(&self, unit: &str) -> Vec<String> {
        let Ok(events) = self.read_current_run() else {
            return Vec::new();
        };
        let already = self.compensated_commits.lock().unwrap();
        let mut commits: Vec<String> = Vec::new();
        for e in events
            .iter()
            .filter(|e| e.type_ == ledger::TYPE_UNIT_INTEGRATED)
        {
            let Ok(v) = serde_json::from_slice::<Value>(&e.data) else {
                continue;
            };
            if v.get("id").and_then(Value::as_str) != Some(unit) {
                continue;
            }
            // A plan-stage integrate (spec 88, criterion 4) can land MULTIPLE commits in
            // one `UnitIntegrated` event (`shas`, the full oldest-first ordered list);
            // `commit` alone is only the NEWEST - a single-sha PROJECTION kept so every
            // OTHER unit's single-commit contract (this function's own historical
            // callers) still reads a plain string. Compensate EVERY commit the event
            // actually landed when `shas` is present, falling back to the lone `commit`
            // for every ordinary (non-producer) integration, which never carries `shas`
            // at all (arch-u88c4-multicommit-landing-breaks-compensation-single-commit-
            // contract).
            let event_commits: Vec<&str> = match v.get("shas").and_then(Value::as_array) {
                Some(shas) => shas.iter().filter_map(Value::as_str).collect(),
                None => v
                    .get("commit")
                    .and_then(Value::as_str)
                    .into_iter()
                    .collect(),
            };
            for commit in event_commits {
                if commit.is_empty()
                    || commit == REVIEW_ONLY_NO_ARTIFACT
                    || already.contains(commit)
                    || commits.iter().any(|c| c == commit)
                {
                    continue;
                }
                commits.push(commit.to_string());
            }
        }
        // Recorded ascending by integration order; reverse to revert newest-first.
        commits.reverse();
        commits
    }

    /// Log a gate SKIP (spec 12, unit 3): the pass did not run `gid` for `reason` - the inner
    /// loop because its `inputs:` globs miss the unit's grounded blast radius
    /// ([`GateKey::Skip`]), the post-merge re-gate because the gate declares `post_merge: false`
    /// ([`GateKey::PostMergeSkip`]); `kind` is the skip's key. Recorded as a `GateVerdict`
    /// carrying `skipped: true` and the reason (no new event type - the skip rides the existing
    /// vocabulary), under the distinct [`gate_key`] so it never shadows the gate-RUN key
    /// the exhaustive integrate pass records, and with NO content digest so it never seeds the
    /// cache. The metrics fold excludes `skipped` verdicts exactly as it excludes the legacy
    /// per-file artifact verdicts older logs hold, so a skip is never counted as a gate pass.
    /// Keyed so a resumed run re-appends it exactly once.
    fn emit_gate_skip(
        &self,
        kind: GateKey,
        unit: &str,
        gid: &str,
        attempt: u32,
        reason: &str,
    ) -> Result<(), Error> {
        // A skip is the same decision on every infra rerun of the attempt (its blast radius and
        // its declaration do not change), so it keys at ordinal 0 and is recorded once per attempt.
        let key = gate_key(kind, unit, attempt, 0, gid);
        {
            // Idempotency guard, identical to `emit_gate_verdict`: a re-step that already
            // recorded this skip re-appends nothing.
            if !self.replayed_keys.insert(&key) {
                return Ok(());
            }
        }
        let ev = Event::new(
            contextgraph::TYPE_GATE_VERDICT,
            serde_json::to_vec(&json!({
                "gate": gid, "pass": true, "skipped": true, "evidence": reason
            }))?,
        )
        .with_meta(META_REPLAY_KEY, &key);
        self.append_and_fold(ev)?;
        Ok(())
    }

    /// Record `row` as a gate's signed `GateVerdict` under its replay key, its content address
    /// `digest` stamped, and cache it so both the exact-key replay
    /// ([`recorded_verdict`](RunCtx::recorded_verdict) over
    /// [`gate_verdicts`](RunCtx::gate_verdicts)) and the content-address cache
    /// ([`green_digests`](RunCtx::green_digests)) can answer a later gate without re-running the
    /// command. The append and the two cache inserts are paired here so they can never drift. The
    /// row is signed under this driver's key, so this process can act on it later.
    ///
    /// `digest` is the gate's [`input_digest`] (`""` when there is no tree to address, e.g.
    /// a repo-less / worktree-less gate run - then content-addressing is simply off).
    /// `cache_hit_of` is `Some(position)` when THIS verdict is itself a content-addressed
    /// cache-hit answering from that prior green (its provenance citation), `None` for a
    /// freshly-run gate. On a GREEN with a non-empty digest the `(position, unit)` is
    /// recorded in the content cache insert-if-absent, so the earliest green for a digest
    /// stays the cited source and a red never enters the cache.
    ///
    /// Returns the recorded row's `(event id, position)`, or `None` when its key was already
    /// recorded and nothing was appended.
    fn emit_gate_verdict(
        &self,
        row: &VerdictRow,
        digest: &str,
        cache_hit_of: Option<u64>,
    ) -> Result<Option<(String, u64)>, Error> {
        // Idempotency guard, identical to `emit_keyed_meta`: a key already recorded (seeded at
        // run start or emitted this process) is a replay - append nothing. The run_gates
        // hit-site already checks the exact-key replay before calling here, so on the live path
        // the key is always new; the guard keeps a double-call safe.
        if !self.replayed_keys.insert(row.replay_key) {
            return Ok(None);
        }
        self.record_gate_verdict(row, digest, cache_hit_of)
            .map(Some)
    }

    /// [`emit_gate_verdict`](RunCtx::emit_gate_verdict) past its replay-key guard: the caller
    /// has already claimed `row`'s key.
    fn record_gate_verdict(
        &self,
        row: &VerdictRow,
        digest: &str,
        cache_hit_of: Option<u64>,
    ) -> Result<(String, u64), Error> {
        // `flaky` is the FlakyVerdict annotation (spec 10, unit 2, NO new event type): a gate
        // that failed then passed on a rerun is recorded as a PASS carrying `flaky: true`, a
        // pass-with-warning the ledger can surface without it demoting the ratchet. The input
        // digest and any cache-hit citation ride as metadata (spec 12: no new event type).
        let mut ev = row.event_addressed(&self.verdict_key, &self.run_id, digest);
        if let Some(pos) = cache_hit_of {
            ev = ev.with_meta(META_CACHE_HIT, pos.to_string());
        }
        let id = ev.id.clone();
        let pos = self.append_and_fold(ev)?;
        self.gate_verdicts.lock().unwrap().insert(
            row.replay_key.to_string(),
            RecordedVerdict {
                pass: row.pass,
                evidence: row.evidence.to_string(),
                id: id.clone(),
                position: pos,
                verified: true,
                commit: row.commit.to_string(),
            },
        );
        // Only a GREEN with a real content address enters the cache, and only if no earlier
        // green already claimed this digest - so the cited source is stable and a red must
        // always re-prove. A cache-hit re-emit carries the same digest, so this is a no-op for
        // it (the original green stays the source). The cited position is the one the store
        // ISSUED for this verdict.
        if row.pass && !digest.is_empty() {
            self.green_digests.record(digest, pos, row.unit);
        }
        Ok((id, pos))
    }

    /// How the exact-key replay answers the gate recorded under `key` (signed verdicts), or `None`
    /// when no verdict is recorded under it. The latest row of `key`'s re-verify chain
    /// ([`reverify_key`]) answers: a red is acted on as recorded, and so is a pass a settle record
    /// cites, which is history. Any other pass is the frontier and is acted on only when its MAC
    /// verifies under the live key and it gated `commit`, the commit the gate would run on now
    /// (empty when it runs on no tree); otherwise the gate runs again under the next re-verify
    /// key, so a verdict this driver cannot vouch for never decides a unit.
    fn recorded_verdict(&self, key: &str, commit: &str) -> Option<Recorded> {
        let latest = {
            let verdicts = self.gate_verdicts.lock().unwrap();
            let mut latest = verdicts.get(key)?;
            let mut n = 0;
            while let Some(v) = verdicts.get(&reverify_key(key, n + 1)) {
                latest = v;
                n += 1;
            }
            (latest.clone(), n)
        };
        let (latest, n) = latest;
        let settled = self.settled.lock().unwrap().contains(&latest.position);
        let same_tree = latest.commit.is_empty() || commit.is_empty() || latest.commit == commit;
        if !latest.pass || settled || (latest.verified && same_tree) {
            return Some(Recorded::Act(latest));
        }
        let mut why = format!(
            "re-run: unverified recorded pass at log position {}",
            latest.position
        );
        if latest.verified {
            why.push_str(&format!(
                " (it gated commit {}, and the gate runs on {commit} now)",
                latest.commit
            ));
        }
        why.push_str("; ");
        Some(Recorded::Rerun {
            key: reverify_key(key, n + 1),
            why,
        })
    }

    /// Settle the gate battery `scope` (a unit, or `deferred`) just completed (signed verdicts):
    /// record one settle record ([`settle_record`]) citing the passes it acted on or wrote,
    /// `acted` as `(event id, position)`, that no settle record cites yet, so a later process
    /// re-reaching them replays them as history. Nothing is recorded when every one is settled.
    fn settle_battery(&self, scope: &str, acted: &[(String, u64)]) -> Result<(), Error> {
        let fresh: Vec<&(String, u64)> = {
            let settled = self.settled.lock().unwrap();
            acted.iter().filter(|(_, p)| !settled.contains(p)).collect()
        };
        if fresh.is_empty() {
            return Ok(());
        }
        let ids: Vec<String> = fresh.iter().map(|(id, _)| id.clone()).collect();
        let record = settle_record(scope, &ids);
        let key = record
            .meta
            .get(META_REPLAY_KEY)
            .cloned()
            .unwrap_or_default();
        if self.replayed_keys.insert(&key) {
            self.append_and_fold(record)?;
        }
        self.settled
            .lock()
            .unwrap()
            .extend(fresh.iter().map(|(_, p)| *p));
        Ok(())
    }

    /// Mark `dir` as `unit`'s worktree, one a `rigger gate <id>` request may gate
    /// ([`answer_gate_request`](RunCtx::answer_gate_request)), for as long as the returned guard
    /// lives.
    fn live_unit(&self, dir: &str, unit: &str) -> LiveUnit<'_> {
        let path = canonical_dir(dir);
        self.live_units
            .lock()
            .unwrap()
            .insert(path.clone(), unit.to_string());
        LiveUnit {
            live: &self.live_units,
            path,
        }
    }

    /// Answer a `rigger gate <id>` request (signed verdicts): run the declared gate on the
    /// committed tree of a unit worktree this run is driving now ([`gate_once`], the gate run and
    /// input resolution the driver's own gates use, under the machine-wide build budget), sign
    /// and record its verdict under that unit, and reply with it and the row's log position. A
    /// green so recorded answers the driver's own gate on that commit as a cache hit. A request
    /// naming any other directory, an undeclared gate, a dirty tree or a tree with no commit is
    /// refused with the reason, and records nothing. No lock is held while the gate runs, so the
    /// run drives on beside it.
    fn answer_gate_request(&self, request: GateRequest) -> GateReply {
        self.gate_request(&request)
            .unwrap_or_else(|e| GateReply::Refused {
                reason: without_halt_markers(e).0,
            })
    }

    /// [`answer_gate_request`](RunCtx::answer_gate_request), its refusal as the error.
    fn gate_request(&self, request: &GateRequest) -> Result<GateReply, Error> {
        let unit = self
            .live_units
            .lock()
            .unwrap()
            .get(&canonical_dir(&request.dir))
            .cloned()
            .ok_or_else(|| {
                Error(format!(
                    "gate: {} is not the worktree of a unit this run is driving; run `rigger \
                     gate <id>` from the unit worktree the driver handed you",
                    request.dir
                ))
            })?;
        let run = gate_once(
            self.cfg,
            self.deps.gates,
            &self.taxonomy,
            &self.deps.repo,
            &request.dir,
            &request.gate,
            self.run_base_env(),
        )?;
        // The first verb key for this commit no verdict holds yet, claimed in the one lookup.
        let key = (0..)
            .map(|n| gate_verb_key(&unit, &run.gate, &run.commit, n))
            .find(|k| self.replayed_keys.insert(k))
            .unwrap_or_default();
        let row = VerdictRow {
            replay_key: &key,
            unit: &unit,
            gate: &run.gate,
            pass: run.pass,
            flaky: run.flaky,
            evidence: &run.evidence,
            command: &run.command,
            commit: &run.commit,
        };
        let (_, position) = self.record_gate_verdict(&row, &run.digest, None)?;
        Ok(GateReply::Ran {
            gate: run.gate,
            pass: run.pass,
            commit: run.commit,
            digest: run.digest,
            evidence: run.evidence,
            position,
        })
    }

    /// The coverage gate, routed through flagSpecDefect (§3.2, §4.4, §8): a remaining
    /// gap is a spec defect, so emit a SpecDefect event with the reason, then halt by
    /// returning the error (the conductor never silently deviates around a gap). The error
    /// adds what a person does about it, since it is the run's fault hold's text
    /// ([`held_on_a_fault`]). The way on is a new `rigger run`, never `rigger release` alone: an
    /// amended spec's criteria begin a new run and an amended workflow drifts the pinned
    /// definition, and the release's relaunch adopts the held run as pinned, refusing both.
    fn check_coverage_or_flag(
        &self,
        stages: &BTreeMap<String, Stage>,
        criteria: &[String],
    ) -> Result<(), Error> {
        if let Some(reason) = coverage_gap(stages, criteria) {
            self.emit(TYPE_SPEC_DEFECT, json!({"reason": reason}))?;
            return Err(Error(format!(
                "{reason}; to continue, amend the spec or the workflow until a stage with an \
                 LLM verifier covers every criterion, then start `rigger run` again, with \
                 `--rebase-definition` after a workflow change"
            )));
        }
        Ok(())
    }

    /// The width (spec 102): how many units are in flight at once across the run, and how many
    /// review lenses of one step run side by side. `defaults.max_parallel_units` when declared;
    /// unset, the build budget's slot count ([`build_budget_of`]), so as many units run at once
    /// as builds may, and an unlimited budget (`0` slots) leaves it unbounded (`0`).
    fn unit_width(&self) -> usize {
        match self.cfg.workflow.defaults.max_parallel_units {
            0 => build_budget_of(self.cfg).slots() as usize,
            declared => declared as usize,
        }
    }

    /// Run one wave of `ready` stages and answer whether the width bound admitted any of them.
    ///
    /// Admission is CONTINUOUS: the wave admits, in `ready` order, every stage [`admissible`]
    /// allows, then waits for ANY running stage to resolve and admits again - so a stage that
    /// finishes frees its slot for the next waiting one at once, instead of every admitted
    /// stage waiting for the slowest of its batch. The wave returns when nothing runs and
    /// nothing more can be admitted; a stage still waiting then (its slot or its files held
    /// by a unit in flight off-process) is left neither integrated nor terminal, so a later
    /// wave (or a resumed step) offers it again.
    ///
    /// With a `frontier`, a landing also widens the wave: once a stage integrates, every stage
    /// the frontier now finds ready that the wave has not offered joins `waiting`
    /// ([`Self::landing_joins`]), so a unit whose need just landed takes a free slot at once
    /// instead of waiting for the slowest stage of the wave. The run loop passes its own
    /// frontier; the planning prelude passes `None`, because the proposed units a `plan`
    /// landing would make ready must first be harvested and pass the plan-critique gate.
    ///
    /// The width bound (spec 102, criterion 1): [`Self::unit_width`] caps how many units are in
    /// flight AT ONCE across the WHOLE run, `0` being unbounded. `in_flight` is seeded from the log
    /// at run start (see `run`'s own seed), so a crash-resumed process counts a spawn still in
    /// flight, and a stage that PARKS keeps its slot. The co-scheduling rule (§3.2, §8): a stage
    /// is admitted only while its safe radius conflicts with no unit in flight that the partition
    /// [holds it apart from](Self::partition_holds_apart) ([`radii_conflict`]: a shared file, or
    /// an empty radius), so two overlapping units the rule is in force for never run at once.
    fn run_wave(
        &self,
        stages: &BTreeMap<String, Stage>,
        ready: &[String],
        frontier: Option<&Frontier<'_>>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
        in_flight: &mut HashSet<String>,
    ) -> Result<bool, Error> {
        let width = self.unit_width();
        let mut radii = self.wave_radii(stages, ready, in_flight)?;
        let mut offered: HashSet<String> = ready.iter().cloned().collect();
        let mut waiting: Vec<String> = ready.to_vec();
        let mut running: HashSet<String> = HashSet::new();
        let mut admitted_any = false;
        let mut first_err = None;
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| loop {
            let mut i = 0;
            while i < waiting.len() {
                if !admissible(&waiting[i], width, in_flight, &radii, |a, b| {
                    self.partition_holds_apart(stages, a, b)
                }) {
                    i += 1;
                    continue;
                }
                let name = waiting.remove(i);
                admitted_any = true;
                running.insert(name.clone());
                in_flight.insert(name.clone());
                let st = stages[&name].clone();
                let done_tx = done_tx.clone();
                s.spawn(move || {
                    // A panicking stage is re-raised on the wave's own thread below, exactly as
                    // joining it would, instead of leaving the wave waiting on a stage that will
                    // never report.
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.start_and_run_stage(&name, &st)
                    }));
                    let _ = done_tx.send((name, r));
                });
            }
            if running.is_empty() {
                break;
            }
            let (name, r) = done_rx
                .recv()
                .expect("a running stage always reports before the wave ends");
            running.remove(&name);
            let r = r.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
            let landed = matches!(r, Ok(true));
            self.settle_stage(name, r, integrated, terminal, in_flight, &mut first_err);
            if !landed || first_err.is_some() {
                continue;
            }
            let Some(frontier) = frontier else {
                continue;
            };
            match self.landing_joins(frontier, stages, &offered, integrated, terminal, in_flight) {
                Ok(Some((joined, joined_radii))) => {
                    radii = joined_radii;
                    offered.extend(joined.iter().cloned());
                    waiting.extend(joined);
                }
                Ok(None) => {}
                Err(e) => first_err = Some(e),
            }
        });
        match first_err {
            Some(e) => Err(e),
            None => Ok(admitted_any),
        }
    }

    /// The stages a landing in a running wave made ready, to join that wave at once: those
    /// `frontier` now finds ready that the wave has not `offered`, checked against the fan-out
    /// gate invariant, with the co-scheduling radii recomputed over every ready stage the way
    /// [`Self::wave_radii`] computes them at a wave's start. `None` when nothing joins: no new
    /// stage is ready, or a review queued a compensation (the run loop drains it once the wave ends, and
    /// a stage that needs the condemned unit must not start before that).
    fn landing_joins(
        &self,
        frontier: &Frontier<'_>,
        stages: &BTreeMap<String, Stage>,
        offered: &HashSet<String>,
        integrated: &HashSet<String>,
        terminal: &HashSet<String>,
        in_flight: &HashSet<String>,
    ) -> Result<Option<(Vec<String>, WaveRadii)>, Error> {
        if !self.compensations.lock().unwrap().is_empty() {
            return Ok(None);
        }
        let ready = frontier.ready(stages, integrated, terminal);
        let joined: Vec<String> = ready
            .iter()
            .filter(|name| !offered.contains(*name))
            .cloned()
            .collect();
        if joined.is_empty() {
            return Ok(None);
        }
        frontier.check(stages, &joined)?;
        Ok(Some((joined, self.wave_radii(stages, &ready, in_flight)?)))
    }

    /// Record one resolved stage of a wave: it is terminal for this process and frees its slot,
    /// except that a PARKED stage keeps it (its spawn is still running off-process). The first
    /// wave-collapsing error is kept in `first_err`.
    fn settle_stage(
        &self,
        name: String,
        r: Result<bool, Error>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
        in_flight: &mut HashSet<String>,
        first_err: &mut Option<Error>,
    ) {
        terminal.insert(name.clone());
        // Freed for every genuine resolution; the PARKED arm below re-occupies the slot - the
        // spawn is still actually running, off-process, and a fresh candidate must not be
        // admitted in its place.
        in_flight.remove(&name);
        match r {
            Ok(true) => {
                integrated.insert(name);
            }
            Ok(false) => {}
            // A PARKED unit (its driver hit an unrecorded frontier,
            // [`is_parked`]) is neither integrated nor failed: it unwound
            // cleanly, its spawn left for a later pass over the log. Record no
            // lesson and do not collapse the wave to an error - the run loop
            // finds no newly-ready units and returns, so the conductor pass
            // ends once every in-flight spawn in the wave is parked. Flag the park so the phase
            // boundary holds the deferred gate until a later step drains the frontier and the tree
            // is fully assembled.
            Err(e) if is_parked(&e) => {
                in_flight.insert(name);
                self.parked.store(true, Ordering::SeqCst);
            }
            // A HALT - any of the [`HALT_MARKERS`] (a degenerate reviewer, a gating
            // persona's verdict-channel mismatch, a plan-stage commit-landing fault, a
            // landing refused by the run checkout's local changes, a unit's infra reruns
            // past the taxonomy's infra limit, a gate's failed guard probe, a git step on a
            // unit's branch or worktree that failed, a review or conflict-resolver spawn crash
            // no infra retry reran) - is an infrastructure or configuration
            // fault, not the unit's failure. ONE arm for all of them: propagate the loud
            // halt as the wave's error with the recognition marker stripped (so the
            // operator's message stays clean), emit NO per-unit lesson here (it would
            // misattribute the fault to the unit under work; `land_refused` records its
            // own path-naming lesson before minting its marker), and charge no attempt -
            // no UnitFailed/UnitEscalated is written on any halt's path.
            Err(e) if HALT_MARKERS.iter().any(|m| carries_marker(&e, m)) => {
                if first_err.is_none() {
                    *first_err = Some(without_halt_markers(e));
                }
            }
            Err(e) => {
                // EVERY erroring stage leaves a record, not just the first
                // (item 8): the wave collapses to a single returned error, so
                // without this the run record could not explain the stages
                // whose errors were dropped. Emit a lesson naming the stage
                // and its error before the collapse, so the log accounts for
                // each terminal stage. The error never propagated up
                // mid-stage, so the lesson is best-effort: its outcome is
                // discarded and the stage's own error is what returns.
                //
                // adj-u104c5 REQUIRED FIX 2
                // (sdet-u104c5-failure-marker-leaks-unstripped-into-operator-visible-
                // text): this is the LAST arm any driver spawn `Err` reaches before
                // becoming operator-facing text - strip a FAILURE_MARKER-bracketed
                // class here too, as defense in depth alongside the leaf sites that
                // already strip it (`spawn_err`, the review-tier and plan-critique
                // wraps), so no current or future call site that lets an `Err`
                // reach this generic fallback unformatted can leak the raw marker.
                // A no-op for every marker-free error (every other driver, or text
                // a leaf site already cleaned).
                let msg = strip_failure_marker(&e);
                let lesson = {
                    let msg = without_refusal_markers(&msg);
                    format!("stage {name:?} failed in its wave: {msg}")
                };
                let _ = self.emit_lesson(None, &name, &lesson, None, None);
                // A charged unit's retry marker rides on to the run's fault hold
                // ([`held_on_a_fault`]), which strips it; a bare refusal's goes here.
                if first_err.is_none() {
                    *first_err = Some(Error(msg.replace(CONTENT_REFUSAL_MARKER, "")));
                }
            }
        }
    }

    /// The SAFE-SUPERSET radius (spec 16 unit 3) of each ready stage AND each unit already in
    /// flight - one parked in an earlier wave still runs off-process, so a ready unit is compared
    /// with it too - that the wave's co-scheduling rule is [in force for](Self::partition_applies).
    /// A unit the rule is not in force for gets no radius here, so a radius recorded before a
    /// unit starts says the rule holds for that unit. The radius is the RECORDED
    /// one: the unit's latest `BlastRadiusComputed` in this run, the same radius the retention
    /// metric reads and a crash-resumed driver re-reads, so the live decision and the log agree.
    /// A unit with no recorded radius yet has its [`grounded_blast_radius`](Self::grounded_blast_radius)
    /// computed and recorded at attempt 0 here - the record its first attempt would otherwise
    /// make - and read back the same way. A grounder that records nothing (no structural index)
    /// has the computed radius used as is. A unit in flight that is neither recorded nor a stage
    /// of this workflow gets the empty radius, which conflicts with every unit (fail-safe).
    fn wave_radii(
        &self,
        stages: &BTreeMap<String, Stage>,
        ready: &[String],
        in_flight: &HashSet<String>,
    ) -> Result<WaveRadii, Error> {
        let mut held = ready
            .iter()
            .chain(in_flight)
            .filter(|name| self.partition_applies(stages, name))
            .peekable();
        if held.peek().is_none() {
            return Ok(HashMap::new());
        }
        let mut recorded: HashMap<String, Vec<String>> = self
            .read_current_run()?
            .iter()
            .filter_map(crate::metrics::recorded_radius)
            .collect();
        let mut radii = HashMap::new();
        for name in held {
            if radii.contains_key(name) {
                continue;
            }
            let safe = match (recorded.remove(name), stages.get(name)) {
                (Some(safe), _) => safe,
                (None, Some(st)) => {
                    let stamped = self.grounded_blast_radius_stamped(st, None);
                    self.record_blast_radius(st, 0, &stamped)?;
                    stamped.radius.safe
                }
                (None, None) => Vec::new(),
            };
            radii.insert(name.clone(), safe);
        }
        Ok(radii)
    }

    /// Whether the co-scheduling rule holds units `a` and `b` apart when their radii conflict
    /// (§3.2, §8): it is [in force](Self::partition_applies) for both. Admission, a landing's
    /// joiners and the plan critique's overlap header all ask this one question, so a unit the
    /// rule is not in force for is never held back by it and never holds another back.
    fn partition_holds_apart(&self, stages: &BTreeMap<String, Stage>, a: &str, b: &str) -> bool {
        self.partition_applies(stages, a) && self.partition_applies(stages, b)
    }

    /// Whether the co-scheduling rule is in force for unit `name`: a grounder computes radii,
    /// and its stage [asks for it](Self::partitions_by_blast). A unit in flight that is no stage
    /// of this workflow is held to the rule, since nothing says it does not ask (fail-safe).
    fn partition_applies(&self, stages: &BTreeMap<String, Stage>, name: &str) -> bool {
        self.deps.grounder.is_some()
            && stages
                .get(name)
                .is_none_or(|st| self.partitions_by_blast(st))
    }

    /// Whether `st` asks for by-blast-radius partitioning: its own `partition` when set,
    /// otherwise `defaults.partition`, is `by-blast-radius`.
    fn partitions_by_blast(&self, st: &Stage) -> bool {
        let partition = if st.partition.is_empty() {
            &self.cfg.workflow.defaults.partition
        } else {
            &st.partition
        };
        partition.eq_ignore_ascii_case("by-blast-radius")
    }

    fn start_and_run_stage(&self, name: &str, st: &Stage) -> Result<bool, Error> {
        // UnitStarted carries the assigned agent, its dependencies, and the unit's
        // DETERMINISTIC branch, so the graph can project ASSIGNED_TO (unit->agent) and
        // BLOCKS (need->unit), and the ledger records the durable checkpoint branch
        // (resume-continuity) the unit's committed work persists on across runs.
        // UnitStarted is a once-per-unit checkpoint (replay-keyed on the unit id), so a
        // step re-running the conductor over recorded history does not re-append it -
        // the double-count that would otherwise deflate the metrics denominators on
        // every replay step (finding adv-replay-dup-lifecycle).
        // Stamp the requested model ALIAS (spec 05 line 52): UnitStarted is the spawn's
        // first recorded unit event and the alias is known at spawn time, so it names the
        // model asked for even before any result. The resolved id is not known yet - it
        // arrives on the spawn's later status events once the worker reports it.
        //
        // ADOPTION KEYS ON THE CRITERION (spec 88, decided): resolved BEFORE the emit
        // below, so a genuinely fresh unit's FIRST (and only, `emit_keyed_meta` is
        // replay-keyed) UnitStarted records the adoption in the SAME event as its own
        // branch/agent - never a second event, and never a window where the emitted
        // record and the actual worktree seed could disagree. Computed unconditionally
        // on every call (one read of the lifecycle types), but its own durable provenance write
        // and git side effect only ever mutate once - see
        // [`Self::adopt_prior_criterion_branch`]'s own doc comment (round 4: the
        // provenance below is never freshly re-derived once decided, so this call is
        // also what a crash-resumed process reads back rather than losing).
        let adopted_from = self.adopt_prior_criterion_branch(st)?;
        self.emit_keyed_meta(
            &format!("{name}/started"),
            ledger::TYPE_UNIT_STARTED,
            unit_started_payload(name, st, &unit_branch(name), adopted_from.as_ref()),
            // UnitStarted is a once-per-unit checkpoint, so it names the model the unit's
            // FIRST attempt asks for: a chosen model, or rung 0 of its persona's cascade. The
            // model each attempt asks for rides on the per-attempt green/verified status
            // events below (spec 10 unit 4).
            &[(META_MODEL_ALIAS, &self.agent_model(st, &st.agent, 0))],
        )?;
        self.run_stage(st)
    }

    fn run_stage(&self, st: &Stage) -> Result<bool, Error> {
        // Async manual-gate queue (§4.3): a stage whose effective autonomy is Manual
        // pauses - its gate is awaiting a human, so emit ManualReview and leave the
        // unit pending (Ok(false), NOT escalated). Independent units in the same wave
        // run concurrently and advance regardless. Only an explicit `autonomy: manual`
        // pauses; the AutoNotify default runs and integrates unattended.
        if self.stage_paused_for_review(st) {
            // The pause recurs every step while the unit awaits a human, so it is
            // replay-keyed on the unit id: the frontier reports one ManualReview, not a
            // fresh one each re-step (spec 04, criterion 4).
            self.emit_keyed(
                &format!("{}/manual-review", st.name),
                TYPE_MANUAL_REVIEW,
                json!({"id": st.name, "unit": st.name}),
            )?;
            // A paused unit is terminal-inserted but NOT integrated and does no work
            // this step, so the tree is not final: flag the pause so the phase boundary
            // holds the deferred gate rather than record it against a tree missing this
            // unit (findings rf-converged-ignores-budget-refusal /
            // adv-confirm-converged-nonpark-partial-tree).
            self.manual_review.store(true, Ordering::SeqCst);
            return Ok(false);
        }
        if is_fan_out(st) {
            return self.run_fan_out_stage(st);
        }
        // First-green-wins speculation (spec 13, unit 3): a fresh unit class declaring
        // `speculation_width: K > 1` races K parallel implementer candidates and integrates the
        // first gate-green adjudicator-approved one. `run_speculation` owns the K isolated
        // worktrees' whole lifecycle. Default width 1 falls through to the single-lane path
        // below, byte-for-byte unchanged (speculation defaults off).
        if self.speculates(st)? {
            return self.run_speculation(st);
        }
        // Resume-continuity: decide whether this unit CONTINUES from a prior window's
        // recorded phase (its deterministic branch carries committed work) or runs the
        // full lifecycle fresh. Computed before the worktree is created so a resumed
        // unit reuses its branch's work instead of re-implementing from scratch.
        let phase = self.resume_phase(st)?;
        let wt = self.stage_worktree(st)?;
        let dir = wt.as_ref().map(|w| w.dir.clone()).unwrap_or_default();
        // Out-of-band any-parked signal (spec 64 c1 round 4,
        // sdet-u1c1-r3-unit-worktree-torn-down-beside-genuine-park): the SAME shape
        // `run_fan_out_stage` reads from `run_fan_out_review_loop` for the review-worktree
        // kind, applied here one level up for the UNIT-worktree kind. `run_single_stage`
        // threads this straight through to `review_unit`'s lens tier
        // (`run_review_agents_concurrently`), which sets it the moment ANY lens in ANY
        // concurrent chunk parks - independently of which single
        // `Result` this call ultimately propagates. Without this, a genuine terminal error
        // from one lens in a chunk (correctly prioritized over a co-chunked park by the
        // swap in `run_review_agents_concurrently`) would read as a plain non-parked Err
        // here, and the UNIT's own durable worktree would be torn down out from under a
        // sibling lens that is genuinely parked and will resume in this exact worktree from
        // a later conductor process - the mirror image of the review-worktree defect this
        // criterion exists to close.
        let any_parked = std::sync::atomic::AtomicBool::new(false);
        // While the unit's lifecycle drives its worktree, a `rigger gate <id>` request from it
        // may be answered (signed verdicts).
        let live = (!dir.is_empty()).then(|| self.live_unit(&dir, &st.name));
        let mut open = OpenAttempt::default();
        let result = self.run_single_stage(st, wt.as_ref(), &dir, phase, &any_parked, &mut open);
        drop(live);
        // Git refusing a step on the unit's own work ended the attempt `open` holds: it is
        // charged like a failed gate, the REQUIRED list it owed still owed, and the tree is kept
        // for the next attempt, which a release of the run's hold launches with the refusal in
        // its prompt. The attempt that spends the bound escalates with its work kept on the
        // unit's kept ref, off its branch, and its tree goes as any escalated unit's does.
        let refused = matches!(&result, Err(e) if refused_unit_work(e));
        let result = match result {
            Err(e) if refused => self.charge_refused_work(st, wt.as_ref(), &open, &e),
            other => other,
        };
        let kept_for_retry = refused && result.is_err();
        // Any other drive that ends on an error leaves the run held, and its release re-enters
        // the unit in this same tree: a tree holding work no commit records (a halted spawn's
        // tree git could not capture, an attempt whose checkpoint git did not answer) is kept
        // for it, one whose status cannot be read counted as holding work. A HALT NEVER
        // DISCARDS A TREE (spec 89, criterion 1).
        let holds_work = result.is_err() && wt.as_ref().is_some_and(|w| tree_is_dirty(&w.dir));
        // A PARKED return is not the stage ending - it is the stage HANDING WORK to
        // out-of-process agents that run BETWEEN conductor processes, in this worktree,
        // against this build cache. Removing either here deletes the tree the parked
        // agents were assigned (recorded at 10+ restorations per unit) and, worse,
        // desynchronizes the gate-verdict cache from its artifacts: a build gate
        // cache-hits on an unchanged digest while its `target/debug` binary is gone,
        // and every test spawning the binary fails NotFound - unconvergeable by
        // construction. So a parked unwind KEEPS worktree, cache,
        // and branch; teardown happens on the TERMINAL returns only. The full
        // phase-aware lifecycle (ensure-on-park, sweep liveness) is specced separately;
        // this is the minimal keep that lets the loop converge at all.
        //
        // `parked_unwind` reads `any_parked` FIRST, apart from whichever single Result
        // `run_single_stage` propagates - a chunk with a genuine error AND a park answers
        // this independently of which one the swap prioritized (see the comment above).
        let parked_unwind =
            any_parked.load(Ordering::SeqCst) || matches!(&result, Err(e) if is_parked(e));
        if let Some(w) = &wt {
            if !parked_unwind && !kept_for_retry && !holds_work {
                self.remove_or_say(w);
            }
            // The unit's branch is its DURABLE checkpoint (resume-continuity): it must
            // survive an interrupted unit so the next run reuses its committed work.
            // Delete it ONLY on a SUCCESSFUL integrate (Ok(true)), where the branch has
            // already merged into the base and the checkpoint has served its purpose -
            // the merged work lives in the base now. An un-integrated unit (Ok(false),
            // an Err, a pause/escalation, or a crash before this line) KEEPS its branch.
            // Deletion happens after the worktree dir is removed, since git refuses to
            // delete a branch that is still checked out in a worktree. The unit's recorded keeps
            // ([`Worktree::keep_tree_aside`]) go with its branch ([`worktree::reap_keeps`]).
            if matches!(result, Ok(true)) {
                let _ = Worktree::delete_branch(&self.deps.repo, &w.branch);
                let keeps = self.recorded_keeps(&st.name);
                let _ = worktree::reap_keeps(&self.deps.repo, &w.branch, keeps);
            }
        }
        result
    }

    /// Whether this stage's gate is paused for human review (§4.3): its effective
    /// autonomy (the stage override, else `defaults.autonomy`) is Manual and it has a
    /// gate to pause on. `gate::decide` maps Manual to `Action::Pause`.
    fn stage_paused_for_review(&self, st: &Stage) -> bool {
        if st.gates.is_empty() {
            return false;
        }
        let raw = if st.autonomy.is_empty() {
            &self.cfg.workflow.defaults.autonomy
        } else {
            &st.autonomy
        };
        let probe = Gate {
            id: String::new(),
            run: String::new(),
            kind: gate::Kind::Core,
            autonomy: gate::parse::<gate::Autonomy>(raw),
            history: Vec::new(),
        };
        gate::decide(&probe) == gate::Action::Pause
    }

    /// Select the review panel for a unit by its observable risk (spec 03 / spec 13
    /// unit 4), routing to the LIGHT or FULL tier via [`route_review_tier`] over the
    /// unit's [`effective_review_panel`](crate::config::Workflow::effective_review_panel).
    /// `blast_radius` is the unit's `.safe` structural blast-radius view (spec 16 unit 3), passed down from
    /// [`review_unit`](RunCtx::review_unit) via a separate
    /// [`grounded_blast_radius`](RunCtx::grounded_blast_radius) call - the UNCAPPED
    /// structural-width superset on the symbols grounder, equal to the grounded seed on the
    /// default lane - and `flapped` is whether the unit's gates flapped (it took
    /// remediation to reach green). When the effective panel carries no `tiers` policy,
    /// every unit routes to the full panel unchanged.
    fn select_review_panel<'a>(
        &'a self,
        st: &'a Stage,
        blast_radius: &[String],
        flapped: bool,
    ) -> TierRouting<'a> {
        route_review_tier(
            self.cfg.workflow.effective_review_panel(st),
            blast_radius,
            flapped,
        )
    }

    /// Log a unit's review-tier routing decision with its inputs (spec 03 / spec 13
    /// unit 4: "every routing decision logged with its inputs"). Rides the existing
    /// `UnitStatus` vocabulary as the fold-neutral [`STATUS_REVIEW_TIER`] marker - a
    /// token `Status::parse` does not recognize, so folding leaves the unit's status
    /// untouched and adds NO new event type (spec 13 global constraint); the routing
    /// inputs land in the unit's evidence (all stringified - evidence is
    /// `BTreeMap<String, String>`). Keyed per unit + attempt so a resumed run
    /// re-appends it exactly once. Called ONLY when a depth policy is configured, so a
    /// workflow without tiers emits nothing new - the shipped default is byte-for-byte
    /// unchanged.
    fn log_review_tier(
        &self,
        st: &Stage,
        attempt: u32,
        routing: &TierRouting,
    ) -> Result<(), Error> {
        self.emit_keyed(
            &review_tier_key(&st.name, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_REVIEW_TIER,
                "evidence": {
                    "review-tier": routing.tier,
                    "blast-radius": routing.blast_radius.to_string(),
                    "threshold": routing.threshold.to_string(),
                    "high-risk-path": routing.high_risk_hit.clone().unwrap_or_default(),
                    "empty-radius": routing.empty_radius.to_string(),
                    "flapped": routing.flapped.to_string(),
                },
            }),
        )
    }

    /// The cwd-isolation invariant for EVERY spawned agent (the worktree-isolation
    /// fix): an agent NEVER runs in the live main-repo checkout. A spawn's `dir`
    /// becomes the agent's working directory (a process host's `current_dir`, the
    /// Agent SDK's `cwd`); an EMPTY `dir` makes the agent inherit the driver's own
    /// cwd, which - for a driver run from the repo root - IS the main
    /// checkout. With `bypassPermissions` on, the agent can then edit the live repo,
    /// so the implementer's edits (and any reviewer that writes via Bash/Edit) land
    /// in the checkout the gates and review never look at, and the unit can never
    /// converge. This guard makes that impossible BY CONSTRUCTION: whenever a repo is
    /// configured, every lifecycle spawn must carry a non-empty `dir` that is a
    /// worktree, never the repo toplevel itself. (A repo-less run has no checkout to
    /// corrupt, so an empty `dir` - the project cwd - is allowed there.)
    fn assert_isolated_cwd(&self, role: &str, agent_id: &str, dir: &str) -> Result<(), Error> {
        if self.deps.repo.is_empty() {
            // No repo => no main checkout to protect; the project cwd is the workspace.
            return Ok(());
        }
        if dir.is_empty() {
            return Err(Error(format!(
                "{role} {agent_id:?} would run in the main repo checkout (empty cwd \
                 inherits the driver's cwd = the repo root); a worktree dir is required"
            )));
        }
        if same_path(dir, &self.deps.repo) {
            return Err(Error(format!(
                "{role} {agent_id:?} would run directly in the main repo checkout \
                 ({dir:?}); a worktree dir distinct from the repo root is required"
            )));
        }
        Ok(())
    }

    /// The choice in force for the unit stage `st` runs: the stage's own with what the unit's
    /// rejects chose (`rechosen`) laid over it, so a reject's entry for an agent beats the
    /// planner's, one a later refine writes included. [`Self::stage_agent`] launches the unit's
    /// spawns at it and [`Self::review_unit`] shows it to the adjudicator.
    fn choice_in_force(&self, st: &Stage) -> RunAtMap {
        let mut in_force = st.run_at.clone();
        if let Some(rechosen) = self.rechosen.lock().unwrap().get(&st.name) {
            in_force.lay_over(rechosen.clone());
        }
        in_force
    }

    /// The agent `agent_id` as stage `st` spawns it as `role` on `attempt`: its persona with the
    /// [`Self::choice_in_force`] for that id laid over it ([`AgentDef::running_at`]), or the
    /// persona unchanged where none is. Every spawn of a unit reads its agent here, so one agent
    /// id in two roles of a unit runs at one choice. The stage error names the stage, the role
    /// and the id when no agent defines it.
    fn stage_agent(
        &self,
        st: &Stage,
        role: &str,
        agent_id: &str,
        attempt: u32,
    ) -> Result<AgentDef, Error> {
        let persona = self.cfg.agents.get(agent_id).ok_or_else(|| {
            Error(format!(
                "stage {:?} references unknown {role} {agent_id:?}",
                st.name
            ))
        })?;
        Ok(match self.choice_in_force(st).0.get(agent_id) {
            Some(choice) => persona.running_at(choice, attempt),
            None => persona.clone(),
        })
    }

    /// Build a REVIEWER's spawn options. A reviewer writes no code to integrate, but
    /// it still has tools that touch the filesystem (every review agent has `Bash`;
    /// the sdet lens has `Edit`/`Write`), so it must NOT run in the live main checkout
    /// either - a `sed -i`, an `Edit`, a stray `git checkout` would corrupt the very
    /// repo the run integrates into. The faithful, read-only-intent cwd is the code
    /// the reviewer is judging: the UNIT'S worktree (where the implementer committed
    /// the diff under review). So a reviewer runs IN that worktree - it reads the
    /// unit's actual code, and any accidental write lands in the throwaway worktree,
    /// never the main repo. `assert_isolated_cwd` enforces the dir is a real worktree.
    // The reviewer coordinates (id, tier role, agent, worktree dir, attempt, parallelism,
    // stage) are each a distinct spawn input threaded straight into one SpawnOpts; the same
    // primitive-argument shape run_reviewer carries, allowed for the same reason.
    #[allow(clippy::too_many_arguments)]
    fn reviewer_spawn_opts(
        &self,
        id: &str,
        role: &str,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        parallel: bool,
        st: &Stage,
        // The routed review roster (spec 67, criterion 4): empty for a lens, else the role tokens
        // of every review step before this spawn's ([`step_roster`]) - always the CALLER's
        // already-computed value (`run_reviewer`'s own `reviews` parameter), never re-derived
        // here.
        reviews: &[String],
    ) -> Result<SpawnOpts, Error> {
        self.assert_isolated_cwd(role, agent_id, dir)
            .map_err(|refused| infra_fault(refused.0))?;
        // The unit cache this spawn builds into ([`Self::spawn_env`]), from its role alone: the
        // sdet-author builds the unit's own tree, so it keeps the unit's cache, warm for the
        // gates that run right after it; every review tier builds into the unit's review cache.
        let cache = if role == ROLE_SDET_AUTHOR {
            crate::worktree::UNIT_CACHE_PREFIX
        } else {
            crate::worktree::UNIT_REVIEW_CACHE_PREFIX
        };
        let agent_def = self.stage_agent(st, role, agent_id, attempt)?;
        let site = self.spawn_env(&self.build_env()?, dir, cache);
        Ok(SpawnOpts {
            system_prompt: self.build_system_prompt(&agent_def),
            dir: dir.to_string(),
            // A reviewer runs in the unit's existing worktree; it does not own a
            // fresh isolated worktree of its own (it must not get its writes merged).
            isolation: false,
            parallel,
            blast_radius: self.grounded_seed(st),
            // The reviewer's deterministic spawn id (its tier's role token + this
            // review's attempt), so a driver answers it from the log or parks it the
            // same way it does the implementer.
            id: id.to_string(),
            unit: st.name.clone(),
            stage: st.name.clone(),
            // The live work-line: the unit's criterion, so a reviewer spawn narrates the
            // WORK it is judging, not just `{unit}:{stage}` (spec 19a, c4).
            title: st.coverage.trim().to_string(),
            // The attempt the driver resolves this spawn's model for. The conductor stamps the
            // adjudicator's alias for the same attempt, so the two agree whether the model is
            // its persona's, a `model_ladder` rung or a chosen one.
            attempt,
            run_id: self.run_id.clone(),
            // The ONE build-environment authority resolved at the `cache` sibling of this `dir`
            // its role picks above - the unit's own for the sdet-author, the unit's review cache
            // for a review tier - so a reviewer's reproduction never builds into the cache the
            // unit's gates use.
            env: site.vars,
            build_cache: site.cache,
            reviews: reviews.to_vec(),
            // The headless host and the cli driver read `settings_json`; the other drivers
            // ignore it.
            settings_json: String::new(),
            // A fresh session; `continue_prior_session` points a later round's spawn at the
            // session to continue.
            resumed_from: String::new(),
            resume_task: String::new(),
            ..SpawnOpts::new(self.spawn_host())
        })
    }

    /// Point `opts` at the session `role`'s latest spawn on the same unit at an earlier attempt
    /// ran as ([`recorded_session`], read from the log), so the spawn continues it with
    /// `resume_task` - what changed since that session's last turn - instead of starting cold.
    /// `opts` is returned unchanged (a fresh spawn on its full prompt) when there is nothing to
    /// send (`resume_task` empty: no failure block, no round delta) or no earlier spawn of the
    /// role recorded a session (a first attempt, or a driver that runs none). A log that cannot
    /// be read is a fault the caller propagates, never a reason to start cold.
    fn continue_prior_session(
        &self,
        mut opts: SpawnOpts,
        role: &str,
        resume_task: Option<String>,
    ) -> Result<SpawnOpts, Error> {
        let Some(task) = resume_task.filter(|t| !t.trim().is_empty()) else {
            return Ok(opts);
        };
        let events = self.read_current_run()?;
        if let Some(prior) = recorded_session(&events, &opts.unit, role, opts.attempt, &opts.dir) {
            opts.resumed_from = prior;
            opts.resume_task = task;
        }
        Ok(opts)
    }

    /// Record the session spawn `opts` ran as on a [`STATUS_SPAWN_SESSION`] mark keyed by its
    /// spawn id, with the session it was asked to continue and the one it did continue, so a
    /// later attempt reads it back from the log and the log tells a fallback (asked, but none
    /// continued: the session was gone, so it ran fresh) from an ordinary fresh spawn. A result
    /// naming no session records nothing. A fallback is also said on the operator's log, when
    /// the spawn ran as a session other than the one it was asked to continue: a spawn the
    /// headless host answers from the run log continued none yet names the session its recorded
    /// result ran as, the requested one when that launch continued it.
    fn record_session(&self, opts: &SpawnOpts, result: &AgentResult) -> Result<(), Error> {
        if result.session_id.is_empty() {
            return Ok(());
        }
        if !opts.resumed_from.is_empty() && result.session_id != opts.resumed_from {
            (self.deps.log)(&format!(
                "spawn {}: session {} to resume is gone; it ran as a fresh session {}",
                opts.id, opts.resumed_from, result.session_id
            ));
        }
        self.emit_keyed_meta(
            &format!("{}/session", opts.id),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": opts.unit,
                "status": STATUS_SPAWN_SESSION,
                "attempt": opts.attempt,
                "dir": opts.dir,
            }),
            &[
                (META_SPAWN, &opts.id),
                (META_SESSION_ID, &result.session_id),
                (META_RESUME_REQUESTED, &opts.resumed_from),
                (META_RESUMED_FROM, &result.resumed_from),
            ],
        )
    }

    /// A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6, round 3,
    /// closing sdet-u103c6-r3-round-start-sha-live-not-log-derived-across-a-park): the
    /// round-start sha every guard in [`Self::review_unit`] restores residue against must
    /// itself be LOG-DERIVED, never a live `worktree::head_sha_of` read repeated on every
    /// entry into that function. A live re-read silently adopts an EARLIER tier's already-
    /// committed residue as the round's own new baseline the instant that tier's park -
    /// crossing tiers within one call (an earlier tier commits residue and returns `Ok`,
    /// a later tier parks), or a same-call SIBLING park in a concurrent chunk (one lens
    /// commits residue and returns `Ok` while a co-chunked sibling parks, so the chunk's
    /// own aggregated `Err` is the park, not a genuine error - see
    /// `run_review_agents_concurrently`) - makes `guard_review_round_tree_on_tier_err`
    /// skip its restore (correctly: an in-flight park has not resolved yet, so THIS call
    /// could not have left new residue) and this exact `(unit, attempt)` is entered again,
    /// either later in the SAME process's next step or by a wholly resumed process.
    ///
    /// Stamps a NEW dedicated, replay-keyed [`STATUS_REVIEW_ROUND_START`] mark
    /// ([`review_round_start_key`]) the FIRST time `review_unit` is entered for this
    /// `(unit, attempt)` - `attempt` is already lane-keyed on the speculation path
    /// (`review_unit`'s own `attempt` parameter IS the candidate's `lane` there) - carrying
    /// the sha `dir` holds at THAT moment, before any tier has run. A later re-entry for
    /// the SAME `(unit, attempt)` finds the key already in
    /// [`replayed_keys`](RunCtx::replayed_keys) (seeded from this run's own history at
    /// construction, or inserted by an earlier entry this same process) and reads the
    /// stamped value back via [`recorded_review_round_start_sha`] instead of re-deriving
    /// it, so a tier's residue from the FIRST entry never becomes a later entry's baseline.
    ///
    /// Deliberately never repurposes the `verified` stamp (round 3,
    /// adv-u103c6-r3-fix-direction-fails-on-speculation-path): on the single-lane path
    /// `verified` is emitted immediately before this same call and would be self-consistent
    /// there, but the speculation phase-B call site (`run_speculation`) runs `review_unit`
    /// BEFORE that lane's own `verified`/`green` are ever emitted - they are deferred to
    /// [`Self::emit_speculation_winner_status`], which runs only for the WINNING lane,
    /// strictly after `review_unit` already returned. `verified` has no durable value yet
    /// at the speculation call site's entry, so reading it there would silently
    /// reintroduce the exact live-read bug this function exists to close.
    fn review_round_start_sha(&self, unit: &str, attempt: u32, dir: &str) -> Result<String, Error> {
        let key = review_round_start_key(unit, attempt);
        if self.replayed_keys.contains(&key) {
            let events = self.read_current_run()?;
            return Ok(recorded_review_round_start_sha(&events, unit, attempt).unwrap_or_default());
        }
        let sha = worktree::head_sha_of(dir);
        self.emit_keyed_meta(
            &key,
            ledger::TYPE_UNIT_STATUS,
            json!({"id": unit, "status": STATUS_REVIEW_ROUND_START, "attempt": attempt}),
            &[(META_WORKTREE_SHA, &sha)],
        )?;
        Ok(sha)
    }

    /// THE ROUND DELTA: what unit `unit`'s worktree `wt` changed since its reviewers last
    /// judged it, as `(base, paths)` - `None` when no review round judged the unit before
    /// `attempt` (a first round has no delta: the whole unit is new), when that round judged
    /// a sha this worktree's branch never passed through (a sibling speculation lane's tip),
    /// when the unit has no worktree, or when the delta cannot be read: every reader then
    /// treats the round as a first one, reviewed whole. `base` is [`round_delta_base`]'s
    /// round-start sha; `paths` are the direct two-dot diff from it
    /// ([`crate::worktree::DiffMode::Direct`]: `base` is in this branch's history) plus
    /// whatever the worktree holds uncommitted, so a delta read at the build seam, before the
    /// pre-gate commit, still sees the implementer's edits.
    fn round_delta(
        &self,
        wt: Option<&Worktree>,
        unit: &str,
        attempt: u32,
    ) -> Option<(String, Vec<String>)> {
        let wt = wt?;
        let events = self.read_current_run().ok()?;
        let base = round_delta_base(&events, unit, attempt)
            .filter(|base| worktree::is_ancestor(&wt.dir, base, "HEAD"))?;
        let mut paths = wt
            .diff_names(&base, crate::worktree::DiffMode::Direct)
            .ok()?;
        paths.extend(wt.changed_files().ok()?);
        paths.sort();
        paths.dedup();
        Some((base, paths))
    }

    /// AN UNCHANGED TREE KEEPS ITS APPROVE: when a later review `round` of `unit` at `attempt`
    /// judges the very tree the round it reviews from approved ([`reusable_approve`]), the tree
    /// of `round_start_sha` in `wt` being the tree of the round's base, record
    /// that approve again as this attempt's `reviewed` status and return it, spawning no
    /// reviewer. Its evidence names the approve it reuses and the sha that round judged
    /// ([`approve_reused`]) above that approve's own evidence; it carries that round's
    /// adjudicator model and this round's start sha, `round_start_sha`. `None`, so the whole
    /// panel runs, when there is no such approve or the log cannot be read. The outcome names no
    /// compensation target: the round that rendered the verdict queued its own.
    fn reuse_approve(
        &self,
        unit: &str,
        attempt: u32,
        round: &ReviewRound,
        tier: Option<&str>,
        wt: Option<&Worktree>,
        round_start_sha: &str,
    ) -> Result<Option<ReviewOutcome>, Error> {
        let Ok(events) = self.read_current_run() else {
            return Ok(None);
        };
        let same_tree =
            wt.is_some_and(|w| w.same_tree(&round.base, round_start_sha).unwrap_or(false));
        let Some((key, approve)) = reusable_approve(&events, unit, attempt, round, tier, same_tree)
        else {
            return Ok(None);
        };
        let prior = approve
            .decode::<Value>()
            .and_then(|v| v["evidence"]["review"].as_str().map(str::to_string))
            .unwrap_or_default();
        let reason = format!("{}\n{prior}", approve_reused(&key, &round.base));
        if let Some(w) = wt {
            git_step(w.ensure_present())?;
        }
        let model = |name: &str| approve.meta.get(name).cloned().unwrap_or_default();
        self.emit_keyed_meta(
            &reviewed_key(unit, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({"id": unit, "status": "reviewed", "evidence": review_evidence(&reason)}),
            &[
                (META_MODEL_ALIAS, &model(META_MODEL_ALIAS)),
                (META_MODEL_RESOLVED, &model(META_MODEL_RESOLVED)),
                (META_WORKTREE_SHA, round_start_sha),
            ],
        )?;
        Ok(Some(ReviewOutcome::approved(reason)))
    }

    /// THE REVIEW PACKET of the round that judges `head`, its round-start sha, in the unit
    /// worktree `wt` ([`ReviewPacket::block`]): the commits and hunks from the base of `round`,
    /// the round that sent the unit back, or on a first round from the unit's fork point, beside
    /// the whole unit's files from that fork point. A check-in stage's fork point is the run's
    /// recorded base ([`Self::run_base_env`]) when it is an ancestor of `head`, so the check-in
    /// reviews the whole run. Empty only when there is no worktree or no `head`; a `head` with
    /// no fork point, or a read that fails, renders the packet's header over the round's base,
    /// else the run's recorded base, else the empty tree ([`worktree::empty_tree`]), so the
    /// read it names shows every line of `head` and never reads a range with no base.
    fn review_packet(
        &self,
        st: &Stage,
        wt: Option<&Worktree>,
        head: &str,
        round: Option<&ReviewRound>,
    ) -> String {
        let Some(wt) = wt.filter(|_| !head.is_empty()) else {
            return String::new();
        };
        let run_base = is_check_in(st, &self.cfg.workflow.stages)
            .then(|| self.run_base_env().to_string())
            .filter(|base| !base.is_empty() && worktree::is_ancestor(&wt.dir, base, head));
        let fork = run_base.or_else(|| wt.fork_point(head).ok());
        let base = round
            .map(|r| r.base.clone())
            .or_else(|| fork.clone())
            .unwrap_or_else(|| self.run_base_env().to_string());
        let base = if base.is_empty() {
            worktree::empty_tree(&wt.dir)
        } else {
            base
        };
        let read = || {
            let fork = fork.as_deref()?;
            let files = wt.diff_files(fork, head).ok()?;
            let delta = if base == fork {
                files.clone()
            } else {
                wt.diff_files(&base, head).ok()?
            };
            Some(PacketChange {
                commits: wt.commits_between(&base, head).ok()?,
                whole: format!("{fork}..{head}"),
                files,
                delta,
            })
        };
        ReviewPacket {
            change: read(),
            head: head.to_string(),
            required: round
                .map(|r| r.required.iter().map(|item| item.path.clone()).collect())
                .unwrap_or_default(),
            base,
        }
        .block()
    }

    /// Run the review of THIS unit's diff over the routed panel's steps
    /// ([`ReviewPanel::steps`](crate::config::ReviewPanel::steps)), in step order, and return
    /// the outcome (whether it is approved, plus the adjudicator's verdict reasoning) (section 3.2).
    /// The steps communicate THROUGH THE CONTEXT GRAPH - the system's actual cross-agent
    /// memory - not through the conductor hand-threading one agent's stdout into the
    /// next agent's prompt. A LENS step: the expert lenses review the diff in parallel and
    /// EMIT each finding as a ReviewFinding (the review_protocol); the projector folds
    /// each finding ABOUT the unit's files live. The ADVERSARY step GROUNDS after the steps
    /// before it, so `graph_context` already surfaces their findings, and it tries to
    /// prove them wrong, emitting its own findings the same way. The ADJUDICATOR step
    /// grounds last, reads every earlier step's findings
    /// from the graph, and renders the gating verdict - it approves ONLY on an
    /// explicit `approve` (fail-closed), blocking the merge otherwise no matter what
    /// the static gates said. So the steps inform each other via the graph
    /// (concurrent lenses see each other live via the side-car), never running
    /// mutually blind and never via spliced prompts. Each step's spawns carry its
    /// [`step_roster`], the role tokens of every earlier step's spawns (a lens step's is
    /// empty), as their `SpawnOpts::reviews`. The lenses/adversary/adjudicator
    /// review the unit (they produce no code), so they DON'T own a fresh worktree -
    /// but they still run IN the unit's worktree (`dir`), reading the actual code
    /// under review, never in the live main checkout where a stray Bash/Edit would
    /// corrupt the repo (the worktree-isolation fix). After the adjudicator approves,
    /// the unit is marked `reviewed` and its evidence carries the verdict reason
    /// (item 4). An empty panel runs no review and approves trivially (the historical
    /// behavior), and a panel with no adjudicator step approves once its steps ran.
    /// `defer_reviewed` (spec 13, unit 3): when TRUE the approved `reviewed` status is NOT
    /// emitted here - it is carried on the outcome (`adj_resolved`) for the winning speculation
    /// candidate to re-emit keyed by its lane. A candidate that is approved but does NOT win
    /// (a later exhaustive-red / blocked-integrate loser) must never fold the SHARED unit id to
    /// ledger `Status::Reviewed`, which would route a resume to the review-SKIPPING
    /// `ResumePhase::Reviewed` path on the canonical lane. The single-lane path passes FALSE and
    /// emits inline, byte-for-byte unchanged.
    ///
    /// `flapped` (spec 03 / spec 13 unit 4) is the gate-outcome risk signal: TRUE when this
    /// unit needed remediation to reach green, forcing the FULL panel even on a small radius.
    /// The caller derives it, because it does NOT coincide with `attempt` on every path: the
    /// single-lane path passes `attempts > 0` (a genuine remediation flap), but the speculation
    /// path passes FALSE - a candidate's `lane` index is a parallel FIRST attempt in its own
    /// worktree, not a remediation, so reusing `attempt > 0` there would force every lane>0 to
    /// the FULL panel and fold a bogus `flapped=true` into the shared unit's evidence.
    ///
    /// `blast_radius` is the unit's `.safe` structural blast-radius view (spec 16 unit 3) - the
    /// UNCAPPED structural-width superset on the symbols grounder, equal to the grounded seed on
    /// the default lane - threaded in so the risk-tier routing (spec 03 / spec 13 unit 4) selects
    /// the LIGHT or FULL
    /// panel from the observable risk (blast-radius size, a high-risk-path hit, an empty radius,
    /// or flapped gates) BEFORE running any step. With no depth policy configured, routing
    /// returns the effective panel unchanged and logs nothing, so behavior is byte-for-byte
    /// unchanged (tiering is opt-in).
    ///
    /// `any_parked` (spec 64 c1 round 4, sdet-u1c1-r3-unit-worktree-torn-down-beside-genuine-
    /// park) is the CALLER's out-of-band any-parked signal, passed straight through to
    /// [`Self::run_review_agents_concurrently`] for a lens step - the ONE step kind that runs a
    /// concurrent chunk where a genuine error can mask a co-chunked sibling's park in whichever
    /// single `Result` this function propagates. `run_stage` (the single-lane caller) reads it
    /// after `run_single_stage` returns, apart from the propagated `Result`, so a lens's park
    /// still keeps the unit's worktree even when a sibling lens in the SAME chunk genuinely
    /// errors and that error is (correctly) what this function's `?` propagates - the exact
    /// mirror, one level up, of the review-worktree fix `run_fan_out_stage` already applies to
    /// `run_fan_out_review_loop`. The adversary and adjudicator are single sequential spawns (no
    /// concurrent chunk to mask), so a park from either of THEM still shows up
    /// directly on the propagated `Result`, unchanged. `run_speculation`'s call site does not
    /// read the signal back (an Err from ANY step here already propagates out of its phase-B
    /// loop via `?` without touching any candidate's worktree, so it is already conservative);
    /// it passes a throwaway `AtomicBool` to satisfy this shared signature.
    ///
    /// `prior_required` is the REQUIRED list this attempt's implementer was handed. On a LATER
    /// review round - one whose unit an earlier round of the same branch judged
    /// ([`Self::round_delta`]) - every step reviews the delta since that round against it
    /// ([`ReviewRound`]); a reject's own REQUIRED list and choice ride back on the outcome. A
    /// later round whose tree is the one that earlier round approved reuses the approve and runs
    /// no step ([`Self::reuse_approve`]). `defer_reviewed` is a speculation lane's review: its
    /// adjudicator is told of no choice, since no attempt takes one a lane's reject states.
    // Each argument is a distinct, already-documented review input (stage, worktree dir,
    // attempt, the two routing/deferral flags, the blast-radius view, the caller's
    // any-parked out-param, the unit worktree object itself for the ensure-on-park
    // re-assert, and the REQUIRED list the round holds the unit to) - the same
    // primitive-argument shape `reviewer_spawn_opts` and `run_reviewer` carry, allowed for
    // the same reason.
    #[allow(clippy::too_many_arguments)]
    fn review_unit(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        // The stage run's infra retry ordinal (F3), which picks the reviewers' retry window
        // ([`review_retry_window`]); 0 outside a unit stage's infra rerun.
        ordinal: u32,
        flapped: bool,
        defer_reviewed: bool,
        blast_radius: &[String],
        any_parked: &std::sync::atomic::AtomicBool,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4): the unit's
        // OWN worktree `dir` names, threaded straight to `run_reviewer` (via each step's
        // helper below) so it can re-assert immediately before EVERY step's spawn, and
        // read again immediately before this function's own `reviewed`-sha stamp -
        // never inferred or reconstructed here.
        wt: Option<&Worktree>,
        prior_required: &[RequiredItem],
    ) -> Result<ReviewOutcome, Error> {
        // Risk-tiered review depth (spec 03 / spec 13 unit 4): route this unit to the
        // LIGHT or FULL panel from its observable risk - the grounded blast-radius size,
        // any high-risk-path hit, and whether the gates `flapped` (the caller-supplied
        // gate-outcome signal) - BEFORE running any step. When a depth policy is
        // configured, LOG the decision with its inputs; when it is not, `routing.panel`
        // IS the effective panel and nothing is logged, so behavior is byte-for-byte
        // unchanged (tiering is opt-in).
        let routing = self.select_review_panel(st, blast_radius, flapped);
        if routing.policy {
            self.log_review_tier(st, attempt, &routing)?;
        }
        let panel = routing.panel;
        if panel.is_empty() {
            return Ok(ReviewOutcome::approved(String::new()));
        }
        // A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6): the sha
        // `dir` carries at THIS unit+attempt's first entry, before any step's spawn, is
        // the sha every step below is about to judge - the one ground truth
        // `guard_review_round_tree` restores to if a step's spawn leaves residue behind.
        // LOG-DERIVED on a later re-entry (round 3): see `review_round_start_sha`'s own
        // doc comment for why a live re-read here would silently adopt an earlier step's
        // already-committed residue as this round's new baseline.
        let round_start_sha = self.review_round_start_sha(&st.name, attempt, dir)?;
        // A LATER REVIEW ROUND reviews the delta since the round that sent the unit back,
        // against the REQUIRED list that round left open; a first round reviews the whole unit.
        let round = self
            .round_delta(wt, &st.name, attempt)
            .map(|(base, delta)| ReviewRound {
                base,
                delta,
                required: prior_required.to_vec(),
                audit: audit_id(&st.name, attempt),
            });
        // AN UNCHANGED TREE KEEPS ITS APPROVE: a later round judging the tree the round it
        // reviews from approved reuses that approve and spawns no reviewer
        // ([`Self::reuse_approve`]). Speculation defers its `reviewed` status to the winning
        // lane, so a candidate always runs the panel.
        if let Some(round) = round.as_ref().filter(|_| !defer_reviewed) {
            let tier = routing.policy.then_some(routing.tier);
            if let Some(reused) =
                self.reuse_approve(&st.name, attempt, round, tier, wt, &round_start_sha)?
            {
                return Ok(reused);
            }
        }
        // THE REVIEW PACKET every step reads: the change this round judges, read from git once,
        // here, when the round starts.
        let packet = self.review_packet(st, wt, &round_start_sha, round.as_ref());
        // THE STEP LOOP: the panel's review sequence ([`ReviewPanel::steps`]) runs in step order,
        // each step grounding AFTER every step before it, so `graph_context` surfaces their
        // findings, each step spawning under its [`review_step_role`] token, computed from
        // `steps()` so a resumed process mints what the first one minted, and carrying its
        // [`step_roster`]: the role tokens of every earlier step's spawns, empty for a lens step. A
        // lens step's lenses emit their findings to the graph (review_protocol); the projector
        // folds them ABOUT the unit's files live. The adversary tries to prove the steps before it
        // wrong and emits its own findings. A step waits for every lens of an earlier step to
        // FINISH, never for the first findings to appear: it weighs each lens's final position (a
        // lens with no finding reads as "clean" only once it has ended - until then it may still be
        // about to raise one), and a lens step's join is where a lens's park or error surfaces
        // before any later step spends a spawn. The adjudicator reads every earlier step's findings
        // from the graph and renders the gating verdict.
        let steps = panel.steps();
        // WHO A LATER ROUND RE-RUNS (`review.later_rounds`): under `finders`, the members whose
        // upheld findings sent the unit back and the adjudicator ([`later_round_finders`]), each
        // spawning under its own step's token, and each step handed only the members that ran;
        // `None` runs every member. A log that cannot be read runs every member.
        let finders = match (&round, panel.later_rounds) {
            (Some(round), LaterRounds::Finders) => {
                let tier = routing.policy.then_some(routing.tier);
                self.read_current_run().ok().and_then(|events| {
                    later_round_finders(&events, &st.name, attempt, round, &steps, tier)
                })
            }
            _ => None,
        };
        let runs = |token: &String| {
            finders
                .as_ref()
                .is_none_or(|members| members.contains(token))
        };
        let in_force = self.choice_in_force(st);
        let unit_agents = self.cfg.workflow.unit_agent_ids(st);
        let offered = self.deps.spawn_host.offered.as_deref();
        let told = (!defer_reviewed).then_some((&in_force, unit_agents.as_slice(), offered));
        let mut verdict = None;
        for (index, step) in steps.iter().enumerate() {
            let k = step_ordinal(&steps, index);
            let roster: Vec<String> = step_roster(&steps, index, review_step_role)
                .into_iter()
                .filter(runs)
                .collect();
            let agents: Vec<String> = step
                .agents()
                .iter()
                .filter(|agent| runs(&review_step_role(step.kind(), agent, k)))
                .cloned()
                .collect();
            if agents.is_empty() {
                continue;
            }
            let ran = match step {
                // Spec 64 c1 round 4: forward the CALLER's any-parked signal (see this
                // function's doc comment) rather than a throwaway local - `run_stage` reads it
                // back after `run_single_stage` returns, so the unit's own worktree survives a
                // lens park even when a co-chunked sibling's genuine error is what this call's
                // `?` propagates below.
                ReviewStep::Lenses(_) => self.run_review_agents_concurrently(
                    st,
                    &agents,
                    dir,
                    attempt,
                    ordinal,
                    k,
                    any_parked,
                    wt,
                    round.as_ref(),
                    &packet,
                    &roster,
                ),
                ReviewStep::Adversary(id) => self.run_finding_reviewer(
                    st,
                    ReviewKind::Adversary,
                    id,
                    dir,
                    attempt,
                    ordinal,
                    k,
                    wt,
                    round.as_ref(),
                    &packet,
                    &roster,
                ),
                ReviewStep::Adjudicator(id) => self
                    .run_adjudicator(
                        st,
                        id,
                        dir,
                        attempt,
                        ordinal,
                        wt,
                        &roster,
                        round.as_ref(),
                        &packet,
                        told,
                    )
                    .map(|judged| verdict = Some((id.as_str(), judged))),
            };
            // A REVIEW ROUND LEAVES THE TREE IT REVIEWED even on a genuine crash (spec 103,
            // criterion 6, adv-u103c6-guard-skipped-on-tier-err): a step has no LATER step to
            // guard the tree on its behalf if ITS OWN spawn is what errors, and residue an
            // earlier step committed must not outlive that crash either, so each step guards
            // itself via `map_err` before the `?` unwinds.
            ran.map_err(|e| {
                self.guard_review_round_tree_on_tier_err(wt, dir, &st.name, &round_start_sha, e)
            })?;
        }
        // The round's last result is now recorded (the last step's own spawn): guard the tree
        // BEFORE acting on the verdict either way, so a reject sees the judged sha too
        // (`failed_sha` below reads `dir` after this returns) and an approve's own stamp (right
        // below) never has to re-derive it.
        self.guard_review_round_tree(wt, dir, &st.name, &round_start_sha)?;
        // A panel with no adjudicator step renders no gating verdict, so it approves.
        let Some((adjudicator, (approved, reason, adj_resolved))) = verdict else {
            return Ok(ReviewOutcome::approved(String::new()));
        };
        // A COMPENSATION target (spec 12, unit 4): the verdict may name a PRIOR integrated
        // unit as the real defect source, INDEPENDENTLY of whether it approves this unit.
        // Carried on the outcome so the run loop can roll that unit back after the wave.
        let compensate = verdict_compensates(&reason);
        let (approved, reason, required, run_at) = if approved {
            (true, reason, Vec::new(), RunAtMap::default())
        } else {
            self.split_reject(&st.name, attempt, ordinal, round.as_ref(), reason)?
        };
        if approved {
            if defer_reviewed {
                // Speculation DEFERS the `reviewed` status to the winning candidate (see
                // `emit_speculation_winner_status`): emitting it here for a candidate that may
                // NOT win would fold the SHARED unit id to `Status::Reviewed`, and a resume of a
                // still-in-flight group would then route to the review-SKIPPING
                // `ResumePhase::Reviewed` path on the canonical lane - landing a non-selected
                // (possibly review-rejected) candidate UNREVIEWED. Carry the adjudicator's
                // resolved id so the winner path re-emits the deferred `reviewed` keyed by its
                // lane with the same audit metadata this inline emit would have.
                let mut outcome = ReviewOutcome::approved(reason);
                outcome.compensate = compensate;
                outcome.adj_resolved = adj_resolved;
                // THE sha this round judged (spec 103, criterion 6) - carried on the
                // outcome so the winning candidate's deferred `reviewed#{lane}` stamp
                // (`emit_speculation_winner_status`) can use it in place of a live
                // `worktree::head_sha_of(dir)` read after real wall-clock work (the
                // exhaustive gate run, and on the merge path `integrate_and_emit`) has
                // had a chance to move `dir`'s tip past it.
                outcome.round_start_sha = round_start_sha.clone();
                return Ok(outcome);
            }
            // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4,
            // adv-u3c3r3-reviewed-and-failed-sha-empty-sentinel-inversion, UPHELD):
            // `run_reviewer` re-asserted before the adjudicator's OWN spawn above, but
            // that spawn is itself real wall-clock time in which its OWN side effect (or
            // an out-of-band actor) could delete the tree AFTER it returns approved and
            // BEFORE the sha read immediately below. `guard_review_round_tree` above
            // already re-asserted presence AND restored the tree to `round_start_sha` if
            // the adjudicator's own spawn left it dirty or moved its tip (spec 103,
            // criterion 6) - re-assert once more anyway, never relying on either of those
            // to still be valid by the time this line runs.
            if let Some(w) = wt {
                git_step(w.ensure_present())?;
            }
            // The adjudicator's verdict reason is folded into the unit's `reviewed`
            // evidence (item 4). Replay-keyed on unit + attempt: a repo-less unit that
            // reached `reviewed` but does not merge (on_pass: none) re-runs its review
            // over the recorded verdicts every step, so the status is appended once
            // (spec 04, criterion 4). It is the adjudicator SPAWN's unit event, so it
            // carries the adjudicator's requested alias and resolved id (spec 05 line 52).
            self.emit_keyed_meta(
                &reviewed_key(&st.name, attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": "reviewed",
                    "evidence": review_evidence(&reason),
                }),
                &[
                    (
                        META_MODEL_ALIAS,
                        &self.agent_model(st, adjudicator, attempt),
                    ),
                    (META_MODEL_RESOLVED, &adj_resolved),
                    // The approved worktree sha (spec 11, unit 1): pairs with a prior
                    // reject on the SAME sha to surface reviewer flip-flop. THE sha the
                    // round judged (spec 103, criterion 6) - never a fresh `head_sha_of`
                    // read here, which could silently pick up residue `guard_review_
                    // round_tree` missed by a hair; `round_start_sha` is the one ground
                    // truth, and the guard above already made `dir` match it again.
                    (META_WORKTREE_SHA, &round_start_sha),
                ],
            )?;
            let mut outcome = ReviewOutcome::approved(reason);
            outcome.compensate = compensate;
            Ok(outcome)
        } else {
            let mut outcome = ReviewOutcome::rejected(reason);
            outcome.compensate = compensate;
            outcome.required = required;
            outcome.run_at = run_at;
            Ok(outcome)
        }
    }

    /// Split a review round's reject (`reason`, the adjudicator's output) into what still holds
    /// the unit back and what goes to the operator. On a LATER round, each REQUIRED item
    /// [`ReviewRound::blocks`] does not keep is recorded as a lesson for the operator about its
    /// file and leaves the verdict; a reject that leaves no item converges to an approve whose
    /// evidence is [`CONVERGED`] above the verdict text, so the notes that round upheld are
    /// read from it like an approve's. Returns the verdict, its reason, the REQUIRED list the
    /// next round holds the unit to, and the choice the reject states, none when it converges. A
    /// first round's reject keeps every item, and so does a reject blaming infrastructure.
    /// `ordinal` is the stage run's infra retry ordinal, so an infra rerun's review records its
    /// own lessons.
    fn split_reject(
        &self,
        unit: &str,
        attempt: u32,
        ordinal: u32,
        round: Option<&ReviewRound>,
        reason: String,
    ) -> Result<(bool, String, Vec<RequiredItem>, RunAtMap), Error> {
        let adjudication = spawn::Adjudication::parse(&reason).unwrap_or_default();
        // A reject blaming infrastructure judged no code (F3): it reaches the stage's failure
        // cause whole, so the stage reruns uncharged.
        let Some(round) = round.filter(|_| !adjudication.is_infra_fault()) else {
            return Ok((false, reason, adjudication.required, adjudication.run_at));
        };
        let (kept, dropped): (Vec<_>, Vec<_>) = adjudication
            .required
            .into_iter()
            .partition(|item| round.blocks(item));
        for (n, item) in dropped.iter().enumerate() {
            // Replay-keyed on unit + attempt + infra retry ordinal + item: a re-run review over
            // the recorded verdict records each lesson once, and an infra rerun's fresh review
            // records its own.
            self.record_lesson(
                Some(&format!("{unit}/operator-lesson#{attempt}~{ordinal}.{n}")),
                &format!("lesson-{unit}-{attempt}-{ordinal}-operator-{n}"),
                &format!(
                    "For the operator: review of unit {unit:?} at attempt {attempt} found, \
                     outside the delta it reviewed, an item that is no correctness defect, so \
                     it no longer holds the unit back - {}: {}",
                    debug_escaped(&item.path),
                    debug_escaped(&item.finding)
                ),
                vec![item.path.clone()],
            )?;
        }
        if kept.is_empty() && !dropped.is_empty() {
            let converged = format!("{CONVERGED}\n{reason}");
            return Ok((true, converged, kept, RunAtMap::default()));
        }
        Ok((false, reason, kept, adjudication.run_at))
    }

    /// A REVIEW ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6): reviewers never
    /// write the unit worktree - the [`REVIEWER_DISCIPLINE`] every lens, the adversary and the
    /// adjudicator carry (through [`review_protocol`] and [`Self::run_adjudicator`]) forbids it,
    /// and the working-discipline body's `## When you review` section, which reaches each of them
    /// through [`crate::instructions::compose`] unless a same-named operator file replaces or
    /// switches it off, has them reproduce a suspected failure in their
    /// OWN scratch worktree instead - so a worktree the round leaves dirty, or whose tip has
    /// moved off `round_start_sha` (the sha [`Self::review_unit`] captured before spawning ANY
    /// tier), is residue: a reviewer's own tooling breaking protocol, or an out-of-band actor,
    /// never legitimate implementer work (the implementer already committed and gated before
    /// the round began). Called from `review_unit` on EVERY exit (spec 103 criterion 6, round 2,
    /// adv-u103c6-guard-skipped-on-tier-err): directly, once after the step loop on the
    /// SUCCESS path (whichever of the adjudicator, the adversary, or the lenses actually ran
    /// last), before the verdict is acted on either way; and via
    /// [`Self::guard_review_round_tree_on_tier_err`] on the ERROR path, when
    /// any tier's own spawn returns a genuine (non-parked) error - so residue an EARLIER
    /// tier left behind before a LATER tier's crash is still named and restored rather than
    /// surviving on the kept branch for the next attempt to silently inherit. The
    /// overwhelmingly common case - a clean worktree still at `round_start_sha` - is a
    /// cheap no-op (one `ensure_present`, one `git status`). Residue is never silently
    /// discarded: it is named in a lesson FIRST (the dirty paths, plus, when the tip moved,
    /// the committed diff since `round_start_sha`), and only then are the worktree and its
    /// branch hard-restored to `round_start_sha` - so the caller's OWN later reads of `dir`
    /// (the `reviewed` stamp, the reject arm's `failed_sha`, and eventually
    /// `integrate_and_emit`) all address exactly the sha the round judged, never the
    /// residue. This never charges a remediation attempt: it is infrastructure hygiene, not
    /// a gate failure or a review verdict, so it never touches the caller's `attempts`
    /// counter - it only ever returns `Err` for a genuine infra fault (e.g. `ensure_present`
    /// failing to restore a deleted worktree), exactly like every other guard in this
    /// function.
    fn guard_review_round_tree(
        &self,
        wt: Option<&Worktree>,
        dir: &str,
        unit: &str,
        round_start_sha: &str,
    ) -> Result<(), Error> {
        let Some(w) = wt else {
            // Repo-less / `isolation: none` unit: no worktree to guard.
            return Ok(());
        };
        if round_start_sha.is_empty() {
            // No resolvable sha at round start (mirrors every other empty-sha no-op in this
            // file) - nothing to compare against, nothing to restore to.
            return Ok(());
        }
        git_step(w.ensure_present())?;
        let dirty = git_step(w.changed_files())?;
        let tip = worktree::head_sha_of(dir);
        let moved = !tip.is_empty() && tip != round_start_sha;
        if dirty.is_empty() && !moved {
            return Ok(());
        }
        let mut residue = dirty;
        if moved {
            // Two-dot, never the merge-base three-dot: `round_start_sha` is
            // THIS worktree's own prior tip, not a possibly-diverged base branch, and a
            // non-ancestor moved tip (residue that rewrote history rather than just
            // adding to it) must not have its named paths inflated by merge-base
            // anchoring (sdet-u103c6-committed-diff-names-triple-dot-non-ancestor).
            residue.extend(git_step(
                w.diff_names(round_start_sha, crate::worktree::DiffMode::Direct),
            )?);
            residue.sort();
            residue.dedup();
        }
        let where_at = if moved {
            format!("its tip moved to {tip}")
        } else {
            "it is dirty".to_string()
        };
        let _ = self.emit_lesson(
            wt,
            unit,
            &format!(
                "a review round left unit {unit:?}'s worktree as residue after judging \
                 {round_start_sha} - {where_at}: {}. Restored to the reviewed sha; no \
                 attempt charged.",
                escaped_list(&residue)
            ),
            None,
            None,
        );
        git_step(w.restore_reviewed_sha(round_start_sha))?;
        Ok(())
    }

    /// The ERROR-path twin of [`Self::guard_review_round_tree`] (spec 103, criterion 6,
    /// round 2, adv-u103c6-guard-skipped-on-tier-err): `review_unit` runs each step of the
    /// panel through `?`, so a genuine spawn crash used to propagate straight out, BEFORE that
    /// function's own call site (which only sits on the SUCCESS path, after a step returns
    /// `Ok`) ever ran. That let residue an
    /// EARLIER step committed by breaking protocol survive - unrestored, unnamed in any
    /// lesson - on the branch a later attempt resumes from, which then treats it as the
    /// implementer's own committed work: exactly the failure this criterion exists to
    /// prevent.
    ///
    /// Called from the step loop's one call site in `review_unit` via `.map_err(...)`, so it
    /// sees EVERY step's error, parked or not - and only acts on the genuine ones. A PARKED exit
    /// (`is_parked`) is not a crash: the driver has not resolved this spawn yet (an
    /// unrecorded frontier, [`is_parked`]), so THIS call could not have left new residue,
    /// and the caller must unwind with the tree untouched for a later step to resume - the
    /// guard is skipped entirely rather than risk disturbing a still in-flight round. Every
    /// other error (a genuine crash, which is not "parked")
    /// guards the tree exactly like the success path does, restoring it to
    /// `round_start_sha` and naming any residue in a lesson first.
    ///
    /// Returns the error to propagate: `e` unchanged when the guard runs clean (the
    /// overwhelmingly common case - the tree was already at `round_start_sha`), or the
    /// guard's OWN error when IT is what fails (a fresh infra fault, e.g. `ensure_present`
    /// failing to restore a deleted worktree, takes precedence over the tier error that
    /// triggered the guard).
    fn guard_review_round_tree_on_tier_err(
        &self,
        wt: Option<&Worktree>,
        dir: &str,
        unit: &str,
        round_start_sha: &str,
        e: Error,
    ) -> Error {
        if is_parked(&e) {
            return e;
        }
        if let Err(guard_err) = self.guard_review_round_tree(wt, dir, unit, round_start_sha) {
            return Error(format!(
                "{} (guard_review_round_tree also failed to restore residue: {guard_err})",
                e.0
            ));
        }
        e
    }

    /// The SDET-author build seam (spec 33): spawn the test author the workflow declares
    /// (`defaults.test_author`) into the unit's OWN worktree `dir` at the build seam - AFTER
    /// the implementer has produced its diff and BEFORE the pre-gate commit - so on EVERY unit
    /// the SDET authors its periphery tests into the SAME committed tree the gates and
    /// reviewers judge. This is the ONE authority for that seam, shared by BOTH code-building
    /// lifecycles: the single-lane [`run_single_stage`](RunCtx::run_single_stage) calls it
    /// before its pre-gate commit, and first-green-wins [`run_speculation`](RunCtx::run_speculation)
    /// calls it per candidate before that candidate's commit - so a speculation-built unit
    /// (K > 1) is NOT a silent hole in the guarantee: whichever candidate wins ships with
    /// its periphery tests in the tree its gates judged. Implementing it once over the shared
    /// abstraction (not a second parallel construction in each lifecycle) keeps the cwd-safety
    /// guard and the parked-spawn discipline identical on both paths.
    ///
    /// The declared id is resolved through the SAME `AgentDef` / `build_system_prompt`
    /// agent-loading path as every other role, so the agent spawned and the persona it is
    /// served are the declared agent's, whatever it is named; the role is always the
    /// `sdet-author` token, which keys the spawn, its unit cache and the session a later
    /// attempt continues, so a renamed author keeps the token's recorded ids. The deterministic
    /// spawn id (`spawn_retry_id(stage, ROLE_SDET_AUTHOR, attempt, retry)` - `attempt` is the
    /// single-lane remediation attempt or the speculation lane, and `retry` the first of the
    /// stage run's infra `ordinal`'s [`review_retry_window`], as the reviewers are keyed, so an
    /// F3 rerun's sdet-author is a fresh spawn) lets a driver answer it from the log or park it
    /// exactly like the implementer; a spawn whose record the emit guard refused re-runs once
    /// under the next id of that window with the refusal after its prompt
    /// ([`rerun_once_on_refusal`]). The spawn is gated on a real worktree (an empty
    /// `dir` is a repo-less or `isolation: none` unit with no tree to author into, and an
    /// Edit/Write agent must never run in the live main checkout) and on a declared test
    /// author (a clean no-op when the workflow declares none, whatever agents the project
    /// defines). The opts funnel through [`reviewer_spawn_opts`](RunCtx::reviewer_spawn_opts)
    /// (the single in-worktree, write-capable opts authority), so the sdet INHERITS its
    /// `assert_isolated_cwd` guard by construction and runs `isolation: false` in the
    /// implementer's EXISTING worktree (its files swept in by the caller's commit, not a fresh
    /// worktree of its own).
    ///
    /// Returns `Ok(())` when the caller may proceed to its commit: a handed-over result (files
    /// authored) or no declared test author. Returns the PARK signal
    /// `Err(parked)` when the spawn parked (a driver's unrecorded frontier); the caller
    /// unwinds per its own discipline - the single lane propagates it (holding the unit, no
    /// commit), a speculation lane collects it into `any_parked` and does NOT commit that
    /// candidate, so a later step replays the sdet and its periphery tests land. Returns the stage
    /// error naming the crash, marked [`SPAWN_CRASH_MARKER`], when the spawn or its opts guard
    /// failed any other way, or its session ended without handing over: no gate may run on a tree
    /// the seam never finished, so the single lane
    /// reruns the stage uncharged under the F3 infra retry and halts loudly past the infra limit,
    /// and a speculation candidate loses. Returns the stage error naming the refusal when the emit
    /// guard refused the re-run's record too: a refusal is a defect in what the sdet printed, never
    /// an outage to rerun, so the single lane fails its stage with it and a speculation candidate
    /// loses. Returns the stage error naming the role and the id, before any spawn, when the
    /// declared id names no defined agent, which only a config that never went through a load
    /// holds: the single lane fails its stage with it and a speculation candidate loses.
    ///
    /// A round whose [`round_delta`](RunCtx::round_delta) in `wt` changed documentation only
    /// appends that round's fact ([`doc_only_round`]) to the prompt and to a resumed session's
    /// task. Both then end with the handover contract ([`author_handover`]): a session that ends
    /// without its line ([`author_handed_over`]) stopped mid-work, so it takes the crash
    /// disposition before any commit or gate.
    fn spawn_sdet_author(
        &self,
        st: &Stage,
        wt: Option<&Worktree>,
        dir: &str,
        attempt: u32,
        // The stage run's infra retry ordinal (F3): the sdet-author spawns over the round's
        // [`review_retry_window`], so an infra rerun's seam is fresh work. 0 for a speculation
        // candidate, which never reruns.
        ordinal: u32,
        // The previous attempt's failure, the same the implementer is handed: the gates it
        // failed and git's refusal of its work are what a later attempt's resumed session is
        // told changed when no review round sent the unit back. Empty on a first attempt.
        prior: &PriorFailure,
    ) -> Result<Option<HandoverMiss>, Error> {
        // Worktree gate: an empty `dir` is a repo-less / `isolation: none` unit with no
        // committed tree for periphery tests to land in, and a write-capable agent must never
        // run in the live main checkout. Skip before any spawn.
        if dir.is_empty() {
            return Ok(None);
        }
        // No declared test author is a clean no-op (the build proceeds without the seam),
        // whatever agents the project defines: the seam spawns only the agent the workflow names.
        let Some(author) = self.cfg.workflow.defaults.declared_test_author() else {
            return Ok(None);
        };
        // A load refuses a declared id no agent defines (`Config::validate`); a config that never
        // went through one fails here, before any spawn, as an unknown review agent does.
        let sdet_def = self.stage_agent(st, ROLE_SDET_AUTHOR, author, attempt)?;
        // The SDET-author spawn is part of the IMPLEMENT lifecycle stage (the build seam), reached
        // only for a non-producer unit (after the producer early-return in `run_single_stage`), so it
        // gets the trimmed implement slice like the implementer it authors periphery tests alongside.
        let mut sdet_prompt = self.build_prompt_with_failure(
            st,
            &PriorFailure::default(),
            attempt,
            GroundingSlice::Implement,
        )?;
        // The doc-only fact is framing, never a gate: a delta that cannot be read leaves the
        // prompt without it, so reading it adds no error to this seam.
        let delta = self.round_delta(wt, &st.name, attempt);
        let doc_only = doc_only_round(delta.as_ref());
        if !doc_only.is_empty() {
            sdet_prompt.push_str("\n\n");
            sdet_prompt.push_str(doc_only);
        }
        // A later attempt continues the sdet-author's own session, sent what sent the unit back
        // - the review round's delta, the gates the last attempt failed, or both - to bring the
        // periphery tests in line with (and the doc-only fact when it holds).
        let mut resume_task =
            later_attempt_block(delta.as_ref(), &prior.gate_evidence, &prior.refusal);
        resume_task.push_str(doc_only);
        // The handover contract ends the prompt and the resumed task alike, so the session hands
        // over whichever it read. An empty resume task stays empty: there is nothing to send, so
        // the spawn starts fresh on its full prompt.
        let handover = author_handover();
        // A rerun after this attempt's sdet-author missed its handover continues the session
        // that missed; its fresh prompt, read when that session cannot be continued, says the
        // tree holds that session's partial work. A speculation candidate (ordinal 0) never
        // reruns.
        let missed_session = if ordinal > 0 {
            missed_handover(
                &self.read_current_run()?,
                &st.name,
                ROLE_SDET_AUTHOR,
                attempt,
            )
        } else {
            None
        };
        sdet_prompt.push_str(missed_handover_note(missed_session.as_deref()));
        sdet_prompt.push_str(&handover);
        if !resume_task.is_empty() {
            resume_task.push_str(&handover);
        }
        let resume_task = Some(resume_task);
        let sdet_emit = |t: &str, v: Value| {
            self.emit_agent(t, v, &[(contextgraph::META_ACTOR, ROLE_SDET_AUTHOR)])
        };
        let window = review_retry_window(ordinal);
        let first_retry = *window.start();
        // A crash names the stage and the seam, its failure class stripped, as a review tier's
        // crash does.
        let crashed = |e: &Error| spawn_crash_of(&st.name, "sdet author", e);
        rerun_once_on_refusal(window, |retry, refused| {
            let sdet_id = spawn_retry_id(&st.name, ROLE_SDET_AUTHOR, attempt, retry);
            let opts = match self.reviewer_spawn_opts(
                &sdet_id,
                ROLE_SDET_AUTHOR,
                author,
                dir,
                attempt,
                false,
                st,
                // The sdet-author writes periphery tests - it is not a review tier judging
                // another agent's output, so it carries no roster (spec 67, criterion 4).
                &[],
            ) {
                // A log that cannot be read is a fault, propagated - never a cold start. A
                // re-run after a refusal starts fresh rather than continuing the session that
                // printed the refused record.
                Ok(opts) if retry == first_retry => {
                    match missed_session.as_deref().filter(|s| !s.is_empty()) {
                        Some(session) => resume_missed(opts, session, &handover),
                        None => self.continue_prior_session(
                            opts,
                            ROLE_SDET_AUTHOR,
                            resume_task.clone(),
                        )?,
                    }
                }
                Ok(opts) => opts,
                // An opts-guard error is a crash of the seam: the spawn cannot run.
                Err(e) => return Err(crashed(&e)),
            };
            // The caller's checkpoint commits the files the author wrote onto the unit's branch
            // once its session ends, so the session is asked before it stops whether that commit
            // would be refused.
            let opts = SpawnOpts {
                tree_duty: wt
                    .map(|w| TreeDuty::Checkpoint {
                        branch: w.branch.clone(),
                    })
                    .unwrap_or_default(),
                ..opts
            };
            match self
                .deps
                .driver
                .spawn(&sdet_def, &refused.task(&sdet_prompt), &opts, &sdet_emit)
            {
                // A handed-over result: its authored files are already in the worktree, so the
                // caller falls through to the commit that sweeps them in. The session it ran as
                // is recorded for its next attempt to continue. A session that ended without
                // handing over stopped mid-work: the miss returns, so no checkpoint and no gate
                // follow until the seam reruns continuing that session.
                Ok(result) => {
                    self.record_session(&opts, &result)?;
                    self.handover_miss(
                        &format!("stage {:?} sdet author: the sdet author", st.name),
                        &opts.id,
                        &result,
                    )
                }
                // A PARKED spawn (its driver reached an unrecorded frontier, [`is_parked`]):
                // surface the park so the caller unwinds cleanly - no UnitFailed, no
                // remediation - and a later step over the log replays the result. A refused record
                // surfaces too: the first re-runs above, a second fails the stage below.
                Err(e) if is_parked_or_refused(&e) => Err(e),
                // A crash (a non-zero exit, a live host's wall-clock stop) is an outage of the
                // seam, never a tree to gate: it surfaces marked for the caller's crash
                // disposition.
                Err(e) => Err(crashed(&e)),
            }
        })
        .map_err(|e| {
            if carries_marker(&e, EMIT_REFUSED_MARKER) {
                Error(spawn_failed(&st.name, "sdet author", &e))
            } else {
                e
            }
        })
    }

    /// THE HALTED-SPAWN CHECKPOINT's guard (spec 103): whether `named_spawn_id` (the
    /// implementer spawn `run_single_stage`'s recovery commit below would name) is
    /// genuinely halted right now, per [`liveness::spawn_is_halted`] - requested, carrying
    /// no real result, and no spawn of `unit` still touching a marker inside its own
    /// wall-clock bound. `events` is the log the caller read fresh at stage entry, scoped to
    /// THIS run alone (mirrors `run()`'s own `prior_events` fold and every
    /// `liveness::hung_spawns` call site): an unscoped whole-stream read would let a
    /// PRIOR run's leftover `SpawnRequested` for a same-named unit (a re-run that reuses a
    /// slug) satisfy this guard for a unit this run has never touched - the same Gap 11
    /// zombie class `crate::run::current_run`'s own doc comment names. Each marker is read
    /// under the root its request recorded ([`liveness::MarkerRoots`], spec 101), and the
    /// scratch root every other `Worktree::create`/reclaim call site in this file computes is
    /// only the fallback for a request that recorded none.
    fn halted_spawn_checkpoint_permitted(
        &self,
        events: &[Event],
        unit: &str,
        named_spawn_id: &str,
    ) -> Result<bool, Error> {
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        Ok(liveness::spawn_is_halted(
            events,
            &scratch,
            &self.run_id,
            unit,
            named_spawn_id,
            std::time::SystemTime::now(),
        )?)
    }

    /// Record an infrastructure failure of `unit`'s stage run at `attempt` under `infra`'s
    /// ordinal (F3): never charged - no `remediate`, no `UnitFailed` - but marked
    /// [`STATUS_INFRA_RETRY`] with its `cause` and `evidence`, and the `missed` spawn when an
    /// author's missed handover caused it ([`META_SPAWN`], which the rerun reads back to continue
    /// that session, [`missed_handover`]). Returns the state the stage reruns under (the next
    /// retry ordinal) while the taxonomy's infra limit allows another run; past it, marks
    /// [`STATUS_INFRA_HALT`] and returns the error that halts the step: [`handover_halt`] after
    /// a missed handover, [`infra_halt`] after any other outage.
    fn retry_infra_failure(
        &self,
        unit: &str,
        attempt: u32,
        infra: InfraRetries,
        cause: &str,
        evidence: &str,
        missed: Option<&str>,
    ) -> Result<InfraRetries, Error> {
        let detail = format!("{cause}: {evidence}");
        let spawn = missed.unwrap_or_default();
        self.emit_infra_mark(
            unit,
            STATUS_INFRA_RETRY,
            attempt,
            infra.ordinal,
            &detail,
            spawn,
        )?;
        if !infra.exhausted(self.taxonomy.infra_limit()) {
            return Ok(infra.after(STATUS_INFRA_RETRY, missed.is_some()));
        }
        self.emit_infra_mark(
            unit,
            STATUS_INFRA_HALT,
            attempt,
            infra.ordinal,
            &detail,
            spawn,
        )?;
        Err(if missed.is_some() {
            handover_halt(unit, attempt, infra.misses + 1, evidence)
        } else {
            infra_halt(unit, attempt, cause, evidence)
        })
    }

    /// Integrate `st` at `attempts` under `approval`, rerunning the merge uncharged on a
    /// [`spawn_crash`] its conflict resolver returned (a store fault before a round's launch):
    /// each crash records an infra-retry mark under `infra`'s ordinal ([`CAUSE_INFRA_SPAWN`]),
    /// spends no resolver round and blocks nothing, and past the taxonomy's infra limit the
    /// [`infra_halt`] error halts the step. Every other result returns as it was.
    fn integrate_under_infra_retry(
        &self,
        wt: Option<&Worktree>,
        st: &Stage,
        attempts: u32,
        approval: IntegrationApproval,
        infra: &mut InfraRetries,
    ) -> Result<Integration, Error> {
        loop {
            match infra_crash(self.integrate_and_emit(wt, st, attempts, approval))? {
                Ok(integration) => return Ok(integration),
                Err(crash) => {
                    *infra = self.retry_infra_failure(
                        &st.name,
                        attempts,
                        *infra,
                        CAUSE_INFRA_SPAWN,
                        &crash,
                        None,
                    )?
                }
            }
        }
    }

    /// Append one infra mark ([`STATUS_INFRA_RETRY`] / [`STATUS_INFRA_HALT`]) for `unit`'s run
    /// at `(attempt, ordinal)`, its `detail` riding as the unit's evidence under the status and
    /// the author `spawn` whose missed handover caused it, when not empty, as its [`META_SPAWN`].
    fn emit_infra_mark(
        &self,
        unit: &str,
        status: &str,
        attempt: u32,
        ordinal: u32,
        detail: &str,
        spawn: &str,
    ) -> Result<(), Error> {
        self.emit_keyed_meta(
            &infra_mark_key(unit, status, attempt, ordinal),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": unit,
                "status": status,
                "attempt": attempt,
                "evidence": { status: detail },
            }),
            &[(META_SPAWN, spawn)],
        )
    }

    /// `any_parked` (spec 64 c1 round 4) is threaded straight through, unread, to the
    /// [`Self::review_unit`] call below - it is `run_stage`'s out-of-band any-parked
    /// signal, read there AFTER this function returns, independently of whatever `Result`
    /// this function itself propagates (see `run_stage`'s doc comment at its call site).
    /// `open` is kept on the attempt the unit is on - its count and the REQUIRED list it owes -
    /// so `run_stage` charges a content step's refusal to the attempt it ended
    /// ([`Self::charge_refused_work`]).
    fn run_single_stage(
        &self,
        st: &Stage,
        wt: Option<&Worktree>,
        dir: &str,
        phase: ResumePhase,
        any_parked: &std::sync::atomic::AtomicBool,
        open: &mut OpenAttempt,
    ) -> Result<bool, Error> {
        // A HALT NEVER DISCARDS A TREE (spec 89, criterion 1): `stage_worktree`'s call
        // to `Worktree::create`, just before this call, ADOPTS a worktree already
        // sitting at this unit's deterministic dir/branch by a path lookup alone -
        // never a checkout or reset - so a prior incarnation of this spawn that was
        // halted (a liveness stop, the outer wall clock, a crash) after editing the
        // tree but BEFORE its own per-attempt checkpoint (below) ever committed
        // leaves that edit sitting dirty right here, on first entry to THIS process's
        // handling of the unit. Captured ONCE, here, as its own `wip` commit on the
        // unit's durable branch, before anything else touches the tree, so it is
        // never silently discarded and never silently blended into a LATER,
        // unrelated attempt's own checkpoint commit as if it were that attempt's
        // work. The checkpoint's own guard (`commit_refusal`) refuses the capture when the
        // HEAD is off the unit's branch or conflict-marker text sits in a changed tracked
        // file, so such a tree is never staged as if resolved (the other half of this
        // criterion). A halt is infrastructure, never the unit's failure, so that refusal
        // charges no attempt: the tree stays as it is and the same attempt goes on in it,
        // its implementer's prompt naming git's refusal. A capture git cannot answer (a
        // lock, a corrupt object) is a held fault through `git_step`, also uncharged. A
        // no-op ("nothing to commit") on the overwhelmingly common clean tree, exactly like
        // the ordinary per-attempt checkpoint's own unconditional call below.
        //
        // Skipped entirely while a merge is ALREADY in progress here (round 2 fix, spec 89
        // criterion 1 - arch-u89c1-halted-commit-guard-preempts-resumed-conflict-idempotency /
        // adv-u89c1-conflict-idempotency-preemption-empirically-confirmed): `merge_in_progress`
        // is true only when a PRIOR `integrate_and_emit` call already ran `merge_into_worktree`
        // on this exact worktree and left it mid-merge - never an ordinary implementer's
        // abandoned edit, which never starts a git merge at all. Two phases reach that tree.
        // The `ResumePhase::Reviewed` branch just below (the sole phase that means "already
        // approved - only the merge could still be running": an adjudicator's `reviewed`, or a
        // stage carrying no review whose log records an integrate attempt at its current
        // attempt) resumes the merge through `merge_into_worktree`'s OWN crash-resume
        // idempotency (spec 88, criterion 1), which reads the worktree's already-recorded
        // conflict list back (`conflicting_paths`) rather than re-attempting the merge command.
        // The Fresh phase reaches it after git refused the merge's finalize and that attempt
        // was charged (`charge_refused_work`): the next attempt's implementer works in the
        // mid-merge tree, and its own checkpoint concludes the merge. Capturing here first
        // would trip the conflict-marker refusal on the merge's own still-unresolved marker
        // text (correct for an abandoned edit, but a false alarm for a legitimate in-progress
        // merge) before either path ever ran.
        //
        // The run's log is read ONCE here, at stage entry: the halted-spawn guard below and
        // the unit's infra reruns (F3) both fold it.
        let events = self.read_current_run()?;
        // Resume of a mid-remediation unit: seed the attempt counter from the prior
        // window's folded `UnitFailed attempts:N` so bounded remediation CONTINUES from
        // where it stopped instead of restarting at 0. A unit that failed twice across a
        // prior window resumes at 2, makes its 3rd (final) attempt this window (under the
        // default bound), and ESCALATES at the configured `max_retries` bound TOTAL - not
        // a fresh `max_retries` every window forever.
        // A unit with no prior failure (fresh, or never failed) starts at 0, unchanged.
        //
        // Compensation re-entry (spec 12, unit 4): a unit a later unit's review proved wrong
        // was reverted and re-entered here at ONE PAST its HIGH-WATER attempt (via
        // `effective_attempts`, which reconciles the run-start `prior_attempts`, the live
        // compensation bump the drain recorded, AND the highest attempt it already recorded a
        // gate verdict at - so the value clears every attempt key its OWN prior in-run
        // remediation consumed). Starting at the advanced attempt is what makes its
        // re-implemented tree gate under a FRESH `(unit, attempt, gate)` key instead of
        // REPLAYING the condemned pass's stale verdict - the reverse gear genuinely re-verifies
        // the fix, never a content-blind false green.
        let mut attempts = self.effective_attempts(&st.name);
        open.attempts = attempts;
        // The infra reruns this attempt already recorded (F3): the stage resumes under the
        // next retry ordinal, so an earlier process's spoiled run is never replayed.
        let mut infra = InfraRetries::recorded(&events, &st.name, attempts);
        let named_halt_spawn = spawn_retry_id(
            &st.name,
            ROLE_IMPLEMENTER,
            attempts,
            implementer_retry(infra.ordinal),
        );
        // Git's refusal of the halted spawn's tree, when it refused to capture it: no attempt
        // is charged for a halt, so the same attempt goes on in that tree, its prompt naming
        // the refusal. That prompt is always built: a halted implementer has no result, so the
        // unit cannot resume past implementing, and an infra rerun after its gates requests no
        // implementer that could have halted.
        let mut capture_refused = String::new();
        let halted_commit = match wt {
            // THE HALTED-SPAWN CHECKPOINT (spec 103), decided: capturing a dirty tree as
            // this recovery commit is reserved for a GENUINE halt - the named spawn was
            // requested, carries no real result, and no spawn of this unit is still live
            // (`halted_spawn_checkpoint_permitted`, backed by `liveness::spawn_is_halted`).
            // Otherwise the tree and the branch are left exactly as found: a live reviewer
            // or sibling attempt's in-progress edit, or a spawn that already answered, is
            // never mistaken for abandoned work.
            Some(w)
                if !w.merge_in_progress()
                    && self.halted_spawn_checkpoint_permitted(
                        &events,
                        &st.name,
                        &named_halt_spawn,
                    )? =>
            {
                match w.commit_checkpoint(&format!(
                    "wip({}): tree of halted spawn {}",
                    st.name, named_halt_spawn
                )) {
                    Ok(commit) => commit,
                    Err(worktree::StepError::Refused(why)) => {
                        capture_refused = why;
                        String::new()
                    }
                    Err(fault) => git_step(Err::<String, _>(fault))?,
                }
            }
            _ => String::new(),
        };
        // Resume-continuity, Reviewed phase: the unit was APPROVED in a prior window (its
        // adjudicator's `reviewed`, or the trivial approve of a stage carrying no review whose
        // log records an integrate attempt) and its branch carries the committed, approved
        // code - only the merge was interrupted. Skip BOTH implement and review and integrate
        // the existing work directly. No implementer, no lenses/adversary/adjudicator spawn:
        // the approval is settled, re-reviewing would re-litigate it and re-spend its spawns.
        // A `none`-on_pass unit (verified-but-never-merged by design) still does not merge.
        if phase == ResumePhase::Reviewed {
            if !integrates(st) {
                return Ok(false);
            }
            // The exhaustive integrate door still gates a RESUMED merge (spec 12, unit 3): a
            // prior window approved the unit after its blast-radius-narrowed inner loop, but
            // may have crashed BEFORE the integrate-time exhaustive suite ran.
            // So re-assert the FULL library here before merging - "done" is measured against the
            // exhaustive suite, never the narrowed subset (R6). Cheap: every gate the prior
            // window already ran replays its recorded verdict; only gates it skipped run now.
            let attempts = self.prior_attempts.get(&st.name).copied().unwrap_or(0);
            open.attempts = attempts;
            // An all-infra red is an outage, not the approved code (F3): the suite reruns
            // uncharged under the next retry ordinal until the taxonomy's infra limit halts
            // the step.
            let mut infra = InfraRetries::recorded(&events, &st.name, attempts);
            let full = loop {
                let full =
                    self.run_gates_at(st, dir, attempts, infra.ordinal, GateSelection::Exhaustive)?;
                if full.pass || !full.infra {
                    break full;
                }
                infra = self.retry_infra_failure(
                    &st.name,
                    attempts,
                    infra,
                    &full.cause(),
                    &full.evidence.join(" | "),
                    None,
                )?;
            };
            if !full.pass {
                // The exhaustive suite is red on a resumed approve (a skipped gate fails):
                // do NOT integrate a failing tree. It is the unit's failed attempt, charged
                // through its remediation, so the unit re-enters its lifecycle next step - or
                // escalates on the attempt that spends its bound - rather than wedging forever
                // on a resumed merge it can never safely land. spec 69, criterion 3: the
                // failure is a plain gate failure - name the gate. Its evidence rides along
                // (gap 61), so the later process that re-enters the unit prompts it from the log.
                let cause = full.cause();
                let failure = PriorFailure {
                    gate_evidence: full.evidence,
                    ..Default::default()
                };
                self.charge_failed_attempt(
                    st,
                    wt,
                    attempts,
                    &failure,
                    &cause,
                    RunAtMap::default(),
                )?;
                return Ok(false);
            }
            // The prior window approved the unit: a `reviewed` is emitted ONLY on an explicit
            // adjudicator approve (`review_unit` / the fan-out review stage), and a stage
            // carrying no review records an integrate attempt only past its passed gates and
            // its empty panel's trivial approve - so this resumed merge carries a real
            // approval.
            let integration = self.integrate_under_infra_retry(
                wt,
                st,
                attempts,
                IntegrationApproval::approved(),
                &mut infra,
            )?;
            if let Some(evidence) = integration.blocked {
                // spec 12, unit 5: the MERGED tree failed the post-merge re-gate on a RESUMED
                // merge (a batch-mate integrated onto the run branch since this unit was
                // approved, and the two auto-merged into a broken tree). The merge was rolled
                // back; it is the unit's failed attempt, charged through its remediation, so
                // the unit re-enters its lifecycle next step and re-implements against the
                // changed world - or escalates on the attempt that spends its bound - rather
                // than wedging on a resumed merge it can never safely land. spec 69, criterion
                // 3: a resumed merge whose post-merge re-gate went red is a merge conflict, not
                // a plain gate failure. The merge-break evidence rides along (gap 61), so the
                // later process that re-enters the unit prompts it from the log.
                let failure = PriorFailure {
                    gate_evidence: evidence,
                    ..Default::default()
                };
                self.charge_failed_attempt(
                    st,
                    wt,
                    attempts,
                    &failure,
                    CAUSE_INTEGRATE_CONFLICT,
                    RunAtMap::default(),
                )?;
                return Ok(false);
            }
            self.emit(
                ledger::TYPE_UNIT_INTEGRATED,
                json!({"id": st.name, "commit": integration.commit}),
            )?;
            return Ok(true);
        }

        // The last attempt's concrete failure, threaded into the NEXT attempt's
        // prompt (item 3 + 5 / spec 02). Empty on the first attempt, so that prompt
        // is unchanged. A unit re-entering at the attempt its logged failure left it
        // at (gap 61: a `rigger resume-unit` grant, or a step picking up a
        // mid-remediation unit) starts from that failure, read back from the log, so
        // its prompt carries the block an in-process retry would.
        let mut prior = self.re_entry_failure(&st.name, attempts);
        // What a relaunch of the halted spawn's interrupted session is told after its note: the
        // capture of the tree it left, or git's refusal to capture it, the passages of this
        // prompt that session never saw. Only this stage's first spawn can be that relaunch.
        let mut relaunch_task = PriorFailure {
            halted_commit: halted_commit.clone(),
            refusal: capture_refused.clone(),
            ..PriorFailure::default()
        }
        .block(&st.name, attempts);
        if !halted_commit.is_empty() {
            prior.halted_commit = halted_commit;
        }
        if !capture_refused.is_empty() {
            prior.refusal = capture_refused;
        }
        // Resume-continuity, Implemented phase: the unit was implemented in a prior
        // window and its branch carries the committed code, but it was not yet
        // approved+merged. Skip the implementer spawn on the FIRST iteration and pick
        // the lifecycle up at gates + the three-tier review on the committed code.
        // Only the first iteration is skipped - if review then rejects, the retry
        // re-spawns the implementer normally to fix the rejected code.
        let mut skip_implement = phase == ResumePhase::Implemented;
        loop {
            // The implementer's requested model ALIAS for THIS attempt (spec 05 line 52),
            // stamped on every unit event this stage records for the implementer spawn.
            // Recomputed each iteration from the live `attempts`, so it names the model the
            // driver spawns on for `attempts`: a chosen model, or the rung a persona's
            // `model_ladder` (spec 10 unit 4) has escalated to. Empty for an agentless stage.
            let impl_alias = self.agent_model(st, &st.agent, attempts);
            // The PRECISE seed for THIS attempt: it seeds the implementer spawn's `blast_radius`
            // AND selects which gates the blast-radius-narrowed inner loop runs (spec 12, unit 3),
            // so the gates a remediation iteration re-verifies are exactly the files the implementer
            // was grounded on. The unit's two-view radius (spec 16 unit 3) comes from the same
            // read: the UNCAPPED `.safe`-superset view routes the review tier (below) - high-risk
            // membership and the size signal read true structural width, so a beyond-cap high-risk
            // file still forces the full panel - and the seed and radius are recorded as a
            // `BlastRadiusComputed` audit (structural grounder only, incl. the empty-radius
            // fail-safe). On the non-symbols default `.safe` equals the seed, so routing is
            // unchanged and no audit is emitted.
            let stamped =
                self.grounded_blast_radius_stamped(st, (!dir.is_empty()).then(|| Path::new(dir)));
            self.record_blast_radius(st, attempts, &stamped)?;
            let StampedRadius {
                seed: blast_radius,
                radius,
                ..
            } = stamped;
            let mut spawn_err: Option<String> = None;
            // The crash of a spawn after the implementer's (the sdet seam's or a review tier's,
            // [`SPAWN_CRASH_MARKER`]) that failed this attempt as an outage: the F3 evidence
            // names it, and the rerun keeps the committed implementation.
            let mut tier_crash: Option<String> = None;
            // The author spawn whose missed handover failed this attempt as an outage
            // ([`CAUSE_INFRA_HANDOVER`]): its infra-retry mark names it, so the rerun continues
            // that session.
            let mut missed: Option<String> = None;
            // The cause wire (spec 69, criterion 3): set at whichever branch below
            // actually fails this attempt, so the single convergent `UnitFailed` emit
            // near the bottom of this loop stamps the REAL cause rather than inferring
            // one post hoc from the shared `next`/`spawn_err` accumulators (which two
            // distinct causes - a plain gate failure and a post-merge conflict - both
            // populate identically for the retry-prompt evidence).
            let mut cause = String::new();
            // What this attempt's reject chooses the next one to run at. Only the charge below
            // takes it, so an infra rerun of this attempt leaves the choice in force as it was.
            let mut run_at = RunAtMap::default();
            // The RESOLVED model id the implementer's driver reported for THIS attempt (the
            // host reads it off the session's stream and records it on the spawn's result,
            // which a replayed answer carries). Empty until the spawn's
            // result is consumed (and on the resume-skip path, which re-uses a prior
            // window's diff without a fresh spawn), so its metadata is then omitted.
            let mut resolved_model = String::new();
            // A fresh accumulator for THIS attempt's failure specifics (item 3 + 5). The
            // REQUIRED list stays open until a review round rules on it, so a crash or a red
            // gate before the review carries it to the next attempt.
            let mut next = PriorFailure {
                required: prior.required.clone(),
                ..PriorFailure::default()
            };
            open.required = next.required.clone();
            if skip_implement {
                // Reuse the prior window's committed implementation: re-record the
                // `green` status (the ledger reflects the reused diff) without
                // re-spawning the implementer, then fall through to gates + review on
                // the existing code.
                let mut green = BTreeMap::new();
                green.insert(
                    "green".to_string(),
                    format!(
                        "resumed from prior window's branch {}",
                        unit_branch(&st.name)
                    ),
                );
                self.emit_keyed_meta(
                    &format!("{}/green#{attempts}", st.name),
                    ledger::TYPE_UNIT_STATUS,
                    json!({"id": st.name, "status": "green", "evidence": green}),
                    &[(META_MODEL_ALIAS, &impl_alias)],
                )?;
                // Subsequent iterations (after a review reject) re-implement normally.
                skip_implement = false;
            } else if !st.agent.is_empty() {
                let agent_def = self.stage_agent(st, "agent", &st.agent, attempts)?;
                // An infra rerun (F3) spawns under its retry ordinal's id, so a crashed or
                // halted run's recorded result is never replayed as this run's.
                let implementer_id = spawn_retry_id(
                    &st.name,
                    ROLE_IMPLEMENTER,
                    attempts,
                    implementer_retry(infra.ordinal),
                );
                // This spawn block is SHARED by the implementer AND the producer/planner (a producer
                // is handled after the spawn, at the `is_producer` early-return below). Spec 36 trims
                // ONLY the implement stage, so the slice is keyed on the implement stage specifically
                // via `implement_slice`: a true implement stage gets the trimmed slice, a producer
                // keeps the FULL context (adv-u36c1-planner-first-spawn-trimmed).
                let mut prompt =
                    self.build_prompt_with_failure(st, &prior, attempts, implement_slice(st))?;
                // The check-in stage's first attempt is the run's note sweep: its prompt ends
                // with the notes the run's review upheld, read from the log at stage entry. A
                // later attempt answers its gates, as every stage's does.
                if attempts == 0 && is_check_in(st, &self.cfg.workflow.stages) {
                    let notes = run_notes(&events).map_err(infra_fault)?;
                    prompt.push_str(&notes_block(&notes));
                }
                // An implementer is an author: its prompt and its resumed task end with the
                // handover contract, which its result is checked against below. A producer
                // writes no attempt to check, so it carries none.
                let handover = if is_producer(st) {
                    String::new()
                } else {
                    author_handover()
                };
                // A rerun after this attempt's implementer missed its handover continues the
                // session that missed; its fresh prompt, read when that session cannot be
                // continued, says the tree holds that session's partial work.
                let missed_session = if infra.ordinal > 0 {
                    missed_handover(
                        &self.read_current_run()?,
                        &st.name,
                        ROLE_IMPLEMENTER,
                        attempts,
                    )
                } else {
                    None
                };
                prompt.push_str(missed_handover_note(missed_session.as_deref()));
                prompt.push_str(&handover);
                // spec 72 round-2 REJECT fix (adv-u72c1-metaspawn-remedy-viable-but-
                // undercosted): stamp META_SPAWN alongside the actor, not only the actor,
                // so a producer/planner spawn's UnitProposed events carry THIS spawn's own
                // deterministic id - the PLAN-EPISODE IDENTITY `harvest_proposed` derives
                // its supersede order from (see the matching comment there). The spawn-bound
                // MCP server already gets this for free (it stamps every emit with its bound
                // spawn); this `emit` callback is
                // the ONLY channel a driver that hands a record through it has for a
                // UnitProposed's attribution, so it must stamp it itself here. Harmless (and
                // consistent with `run_reviewer`'s identical pattern) for a plain implementer's own
                // DecisionMade emits, which carry no episode significance.
                let emit = |t: &str, v: Value| {
                    self.emit_agent(
                        t,
                        v,
                        &[
                            (contextgraph::META_ACTOR, st.agent.as_str()),
                            (META_SPAWN, implementer_id.as_str()),
                        ],
                    )
                };
                let build_env = self.build_env()?;
                // cwd-isolation invariant (the worktree-isolation fix): an implementer
                // that is SUPPOSED to be isolated must never run in the live main
                // checkout. When the agent declared isolation (the default) and a repo is
                // configured, it must have a worktree dir (distinct from the repo root);
                // an empty/repo-root dir there would let its edits and remediation fixes
                // land in the checkout the gates and review never inspect, so the unit
                // could never converge - the exact bug this guard closes. An agent that
                // DELIBERATELY opted out (`isolation: none`) runs in the project cwd by
                // design (§3.1, §6), so it is exempt. A guard failure is a spawn error
                // (never the unit's code, so never charged) - the discipline a mid-spawn
                // crash gets.
                let isolation_check = if self.agent_isolated(&st.agent) {
                    self.assert_isolated_cwd("implementer", &st.agent, dir)
                } else {
                    Ok(())
                };
                // A RE-ATTEMPT CONTINUES THE IMPLEMENTER'S SESSION: a later attempt resumes the
                // session its earlier attempt ran as, sent the prior-failure block alone - the
                // session already holds the criterion and the slice. A rerun after a missed
                // handover resumes the session that missed instead.
                // The ONE build-environment authority resolved at this spawn's own per-unit
                // cache: the implementer's own `cargo build`/`cargo test` invocations see
                // what a gate build for this `dir` sees, over the same per-unit cache,
                // instead of embedding a `target/` dir inside the worktree itself.
                let site = self.spawn_env(&build_env, dir, crate::worktree::UNIT_CACHE_PREFIX);
                let fresh = SpawnOpts {
                    system_prompt: self.build_system_prompt(&agent_def),
                    dir: dir.to_string(),
                    isolation: wt.is_some(),
                    parallel: false,
                    blast_radius: blast_radius.clone(),
                    id: implementer_id.clone(),
                    unit: st.name.clone(),
                    stage: st.name.clone(),
                    // The live work-line: the unit's criterion, so the run's live views
                    // narrate the actual WORK, not just `{unit}:{stage}` (spec 19a, c4).
                    title: st.coverage.trim().to_string(),
                    // The cascade rung the driver resolves for this attempt (spec 10
                    // unit 4) - the same `attempts` the alias stamp above uses.
                    attempt: attempts,
                    run_id: self.run_id.clone(),
                    env: site.vars,
                    build_cache: site.cache,
                    // An implementer is never a review tier: no roster to render
                    // (spec 67, criterion 4).
                    reviews: Vec::new(),
                    // The headless host and the cli driver read `settings_json`; the
                    // other drivers ignore it.
                    settings_json: String::new(),
                    // Set below when there is a session to continue.
                    resumed_from: String::new(),
                    resume_task: String::new(),
                    relaunch_task: std::mem::take(&mut relaunch_task),
                    // The attempt's checkpoint commits this tree onto the unit's branch once
                    // the session ends, so the session is asked before it stops whether that
                    // commit would be refused. A producer's work is integrated from its own
                    // commits alone, never a checkpoint, so it is asked instead whether work of
                    // its output is left outside a commit.
                    tree_duty: match wt {
                        Some(_) if is_producer(st) => TreeDuty::OwnCommits {
                            output: self.deps.spawn_host.producer_output.clone(),
                        },
                        Some(w) => TreeDuty::Checkpoint {
                            branch: w.branch.clone(),
                        },
                        None => TreeDuty::None,
                    },
                    ..SpawnOpts::new(self.spawn_host())
                };
                let opts = match missed_session.as_deref().filter(|s| !s.is_empty()) {
                    Some(session) => resume_missed(fresh, session, &handover),
                    None => self.continue_prior_session(
                        fresh,
                        ROLE_IMPLEMENTER,
                        Some(prior.block(&st.name, attempts))
                            .filter(|block| !block.trim().is_empty())
                            .map(|block| block + &handover),
                    )?,
                };
                let spawned = isolation_check
                    .and_then(|()| self.deps.driver.spawn(&agent_def, &prompt, &opts, &emit));
                let miss = match &spawned {
                    Ok(result) if !is_producer(st) => self.handover_miss(
                        &format!("agent {:?}: the implementer", st.agent),
                        &opts.id,
                        result,
                    )?,
                    _ => None,
                };
                match spawned {
                    // An implementer session that ended without handing over (a denied
                    // command, a turn that ended mid-work) stopped before its work was done: it
                    // takes the crash arm's disposition below, before any `green` stamp or
                    // checkpoint, and reruns uncharged over the tree it left, continuing the
                    // session that missed.
                    Ok(result) if miss.is_some() => {
                        self.record_session(&opts, &result)?;
                        if let Some(miss) = miss {
                            spawn_err = Some(miss.evidence());
                            missed = Some(miss.id);
                        }
                        cause = CAUSE_INFRA_HANDOVER.to_string();
                    }
                    Ok(result) => {
                        self.record_session(&opts, &result)?;
                        // The resolved model the driver reported (spec 05 line 52):
                        // captured here so the green status - and the verified status
                        // below, for the same spawn - both carry it. Empty on a live
                        // (non-replay) driver that does not learn the resolved id.
                        resolved_model = result.resolved_model;
                        // The green status records that the implementer produced a
                        // diff (item 4) and handed it over (the arm above takes a session
                        // that did not): the per-unit evidence names the agent that
                        // implemented it.
                        let mut green = BTreeMap::new();
                        green.insert("green".to_string(), format!("implemented by {}", st.agent));
                        // Replay-keyed on unit + attempt: a step replaying the recorded
                        // implementer result re-reaches this line every step, but the
                        // green status is appended once per attempt (spec 04, criterion 4).
                        // Stamped with the requested alias AND the resolved id the spawn
                        // started on (spec 05 line 52).
                        self.emit_keyed_meta(
                            &format!("{}/green#{attempts}", st.name),
                            ledger::TYPE_UNIT_STATUS,
                            json!({"id": st.name, "status": "green", "evidence": green}),
                            &[
                                (META_MODEL_ALIAS, &impl_alias),
                                (META_MODEL_RESOLVED, &resolved_model),
                            ],
                        )?;
                    }
                    // A PARKED spawn (its driver reached an unrecorded frontier,
                    // [`is_parked`]) is NOT a failure: unwind this unit cleanly, with no
                    // UnitFailed and no remediation, so the step ends once every in-flight
                    // spawn is parked and a later step over the log replays the result.
                    Err(e) if is_parked(&e) => return Err(e),
                    // A record this spawn emitted that the emit guard refused
                    // ([`Deps::check_emit`]) is a defect in what the attempt printed, not an
                    // outage: an uncharged rerun would reprint it. It is charged like a review
                    // reject - CAUSE_REJECT already covers "this unit's output was refused" -
                    // and the refusal rides into the next attempt's prompt, so the agent learns
                    // why. An implementer's edits are committed as the
                    // attempt's checkpoint, as a gate failure's are before its gates run, so the
                    // UnitFailed below carries that sha and an escalation's teardown keeps them; a
                    // producer's tree is never checkpointed, as only the commits it makes land.
                    Err(e) if carries_marker(&e, EMIT_REFUSED_MARKER) => {
                        if !is_producer(st) {
                            checkpoint_attempt(wt, &st.name, attempts)?;
                        }
                        cause = CAUSE_REJECT.to_string();
                        next.review_reason = strip_failure_marker(&e);
                    }
                    // A mid-spawn crash (a non-zero exit, a live host's wall-clock stop) is
                    // an infrastructure failure: rerun uncharged at the same attempt (F3)
                    // below, never propagated - it must not abort the whole run (§8).
                    Err(e) => {
                        // adj-u104c5 REQUIRED FIX 2: this text reaches the operator
                        // verbatim via the escalation lesson below (`why`) - strip a
                        // FAILURE_MARKER-bracketed class before it does, a no-op for
                        // every driver whose error carries none.
                        spawn_err = Some(format!(
                            "agent {:?}: {}",
                            st.agent,
                            strip_failure_marker(&e)
                        ));
                        cause = CAUSE_INFRA_SPAWN.to_string();
                    }
                }
            }

            // The SDET-author spawn (spec 33): author periphery tests into the implementer's OWN
            // worktree (`dir`) at the build seam - AFTER the implementer's green status and BEFORE
            // the pre-gate commit below - so on every unit the SDET authors its periphery tests
            // into the same tree that commit sweeps in and the unscoped gates and the reviewers
            // judge. ONE shared seam authority (`spawn_sdet_author`), so the single-lane path and
            // the speculation path place the spawn identically; a producer writes no code, so it
            // has no seam. A park propagates through `?`, holding the unit with no commit until a
            // later step replays the sdet and its periphery tests land in the committed tree. A
            // crash is an outage (op-105-sdet-seam-joins-the-infra-retry): no gate may run on a
            // tree the seam never touched, so the stage reruns uncharged under the F3 retry below
            // with the crash as its evidence. An attempt whose gates already started never re-runs
            // the seam: an adopting relaunch or an F3 review rerun re-enters with the seam's work
            // committed and gated, and a fresh sdet-author would move a tip whose gate verdicts,
            // `verified` stamp and review-round start all replay from the log.
            if cause.is_empty()
                && !is_producer(st)
                && !self.attempt_gates_started(&st.name, attempts)
            {
                let seam = self.spawn_sdet_author(st, wt, dir, attempts, infra.ordinal, &prior);
                match infra_crash(seam)? {
                    Err(crash) => {
                        tier_crash = Some(crash);
                        cause = CAUSE_INFRA_SPAWN.to_string();
                    }
                    Ok(Some(miss)) => {
                        tier_crash = Some(miss.evidence());
                        missed = Some(miss.id);
                        cause = CAUSE_INFRA_HANDOVER.to_string();
                    }
                    Ok(None) => {}
                }
            }

            // The unit's own lifecycle (§3.2): implement -> the unit's gates -> the
            // three-tier review OF THIS UNIT -> integrate. The gates and the
            // adjudicator's verdict BOTH gate integration: a gate failure OR a reject
            // feeds back into this same loop (re-ground via build_prompt, re-implement
            // WITH THE FEEDBACK, re-review) and escalates after the retry bound. Review
            // runs only once the implementer's own gates are green, so the lenses never
            // review a red diff. None of it runs once the implementer or the sdet seam failed
            // this attempt (a crash or a refused emit, each setting `cause` above).
            if cause.is_empty() {
                // A `produces` (planner) stage emits a DAG, NOT code: its agent has
                // just proposed the units (UnitProposed events). It wrote no diff, so
                // there is nothing to gate, nothing for the three-tier review to read
                // (lenses/adversary/adjudicator would review an empty diff - pointless
                // and slow, and it stalled the live run before the implement units
                // could start), and nothing to merge. It reaches the DAG-terminal
                // `Integrated` TRUTHFULLY with the REVIEW_ONLY_NO_ARTIFACT marker (the
                // same no-code-artifact representation a standalone review stage uses),
                // so its dependents become ready - WITHOUT `review_unit` and WITHOUT a
                // code integrate. A non-producer stage keeps the full per-unit
                // lifecycle (implement -> gates -> three-tier review -> integrate)
                // below, unchanged.
                if is_producer(st) {
                    // PLAN AMENDMENTS LAND (spec 88, criterion 4): resolve the
                    // worktree BEFORE the historical no-artifact integration, so a
                    // spec amendment the planner committed directly reaches the run
                    // branch instead of dying with the worktree. See
                    // `integrate_plan_commits`'s doc comment for the mechanism and
                    // why this is the one place it must happen.
                    match self.integrate_plan_commits(&st.name, wt)? {
                        PlanCommitOutcome::None => {
                            self.emit(
                                ledger::TYPE_UNIT_INTEGRATED,
                                json!({"id": st.name, "commit": REVIEW_ONLY_NO_ARTIFACT}),
                            )?;
                            return Ok(true);
                        }
                        PlanCommitOutcome::Landed(shas) => {
                            // `commit` is the newest landed sha - a single valid,
                            // reachable, revertible run-branch ref (the same
                            // single-sha contract `commits_to_compensate` reads for
                            // every other unit); `shas` carries the full ordered
                            // list for provenance.
                            self.emit(
                                ledger::TYPE_UNIT_INTEGRATED,
                                json!({
                                    "id": st.name,
                                    "commit": shas.last().cloned().unwrap_or_default(),
                                    "shas": shas,
                                }),
                            )?;
                            return Ok(true);
                        }
                        PlanCommitOutcome::OutOfScope(paths) => {
                            // A plan-stage commit may touch ONLY its output: fail the
                            // stage loudly, naming exactly what it touched, and feed
                            // the normal remediation loop below - CAUSE_REJECT
                            // already covers "this unit's output was refused" (see
                            // its doc comment); a conductor-detected scope violation
                            // is the same kind of refusal.
                            cause = CAUSE_REJECT.to_string();
                            let output = &self.deps.spawn_host.producer_output;
                            next.review_reason = format!(
                                "a plan-stage commit touched paths outside {output}: {}",
                                paths.join(", ")
                            );
                        }
                        PlanCommitOutcome::Uncommitted { refusals, status } => {
                            // The planner's session ended with work of its output outside a
                            // commit - past its `Stop` hook's bound, or on a host that runs no
                            // hook - which nothing would land: the same refusal of its output as
                            // a scope violation, retried in this same tree, where the work still
                            // is. The attempt that spends the bound keeps that work on the
                            // unit's kept ref, off its branch, before the escalation removes the
                            // tree.
                            cause = CAUSE_REJECT.to_string();
                            next.review_reason = format!(
                                "{}\n\ngit status in {} reads:\n{status}",
                                refusals.join("\n"),
                                wt.map(|w| w.dir.as_str()).unwrap_or_default()
                            );
                            next.kept = self.kept_at_the_bound(
                                st,
                                wt,
                                attempts,
                                "whose plan was left outside a commit",
                            )?;
                        }
                        PlanCommitOutcome::Conflict(detail) => {
                            // CONSTRAINTS WALK (spec 88 c4): a plan amendment that
                            // conflicts with a concurrent operator commit in its
                            // output must escalate to a human rather than
                            // silently drop the amendment - bounded remediation
                            // below eventually reaches UnitEscalated (this
                            // project's "awaiting a human") when the planner's
                            // retries do not resolve it.
                            cause = CAUSE_INTEGRATE_CONFLICT.to_string();
                            let output = &self.deps.spawn_host.producer_output;
                            next.review_reason = format!(
                                "the plan amendment conflicts with a concurrent {output} change: \
                                 {}",
                                detail.trim()
                            );
                        }
                    }
                } else {
                    // Commit the implementer's worktree, with the sdet seam's periphery tests,
                    // BEFORE running the gates (§3.2),
                    // so the gate measures EXACTLY the committed artifact that the
                    // subsequent integrate merges - never a dirty worktree. A unit could
                    // otherwise pass `cargo test` on uncommitted files (e.g. three new
                    // tests the implementer wrote but never `git add`ed) while the
                    // committed tree the adjudicator inspects is still short: a false
                    // green that loops the unit forever on a reject it can never satisfy.
                    // Committing here collapses gate-green to committed-green. The
                    // worktree-less path (no `wt`, e.g. an `isolation: none` agent or a
                    // repo-less run) has no commit step and is unchanged.
                    checkpoint_attempt(wt, &st.name, attempts)?;
                    // Blast-radius gate selection (spec 12, unit 3): the implement/remediate
                    // INNER LOOP runs only the gates whose `inputs:` intersect the unit's grounded
                    // blast radius (its `grounded_seed`, the SAME radius the spawn uses),
                    // skipping and logging the rest. A remediation iteration
                    // then re-verifies only what its change could have touched; the exhaustive suite
                    // is asserted once at the integrate door below.
                    let gate_outcome = self.run_gates_at(
                        st,
                        dir,
                        attempts,
                        infra.ordinal,
                        GateSelection::Narrowed(&blast_radius),
                    )?;
                    if gate_outcome.pass {
                        // Ensure-on-park, defense in depth (spec 64 criterion 3): `stage_worktree`
                        // asserted this worktree exists exactly ONCE, before this call began - the
                        // gates that just ran above are real wall-clock time (a genuine cargo
                        // build/test), the exact window in which an out-of-band actor could delete
                        // it before the review tier's spawns below consume it. Re-assert now, right
                        // before handing it out again, with the SAME deterministic adopt-or-create
                        // machinery `stage_worktree` already uses - a no-op when nothing disturbed
                        // it (see [`Worktree::ensure_present`]). This MUST run before the sha stamp
                        // immediately below: a gate that deleted the worktree as its own side
                        // effect (proven live above) would otherwise leave `head_sha_of` reading a
                        // directory that does not exist yet, silently stamping an EMPTY sha
                        // (`unwrap_or_default`) instead of the tree the review tier is about to
                        // judge (adj-u3c3 round-2 reject: sdet-u3c3-verified-sha-stamped-before-
                        // restore).
                        if let Some(w) = wt {
                            git_step(w.ensure_present())?;
                        }
                        // The verified status carries the gate evidence (item 4): each
                        // gate that ran summarized for the ledger's per-unit evidence.
                        // Replay-keyed on unit + attempt so a re-step past this unit's
                        // recorded gates does not re-append it (spec 04, criterion 4). It is
                        // still an event of the implementer spawn, so it carries the same
                        // requested alias and resolved id as the green status (spec 05 line 52).
                        // The worktree HEAD the tiers are about to judge (spec 11, unit 1):
                        // the implementer's committed tree (committed above, before gating,
                        // and just re-asserted present by `ensure_present` above), stamped so
                        // a later reject/approve on the SAME sha reads as a flip-flop. Empty
                        // (omitted) on a repo-less unit with no worktree.
                        let reviewed_sha = worktree::head_sha_of(dir);
                        self.emit_keyed_meta(
                            &verified_key(&st.name, attempts),
                            ledger::TYPE_UNIT_STATUS,
                            json!({
                                "id": st.name,
                                "status": "verified",
                                "evidence": verified_evidence(&st.gates),
                            }),
                            &[
                                (META_MODEL_ALIAS, &impl_alias),
                                (META_MODEL_RESOLVED, &resolved_model),
                                (META_WORKTREE_SHA, &reviewed_sha),
                            ],
                        )?;
                        // Route the review tier over the UNCAPPED safe-superset view (spec 16 unit 3),
                        // not the capped precise seed: high-risk membership tested over the full
                        // structural width forces the full panel for a beyond-cap high-risk file, and a
                        // wide structural change earns the full panel by size. On the non-symbols
                        // default `radius.safe == radius.precise`, so routing is byte-for-byte unchanged.
                        let review = self.review_unit(
                            st,
                            dir,
                            attempts,
                            infra.ordinal,
                            attempts > 0,
                            false,
                            &radius.safe,
                            any_parked,
                            wt,
                            &prior.required,
                        );
                        match infra_crash(review)? {
                            // A review tier's spawn crashed: an outage of the round, never a
                            // verdict (op-105-sdet-seam-joins-the-infra-retry). The stage reruns
                            // uncharged under the F3 retry below while the committed
                            // implementation stands, the rerun's reviewers fresh spawns under the
                            // next infra ordinal's [`review_retry_window`].
                            Err(crash) => {
                                tier_crash = Some(crash);
                                cause = CAUSE_INFRA_SPAWN.to_string();
                            }
                            Ok(mut review) => {
                                // The round has ruled on the REQUIRED list: what stays open is what
                                // its verdict requires (nothing, on an approve).
                                next.required = std::mem::take(&mut review.required);
                                open.required = next.required.clone();
                                // A contradiction against a PRIOR integrated unit (spec 12, unit
                                // 4): the adjudicator named another, already-integrated unit as the
                                // real defect source. QUEUE the rollback for the run loop to drain
                                // after this wave (single-threaded, so the git revert never races a
                                // concurrent merge). A unit never compensates ITSELF (that is
                                // ordinary remediation below).
                                if let Some(target) = &review.compensate {
                                    if target != &st.name {
                                        // DURABLY record the compensation INTENT here, the MOMENT
                                        // the review names the target - BEFORE this unit integrates
                                        // and before the post-wave drain reverts anything - so a
                                        // crash between now and the drain does not silently drop
                                        // the rollback. A resume re-derives this un-drained mark
                                        // (`pending_compensations_from_log`) and the pre-loop drain
                                        // re-drives it. Rides the existing `UnitStatus` vocabulary
                                        // as a fold-neutral marker (no new event type, spec 12 G2):
                                        // `META_COMPENSATE_TARGET` names the unit to roll back and
                                        // `META_CONTRADICTION` the reason; keyed so a resumed
                                        // run re-appends it exactly once. The mark's `id` is the
                                        // TARGET and its status token is not a real lifecycle
                                        // status, so folding it leaves the target `Integrated`
                                        // until the drain reverts it.
                                        self.emit_keyed_meta(
                                            &compensation_queued_key(&st.name, target, attempts),
                                            ledger::TYPE_UNIT_STATUS,
                                            json!({
                                                "id": target,
                                                "status": STATUS_COMPENSATION_QUEUED,
                                                "evidence": {
                                                    "compensation-queued": review.reason.trim(),
                                                },
                                            }),
                                            &[
                                                (META_COMPENSATE_TARGET, target),
                                                (META_CONTRADICTION, review.reason.trim()),
                                            ],
                                        )?;
                                        self.compensations.lock().unwrap().push(Compensation {
                                            target: target.clone(),
                                            reason: review.reason.clone(),
                                        });
                                    }
                                }
                                if review.approved {
                                    // on_pass governs integration (§3.2): empty or `merge` lands
                                    // the work; any other value (e.g. `none`) runs the gates but
                                    // never integrates - the verified, reviewed work stays
                                    // un-merged.
                                    if !integrates(st) {
                                        return Ok(false);
                                    }
                                    // The integrate door's EXHAUSTIVE gate (spec 12, unit 3):
                                    // "done" is asserted against the FULL gate library, never the
                                    // blast-radius-narrowed inner-loop subset, so a unit never
                                    // lands on a partial suite (R6). Cheap via unit-1's content
                                    // cache - the gates the inner loop already ran replay from the
                                    // log, so only the gates it SKIPPED actually run here. A red
                                    // here (a skipped gate the merged-to-be tree fails) BLOCKS the
                                    // merge and feeds remediation, exactly like an inner-loop gate
                                    // failure. `integrate_and_emit` itself is untouched - the
                                    // exhaustive suite gates whether it is CALLED.
                                    let full = self.run_gates_at(
                                        st,
                                        dir,
                                        attempts,
                                        infra.ordinal,
                                        GateSelection::Exhaustive,
                                    )?;
                                    if full.pass {
                                        // The gates passed AND the review explicitly approved: the
                                        // only path that mints an `IntegrationApproval`, so the
                                        // only path that can merge. The reject branch below has no
                                        // approval to hand to `integrate_and_emit`, so it cannot
                                        // land the unit's code.
                                        //
                                        // Gap 16 invariant (spec 06 unit 3): the verdict is folded
                                        // and acted on HERE, and an approve returns before the
                                        // `remediate` terminal check below ever runs. So an
                                        // approval on a unit's FINAL permitted attempt integrates -
                                        // `max_retries` gates only STARTING another attempt, it
                                        // never overrides an approval. This ordering (verdict-fold
                                        // before attempt-counter) is load-bearing; reversing it
                                        // re-opens the bug where unit-2's approved-on-attempt-6
                                        // review was recorded as UnitFailed/UnitEscalated.
                                        let integration = self.integrate_under_infra_retry(
                                            wt,
                                            st,
                                            attempts,
                                            IntegrationApproval::approved(),
                                            &mut infra,
                                        )?;
                                        match integration.blocked {
                                            None => {
                                                self.emit(
                                                ledger::TYPE_UNIT_INTEGRATED,
                                                json!({"id": st.name, "commit": integration.commit}),
                                            )?;
                                                return Ok(true);
                                            }
                                            // The post-merge re-gate went RED (spec 12, unit 5):
                                            // the pre-merge gates passed in this unit's OWN
                                            // worktree, but the MERGED tree failed - an unpredicted
                                            // batch-mate overlap auto-merged into a broken tree.
                                            // The merge was ROLLED BACK (nothing landed), so
                                            // capture the merge-break evidence and fall through to
                                            // remediation, exactly like the exhaustive pre-merge
                                            // red below - never integrate a broken merged tree.
                                            Some(evidence) => {
                                                // spec 69, criterion 3: a post-merge break is a
                                                // merge conflict, never a plain gate cause - set it
                                                // HERE, at the branch that detected it, not
                                                // inferred later from the evidence this shares with
                                                // a plain gate failure.
                                                cause = CAUSE_INTEGRATE_CONFLICT.to_string();
                                                next.gate_evidence = evidence;
                                            }
                                        }
                                    } else {
                                        // The exhaustive suite went red on an approved unit (a gate
                                        // the inner loop had skipped fails against the merged-to-be
                                        // tree): treat it like any gate failure - capture the
                                        // evidence and fall through to remediation, do NOT
                                        // integrate a tree that fails the full suite.
                                        cause = full.cause();
                                        next.gate_evidence = full.evidence;
                                    }
                                } else {
                                    // A rejecting adjudicator is treated exactly like a gate
                                    // failure: capture its reasoning for the next attempt's prompt
                                    // (item 5) and fall through to remediation, do NOT integrate. A
                                    // reject blaming infrastructure reruns the stage uncharged
                                    // instead (F3).
                                    cause = review_failure_cause(&review.reason);
                                    run_at = review.run_at;
                                    next.review_reason = review.reason;
                                }
                            }
                        }
                    } else {
                        // Capture the failing gates' evidence for the next attempt's
                        // prompt (item 3 / spec 02).
                        cause = gate_outcome.cause();
                        next.gate_evidence = gate_outcome.evidence;
                    }
                } // end `else` (non-producer lifecycle), spec 88 criterion 4
            }

            // An infrastructure failure (F3) is never the author's: no `remediate`, no
            // `UnitFailed`. The stage reruns at the SAME attempt under the next retry ordinal -
            // re-implementing only when the implementer itself crashed, otherwise re-running the
            // seam (when it crashed before any gate), re-gating and re-reviewing the committed
            // tree - until the taxonomy's infra limit halts the step. `prior` is left as it was:
            // an outage is no feedback for the author.
            if is_infra_cause(&cause) {
                let evidence = spawn_err
                    .clone()
                    .or_else(|| tier_crash.clone())
                    .unwrap_or_else(|| next.summary());
                infra = self.retry_infra_failure(
                    &st.name,
                    attempts,
                    infra,
                    &cause,
                    &evidence,
                    missed.as_deref(),
                )?;
                skip_implement = spawn_err.is_none();
                // The rerun spawns every review tier afresh under its own window, so a park of
                // the round the outage spoiled no longer holds this unit's worktree; a park of
                // the rerun sets it again.
                any_parked.store(false, Ordering::SeqCst);
                continue;
            }
            // spec 69, criterion 3: `cause` was set above, at the branch that actually failed
            // this attempt (spawn crash / gate / merge-block / review reject) - never inferred
            // here from the shared evidence.
            let rem = self.charge_failed_attempt(st, wt, attempts, &next, &cause, run_at)?;
            if rem.decision == safety::Decision::Escalate {
                return Ok(false);
            }
            attempts = rem.attempts;
            open.attempts = attempts;
            // The new attempt's infra reruns, from the log read at entry (none, unless an
            // earlier process already ran it).
            infra = InfraRetries::recorded(&events, &st.name, attempts);
            // Carry this attempt's failure into the next iteration's prompt.
            prior = next;
            // otherwise loop and retry the stage (re-grounding + the prior-failure
            // block via build_prompt_with_failure)
        }
    }

    /// A SPECULATION LANE GIT REFUSED: lane `lane` of unit `st`'s group, its tree `w`, lost on
    /// git refusing a content step on its work (`e`). The lane's tree and branch go at the group's
    /// outcome, and a group with no winner escalates, as the attempt that spends a single lane's bound
    /// does ([`Self::kept_at_the_bound`]), so the lane's work is kept first on the lane's own
    /// kept ref ([`Worktree::keep_lane_aside`]): `rigger/kept/<unit>` for lane 0 and
    /// `rigger/kept/<unit>-spec<lane>` for lane `lane`, as its branch is named. The refusal and
    /// the keep join the group's loss ([`LostLanes::refused`]): a group with no winner records
    /// and names each keep, and a lane that wins drops them. A keep git cannot make does not stop
    /// the lanes that can still win: it is said through [`Deps::log`], naming the lane's tree, its
    /// branch and the fault, and held as the group's [`LostLanes::keep_fault`], the lane's tree and
    /// branch staying with the group's losses. A win removes them with its other losers; a group
    /// with no winner holds the run on that fault, uncharged, every tree in place for the release,
    /// whose re-entry meets the refusal in the same tree and tries the keep again.
    fn lane_refused(&self, st: &Stage, lane: u32, w: &Worktree, e: &Error, lost: &mut LostLanes) {
        match git_step(w.keep_lane_aside(&format!(
            "wip({}): tree of speculation lane {lane}, which git refused",
            st.name
        ))) {
            Ok(kept) => lost.refused(e, kept.into_iter().collect()),
            Err(fault) => {
                (self.deps.log)(&format!(
                    "rigger: left speculation lane {lane} of {} in its worktree at {} (branch {}): \
                     its keep failed, and the run holds on it if no other lane wins: {}",
                    st.name,
                    w.dir,
                    w.branch,
                    without_halt_markers(Error(fault.0.clone())).0
                ));
                lost.refused(e, Vec::new());
                lost.keep_fault.get_or_insert(fault);
            }
        }
    }

    /// REMOVE A TREE ITS STAGE IS DONE WITH, OR SAY WHY IT STAYS: `w`'s removal where its stage
    /// ends, its outcome already decided. Git refusing it (a lock a person set meanwhile, which
    /// [`Worktree::remove`] reads) or a read failing keeps the tree where it is, and the run says
    /// so through [`Deps::log`], naming the tree, its branch and the refusal. Nothing else would:
    /// a transient tree (a standalone review's, the plan-critique gate's, a post-merge
    /// re-gate's) is never created again to read the lock, and a unit's tree is held only at its
    /// next create. The error is not propagated: it would make a person's lock the failure of a
    /// stage whose outcome is already recorded, or mask the error the stage ended on. A tree
    /// already gone keeps nothing, so nothing is said of it.
    fn remove_or_say(&self, w: &Worktree) {
        if let Err(e) = w.remove() {
            if std::path::Path::new(&w.dir).exists() {
                (self.deps.log)(&format!(
                    "rigger: kept the worktree at {} (branch {}): {}",
                    w.dir, w.branch, e.0
                ));
            }
        }
    }

    /// Tear down a speculation lane's tree `w` ([`Self::remove_or_say`]) and its branch, once
    /// its group is done with the lane.
    fn remove_lane(&self, w: &Worktree) {
        self.remove_or_say(w);
        let _ = Worktree::delete_branch(&self.deps.repo, &w.branch);
    }

    /// The effective first-green-wins speculation width for a unit class (spec 13, unit 3):
    /// the stage's own `speculation_width` when set (`> 0`), else `defaults.speculation_width`,
    /// with a floor of 1. Width 1 (the default) is speculation OFF - a single implementer
    /// candidate, the historical [`run_single_stage`](RunCtx::run_single_stage) path unchanged.
    fn effective_speculation_width(&self, st: &Stage) -> u32 {
        let raw = if st.speculation_width > 0 {
            st.speculation_width
        } else {
            self.cfg.workflow.defaults.speculation_width
        };
        raw.max(1)
    }

    /// Whether a unit runs first-green-wins speculation (spec 13, unit 3): its effective width
    /// is `> 1`; it is a FRESH unit (a resumed unit continues its recorded candidate, it does
    /// not re-fan-out); it names a real implementer agent that runs ISOLATED in a worktree
    /// (speculation parks candidates in isolated worktrees, so a repo-less or `isolation: none`
    /// unit cannot speculate); and it is not a producer (a planner emits a DAG, not a diff to
    /// gate/review). Any false condition falls through to the single-lane `run_single_stage`,
    /// so the default (width 1) changes no current behavior.
    /// The resume read comes last, so only a unit that would speculate reads its branch, and a
    /// read git cannot answer is the error.
    fn speculates(&self, st: &Stage) -> Result<bool, Error> {
        Ok(self.effective_speculation_width(st) > 1
            && !st.agent.is_empty()
            && !is_producer(st)
            && !self.deps.repo.is_empty()
            && self.agent_isolated(&st.agent)
            && self.resume_phase(st)? == ResumePhase::Fresh)
    }

    /// What the error `e` of `unit`'s speculation lane at `attempt` means ([`LaneError::of`]),
    /// with one guard: git refusing the lane's merge after its work landed on the run branch is
    /// no lost candidate, as a later lane winning would land a second lane's work over it, so
    /// the drive ends on it as on a fault.
    fn lane_error(&self, unit: &str, attempt: u32, e: &Error) -> LaneError {
        match LaneError::of(e) {
            LaneError::Refused
                if cached(&self.landed, &conflict_regenerate_key(unit, attempt)).is_some() =>
            {
                LaneError::Fault
            }
            class => class,
        }
    }

    /// The isolated worktree for speculation candidate `lane` (spec 13, unit 3). Candidate 0
    /// uses the unit's CANONICAL deterministic worktree/branch, so a lane-0 winner integrates
    /// exactly as the single-lane path; each candidate `lane > 0` gets a deterministic
    /// lane-suffixed sibling (`...-spec<lane>` dir AND branch) so the K candidates never share
    /// a worktree or a branch. Both derive purely from the unit id + lane (no per-process
    /// uuid), so a resumed step recomputes the same path and [`Worktree::create`] ADOPTS the
    /// candidate's prior committed work rather than re-implementing it.
    fn speculation_lane_worktree(&self, st: &Stage, lane: u32) -> Result<Worktree, Error> {
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        let dir = worktree::lane_name(&unit_worktree_dir(&scratch, &st.name), lane);
        let branch = worktree::lane_name(&unit_branch(&st.name), lane);
        git_step(Worktree::create(&self.deps.repo, &dir, &branch, &scratch))
    }

    /// First-green-wins speculation (spec 13, unit 3). A unit class declaring
    /// `speculation_width: K > 1` parks K parallel implementer candidates (one deterministic
    /// speculation group) in isolated worktrees; the FIRST candidate to pass its gates AND the
    /// adjudicator wins and integrates, and every other candidate is CANCELLED - the group,
    /// winner, and losers recorded as metadata on the existing event vocabulary (no new event
    /// type). Candidate `lane` runs at attempt `base + lane` ([`speculation_lane_base`]: 0 on a
    /// first entry, past every recorded attempt on a re-entry), so each candidate's gates,
    /// statuses, and review tiers key apart while staying a PURE function of the run structure
    /// (replay-safe).
    ///
    /// This REUSES the single mutation authorities - [`Self::run_gates`], [`Self::review_unit`],
    /// [`Self::integrate_and_emit`] - and adds only the K-lane fan-out and winner selection;
    /// the default-off (`run_single_stage`) path is untouched.
    ///
    /// PHASE A parks/spawns all K candidates, COLLECTING parks rather than propagating the
    /// first, so under a parking driver all K park in ONE step and a later step answers them
    /// together. PHASE B evaluates the candidates in
    /// deterministic lane order and integrates the first gate-green adjudicator-approved one;
    /// if none wins, the unit escalates (its K candidates were its attempts) rather than
    /// re-fanning-out forever.
    fn run_speculation(&self, st: &Stage) -> Result<bool, Error> {
        let width = self.effective_speculation_width(st);
        let group = speculation_group_id(&st.name);
        // The PRECISE seed seeds every lane's spawn + the blast-radius-narrowed gate loop. The
        // unit's two-view radius (spec 16 unit 3) supplies the UNCAPPED `.safe` view that routes
        // each lane's review tier. A speculation group is ONE unit reviewed per lane, so the audit
        // event is recorded once for the unit (keyed at attempt 0); on the non-symbols default
        // `.safe` equals the seed and no audit is emitted.
        let stamped = self.grounded_blast_radius_stamped(st, None);
        self.record_blast_radius(st, 0, &stamped)?;
        let StampedRadius {
            seed: blast_radius,
            radius,
            ..
        } = stamped;

        // The ONE build-environment authority (spec 65): read once for the whole fan-out,
        // not once per lane - every speculation candidate shares the one declaration, and
        // each lane's spawn and gates resolve it at that lane's own site cache.
        let build_env = self.build_env()?;

        // Gap 61: a group re-entered in a LATER process than the one that saw its failure (an
        // operator's `rigger resume-unit` grant re-enters every lane) starts from the failure
        // the log recorded - a lane's post-merge block - so every lane's prompt carries the
        // block a single-lane retry would, and a compensation re-entry carries its
        // contradiction. All K lanes are spawned before any is judged, so a group has no
        // in-process retry to thread a failure into; the log is its only source. Read at the
        // group's counted attempts, so a compensation re-entry, which advanced past that
        // failure, is never handed it.
        let logged = self.re_entry_failure(&st.name, self.counted_attempts(&st.name));
        // A re-entered group numbers its lanes past every attempt its
        // run recorded before the re-entry, so a grant or a compensation re-drives the lanes
        // instead of answering the first entry's ids from the log. Lane `n` runs at attempt
        // `base + n`; its worktree and branch stay keyed by `n`. The group's records are keyed
        // by its entry, the position of the boundary it re-entered past ([`speculation_key`]).
        let run = self.read_current_run()?;
        let base = speculation_lane_base(&run, &st.name);
        let entry = re_entry_boundary(&run, &st.name).map(|at| run[at].position);

        // PHASE A: park/spawn every candidate. Lane worktree dirs are kept ALIVE across a
        // park (removed only at a terminal outcome below), so the out-of-process worker
        // always finds the pre-created candidate worktree the conductor owns - a lane's
        // branch is not re-derivable from its SpawnRequest, so the conductor never lets the
        // dir be reclaimed mid-flight.
        let mut candidates: Vec<SpecCandidate> = Vec::with_capacity(width as usize);
        let mut any_parked = false;
        // Every lane's loss is gathered here, from Phase A's refusals on, so a group with no
        // winner records why it lost for its re-entry.
        let mut lost = LostLanes::default();
        for lane in 0..width {
            let attempt = base + lane;
            let agent_def = self.stage_agent(st, "agent", &st.agent, attempt)?;
            let impl_id = spawn_id(&st.name, ROLE_IMPLEMENTER, attempt);
            let wt = self.speculation_lane_worktree(st, lane)?;
            let dir = wt.dir.clone();
            // While the candidate drives its lane's worktree, a `rigger gate <id>` request from
            // it may be answered (signed verdicts).
            let _live = self.live_unit(&dir, &st.name);
            // Speculation lanes are implementer candidates by construction (`speculates` excludes
            // producers), so each candidate gets the trimmed implement slice - byte-identical to the
            // single-lane implementer's, since the lanes differ only in SCHEDULING, not assembly.
            let mut prompt =
                self.build_prompt_with_failure(st, &logged, attempt, GroundingSlice::Implement)?;
            // A lane's implementer is an author: its prompt ends with the handover contract,
            // and a session that ended without the line loses the lane as a crash does.
            prompt.push_str(&author_handover());
            let emit = |t: &str, v: Value| {
                self.emit_agent(t, v, &[(contextgraph::META_ACTOR, st.agent.as_str())])
            };
            let isolation_check = self.assert_isolated_cwd("implementer", &st.agent, &dir);
            // The ONE build-environment authority resolved at this lane's own per-unit cache:
            // every speculation candidate's own `cargo` invocations land in its own lane's
            // per-unit cache, never a `target/` dir embedded in its own lane worktree.
            let site = self.spawn_env(&build_env, &dir, crate::worktree::UNIT_CACHE_PREFIX);
            let spawned = isolation_check
                .and_then(|()| {
                    self.deps.driver.spawn(
                        &agent_def,
                        &prompt,
                        &SpawnOpts {
                            system_prompt: self.build_system_prompt(&agent_def),
                            dir: dir.clone(),
                            isolation: true,
                            parallel: true,
                            blast_radius: blast_radius.clone(),
                            id: impl_id.clone(),
                            unit: st.name.clone(),
                            stage: st.name.clone(),
                            // The live work-line: the unit's criterion, so each speculation
                            // candidate narrates the WORK, not just `{unit}:{stage}` (spec 19a, c4).
                            title: st.coverage.trim().to_string(),
                            attempt,
                            run_id: self.run_id.clone(),
                            env: site.vars,
                            build_cache: site.cache,
                            // A speculation candidate is an implementer lane, never a review
                            // tier: no roster to render (spec 67, criterion 4).
                            reviews: Vec::new(),
                            // The headless host and the cli driver read these; the other
                            // drivers ignore them.
                            settings_json: String::new(),
                            resumed_from: String::new(),
                            resume_task: String::new(),
                            // The candidate's checkpoint commits its lane's tree onto the
                            // lane's branch once the session ends.
                            tree_duty: TreeDuty::Checkpoint {
                                branch: wt.branch.clone(),
                            },
                            ..SpawnOpts::new(self.spawn_host())
                        },
                        &emit,
                    )
                })
                // The SDET-author spawn (spec 33): author periphery tests into THIS candidate's
                // worktree at the same build seam the single-lane path uses - AFTER the implementer
                // produced its diff and BEFORE this candidate's commit below - through the ONE shared
                // seam authority. So the committed tree PHASE B's gates judge (and the winner
                // integrates) carries the periphery tests for WHICHEVER candidate wins - a
                // speculation-built unit is not a silent hole in the "no boundary surface lands
                // untested" guarantee. Each lane spawns its OWN sdet id (keyed on the lane's
                // attempt).
                //
                // A PARKED sdet (a driver's unrecorded frontier) takes the park arm below -
                // like the implementer park - and this candidate is NOT committed, so all K park
                // together this step and a later step replays the sdet and commits the candidate
                // WITH its periphery. The lane dir persists across the park (dropping `wt` does not
                // remove it - `Worktree` has no `Drop`), so the worker finds it. An sdet that
                // crashed, or whose record the emit guard refused again after its one re-run,
                // takes the crash arm: the candidate loses, as a losing candidate has no later
                // attempt or infra rerun to carry the crash or the refusal into (infra ordinal 0).
                .and_then(|result| {
                    match self.handover_miss(
                        "the speculation lane's implementer",
                        &impl_id,
                        &result,
                    )? {
                        None => Ok(result),
                        Some(miss) => Err(Error(miss.evidence())),
                    }
                })
                .and_then(|result| {
                    match self.spawn_sdet_author(
                        st,
                        Some(&wt),
                        &dir,
                        attempt,
                        0,
                        &PriorFailure::default(),
                    )? {
                        None => Ok(result),
                        Some(miss) => Err(Error(miss.evidence())),
                    }
                })
                // The candidate produced a diff: commit its worktree so the gates measure
                // exactly the committed artifact. A commit git refuses loses the lane, and one
                // git does not answer ends the drive ([`LaneError`]).
                .and_then(|result| {
                    git_step(wt.commit_checkpoint(&format!(
                        "rigger: {} speculation candidate {lane}",
                        st.name
                    )))?;
                    Ok(result)
                });
            match spawned.map_err(|e| (self.lane_error(&st.name, attempt, &e), e)) {
                Ok(result) => {
                    // Its `green` status is DEFERRED until it is
                    // chosen the winner below - emitting a routing status (Green/Verified) per
                    // candidate here would fold the unit out of `Fresh` and mis-route a resume
                    // of a divergent group onto the canonical lane-0 branch (and collide the
                    // lane-L candidate spawn id with lane-0 remediation attempt L). Keeping the
                    // unit `Fresh` across phase B makes a resume re-enter `run_speculation`
                    // deterministically (replaying the recorded candidates + gates + review).
                    candidates.push(SpecCandidate {
                        attempt,
                        wt,
                        dir,
                        resolved_model: result.resolved_model,
                    });
                }
                // A candidate parked (a driver's unrecorded frontier): collect it and keep going so
                // ALL K candidates park this step. The dir persists for the worker.
                Err((LaneError::Parked, _)) => any_parked = true,
                // A fault no lane made: no later lane is asked, and the drive ends on it, held
                // for the orchestrator, whose release re-enters the group in this same tree. A
                // HALT NEVER DISCARDS A TREE: one holding work no commit records (one whose
                // status cannot be read counted so) is kept, a clean one removed, and the
                // lane's branch kept either way.
                Err((LaneError::Fault, e)) => {
                    if !tree_is_dirty(&dir) {
                        self.remove_or_say(&wt);
                    }
                    // A store read failing before the implementer's launch carries no halt
                    // marker, so it reaches the wave as the infra halt it is. One before the sdet
                    // author's launch is that seam's crash, which names the seam and halts as it
                    // stands.
                    return Err(
                        if is_store_fault(&e) && !carries_marker(&e, SPAWN_CRASH_MARKER) {
                            infra_fault(spawn_failed(
                                &st.name,
                                &format!("speculation lane {lane}'s implementer"),
                                &e,
                            ))
                        } else {
                            e
                        },
                    );
                }
                // A candidate git REFUSED, or one that CRASHED (usage limit, non-zero exit, an
                // sdet crash, or an sdet record refused past its re-run): it is simply absent
                // from the group - a losing candidate whose diff never commits. The remaining
                // candidates still race; if none survives, the escalation tail fires, its
                // failure carrying each refusal and where each refused tree is kept (a crash is
                // no feedback for the author). Its lane worktree AND branch were already created
                // (above), and `Worktree` has no `Drop`, so the conductor owns them here (spec
                // 13, unit 3). A crashed lane's are removed now: its loss is answered from the
                // log on any re-entry. A refused lane's work is kept, and its tree and branch
                // stay with the group's losses ([`LostLanes::left`]) until the group's outcome
                // removes them: a re-entry before it (another lane's park, a hold's release)
                // answers this lane's implementer from the log, so only the same tree meets the
                // same refusal again; a fresh one would commit nothing and race empty.
                Err((class, e)) => {
                    if class == LaneError::Refused {
                        self.lane_refused(st, lane, &wt, &e, &mut lost);
                        lost.left.push(wt);
                    } else {
                        self.remove_lane(&wt);
                    }
                }
            }
        }
        if any_parked {
            // Every requested candidate parked together this step; unwind cleanly so a later
            // step evaluates the group once their results are recorded.
            return Err(parked_spawn(&group));
        }

        // PHASE B: evaluate candidates in deterministic lane order; the FIRST gate-green
        // adjudicator-approved candidate WINS and integrates, and every other candidate is
        // cancelled. A candidate's review tiers park across steps exactly like the single-lane
        // path (their spawns are keyed by the candidate's attempt). Every lane's loss is gathered
        // into `lost`, so a group with no winner records why it lost for its re-entry.
        for i in 0..candidates.len() {
            let attempt = candidates[i].attempt;
            let dir = candidates[i].dir.clone();
            let gate_outcome =
                self.run_gates(st, &dir, attempt, GateSelection::Narrowed(&blast_radius))?;
            if !gate_outcome.pass {
                lost.gates(gate_outcome.cause(), gate_outcome.evidence);
                continue; // gate-red candidate loses; a later candidate may still win.
            }
            // This candidate's gates are green: review it. Its `green`/`verified`/`reviewed`
            // statuses are ALL DEFERRED to the winner path below (`defer_reviewed: true`) so a
            // candidate that is approved but does NOT win never folds the shared unit out of
            // `Fresh`, and the review tiers park across steps while the unit stays `Fresh`.
            // `flapped: false` - a candidate `lane` is a parallel FIRST attempt, NOT a
            // remediation, so the review tier routes by RISK per lane rather than force-routing
            // every lane>0 to the FULL panel (sdet-u13rt-flapped-conflates-lane-in-speculation).
            // Route the tier over the UNCAPPED safe-superset view (spec 16 unit 3), as the
            // single-lane path does; `radius.safe == radius.precise` on the non-symbols default.
            //
            // A throwaway `AtomicBool` for the any-parked out-param (spec 64 c1 round 4,
            // see `review_unit`'s doc comment): this phase-B loop already never tears a
            // candidate's worktree down on an `Err` from `review_unit` - the `?` below
            // propagates straight out of `run_speculation` on ANY error (park or genuine
            // crash) without reaching the per-candidate/final cleanup
            // loops, so every candidate's worktree already survives regardless. The signal
            // has no consumer to correct here.
            let lane_any_parked = std::sync::atomic::AtomicBool::new(false);
            let review = self.review_unit(
                st,
                &dir,
                attempt,
                0,
                false,
                true,
                &radius.safe,
                &lane_any_parked,
                Some(&candidates[i].wt),
                // A candidate is a parallel first attempt: no REQUIRED list is open on it.
                &[],
            )?;
            // A candidate's review may name a PRIOR integrated unit as the real defect source
            // (spec 12, unit 4), independent of whether it approves this candidate: queue the
            // rollback exactly as the single-lane path does, so the reverse gear is not lost.
            if let Some(target) = &review.compensate {
                if target != &st.name {
                    self.emit_keyed_meta(
                        &compensation_queued_key(&st.name, target, attempt),
                        ledger::TYPE_UNIT_STATUS,
                        json!({
                            "id": target,
                            "status": STATUS_COMPENSATION_QUEUED,
                            "evidence": {"compensation-queued": review.reason.trim()},
                        }),
                        &[
                            (META_COMPENSATE_TARGET, target),
                            (META_CONTRADICTION, review.reason.trim()),
                        ],
                    )?;
                    self.compensations.lock().unwrap().push(Compensation {
                        target: target.clone(),
                        reason: review.reason.clone(),
                    });
                }
            }
            if !review.approved {
                // Record the reject on the review-quality fold BEFORE moving on: a losing
                // candidate is otherwise invisible to it (all lifecycle statuses defer to the
                // winner), so a speculating unit would report inflated review quality to the
                // spec-13 self-improvement loop. A fold-neutral marker keeps the shared unit
                // `Fresh` for resume while the metrics fold counts the reject.
                self.record_speculation_reject(st, attempt, &dir, &group, &candidates[i].wt)?;
                lost.review(review_failure_cause(&review.reason), &review.reason);
                continue; // rejected candidate loses; try the next candidate.
            }
            // A candidate that passed its narrowed gates AND the adjudicator. Assert the
            // exhaustive suite (the integrate door, spec 12 unit 3) before merging.
            let full = self.run_gates(st, &dir, attempt, GateSelection::Exhaustive)?;
            if !full.pass {
                lost.gates(full.cause(), full.evidence);
                continue; // even a full-suite-red candidate cannot land - try the next.
            }
            let losers: Vec<String> = candidates
                .iter()
                .filter(|c| c.attempt != attempt)
                .map(|c| spawn_id(&st.name, ROLE_IMPLEMENTER, c.attempt))
                .collect();
            if !integrates(st) {
                // Verified + approved but never merges (`on_pass: none`): the group settled on a
                // winner, but no code lands. Record the winner's deferred green/verified/reviewed
                // (the verified-but-unmerged checkpoint - the group is terminal here, so no later
                // lane is in flight), cancel the other candidates, and stop.
                self.record_lane_breaks(st, entry, &lost)?;
                self.emit_speculation_winner_status(
                    st,
                    attempt,
                    &group,
                    &dir,
                    &candidates[i],
                    &review,
                )?;
                self.cancel_speculation_candidates(st, &group, attempt, &candidates, &lost)?;
                // The refused lanes' keeps go with the group; the unit's own recorded keeps wait
                // for its landing.
                let _ = worktree::drop_keeps(&self.deps.repo, lost.kept());
                return Ok(false);
            }
            let integration = match self.integrate_and_emit(
                Some(&candidates[i].wt),
                st,
                attempt,
                IntegrationApproval::approved(),
            ) {
                Ok(integration) => integration,
                // Git refused the merge on the candidate's own work before any of it landed:
                // the run branch is as it was, so the candidate loses, its work kept, and the
                // next is tried.
                Err(e) if self.lane_error(&st.name, attempt, &e) == LaneError::Refused => {
                    let wt = &candidates[i].wt;
                    self.lane_refused(st, attempt - base, wt, &e, &mut lost);
                    continue;
                }
                Err(e) => return Err(e),
            };
            if let Some(evidence) = integration.blocked {
                // The post-merge re-gate went RED (spec 12, unit 5): the merge was rolled back,
                // so this candidate cannot land this step. CAPTURE the merge-break evidence so the
                // signal is not lost and the escalation lesson stays accurate, then treat it as a
                // loser and try the next. The winner's green/verified/reviewed are DEFERRED PAST
                // this check, so a blocked candidate followed by a later parking lane leaves the
                // unit folded below `green`, so a resume RE-ENTERS `run_speculation` instead of
                // mis-routing to the review-skipping single-lane `Reviewed` path on the canonical
                // lane, where this candidate meets its integrate door again.
                //
                // Ensure-on-park, defense in depth (spec 64 criterion 3, round 6,
                // adv-u3c3r5-two-more-unguarded-empty-sha-siblings, UPHELD): the exhaustive
                // post-merge re-gate that produced this `blocked` result runs against
                // `self.deps.repo`, never re-touching `candidates[i].wt.dir` - so
                // `integrate_and_emit`'s own internal re-assert (which ran BEFORE that
                // re-gate) cannot cover this read. Re-assert immediately before it, matching
                // the identical guard `emit_speculation_winner_status` already uses on this
                // same candidate below.
                git_step(candidates[i].wt.ensure_present())?;
                // Held until the group's outcome is known ([`LostLanes`]): written as this
                // lane's own failure when a later lane wins, or carried in the group's one
                // record when none does, so one loss is never counted twice.
                lost.post_merge(attempt, evidence, worktree::head_sha_of(&dir));
                continue;
            }
            // The winner integrated (integration.blocked is None): NOW record its DEFERRED
            // green/verified/reviewed lifecycle, then the group / winner / losers on the existing
            // UnitIntegrated (no new event type), then cancel every displaced candidate. An
            // earlier lane whose merge broke post-merge records its failure first.
            self.record_lane_breaks(st, entry, &lost)?;
            self.emit_speculation_winner_status(
                st,
                attempt,
                &group,
                &dir,
                &candidates[i],
                &review,
            )?;
            self.emit_meta(
                ledger::TYPE_UNIT_INTEGRATED,
                json!({"id": st.name, "commit": integration.commit}),
                &[
                    (META_SPEC_GROUP, &group),
                    (
                        META_SPEC_WINNER,
                        &spawn_id(&st.name, ROLE_IMPLEMENTER, attempt),
                    ),
                    (META_SPEC_LOSERS, &losers.join(",")),
                ],
            )?;
            self.cancel_speculation_candidates(st, &group, attempt, &candidates, &lost)?;
            // The winner's work merged into the base: tear down its worktree and branch too,
            // exactly as the single-lane path deletes an integrated unit's branch, and the
            // unit's recorded keeps with them, the keeps of this group's refused lanes included.
            self.remove_lane(&candidates[i].wt);
            let keeps: Vec<ledger::Kept> = self
                .recorded_keeps(&st.name)
                .iter()
                .chain(lost.kept())
                .cloned()
                .collect();
            let _ = worktree::reap_keeps(&self.deps.repo, &unit_branch(&st.name), &keeps);
            return Ok(true);
        }

        // NO candidate won: every candidate was gate-red, review-rejected, crashed, refused by
        // git, or its winning merge broke post-merge (its evidence held in `lost` above). The K candidates
        // were the unit's parallel attempts, so it ESCALATES rather than re-fanning out forever
        // on the fresh re-entry. A refused lane whose keep failed holds the run instead, uncharged,
        // before any tree goes: the release re-enters the group in the same trees, where the
        // lane meets its refusal again and its keep is tried again.
        if let Some(fault) = lost.keep_fault.take() {
            return Err(fault);
        }
        // Clean up the losing lanes' worktrees, the candidates' and those Phase A lost to a
        // refusal: each lane git refused was kept when it was refused, and its record below
        // names where.
        for wt in candidates.iter().map(|c| &c.wt).chain(&lost.left) {
            self.remove_lane(wt);
        }
        // Record why the group lost as the unit's failure, one past its
        // last lane, so an operator's grant re-drives every lane told it, as a single lane
        // re-entering after its own failure is told, and teach it as the escalation's lesson. Keyed
        // by the group's entry and lane base ([`speculation_key`]), so a relaunch replaying this
        // entry records it once and a later group past a boundary records its own. A group
        // whose every lane crashed or lost to infrastructure records and teaches neither: an
        // outage is no feedback for the author.
        // A lane whose merge broke post-merge is part of this one record, which names that
        // lane's worktree sha.
        let break_sha = lost.break_sha();
        let reason = lost.escalation_reason(width);
        if let Some((cause, failure)) = lost.failure() {
            let mut meta = vec![(META_SPEC_GROUP, group.as_str())];
            if let Some(sha) = &break_sha {
                meta.push((META_WORKTREE_SHA, sha));
            }
            // A log an older build wrote keys this record with no entry part, read as entry
            // `none`: a group at no boundary whose record that log holds records nothing more.
            let older = format!("{}/{SPECULATION_LOST}#{base}", st.name);
            let key = if entry.is_none() && self.replayed_keys.contains(&older) {
                older
            } else {
                speculation_key(&st.name, SPECULATION_LOST, entry, base)
            };
            self.emit_keyed_meta(
                &key,
                ledger::TYPE_UNIT_FAILED,
                failure.failed_body(
                    &st.name,
                    base + width,
                    self.max_retries_for(&st.name, st),
                    &cause,
                ),
                &meta,
            )?;
            let _ = self.emit_lesson(
                None,
                &st.name,
                &format!(
                    "unit {:?} escalated: all {width} speculation candidates failed their gates, review, or post-merge integration, or git refused their work; {reason}",
                    st.name,
                ),
                None,
                None,
            );
        }
        self.emit_meta(
            ledger::TYPE_UNIT_ESCALATED,
            json!({"id": st.name}),
            &[(META_SPEC_GROUP, &group), (META_ESCALATION_REASON, &reason)],
        )?;
        Ok(false)
    }

    /// Record, once a later lane of `st`'s speculation group won, each earlier lane whose merge
    /// broke post-merge as its own `UnitFailed`: the merge-break evidence (gap 61) at the
    /// lane's attempt, cause `integrate-conflict` (spec 69, criterion 3), and the lane
    /// worktree's sha. Each is keyed by the group's `entry` and the lane's attempt
    /// ([`speculation_key`]), so a resumed winner path over a log that already holds it records
    /// it once. A group with no winner carries these in its one record instead.
    fn record_lane_breaks(
        &self,
        st: &Stage,
        entry: Option<Position>,
        lost: &LostLanes,
    ) -> Result<(), Error> {
        for lane in &lost.breaks {
            let failure = PriorFailure {
                gate_evidence: lane.evidence.clone(),
                ..Default::default()
            };
            self.emit_keyed_meta(
                &speculation_key(&st.name, SPECULATION_BREAK, entry, lane.attempt),
                ledger::TYPE_UNIT_FAILED,
                failure.failed_body(
                    &st.name,
                    lane.attempt + 1,
                    self.max_retries_for(&st.name, st),
                    CAUSE_INTEGRATE_CONFLICT,
                ),
                &[(META_WORKTREE_SHA, &lane.sha)],
            )?;
        }
        Ok(())
    }

    /// Record a confirmed speculation WINNER's DEFERRED lifecycle statuses (spec 13, unit 3):
    /// `green` + `verified` + (when an adjudicator actually rendered the verdict) `reviewed`,
    /// each keyed by the winning candidate's `attempt` and tagged with the speculation `group`. These are
    /// DEFERRED from phase A/B - a candidate that never wins emits NONE of them - so a speculating
    /// unit stays folded out of `green`/`verified`/`reviewed` (`resume_phase` == `Fresh`) across
    /// every phase-B parking step until a winner is confirmed. For an integrating unit this is
    /// called ONLY AFTER `integration.blocked` is `None` (a rolled-back merge leaves no winner
    /// status); for an `on_pass: none` unit it records the verified-but-unmerged checkpoint. This
    /// is the SINGLE deferred-emission authority the winner-integrate and `on_pass: none` arms
    /// share; it must stay in sync with the single-lane inline emission (`run_single_stage`), the
    /// honest reuse decision `d13-u3-defer-all-three-statuses` sanctions.
    fn emit_speculation_winner_status(
        &self,
        st: &Stage,
        attempt: u32,
        group: &str,
        dir: &str,
        candidate: &SpecCandidate,
        review: &ReviewOutcome,
    ) -> Result<(), Error> {
        let winner_alias = self.agent_model(st, &st.agent, attempt);
        let winner_resolved = candidate.resolved_model.clone();
        let mut green = BTreeMap::new();
        green.insert(
            "green".to_string(),
            format!("speculation winner {attempt} implemented by {}", st.agent),
        );
        self.emit_keyed_meta(
            &format!("{}/green#{attempt}", st.name),
            ledger::TYPE_UNIT_STATUS,
            json!({"id": st.name, "status": "green", "evidence": green}),
            &[
                (META_MODEL_ALIAS, &winner_alias),
                (META_MODEL_RESOLVED, &winner_resolved),
                (META_SPEC_GROUP, group),
            ],
        )?;
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5,
        // arch-u3c3r4-speculation-winner-sha-unguarded, UPHELD): the caller's own
        // exhaustive gate run (real wall-clock time - a genuine cargo build/test) is the
        // LAST thing that touches `dir` before this read, and for an `on_pass: none` unit
        // there is no `integrate_and_emit` call in between to re-assert it - mirroring the
        // identical bug class already fixed for the single-lane `verified`/`reviewed`/
        // `failed` stamps. Re-assert right before the read, never relying on an earlier
        // spawn-time re-assert to still be valid by the time this line runs.
        git_step(candidate.wt.ensure_present())?;
        let winner_sha = worktree::head_sha_of(dir);
        self.emit_keyed_meta(
            &verified_key(&st.name, attempt),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": "verified",
                "evidence": verified_evidence(&st.gates),
            }),
            &[
                (META_MODEL_ALIAS, &winner_alias),
                (META_MODEL_RESOLVED, &winner_resolved),
                (META_SPEC_GROUP, group),
                (META_WORKTREE_SHA, &winner_sha),
            ],
        )?;
        // The winner's `reviewed` status was DEFERRED out of `review_unit` (so a non-winning
        // approved candidate never folds the shared unit to `Reviewed`). Re-emit it here keyed
        // by the winning attempt, but ONLY when an adjudicator actually rendered the verdict: an
        // empty / adjudicator-less panel approves trivially and emits no `reviewed`, exactly as
        // the single-lane path does. It carries the adjudicator's requested alias + the resolved
        // id `review_unit` stashed, and the winner's reviewed-tree sha (spec 11, unit 1).
        //
        // THE sha the round judged, never `winner_sha` (spec 103, criterion 6, round 4 fix
        // for adv-u103c6-r4-speculation-winner-sha-not-round-start): `winner_sha` above is
        // read AFTER the caller's exhaustive gate run and, on the merge path, AFTER
        // `integrate_and_emit` (whose `catch_up_owed_regeneration` can itself add a real
        // regenerate commit to `dir`) - either can move `dir`'s tip past the sha
        // `review_unit` actually reviewed. `review.round_start_sha` is `review_unit`'s own
        // log-derived round-start sha (`review_round_start_sha`), carried on the outcome
        // for exactly this deferred re-emission - the same ground truth the single-lane
        // `reviewed` stamp uses inline, never a fresh live read here. `verified#{attempt}`
        // above legitimately keeps `winner_sha`: it records what the gates verified, not
        // what the review judged.
        let steps = self.cfg.workflow.effective_review_panel(st).steps();
        if let Some(adjudicator) = step_adjudicator(&steps) {
            self.emit_keyed_meta(
                &reviewed_key(&st.name, attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": "reviewed",
                    "evidence": review_evidence(&review.reason),
                }),
                &[
                    (
                        META_MODEL_ALIAS,
                        &self.agent_model(st, adjudicator, attempt),
                    ),
                    (META_MODEL_RESOLVED, &review.adj_resolved),
                    (META_WORKTREE_SHA, &review.round_start_sha),
                    (META_SPEC_GROUP, group),
                ],
            )?;
        }
        Ok(())
    }

    /// Record a REVIEW-REJECTED speculation candidate on the review-quality fold (spec 13,
    /// unit 3; addresses adv-u13-speculation-losers-invisible-to-review-metrics). A losing
    /// candidate the adjudicator rejected used to just `continue`, emitting nothing, so the
    /// spec-11/spec-01 review-quality fold never saw the reject and `first_pass_clean` counted
    /// the unit clean - the exact review-reject-uncounted class the metrics fold was hardened
    /// against on the fan-out path, re-introduced on this third review path.
    ///
    /// The reject CANNOT ride a real `verified`+`UnitFailed` pair: that lifecycle status folds
    /// the SHARED unit id out of `Fresh` and mis-routes a resume of the still-racing group onto
    /// the canonical lane (the exact hazard the winner-status deferral,
    /// `d13-u3-defer-all-three-statuses`, exists to close). So it rides a FOLD-NEUTRAL
    /// `UnitStatus` marker - like [`STATUS_SPECULATION_CANCELLED`], its status is not a
    /// [`ledger::Status`] variant, so the ledger fold leaves the unit's real status untouched -
    /// that the METRICS fold counts directly as a review reject. The fold stays the single
    /// counting authority; the producer only records the fact. Keyed by the candidate's attempt so a resume
    /// RE-EVALUATING the recorded candidate dedups it, tagged with the `group`, and stamped with
    /// the reviewed sha so a later approve on the SAME sha reads as a flip-flop (spec 11).
    fn record_speculation_reject(
        &self,
        st: &Stage,
        attempt: u32,
        dir: &str,
        group: &str,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5): the candidate's
        // OWN worktree, so this can re-assert immediately before its own `head_sha_of`
        // read below - never inferred or reconstructed from `dir` alone.
        wt: &Worktree,
    ) -> Result<(), Error> {
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 5,
        // arch-u3c3r4-speculation-reject-sha-unguarded, UPHELD): `review_unit` re-asserts
        // before the adjudicator's OWN spawn, but that spawn is itself real wall-clock time
        // in which its OWN side effect (or an out-of-band actor) could delete the tree
        // AFTER it returns reject and BEFORE this read - the identical bug class already
        // fixed for the single-lane `failed_sha` stamp, mirrored here for the speculation
        // candidate's reject sibling.
        git_step(wt.ensure_present())?;
        self.emit_keyed_meta(
            &format!("{}/spec-rejected#{attempt}", st.name),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_SPECULATION_REJECTED,
                "evidence": {
                    "speculation-rejected": format!(
                        "candidate {attempt} rejected by the adjudicator"
                    ),
                },
            }),
            &[
                (META_SPEC_GROUP, group),
                (META_WORKTREE_SHA, &worktree::head_sha_of(dir)),
            ],
        )?;
        Ok(())
    }

    /// Cancel every non-winning speculation candidate (spec 13, unit 3): record each loser's
    /// `speculation-cancelled` status (keyed by its attempt, tagged with the group so the log
    /// ties it back to the winner) and tear down its worktree + branch - the winner's code
    /// already landed, so the displaced candidates' isolated work is discarded. The candidate
    /// at the `winner` attempt is SKIPPED here (its worktree/branch is the caller's to clean up: removed once it merged, or
    /// kept as the verified-but-unmerged checkpoint on an `on_pass: none` unit).
    /// `STATUS_SPECULATION_CANCELLED` is not a real lifecycle status, so folding it leaves the
    /// unit's terminal state as the winner's `Integrated`. The trees and branches of the lanes
    /// Phase A lost to a refusal (`lost`'s [`LostLanes::left`]) go with the group too.
    fn cancel_speculation_candidates(
        &self,
        st: &Stage,
        group: &str,
        winner: u32,
        candidates: &[SpecCandidate],
        lost: &LostLanes,
    ) -> Result<(), Error> {
        for wt in &lost.left {
            self.remove_lane(wt);
        }
        for c in candidates {
            // The winner is NOT cancelled and its worktree/branch is the caller's to clean up
            // (deleted once it MERGED, or kept as the verified-but-unmerged checkpoint on an
            // `on_pass: none` unit), so skip it entirely here.
            if c.attempt == winner {
                continue;
            }
            self.emit_keyed_meta(
                &format!("{}/speculation-cancelled#{}", st.name, c.attempt),
                ledger::TYPE_UNIT_STATUS,
                json!({
                    "id": st.name,
                    "status": STATUS_SPECULATION_CANCELLED,
                    "evidence": {
                        "speculation-cancelled": format!(
                            "candidate {} displaced by winner {}",
                            c.attempt, winner
                        ),
                    },
                }),
                &[(META_SPEC_GROUP, group)],
            )?;
            self.remove_lane(&c.wt);
        }
        Ok(())
    }

    fn run_fan_out_stage(&self, st: &Stage) -> Result<bool, Error> {
        // A standalone review stage produces no code, so it has no UNIT worktree - but
        // its reviewers must STILL not run in the live main checkout (a stray Bash/Edit
        // would corrupt the repo the run integrates into). So we mint a throwaway
        // read-only worktree of the base HEAD and run every reviewer IN it: they see
        // the integrated code under review, and any accidental write lands in the
        // throwaway, never the main repo. A repo-less run has no checkout to protect,
        // so `dir` stays empty there (the project cwd, guarded by `assert_isolated_cwd`
        // which is a no-op when no repo is configured). The worktree is torn down on
        // every TERMINAL exit path here, including the early-return ones inside the
        // loop - but NOT on a parked unwind (spec 64 criterion 1):
        // a reviewer/adjudicator spawn parks and resumes in a LATER conductor process,
        // in this SAME throwaway worktree, exactly like a unit's own worktree - the
        // identical defect class `run_stage`'s split (below `parked_unwind`) fixes for
        // the unit-worktree kind, applied here to the review-worktree kind.
        //
        // The review worktree derives from the stage AND the review attempt (spec 06);
        // seed the attempt from the prior log's folded remediation count exactly as
        // `run_fan_out_review_loop` does below, so both agree and a resumed step
        // recomputes the same deterministic worktree path.
        let attempt = self.prior_attempts.get(&st.name).copied().unwrap_or(0);
        let review_wt = self.review_only_worktree(st, attempt)?;
        let dir = review_wt
            .as_ref()
            .map(|w| w.dir.clone())
            .unwrap_or_default();
        // Out-of-band any-parked signal (spec 64 c1 round 3,
        // adv-u1c1-r2-park-swap-swallows-concurrent-genuine-error): set by
        // `run_review_agents_concurrently` whenever ANY lens in a concurrent chunk
        // parks, independently of which single `Result` that call
        // propagates - so a genuine terminal error from a co-chunked sibling still
        // reaches `result` below for `run_wave`'s dedicated halt handling, while the
        // worktree-keep decision reads this flag directly instead of inferring "did
        // anything park" from `result` alone (which a genuine error now correctly wins).
        let any_lens_parked = std::sync::atomic::AtomicBool::new(false);
        let result = self.run_fan_out_review_loop(st, &dir, &any_lens_parked);
        // `any_lens_parked` covers the concurrent lens fan-out; the adversary and
        // adjudicator are single, sequential spawns within the same loop (no concurrent
        // chunk to mask), so a park from either of THEM still shows up
        // directly on `result` - the `matches!` disjunct below still catches those.
        let parked_unwind =
            any_lens_parked.load(Ordering::SeqCst) || matches!(&result, Err(e) if is_parked(e));
        if let Some(w) = &review_wt {
            // A read-only review worktree carries no work to checkpoint, so a TERMINAL
            // return removes the transient dir AND its throwaway branch unconditionally,
            // exactly as before. A PARKED unwind keeps both - the
            // out-of-process reviewer runs BETWEEN conductor processes in this exact tree.
            if !parked_unwind {
                self.remove_or_say(w);
                let _ = Worktree::delete_branch(&self.deps.repo, &w.branch);
            }
        }
        result
    }

    /// The standalone-review-stage loop, factored out of [`Self::run_fan_out_stage`]
    /// so the throwaway review worktree it runs in is torn down on EVERY exit path -
    /// the `?` early-returns here are caught by the wrapper, which always cleans up.
    /// `dir` is the read-only review worktree the reviewers run in (empty only on a
    /// repo-less run, where there is no main checkout to protect). `any_lens_parked` is
    /// threaded straight through to [`Self::run_review_agents_concurrently`] (spec 64 c1
    /// round 3) so the wrapper can read the out-of-band any-parked signal after this call
    /// returns, independently of whatever this function's own `Result` propagates.
    fn run_fan_out_review_loop(
        &self,
        st: &Stage,
        dir: &str,
        any_lens_parked: &std::sync::atomic::AtomicBool,
    ) -> Result<bool, Error> {
        // The fan-out lens set is `agents` when populated; a `strategy: fan-out`
        // stage that names a single `agent` (and no `agents`) runs that one agent as
        // its lone lens on the parallel path, so `strategy` is honored even without an
        // explicit lens list (§3.2).
        let lenses = fan_out_lenses(st);
        // Resume/replay-continuity, mirroring the per-unit path (`run_single_stage`):
        // seed the attempt counter from the prior log's folded `UnitFailed attempts:N`.
        // A rejected standalone-review stage is `Failed` - which is NOT terminal - so it
        // is re-seeded ready every step; without this seed each step would restart at
        // attempt 0, re-run the recorded rejecting reviews, and re-append a duplicate
        // UnitFailed (finding rf-fanout-replay-dup-unitfailed). Seeding makes a replay
        // step instead PARK at the next unrecorded review-attempt frontier without
        // re-emitting the recorded failure, and the escalation bound ACCUMULATES across
        // steps (the unit escalates at `max_retries` TOTAL, not per-window forever).
        let mut attempts = self.prior_attempts.get(&st.name).copied().unwrap_or(0);
        loop {
            // Three-tier review (§3.2), communicating THROUGH THE CONTEXT GRAPH (item
            // 1): the expert lenses review the diff in parallel and EMIT each finding
            // as a ReviewFinding the projector folds ABOUT the diff's files live (and
            // concurrent lenses see each other's via the side-car); THEN the adversary
            // GROUNDS after them, so `graph_context` surfaces their findings, and it
            // tries to prove them wrong (a higher bar than the lenses; it reviews the
            // reviews, it is not a parallel lens), emitting its own findings the same
            // way; THEN the neutral adjudicator grounds last, reads BOTH the lenses'
            // and the adversary's findings from the graph, and its verdict gates the
            // stage. So the three tiers inform each other via the graph, not via the
            // conductor splicing one agent's stdout into another's prompt.
            // `None`: this throwaway review-only worktree keeps its OWN create/discard
            // lifecycle (see this function's own doc comment), never the durable unit
            // worktree `run_reviewer`'s ensure-on-park re-assert (spec 64 criterion 3)
            // guards - unchanged by that fix.
            self.run_review_agents_concurrently(
                st,
                &lenses,
                dir,
                attempts,
                0,
                // The fan-out stage's one lens step, so its bare tokens.
                1,
                any_lens_parked,
                None,
                None,
                // No unit worktree, so no review packet: each reviewer reads the stage's
                // change itself.
                "",
                &step_roster(&[ReviewStep::Lenses(lenses.clone())], 0, review_step_role),
            )?;
            if !st.adversary.is_empty() {
                self.run_finding_reviewer(
                    st,
                    ReviewKind::Adversary,
                    &st.adversary,
                    dir,
                    attempts,
                    0,
                    // The fan-out stage's one adversary step, so its bare token.
                    1,
                    None,
                    None,
                    "",
                    &review_roster(&lenses),
                )?;
            }
            // The neutral adjudicator's verdict gates the stage (§3.2), fail-closed:
            // it approves ONLY on an explicit `approve`, blocking integration
            // otherwise, no matter the static gates.
            let (approved, reason, adj_resolved) = if st.adjudicator.is_empty() {
                (true, String::new(), String::new())
            } else {
                self.run_adjudicator(
                    st,
                    &st.adjudicator,
                    dir,
                    attempts,
                    0,
                    None,
                    &adjudicator_roster(&lenses, &st.adversary),
                    None,
                    "",
                    None,
                )?
            };

            // A standalone review stage integrates no code of its own, so there is nothing to
            // narrow by blast radius: it runs the EXHAUSTIVE gate library (spec 12, unit 3),
            // exactly as before. Gates run ONLY when approved (short-circuit, unchanged) -
            // `gate_result` is `None` on a reject, so the cause wire (spec 69, criterion 3)
            // below can tell "the gates never ran" (reject) from "the gates ran and failed"
            // (gate:<name>) without re-deriving `approved`.
            let gate_result = if approved {
                Some(self.run_gates(st, dir, attempts, GateSelection::Exhaustive)?)
            } else {
                None
            };
            let gates_pass = gate_result.as_ref().is_some_and(|g| g.pass);
            if gates_pass {
                // Gap 16 invariant (spec 06 unit 3): the adjudicator's verdict is folded
                // and acted on HERE - an approve (with green gates) integrates and returns
                // BEFORE the `remediate` terminal check below. So a standalone review
                // approved on its FINAL permitted attempt integrates; `max_retries` gates
                // only STARTING another attempt. This is the exact path that recorded
                // unit-2-the-adjudicator-persona's approved-on-attempt-6 review as
                // UnitFailed/UnitEscalated when the terminal check preceded the fold;
                // keep the verdict-fold ahead of the attempt-counter.
                //
                // on_pass governs integration (§3.2): any value other than empty /
                // `merge` runs the gates but does not mark the stage integrated.
                if !integrates(st) {
                    return Ok(false);
                }
                // A standalone review stage produces NO code artifact, so it must not
                // fabricate an integration (item 7). The terminal status is `reviewed`
                // and carries the adjudicator's verdict in its evidence; the unit then
                // reaches the DAG-terminal `Integrated` with an EXPLICIT "no artifact"
                // marker (REVIEW_ONLY_NO_ARTIFACT) instead of an empty commit hash
                // that reads as a dropped value. Dependents still see it as satisfied.
                //
                // `reviewed` is replay-keyed on unit + attempt (mirroring the per-unit
                // path's `verified`): it and `UnitIntegrated` are two separate appends,
                // so a crash between them - or a replay - re-reaches this line with the
                // reviewers/gates all replayed; keying `reviewed` skips the duplicate and
                // lets `UnitIntegrated` (terminal, never re-scheduled) land exactly once.
                self.emit_keyed_meta(
                    &reviewed_key(&st.name, attempts),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": st.name,
                        "status": "reviewed",
                        "evidence": review_evidence(&reason),
                    }),
                    &[
                        (
                            META_MODEL_ALIAS,
                            &self.agent_model(st, &st.adjudicator, attempts),
                        ),
                        (META_MODEL_RESOLVED, &adj_resolved),
                        // The reviewed base-HEAD sha of the throwaway review worktree
                        // (spec 11, unit 1): a standalone review re-judging the SAME sha
                        // and flipping its verdict is reviewer noise the flip-flop fold
                        // surfaces.
                        (META_WORKTREE_SHA, &worktree::head_sha_of(dir)),
                    ],
                )?;
                self.emit(
                    ledger::TYPE_UNIT_INTEGRATED,
                    json!({"id": st.name, "commit": REVIEW_ONLY_NO_ARTIFACT}),
                )?;
                return Ok(true);
            }

            // Replay-keyed on the FAILING attempt so a replay that re-reaches this
            // recorded rejection (before the seeded frontier parks it) appends no
            // duplicate UnitFailed - the bound accumulates from the log, it is never
            // re-counted (finding rf-fanout-replay-dup-unitfailed).
            let failed_attempt = attempts;
            let max_retries = self.max_retries_for(&st.name, st);
            let rem = safety::remediate(attempts, max_retries);
            attempts = rem.attempts;
            // spec 69, criterion 3 (the cause wire): `approved` means the gates ran and
            // failed (`gate_result` is `Some`); otherwise the adjudicator itself rejected.
            // The failure's specifics ride along (gap 61): the failing gates' evidence, or
            // the adjudicator's rejection reasoning.
            let (cause, failure) = match gate_result {
                Some(g) => (
                    gate_failure_cause(&g.evidence),
                    PriorFailure {
                        gate_evidence: g.evidence,
                        ..Default::default()
                    },
                ),
                None => (
                    CAUSE_REJECT.to_string(),
                    PriorFailure {
                        review_reason: reason.clone(),
                        ..Default::default()
                    },
                ),
            };
            self.emit_keyed_meta(
                &failed_key(&st.name, failed_attempt),
                ledger::TYPE_UNIT_FAILED,
                failure.failed_body(&st.name, attempts, max_retries, &cause),
                // The reviewed base-HEAD sha (spec 11, unit 1): a standalone-review reject
                // pairs with a later approve on the SAME sha for the flip-flop fold.
                &[(META_WORKTREE_SHA, &worktree::head_sha_of(dir))],
            )?;
            if rem.decision == safety::Decision::Escalate {
                let why = if approved {
                    "its gates would not pass".to_string()
                } else if reason.trim().is_empty() {
                    "the adjudicator did not approve".to_string()
                } else {
                    format!("review rejected: {}", reason.trim())
                };
                let _ = self.emit_lesson(
                    None,
                    &st.name,
                    &format!(
                        "review stage {:?} escalated after {attempts} attempts; {why}",
                        st.name
                    ),
                    None,
                    None,
                );
                self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": st.name}))?;
                return Ok(false);
            }
        }
    }

    /// Run the expert lenses of one lens step concurrently. Each lens REVIEWS the diff and
    /// EMITS its findings to the shared context graph as ReviewFindings (the
    /// review_protocol), so the later steps and concurrent lenses retrieve them via
    /// grounding + the side-car rather than via the conductor splicing one lens's
    /// stdout into another agent's prompt. The lenses produce no code to integrate, so
    /// they own NO worktree of their own and never integrate (item 6: a reviewing lens
    /// must not get its writes merged into the base repo) - they run IN the unit's
    /// worktree (`dir`), reading the code under review, never the live main checkout.
    ///
    /// `any_parked` is an OUT-OF-BAND signal (adv-u1c1-r2-park-swap-swallows-concurrent-
    /// genuine-error, spec 64 criterion 1 round 3): set to `true` the moment ANY lens in
    /// ANY chunk parks, independently of which single `Result` this
    /// function returns. Two concerns share one concurrent chunk and neither may answer
    /// the other:
    ///   - "did anything here park" (the worktree-keep decision `run_fan_out_stage` makes
    ///     from `any_parked`, spec 64 c1) - a park anywhere in the chunk answers yes, no
    ///     matter what else also happened in that chunk;
    ///   - "did anything here need to halt the run loudly" (the propagated `Result`,
    ///     which `run_wave` routes through its halt arm over [`HALT_MARKERS`] or its
    ///     catch-all, per spec 19c) - a GENUINE terminal error anywhere in
    ///     the chunk must reach that dispatch, not be masked by a co-chunked park.
    ///
    /// Collapsing both into the ONE `Result` this function returns (round 2's swap-to-
    /// front, whichever entry it prioritized) can only answer ONE of the two: prioritize
    /// the park and a genuine sibling error is silently swallowed with zero trace;
    /// prioritize the genuine error (as below) and the LOSING half must come from
    /// somewhere else - `any_parked` is that somewhere else, read by `run_fan_out_stage`
    /// separately from the propagated Err.
    // Each argument is a distinct review input - the stage, its lens ids, the worktree dir,
    // the attempt and its infra retry ordinal, the step's ordinal among the lens steps, the
    // any-parked out-param, the unit worktree, the later-round block, the round's review packet,
    // the lens step's roster - the same primitive-argument shape `run_reviewer` carries this
    // allow for.
    #[allow(clippy::too_many_arguments)]
    fn run_review_agents_concurrently(
        &self,
        st: &Stage,
        agent_ids: &[String],
        dir: &str,
        attempt: u32,
        ordinal: u32,
        // The step's 1-based ordinal among the lens steps ([`step_ordinal`]), the `k` of the
        // token every lens of this step spawns under.
        k: u32,
        any_parked: &std::sync::atomic::AtomicBool,
        wt: Option<&Worktree>,
        round: Option<&ReviewRound>,
        // The round's review packet ([`Self::review_packet`]), the caller's value.
        packet: &str,
        // The roster every lens of this step carries ([`step_roster`]), the caller's value.
        roster: &[String],
    ) -> Result<(), Error> {
        // The lenses run in chunks of the declared width, each chunk a scoped thread group, and
        // an unbounded width runs them all at once. Every lens still runs.
        let width = match self.unit_width() {
            0 => agent_ids.len().max(1),
            w => w,
        };
        for chunk in agent_ids.chunks(width) {
            let mut chunk_results: Vec<Result<(), Error>> = std::thread::scope(|s| {
                let handles: Vec<_> = chunk
                    .iter()
                    .map(|a| {
                        s.spawn(move || {
                            self.run_finding_reviewer(
                                st,
                                ReviewKind::Lens,
                                a,
                                dir,
                                attempt,
                                ordinal,
                                k,
                                wt,
                                round,
                                packet,
                                roster,
                            )
                        })
                    })
                    .collect();
                handles.into_iter().map(|h| h.join().unwrap()).collect()
            });
            // Answer "did anything park" FIRST, independently of the swap below - a park
            // anywhere in this chunk sets the flag regardless of whether its Err ends up
            // being the one propagated (see the doc comment above).
            if chunk_results
                .iter()
                .any(|r| matches!(r, Err(e) if is_parked(e)))
            {
                any_parked.store(true, Ordering::SeqCst);
            }
            // `chunk_results` arrives in FIXED agent-list index order (the `map` above
            // preserves `chunk`'s order across the thread join), not completion order.
            // Prefer propagating a GENUINE terminal error over a parked
            // sibling from the SAME chunk, regardless of index, by moving it to the front
            // before the index-ordered `?` loop below - so a real crash or a Gap-18
            // degenerate-reviewer HALT still reaches `run_wave`'s dedicated halt arms even
            // when a sibling lens in the same chunk parked (the worktree survives anyway,
            // answered above via `any_parked`, so masking is no longer needed to protect
            // it). When the chunk has NO genuine error - every Err is a park, or there is
            // no Err at all - this is a no-op and plain index order
            // decides exactly as before, so a pure-park (or pure-success) chunk is
            // unaffected.
            if let Some(pos) = chunk_results
                .iter()
                .position(|r| matches!(r, Err(e) if !is_parked(e)))
            {
                chunk_results.swap(0, pos);
            }
            for r in chunk_results {
                r?;
            }
        }
        Ok(())
    }

    /// Run one reviewer whose output is its findings, never a verdict: one lens of a lens step or
    /// the adversary of an adversary step, under its step's [`review_step_role`] token. `kind` is
    /// [`ReviewKind::Lens`] or [`ReviewKind::Adversary`], an adjudicator's output being a verdict.
    /// `k` is the step's 1-based ordinal among the steps of `kind` ([`step_ordinal`]).
    ///
    /// A reviewer writes no code, so it owns NO worktree and its output is never integrated
    /// (item 6); it runs IN the unit's worktree (`dir`), so it reads the actual code under review
    /// and any stray write (every lens has Bash; the sdet lens has Edit/Write) lands in the
    /// throwaway worktree, never the live main checkout. It is prompted with the grounded base
    /// prompt plus the review_protocol, so it EMITS each finding it raises to the shared context
    /// graph (the cross-agent memory), where every later step and its fellow lenses retrieve it.
    /// Its stdout is no longer captured to thread into another agent's prompt - the graph is the
    /// channel.
    ///
    /// A lens step's lenses run side by side and judge the diff directly. An adversary step is one
    /// sequential spawn that tries to prove the steps before it wrong: it runs AFTER them, so
    /// their ReviewFindings are already folded into the graph and its grounded prompt (via
    /// `graph_context`) surfaces them. Its output does NOT gate the stage; it informs the
    /// adjudicator's judgment via the graph.
    ///
    /// `roster` is the step's routed review roster (spec 67, criterion 4) - the CALLER's
    /// already-computed value over the routed panel (light or full), [`step_roster`] or
    /// [`review_roster`], empty for a lens - stamped verbatim as this spawn's
    /// [`SpawnOpts::reviews`].
    // Each argument is a distinct review input (stage, step kind, agent id, dir, attempt and its
    // infra retry ordinal, the step's ordinal, the ensure-on-park worktree, the later-round block,
    // the round's review packet, the step's roster) - the same primitive-argument shape
    // `run_reviewer` carries this allow for.
    #[allow(clippy::too_many_arguments)]
    fn run_finding_reviewer(
        &self,
        st: &Stage,
        kind: ReviewKind,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        k: u32,
        wt: Option<&Worktree>,
        round: Option<&ReviewRound>,
        packet: &str,
        roster: &[String],
    ) -> Result<(), Error> {
        // The output is not a verdict - the findings go to the graph - so the substantive result
        // is discarded here; the shared `run_reviewer` loop only needs it to be non-degenerate
        // (Gap 18) before the review proceeds. The reviewer attributes each finding to its
        // step's token so an out-of-process emit (`rigger emit`, the spawn-bound MCP server)
        // carries attribution too.
        let role = review_step_role(kind, agent_id, k);
        let prompt = self.build_review_prompt(st, dir, &role, round, packet)?;
        let resume = round
            .map(|r| self.review_resume_task(st, dir, r, packet))
            .transpose()?;
        self.run_reviewer(
            st,
            kind.tier(),
            &role,
            agent_id,
            dir,
            attempt,
            ordinal,
            kind == ReviewKind::Lens,
            // Stdout is NOT the verdict - the findings go to the graph - so an empty stdout is
            // degenerate only when the reviewer also emitted no ReviewFinding.
            ReviewerOutput::Findings,
            false,
            &prompt,
            resume.as_deref(),
            wt,
            roster,
        )?;
        Ok(())
    }

    /// Run a single reviewer spawn of any tier (lens/adversary/adjudicator) with the
    /// Gap-18 degenerate-result respawn loop, returning its GUARANTEED-non-degenerate
    /// result. This is the ONE authority for the check-and-respawn behavior across all
    /// three tiers - [`Self::run_finding_reviewer`] discards the returned result, while
    /// `run_adjudicator` reads its verdict.
    ///
    /// A DEGENERATE reviewer result is an INFRASTRUCTURE fault, not a verdict (spec 07):
    /// the conductor respawns the SAME reviewer under a deterministic `~retry{n}` id
    /// ([`spawn_retry_id`]) - a NEW spawn a driver parks or answers from the log
    /// independently - and only a NON-degenerate result is returned to fold into the review
    /// outcome. What COUNTS as degenerate is tier-specific (see
    /// [`reviewer_result_is_degenerate`](RunCtx::reviewer_result_is_degenerate)): the
    /// adjudicator's empty stdout is degenerate (its stdout is the verdict), while a
    /// lens/adversary is degenerate only when it emitted no ReviewFinding AND an empty
    /// stdout on the LIVE path (a replayed empty result is a valid graph-channel outcome).
    /// The loop is bounded at [`REVIEWER_RESPAWN_BOUND`] respawns; if every spawn (its
    /// original plus the respawns) is degenerate, it returns the [`degenerate_reviewer`]
    /// halt error - a [`DEGENERATE_MARKER`]-tagged error [`run_wave`](RunCtx::run_wave)
    /// routes through its dedicated no-lesson arm and propagates out of `run`, so a dead
    /// reviewer HALTS the run loudly rather than escalating the unit. The respawn loop
    /// lives INSIDE one review attempt: it never touches the unit's remediation counter, so
    /// a degenerate reviewer never charges the unit an attempt (spec 07 exclusion). The
    /// halt is RECOVERABLE on the replay driver: results are last-write-wins, so recording
    /// a substantive result for a retry id lets the next step replay it and fold normally
    /// (see [`degenerate_reviewer`]).
    ///
    /// A spawn whose RECORDED result is an error re-drives the same way, but a window that
    /// ends with a recorded error among its spawns is an outage of the round, not a dead
    /// reviewer: it returns the [`spawn_crash`] error naming the last such error, so the single
    /// lane reruns the review uncharged under its F3 infra retry in the next ordinal's window
    /// and halts on infrastructure past the taxonomy's infra limit.
    ///
    /// A spawn whose record the emit guard refused ([`Deps::check_emit`]) is the reviewer's own
    /// defect, not infra: it re-runs once at the
    /// window's next id with the refusal after its prompt ([`RefusedRecord`]), so the reviewer
    /// reads why; a second refusal, or one at the window's last id, takes the stage error below,
    /// its text unmarked.
    ///
    /// `tier` is the kind label the audit trail/`reviewer_spawn_opts` and the error text use,
    /// the same for every step of a kind; `role` is the step's deterministic-id role token
    /// ([`review_step_role`], the plan-critique gate's own at that gate); `parallel` sets the
    /// reviewer's isolation-opt (lenses run in parallel); `output` selects the tier-specific
    /// degeneracy signal (see
    /// [`reviewer_result_is_degenerate`](RunCtx::reviewer_result_is_degenerate)); `prompt`
    /// is the tier's already-grounded prompt. Every spawn's task, `prompt` or the
    /// `resume_task`, closes on the [`round_findings_block`] of the findings its round already
    /// recorded: every one when `whole_round` is set (a unit's adjudicator), else the role's own. `reviews` is the routed review roster
    /// (spec 67, criterion 4) this spawn's `SpawnOpts` carries verbatim - empty for a lens,
    /// the tokens of every earlier step's spawns for an adversary or the adjudicator - always
    /// the CALLER's already-computed value, never re-derived here.
    #[allow(clippy::too_many_arguments)]
    fn run_reviewer(
        &self,
        st: &Stage,
        tier: &str,
        role: &str,
        agent_id: &str,
        dir: &str,
        attempt: u32,
        // The stage run's infra retry ordinal (F3): this reviewer spawns over the round's
        // [`review_retry_window`], so an infra rerun's review is fresh work.
        ordinal: u32,
        parallel: bool,
        output: ReviewerOutput,
        // Whether this spawn's task lists every finding its round recorded (a unit's
        // adjudicator) rather than the ones its own role recorded.
        whole_round: bool,
        prompt: &str,
        // What a later review round sends this role's resumed session in place of `prompt`
        // ([`RunCtx::review_resume_task`]), or `None` when the caller has no round to
        // continue a session over (a first round, or a review that is not a unit's).
        resume_task: Option<&str>,
        // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4): the unit
        // worktree this tier's spawn runs in, or `None` when the caller has none to
        // offer - a review-only throwaway worktree (the standalone-review-stage and
        // plan-critique-gate callers), which keeps its OWN separate create/discard
        // lifecycle, untouched here. `Some` when the caller ultimately traces back to a
        // unit's OWN durable worktree (`review_unit`, reached from both the single-lane
        // and speculation lifecycles).
        wt: Option<&Worktree>,
        reviews: &[String],
    ) -> Result<AgentResult, Error> {
        let agent_def = self.stage_agent(st, tier, agent_id, attempt)?;
        // The round's first retry id is the reviewer's ORIGINAL spawn (its plain `spawn_id` on
        // a stage's first run); each later id is a `~retry{n}` respawn. At most
        // `1 + REVIEWER_RESPAWN_BOUND` spawns per round.
        let window = review_retry_window(ordinal);
        let first_retry = *window.start();
        let last_retry = *window.end();
        // Whether a gating result of this round already came back with no verdict line: the
        // first re-drives the review, a second halts (one bounded re-drive, never a loop).
        let mut verdictless = false;
        let mut refused = RefusedRecord::default();
        // The stage error a spawn error of this reviewer reads as, its failure class stripped.
        let failed = |e: &Error| spawn_failed(&st.name, &format!("{tier} {agent_id:?}"), e);
        // The last recorded spawn error of this round, which makes the round an outage.
        let mut errored: Option<String> = None;
        for retry in window {
            let id = spawn_retry_id(&st.name, role, attempt, retry);
            let opts =
                self.reviewer_spawn_opts(&id, tier, agent_id, dir, attempt, parallel, st, reviews)?;
            // The findings this round already recorded, read afresh for every spawn: a reviewer
            // re-driven within its round (its driver died after it recorded, or its result was
            // degenerate or verdict-less) is told its own, and the adjudicator every one.
            let run = self.read_current_run()?;
            let found = round_findings(&run, &st.name, attempt);
            let unstamped = unstamped_round_authors(&run, &st.name, attempt);
            let block = round_findings_block(&found, role, whole_round, reviews, &unstamped);
            let held = found.iter().any(|f| f.role == role);
            // A later round's first spawn of this role continues the session the role's last
            // round ran as; a respawn within the round (a degenerate or verdict-less result)
            // starts fresh rather than continuing the session that produced it.
            let opts = if retry == first_retry {
                self.continue_prior_session(opts, role, resume_task.map(|t| format!("{t}{block}")))?
            } else {
                opts
            };
            // Ensure-on-park, defense in depth (spec 64 criterion 3, round 4,
            // adv-u3c3r3-ensure-present-covers-only-the-first-tier, UPHELD): `run_reviewer`
            // is the ONE shared authority every tier (lens/adversary/adjudicator) and every
            // retry-respawn funnels through, so re-asserting HERE - immediately before the
            // spawn that is about to consume `dir` - covers all three tiers uniformly,
            // instead of the round-2 fix's single call before `review_unit` began (which
            // could only protect whichever tier ran FIRST). A no-op fast path when nothing
            // disturbed the tree since the LAST re-assert (see [`Worktree::ensure_present`]).
            if let Some(w) = wt {
                git_step(w.ensure_present())?;
            }
            // Count the ReviewFindings this spawn emits to the graph - a lens/adversary's
            // REAL work channel (the review_protocol). A reviewer that emitted its findings
            // but self-reported an empty stdout DID its work and must not be misread as
            // degenerate (Gap 18, adv-u2gap18-empty-success-is-a-valid-outcome-misread-as-
            // degenerate). The callback fires only while the agent runs IN-PROCESS.
            let findings = std::cell::Cell::new(0u32);
            let emit = |t: &str, v: Value| {
                if t == contextgraph::TYPE_REVIEW_FINDING {
                    findings.set(findings.get() + 1);
                }
                // Stamp the reviewer's ROLE token (not its raw agent id) as the actor, so
                // the in-process attribution matches the `by` role token the same reviewer
                // carries on the out-of-process emit path (see `review_protocol`): a
                // finding is attributed the ONE same way (its step's token: `lens:<id>`,
                // `adversary`, or either with `@<k>` from a kind's second step) on both
                // driver paths, which is what lets the review-quality folds key an upheld
                // finding to its tier regardless of which driver recorded it. ALSO stamp
                // this spawn's deterministic id ([`META_SPAWN`]) so an approve-shaped verdict
                // a GATING adjudicator hands through this callback is attributable to
                // THAT spawn EXACTLY - not just its shared role token,
                // which a concurrent sibling adjudicator (`run_wave` fan-out) carries too -
                // the per-spawn correlation the mismatch backstop (`gating_spawn_emitted_approve`)
                // keys on to exclude a sibling's approve.
                self.emit_agent(t, v, &[(contextgraph::META_ACTOR, role), (META_SPAWN, &id)])
            };
            let result = match self.deps.driver.spawn(
                &agent_def,
                &refused.task(&format!("{prompt}{block}")),
                &opts,
                &emit,
            ) {
                Ok(result) => {
                    self.record_session(&opts, &result)?;
                    result
                }
                Err(e) if refused.reruns(&e, retry < last_retry) => continue,
                Err(e) => {
                    // REVIEWER ERROR RE-PARK (spec 51, criterion 1): a REVIEW-stage spawn whose
                    // RECORDED result is a plain ERROR - an externally-killed reviewer (quota
                    // exhaustion, a crash) whose error the host (or the operator's `rigger
                    // result --error`) recorded on its id - is an INFRASTRUCTURE fault, NOT a
                    // verdict. An error is not a verdict: review must COMPLETE. So the
                    // conductor does NOT adopt the error as the review outcome and does NOT
                    // fail the step; it charges the unit no attempt (the work was never judged)
                    // and RE-PARKS a FRESH attempt of the SAME review by looping to the next
                    // `spawn_retry_id`. That id is unrecorded, so the host launches it fresh (a
                    // parking driver parks it for a later step); a completed real verdict then
                    // folds through the NORMAL adjudication path below. The round's window
                    // bounds it exactly like the degenerate loop: a round whose window ends
                    // with a recorded error among its spawns is an outage of the round, so it
                    // returns the crash below the loop, and the single lane reruns the review
                    // uncharged under its F3 infra retry in the next ordinal's window until the
                    // taxonomy's infra limit halts the step
                    // (op-105-errored-review-window-joins-the-infra-retry).
                    //
                    // A driver PARK (the replay frontier) unwinds the unit cleanly and PROPAGATES
                    // unchanged (its marker survives the `format!` wrapping, so `is_parked` still
                    // recognizes it upstream).
                    // The headless host RECORDS its result, and on
                    // `rigger run` the decorator records an unmarked error the host hands back
                    // for a spawn the run has not ended, so a failed hosted review re-drives
                    // through this same bound. Where no result is recorded (the cli
                    // driver records none), `review_spawn_errored` is false and the genuine
                    // crash surfaces marked ([`SPAWN_CRASH_MARKER`]), so the single lane
                    // reruns the whole review uncharged under its F3 infra retry
                    // (op-105-sdet-seam-joins-the-infra-retry) while every other caller halts
                    // on it.
                    if !is_parked(&e) && self.review_spawn_errored(&id)? {
                        errored = Some(failed(&e));
                        continue;
                    }
                    // adj-u104c5 REQUIRED FIX 2: `strip_failure_marker` drops only its own
                    // `\u{2}`-bracketed class and the emit guard's refusal marker, so a
                    // PARKED_MARKER error still passes through byte-for-byte unchanged here -
                    // `is_parked` upstream is unaffected. A park or a refused record is no crash.
                    let message = failed(&e);
                    return Err(if is_parked_or_refused(&e) {
                        Error(message)
                    } else {
                        spawn_crash(message)
                    });
                }
            };
            // A substantive result folds into the review; a degenerate one loops to respawn
            // the SAME reviewer under the next retry id.
            if !self.reviewer_result_is_degenerate(output, &id, &result, findings.get(), held)? {
                // Runtime verdict-channel mismatch backstop (spec 18, unit 3): a GATING
                // spawn (a verdict `output`) that returned a non-degenerate result with NO
                // parseable verdict line, yet emitted an approve-shaped verdict via
                // rigger_emit during the spawn, mistook the event channel for the gate. The
                // gate reads ONLY the result channel, so folding this empty verdict as a
                // reject would remediate a unit the reviewer approved, until it escalated.
                // HARD-ERROR with the SPEC-pinned fix instead - the diagnostic use of
                // events (they explain the failure) while the result channel still decides.
                // The emitted approve is read from the STORE and CORRELATED to THIS spawn's
                // own emit (`gating_spawn_emitted_approve`) by its [`META_SPAWN`] stamp: the
                // headless host's spawn-bound MCP server stamps it with its bound id, and
                // `rigger emit --spawn <id>` stamps it at record time - so on EVERY driver the
                // approve names its emitting spawn and a CONCURRENT sibling adjudicator's approve
                // (which carries the SIBLING's id) is excluded by identity, not by a shared-stream
                // position window a sibling could fall inside (addendum 2.2). So the backstop fires
                // on every driver a conductor run takes: the headless host (`rigger run`) and the
                // replay driver. The result-channel check is
                // FIRST, so the store read is taken only for a genuinely empty verdict.
                if output != ReviewerOutput::Findings
                    && !has_verdict_line(&result.output)
                    && self.gating_spawn_emitted_approve(&id)?
                {
                    return Err(spawn_halt(
                        SpawnHalt::VerdictChannelMismatch,
                        &st.name,
                        tier,
                        agent_id,
                    ));
                }
                // A GATING result with NO verdict line and no emitted verdict is an
                // INFRASTRUCTURE fault on the spawn, never a reject: a reviewer whose session
                // closed while work it started was still running (a helper it waits on, its
                // battery) exits with its narration and no verdict, and folding that as a
                // reject would charge the unit an attempt it never earned. The SAME re-drive
                // the error re-park and the degenerate respawn ride: loop to the next retry id
                // - an in-process respawn on a blocking host, a fresh park on a parking one -
                // charging nothing, and say the fault with the output's tail. A second
                // verdict-less result (or one with no retry id left) halts loudly instead.
                if output != ReviewerOutput::Findings && !has_verdict_line(&result.output) {
                    if verdictless || retry == last_retry {
                        return Err(verdictless_reviewer(
                            &st.name,
                            tier,
                            agent_id,
                            &id,
                            &result.output,
                        ));
                    }
                    (self.deps.log)(&no_verdict_line(
                        &st.name,
                        tier,
                        agent_id,
                        &id,
                        &result.output,
                    ));
                    verdictless = true;
                    continue;
                }
                return Ok(result);
            }
        }
        // A window spent with a recorded spawn error among its spawns is an outage, the crash the
        // single lane reruns under its infra retry; one spent on empty outputs alone is the
        // degenerate halt.
        Err(match errored {
            Some(message) => spawn_crash(message),
            None => degenerate_reviewer(&st.name, tier, agent_id, role, attempt, ordinal),
        })
    }

    /// Whether the GATING spawn `id` emitted an approve-shaped verdict via `rigger_emit`
    /// DURING its run (spec 18, unit 3), read from the STORE so the backstop fires on
    /// EVERY driver - the emit callback, the headless host's spawn-bound `rigger` server,
    /// `rigger emit` AND the replay driver. The emitted
    /// approve is the DIAGNOSTIC signal of a persona that recorded its verdict as an event
    /// instead of on the result channel the gate reads; the result channel still DECIDES
    /// (the caller pairs this with `!has_verdict_line`), honoring addendum 2.2.
    ///
    /// CORRELATED to THIS spawn's OWN emit by its [`META_SPAWN`] STAMP - matched EXACTLY by
    /// spawn id, NEVER a shared-stream position window a CONCURRENT sibling adjudicator (the
    /// units [`run_wave`](RunCtx::run_wave) runs in parallel, all emitting
    /// to the ONE store) could fall inside. Every driver stamps the emit with the emitting
    /// spawn's id at RECORD time, so the same one identity check works on all three:
    /// - the headless host's spawn-bound MCP server (`rigger mcp --spawn <id>`) stamps it with
    ///   its bound id;
    /// - the cli driver's emit callback stamps it in-process;
    /// - `rigger emit --spawn <id>` stamps it too - the worker's own spawn id rides that
    ///   invocation and the `rigger emit` cli records the stamp - so the recording a replay
    ///   driver later folds already carries the emitting spawn's id.
    ///
    /// A sibling's stamped emit carries the SIBLING's id and a superseded attempt's a different
    /// `#N`, so neither counts (the sequential-attempt AND concurrent-sibling pollution
    /// addendum 2.2 forbids); a sibling's park/result window OVERLAPPING this spawn's own
    /// approve is irrelevant, because attribution is by identity, not position. An UNSTAMPED
    /// emit (a legacy or stray recording) is NOT attributed at all: a bare stream position is
    /// never enough to name its emitter, so the backstop FAILS SAFE to the ordinary reject
    /// rather than a run-halting false positive that could blame an innocent unit. This retires
    /// the ambiguous position-window logic entirely (adv-u18-3r4: no bracket rule can say WHICH
    /// overlapping spawn emitted; toggling it only swaps which direction fails).
    ///
    /// All scoping is within the CURRENT run ([`current_run`](crate::run::current_run)), so a
    /// prior run's approve never counts.
    fn gating_spawn_emitted_approve(&self, id: &str) -> Result<bool, Error> {
        let events = self.read_current_run()?;
        Ok(events.iter().any(|e| {
            e.type_ == contextgraph::TYPE_DECISION_MADE
                // Attributed EXACTLY by the emitting spawn's [`META_SPAWN`] stamp: it counts
                // only if it is THIS spawn's own emit. An unstamped emit names no emitter, so
                // it is never attributed (the backstop fails safe to the ordinary reject).
                && e.meta.get(META_SPAWN).map(String::as_str) == Some(id)
                && serde_json::from_slice::<Value>(&e.data)
                    .ok()
                    .is_some_and(|v| emitted_verdict_approves(&v))
        }))
    }

    /// Whether the review spawn `id` has a RECORDED result that is a plain ERROR (spec 51,
    /// criterion 1: REVIEWER ERROR RE-PARK) - the signal that an externally-killed reviewer
    /// (quota exhaustion, a crash) had an error result recorded on its id by the host or by the
    /// operator's `rigger result --error`. An error is NOT a verdict: review must COMPLETE, so on
    /// this signal [`run_reviewer`](RunCtx::run_reviewer) treats the result as an INFRASTRUCTURE
    /// fault on that spawn and RE-PARKS a FRESH attempt of the SAME review (the next
    /// [`spawn_retry_id`]) rather than adopting the error as the review outcome and failing the
    /// step - charging the unit NO remediation attempt, because the work was never judged.
    ///
    /// A LIVENESS fault ([`SpawnResult::is_liveness_fault`](spawn::SpawnResult::is_liveness_fault))
    /// is EXCLUDED: a hung review agent has its OWN path (the host stops a session silent past
    /// its `max_wall_clock` and records the liveness fault itself, and a later launch of the
    /// same id supersedes it), so it must never ALSO be silently re-driven here. A non-error
    /// (substantive) result is likewise excluded - it is a real verdict that folds normally.
    ///
    /// Scoped to the CURRENT run (like every execution-replay lookup, spec 06 unit 1), so a
    /// prior run's recorded review error never re-parks a fresh run's same-id review spawn. The
    /// headless host records its result, and on `rigger run` the
    /// decorator records an unmarked error the host hands back for a spawn the run has not
    /// ended, so this reads a failed hosted review as it reads a replayed one. The cli
    /// driver records no spawn result, so this is always `false` there and
    /// [`run_reviewer`](RunCtx::run_reviewer) returns a genuine in-process review failure marked
    /// as a spawn crash ([`SPAWN_CRASH_MARKER`]).
    fn review_spawn_errored(&self, id: &str) -> Result<bool, Error> {
        let events = self.read_current_run()?;
        Ok(spawn::result_of(&events, id)
            .map_err(infra_fault)?
            .is_some_and(|res| res.is_error() && !res.is_liveness_fault()))
    }

    /// Whether a reviewer spawn's `result` is DEGENERATE (Gap 18) - an infrastructure
    /// fault the conductor respawns/halts on rather than folding into the review. The
    /// signal DIFFERS by tier because each tier's WORK lands in a different channel:
    ///
    /// - The ADJUDICATOR's stdout IS its verdict (a verdict `output`), so an empty or
    ///   whitespace-only stdout is degenerate on EVERY path - including a recorded empty
    ///   result replayed from the log. That is the wedge Gap 18 must catch (and
    ///   let recover): `build_result` records an empty success with no non-empty check, so
    ///   an infra-broken adjudicator's empty result would otherwise fold as a silent
    ///   reject. On a later review round ([`ReviewerOutput::RoundVerdict`]) a verdict line
    ///   that rejects without naming a REQUIRED item is degenerate too: the next round
    ///   could hold the unit to nothing.
    /// - A LENS/ADVERSARY emits its findings to the GRAPH and its stdout is discarded, so
    ///   an empty stdout is the NORMAL outcome, never degeneracy by itself. It is
    ///   degenerate only when the conductor OBSERVED it produce nothing at all: zero
    ///   ReviewFindings from this spawn's emit callback AND an empty stdout. That
    ///   observation is possible only while the agent runs IN-PROCESS (the cli driver);
    ///   on the hosted and the replay path the agent ran out-of-process and its findings,
    ///   if any, are already in the graph, so a result whose outcome is already recorded
    ///   in the log is a VALID outcome, never degeneracy. This is why a healthy
    ///   lens/adversary that correctly emitted its findings and self-reported an empty
    ///   success is NOT misread as degenerate on an out-of-process driver
    ///   (adv-u2gap18-empty-success-is-a-valid-outcome-misread-as-degenerate), with no
    ///   fragile per-spawn actor attribution of the recorded findings. A lens/adversary
    ///   whose role already recorded a finding in this round (`held`, a spawn re-driven after
    ///   its driver died) did its work too, so its empty result is no degeneracy either.
    fn reviewer_result_is_degenerate(
        &self,
        output: ReviewerOutput,
        id: &str,
        result: &AgentResult,
        findings_emitted: u32,
        // Whether this spawn's role already recorded a finding this round, before it ran.
        held: bool,
    ) -> Result<bool, Error> {
        if output == ReviewerOutput::RoundVerdict && rejects_without_required(&result.output) {
            // A later round's reject that names no REQUIRED item is no verdict the next
            // round can hold the unit to.
            return Ok(true);
        }
        if !result.output.trim().is_empty() {
            return Ok(false);
        }
        if output != ReviewerOutput::Findings {
            // The adjudicator's verdict IS its stdout: empty is degenerate on both the
            // live and the replay path.
            return Ok(true);
        }
        if findings_emitted > 0 || held {
            // A lens/adversary that emitted a ReviewFinding this spawn, or that its round
            // already holds one from, did its work.
            return Ok(false);
        }
        // Empty stdout, zero observed findings: degenerate only if the agent actually ran
        // in-process. A spawn whose result is ALREADY recorded ran out-of-process - replayed,
        // or hosted as a headless session, whose host records the result - and its findings
        // went to the graph, so its empty stdout is a valid outcome, not degeneracy. The
        // cli driver records no spawn result, so this read is `None` there and the
        // in-process observation stands.
        let events = self.read_current_run()?;
        let replayed = spawn::result_of(&events, id)
            .map_err(infra_fault)?
            .is_some();
        Ok(!replayed)
    }

    /// Run the adjudicator and return whether it approves PLUS its raw output (the
    /// verdict reasoning). Its verdict gates the stage. The adjudicator grounds LAST,
    /// so the lenses' and the adversary's ReviewFindings are already in the graph and
    /// its grounded prompt (via `graph_context`) surfaces the ones about its seed, and its
    /// task closes on every finding its round recorded, by id, whatever file each names
    /// ([`round_findings_block`]). The reviewer produces no code to integrate. The returned output is the
    /// verdict reason: it is folded into the unit's `reviewed` evidence on approval
    /// (item 4) and into the next attempt's prompt on a reject (item 5). `roster` is the
    /// step's routed review roster (spec 67, criterion 4) - the CALLER's already-computed value
    /// over the routed panel (light or full), [`step_roster`] or [`adjudicator_roster`] -
    /// stamped verbatim as this spawn's [`SpawnOpts::reviews`].
    /// Its prompt carries the [`adjudicator_contract`] - which findings its verdict line upholds
    /// ([`UPHELD_PROTOCOL`]), how a reject names its REQUIRED list ([`REQUIRED_PROTOCOL`]) and,
    /// when it is `told` of a choice, how a reject states the next attempt's
    /// ([`NEXT_PROTOCOL`]) - and, on a later review round, ends with that round's block, where a
    /// reject naming no REQUIRED item is degenerate ([`ReviewerOutput::RoundVerdict`]).
    // Each argument is a distinct, already-documented review input (stage, agent id, dir,
    // attempt, the ensure-on-park worktree, the step's roster, the review round, its review
    // packet and the choice it is told of) - the same primitive-argument shape
    // `run_reviewer`/`reviewer_spawn_opts` already carry this allow for.
    #[allow(clippy::too_many_arguments)]
    fn run_adjudicator(
        &self,
        st: &Stage,
        adj_id: &str,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        wt: Option<&Worktree>,
        roster: &[String],
        round: Option<&ReviewRound>,
        packet: &str,
        told: Option<ChoiceTold<'_>>,
    ) -> Result<(bool, String, String), Error> {
        // Unlike the other tiers the adjudicator's result IS the verdict, so it is read
        // here (not discarded). `run_reviewer` guarantees it is non-degenerate before it
        // is judged (Gap 18): an empty/whitespace-only verdict is an infrastructure fault
        // that respawns or halts, never a silent reject.
        //
        // The adjudicator never calls `build_review_prompt` (it emits a verdict, not a
        // ReviewFinding, so the finding-recording half of `review_protocol` would be
        // noise) but it DOES run `isolation: false` in the unit's own real worktree
        // exactly like a lens or the adversary, and its own spawn is the historically
        // riskiest one (spec 64 c3's own worktree-deletion tests are all adjudicator-
        // driven) - so it carries the SAME reviewer discipline those two tiers get via
        // `review_protocol` (spec 103, criterion 6), appended directly here, its build cache
        // sentence included exactly when its spawn at `dir` carries the unit's review cache.
        let prompt = format!(
            "{}{}{}",
            self.review_base_prompt(st, dir, packet)?,
            adjudicator_contract(self.reviewer_has_build_cache(dir)?, told),
            round.map(ReviewRound::block).unwrap_or_default()
        );
        let resume = round
            .map(|r| self.review_resume_task(st, dir, r, packet))
            .transpose()?;
        let result = self.run_reviewer(
            st,
            ReviewKind::Adjudicator.tier(),
            &review_step_role(ReviewKind::Adjudicator, adj_id, 1),
            adj_id,
            dir,
            attempt,
            ordinal,
            false,
            // The adjudicator's stdout IS the gating verdict, so an empty/whitespace-only
            // stdout is degenerate on every path (including a replayed recorded result), and
            // on a later round so is a reject that names no REQUIRED item.
            if round.is_some() {
                ReviewerOutput::RoundVerdict
            } else {
                ReviewerOutput::Verdict
            },
            // The graph slice carries only the findings about its seed; the verdict weighs
            // every finding of the round.
            true,
            &prompt,
            resume.as_deref(),
            wt,
            roster,
        )?;
        // The resolved model the adjudicator started on (spec 05 line 52) rides back with the
        // verdict so the `reviewed` status - this spawn's unit event - can carry it.
        Ok((
            verdict_approves(&result.output),
            result.output,
            result.resolved_model,
        ))
    }

    /// The fan-out implement units in the live DAG, each paired with its blast-radius
    /// files (Unit 1, spec 10). These are the baseline + planner-proposed units the
    /// plan-critique gate reviews: a stage that carries an implementer `agent`, is not
    /// the producer, is not the fan-out TEMPLATE (which is removed once expanded but
    /// guarded here defensively), and is not the gate itself. Each unit's blast radius is the
    /// SAFE-superset view [`grounded_blast_radius`](Self::grounded_blast_radius) computes, NOT the
    /// precise seed (spec 17 unit 3, 3b): rule-6 conflict detection is a SAFETY consumer, so it
    /// grounds on the same safe superset `run_wave` schedules by - two units that share a reference
    /// visible only to grep (a macro body, a re-export, a reflection string) are detected as
    /// conflicting at decomposition time, not merely serialized at runtime. Computed in the stages'
    /// stable (BTreeMap) name order so the analysis is deterministic across steps.
    /// The units the plan-critique gate critiques: the implement-lifecycle units that will
    /// actually FAN OUT this run. An already-INTEGRATED or TERMINAL (escalated/superseded)
    /// unit is EXCLUDED (Gap 22): it is settled, not a decomposition candidate, so its blast
    /// radius overlapping a fresh planner proposal is a resume artifact - not a rule-6
    /// split the planner could fix (it cannot un-integrate). Including them made the gate
    /// flag baseline-vs-replan "duplicates" and escalate on every resumed run, wedging the
    /// fan-out. Critiquing only the not-yet-run units keeps the gate catching REAL
    /// duplicate-among-pending decompositions (which the planner CAN fix by superseding)
    /// while never re-litigating settled work.
    fn dag_unit_blast_radii(
        &self,
        stages: &BTreeMap<String, Stage>,
        gate_name: &str,
        integrated: &HashSet<String>,
        terminal: &HashSet<String>,
    ) -> Vec<(String, Vec<String>)> {
        let mut units = Vec::new();
        for (name, st) in stages {
            if st.agent.is_empty()
                || is_producer(st)
                || name == gate_name
                || st.strategy.eq_ignore_ascii_case("fan-out")
                || integrated.contains(name)
                || terminal.contains(name)
            {
                continue;
            }
            units.push((name.clone(), self.grounded_blast_radius(st).safe));
        }
        units
    }

    /// Re-spawn the planner with the plan-critique's rejection feedback so it revises the
    /// DAG (Unit 1, spec 10: "a reject feeds back to the planner"). The re-plan spawn id
    /// is deterministic (`plan/replan#<critique-attempt>`), distinct from the plan stage's
    /// own `plan/implementer#0`, so a driver parks it or answers it from the log exactly
    /// like any other spawn. A re-plan whose
    /// record the emit guard refused re-runs once as `plan/replan#<critique-attempt>~retry1`,
    /// told why ([`rerun_once_on_refusal`]); a second refusal is the gate's error, unmarked. The
    /// planner (`isolation: none`) runs in the project cwd like its first-wave spawn. Its revised
    /// `UnitProposed` emits land in the log; the caller re-harvests them into the DAG.
    fn re_plan(
        &self,
        plan_name: &str,
        plan_st: &Stage,
        critique_attempt: u32,
        feedback: &str,
    ) -> Result<(), Error> {
        let agent_def = self.cfg.agents.get(&plan_st.agent).ok_or_else(|| {
            Error(format!(
                "plan-critique re-plan references unknown planner {:?}",
                plan_st.agent
            ))
        })?;
        let prompt = format!("{}{}", re_plan_lead(feedback), self.build_prompt(plan_st)?);
        let build_env = self.build_env()?;
        rerun_once_on_refusal(review_retry_window(0), |retry, refused| {
            let id = spawn_retry_id(plan_name, ROLE_REPLAN, critique_attempt, retry);
            // spec 72 round-2 REJECT fix (adv-u72c1-metaspawn-remedy-viable-but-undercosted):
            // stamp META_SPAWN with THIS re-plan spawn's own deterministic id, mirroring the
            // matching fix at the initial planner spawn site (`run_single_stage`) - see its
            // comment for why. A re-plan is a distinct PLAN-EPISODE from the initial wave
            // (and from any earlier re-plan), so it needs its own stamp here too.
            let emit = |t: &str, v: Value| {
                self.emit_agent(
                    t,
                    v,
                    &[
                        (contextgraph::META_ACTOR, plan_st.agent.as_str()),
                        (META_SPAWN, id.as_str()),
                    ],
                )
            };
            // The planner opts out of isolation (`isolation: none`), so - like its first-wave
            // spawn in `run_single_stage` - it runs in the project cwd; only an ISOLATED agent
            // must carry a worktree dir (asserted there, not here). An isolated planner would
            // be a misconfiguration the first-wave spawn already rejects.
            //
            // The ONE build-environment authority, routed through `spawn_env` like every other
            // spawn: the planner's own `dir` is always empty (no worktree, `isolation: none`),
            // so it has no unit sibling and a `{build_cache}` variable is left out.
            let site = self.spawn_env(&build_env, "", crate::worktree::UNIT_CACHE_PREFIX);
            self.deps
                .driver
                .spawn(
                    agent_def,
                    &refused.task(&prompt),
                    &SpawnOpts {
                        system_prompt: self.build_system_prompt(agent_def),
                        dir: String::new(),
                        isolation: false,
                        parallel: false,
                        blast_radius: self.grounded_seed(plan_st),
                        id: id.clone(),
                        unit: plan_name.to_string(),
                        stage: plan_name.to_string(),
                        // The live work-line: the plan stage's criterion, so a re-plan spawn
                        // narrates what it is decomposing, not just `{unit}:{stage}` (spec 19a,
                        // c4).
                        title: plan_st.coverage.trim().to_string(),
                        run_id: self.run_id.clone(),
                        // The re-plan is remediation of the DECOMPOSITION: the critique
                        // attempt drives the planner's ladder rung exactly as a unit's
                        // remediation attempt drives its implementer's (spec 10 unit 4).
                        attempt: critique_attempt,
                        env: site.vars,
                        build_cache: site.cache,
                        // The planner/re-planner is never a review tier: no roster to render
                        // (spec 67, criterion 4).
                        reviews: Vec::new(),
                        // The headless host and the cli driver read these; the other drivers
                        // ignore them.
                        settings_json: String::new(),
                        resumed_from: String::new(),
                        resume_task: String::new(),
                        ..SpawnOpts::new(self.spawn_host())
                    },
                    &emit,
                )
                .map(|_| ())
        })
        .map_err(|e| {
            // adj-u104c5 REQUIRED FIX 2: strip a FAILURE_MARKER-bracketed class (or an emit
            // refusal's marker) before it reaches this wrapped, operator-visible text - a no-op
            // for a park (it survives, see the review-tier site's own comment) and every
            // marker-free driver error.
            Error(format!(
                "plan-critique re-plan {:?}: {}",
                plan_st.agent,
                strip_failure_marker(&e)
            ))
        })
    }

    /// Whether a re-plan of `plan_name` at critique attempt `attempt` recorded a `UnitProposed`
    /// in the current run: the re-plan's own emits carry its [`META_SPAWN`] stamp
    /// (`plan/replan#<attempt>`, a `~retry{n}` rerun included). A round a resume opens, or one
    /// a later process enters after its re-plan parked unanswered, finds none.
    fn re_plan_proposed(&self, plan_name: &str, attempt: u32) -> Result<bool, Error> {
        let seat = format!("{plan_name}/{ROLE_REPLAN}");
        Ok(self.read_current_run()?.iter().any(|e| {
            e.type_ == TYPE_UNIT_PROPOSED
                && e.meta.get(META_SPAWN).is_some_and(|id| {
                    spawn::unit_role_of(id) == seat && spawn::attempt_of(id) == attempt
                })
        }))
    }

    /// Run the adversarial plan-critique gate (Unit 1, spec 10): the existing adversary +
    /// adjudicator review the PROPOSED unit DAG BEFORE any implementer runs. It runs
    /// SYNCHRONOUSLY inside the producer prelude (after the planner wave and its harvest, or,
    /// under a parking driver, parked beside the planner in the same step), not as
    /// a main-loop stage, so its reject can loop the PLANNER - a coupling the per-stage DAG
    /// scheduler does not express - while the fan-out stays gated on its release. Returns how
    /// the gate ended ([`GateEnd`]): the caller runs the implement waves only when it released
    /// the fan-out (an adjudicator approve), and halts the step before the coverage check when
    /// it stopped on a spec defect. The reviewers run in a throwaway read-only
    /// worktree (like a standalone review stage) so a stray Bash/Edit never touches the
    /// main checkout; it is torn down on every exit path.
    fn run_plan_critique_gate(
        &self,
        gate_name: &str,
        plan_name: &str,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<GateEnd, Error> {
        let gate_st = stages[gate_name].clone();
        // Seed the review worktree at the folded attempt so a resumed step recomputes the
        // same deterministic path (mirrors `run_fan_out_stage`).
        let seeded = self.prior_attempts.get(gate_name).copied().unwrap_or(0);
        let review_wt = self.review_only_worktree(&gate_st, seeded)?;
        let dir = review_wt
            .as_ref()
            .map(|w| w.dir.clone())
            .unwrap_or_default();
        let result = self.plan_critique_loop(
            &gate_st, plan_name, &dir, stages, proposed, integrated, terminal,
        );
        // Spec 64 criterion 1: the adversary or adjudicator can PARK mid-review (a
        // driver's unrecorded frontier) and resumes in a LATER conductor process, in this
        // exact throwaway worktree - the identical defect class `run_fan_out_stage` and
        // `run_stage` both fix with the same `parked_unwind` guard, mirrored here.
        let parked_unwind = matches!(&result, Err(e) if is_parked(e));
        if let Some(w) = &review_wt {
            if !parked_unwind {
                self.remove_or_say(w);
                let _ = Worktree::delete_branch(&self.deps.repo, &w.branch);
            }
        }
        result
    }

    /// The plan-critique review + planner-remediation loop, factored out of
    /// [`run_plan_critique_gate`](Self::run_plan_critique_gate) so the throwaway review
    /// worktree is torn down on EVERY exit path (the `?` early-returns here are caught by
    /// the wrapper). `dir` is the read-only worktree the reviewers run in (empty only on a
    /// repo-less run). The attempt counter is seeded from the prior log so the escalation
    /// bound ACCUMULATES across steps and a replay parks at the next unrecorded frontier
    /// (mirrors `run_fan_out_review_loop`).
    ///
    /// Round `k` critiques at attempt `k`; its reject records `UnitFailed` under
    /// [`failed_key`] at `k` and returns to the round head at attempt `k + 1`. The round head
    /// decides, in order (spec 112, criterion 5): the spec-defect stop
    /// ([`stopped_on_spec_defect`](Self::stopped_on_spec_defect)); else, for a reject this call
    /// recorded, the remediation decision - escalate, or re-plan at the new attempt and
    /// harvest; then the critique. On entry the attempt is the seeded one, so a step re-entering
    /// after a crash mid-stop completes the stop without spawning, and a round a later step
    /// enters re-plans nothing.
    #[allow(clippy::too_many_arguments)]
    fn plan_critique_loop(
        &self,
        gate_st: &Stage,
        plan_name: &str,
        dir: &str,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<GateEnd, Error> {
        let gate_name = gate_st.name.clone();
        let plan_st = stages[plan_name].clone();
        // The gate is a real DAG unit: record its start once (replay-keyed) so the ledger
        // projects it between plan and implement. It reviews the DAG, not a criterion, so
        // its spec_criterion is empty; the adjudicator is its representative agent.
        self.emit_keyed_meta(
            &format!("{gate_name}/started"),
            ledger::TYPE_UNIT_STARTED,
            json!({
                "id": gate_name,
                "unit": gate_name,
                "spec_criterion": "",
                "criterion": "",
                "agent": gate_st.adjudicator,
                "needs": gate_st.needs,
                "branch": unit_branch(&gate_name),
            }),
            // The gate's representative alias is informational on its start event; the
            // seeded attempt keeps the stamp consistent with the rung the adjudicator
            // actually resolves on this attempt (spec 10 unit 4's ladder).
            &[(
                META_MODEL_ALIAS,
                &self.agent_model(
                    gate_st,
                    &gate_st.adjudicator,
                    self.prior_attempts.get(&gate_name).copied().unwrap_or(0),
                ),
            )],
        )?;
        let mut attempts = self.prior_attempts.get(&gate_name).copied().unwrap_or(0);
        // Gap 61: a round entered in a LATER process than the reject it retries (its re-plan
        // parked across a step) opens with that reject read back from the log, exactly as the
        // in-process retry round below does.
        let mut prior_reason = self
            .logged_prior_failure(&gate_name, attempts)
            .review_reason;
        // The remediation decision of a reject THIS call recorded, which the round head takes;
        // a round entered from the log carries none, so it re-plans nothing.
        let mut rejected: Option<safety::Decision> = None;
        loop {
            // The round head: the spec-defect stop first (spec 112, criterion 5)...
            if self.stopped_on_spec_defect(&gate_name, plan_name, attempts)? {
                // Terminal but NOT integrated, like the escalation below: the fan-out stays
                // gated and the step halts with the amend route.
                terminal.insert(gate_name.clone());
                return Ok(GateEnd::Stopped);
            }
            // ...else the remediation of the reject this call recorded...
            if let Some(decision) = rejected.take() {
                if decision == safety::Decision::Escalate {
                    let why = if prior_reason.trim().is_empty() {
                        "the adjudicator did not approve the decomposition".to_string()
                    } else {
                        format!("plan-critique rejected: {}", prior_reason.trim())
                    };
                    let _ = self.emit_lesson(
                        None,
                        &gate_name,
                        &format!(
                            "plan-critique {gate_name:?} escalated after {attempts} attempts; {why}"
                        ),
                        None,
                        None,
                    );
                    self.emit(ledger::TYPE_UNIT_ESCALATED, json!({"id": gate_name}))?;
                    // Terminal but NOT integrated: the fan-out stays gated, so nothing
                    // implements over a decomposition three reviews could not fix.
                    terminal.insert(gate_name.clone());
                    return Ok(GateEnd::Held);
                }
                // Retry: feed the rejection back to the planner (bounded by remediation
                // depth) and re-harvest its revised DAG for this round's critique.
                self.re_plan(plan_name, &plan_st, attempts, &prior_reason)?;
                self.harvest_proposed(stages, proposed, integrated, terminal)?;
            }
            // ...then the critique.
            // Ground each not-yet-run unit and surface the pairs that share a blast radius
            // as INFORMATIONAL context for the reviewers - NOT a reject trigger. Overlapping
            // units run one after the other only when `partition: by-blast-radius` is in
            // force for both, and the overlap header says whether it is; otherwise they run
            // side by side unless one `needs` the other, directly or through other units. Only
            // the side-by-side pairs are listed, and the block and its file lists are bounded
            // ([`DagOverlap`]), so a wide plan's prompt stays within what the host accepts.
            // Either way each is reviewed under per-unit worktree isolation, so mechanical
            // overlap is not a defect; the gate judges cross-unit OWNERSHIP (rule 7) and open
            // DISPOSITIONS (rule 8), which per-unit review cannot see.
            let radii = self.dag_unit_blast_radii(stages, &gate_name, integrated, terminal);
            let overlap = DagOverlap::new(stages, &radii);
            let serialized = overlap
                .pairs
                .iter()
                .all(|(a, other, _)| self.partition_holds_apart(stages, a, other));
            let prompt = build_dag_critique_prompt(
                stages,
                &radii,
                &overlap,
                serialized,
                &prior_reason,
                self.re_plan_proposed(plan_name, attempts)?,
            );
            // TIER 2: the adversary reviews the DAG and emits its findings to the graph
            // (the review_protocol), so the adjudicator - grounding after it - reads them.
            // `None`: like `run_fan_out_review_loop`, this gate reviews in a throwaway
            // read-only worktree of the DAG under critique, never a durable unit
            // worktree - outside ensure-on-park's (spec 64 criterion 3) blast radius.
            if !gate_st.adversary.is_empty() {
                self.run_reviewer(
                    gate_st,
                    "adversary",
                    ROLE_ADVERSARY,
                    &gate_st.adversary,
                    dir,
                    attempts,
                    0,
                    false,
                    ReviewerOutput::Findings,
                    false,
                    &format!(
                        "{prompt}{}",
                        review_protocol(ROLE_ADVERSARY, self.reviewer_has_build_cache(dir)?)
                    ),
                    None,
                    None,
                    // The DAG-level critique names no lens tier of its own (spec 67, c4): an
                    // empty roster here is the honest one, never a fabricated lens.
                    &[],
                )?;
            }
            // TIER 3: the adjudicator renders the gating verdict over the DAG, fail-closed.
            let (approved, reason, adj_resolved) = if gate_st.adjudicator.is_empty() {
                (true, String::new(), String::new())
            } else {
                let result = self.run_reviewer(
                    gate_st,
                    "adjudicator",
                    ROLE_ADJUDICATOR,
                    &gate_st.adjudicator,
                    dir,
                    attempts,
                    0,
                    false,
                    ReviewerOutput::Verdict,
                    false,
                    &prompt,
                    None,
                    None,
                    // No lens tier at the DAG level, so the shared helper's roster reduces to
                    // just the adversary token when one ran (spec 67, c4) - never fabricated.
                    &adjudicator_roster(&[], &gate_st.adversary),
                )?;
                (
                    verdict_approves(&result.output),
                    result.output,
                    result.resolved_model,
                )
            };

            if approved {
                // Approve RELEASES the fan-out: mark the gate reviewed + integrated (a
                // review-only unit with no code artifact, like a standalone review stage),
                // and record it terminal + integrated so the main loop never re-runs it and
                // the fan-out units that need it become ready.
                self.emit_keyed_meta(
                    &reviewed_key(&gate_name, attempts),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": gate_name,
                        "status": "reviewed",
                        "evidence": review_evidence(&reason),
                    }),
                    &[
                        (
                            META_MODEL_ALIAS,
                            &self.agent_model(gate_st, &gate_st.adjudicator, attempts),
                        ),
                        (META_MODEL_RESOLVED, &adj_resolved),
                    ],
                )?;
                self.emit(
                    ledger::TYPE_UNIT_INTEGRATED,
                    json!({"id": gate_name, "commit": REVIEW_ONLY_NO_ARTIFACT}),
                )?;
                integrated.insert(gate_name.clone());
                terminal.insert(gate_name.clone());
                return Ok(GateEnd::Released);
            }

            // Reject: charge a remediation attempt (replay-keyed on the failing attempt so a
            // replay re-reaching it appends no duplicate); the round head decides what follows.
            let failed_attempt = attempts;
            let max_retries = self.max_retries_for(&gate_name, gate_st);
            let rem = safety::remediate(attempts, max_retries);
            attempts = rem.attempts;
            let failure = PriorFailure {
                review_reason: reason.clone(),
                ..Default::default()
            };
            self.emit_keyed(
                &failed_key(&gate_name, failed_attempt),
                ledger::TYPE_UNIT_FAILED,
                // spec 69, criterion 3: the plan-critique gate runs no gates of its
                // own - every reject here is the adjudicator's, and its reasoning rides
                // along (gap 61).
                failure.failed_body(&gate_name, attempts, max_retries, CAUSE_REJECT),
            )?;
            rejected = Some(rem.decision);
            prior_reason = reason;
        }
    }

    /// The round head's spec-defect stop (spec 112, criterion 5): when [`spec_defect_stop`]
    /// holds over the current run for the plan-critique gate `gate` (producer `plan`) at attempt
    /// `s`, record the stop and answer `true`; else record nothing and answer `false`. The stop
    /// records three events in order, each under its own replay key so a step re-reaching it
    /// appends only what is missing: a lesson about the run's spec naming the stopping reject's
    /// upheld ids, the `SpecDefect` carrying the halt text (its fold sets `RunState::spec_defect`),
    /// then the gate's `UnitEscalated` under the completion key, its payload `{id, reason}` with
    /// `reason` the halt text: the log-carried fact the step's halt
    /// ([`halt_reason`](Self::halt_reason)) and every needs-you surface read the stop from. It
    /// re-plans nothing.
    fn stopped_on_spec_defect(&self, gate: &str, plan: &str, s: u32) -> Result<bool, Error> {
        let run = self.read_current_run()?;
        let Some(stopping) = spec_defect_stop(&run, gate, plan, s) else {
            return Ok(false);
        };
        let k = s - 1;
        let spec = crate::run::current_run_spec_path(&run);
        let halt = spec_defect_halt(&spec, &stopping.upheld);
        self.emit_lesson(
            None,
            gate,
            &format!(
                "plan-critique {gate:?} stopped the run: its {} reject at attempt {k} followed a \
                 re-plan that did not clear the previous one; {halt}",
                spawn::CAUSE_SPEC_AMBIGUITY
            ),
            Some(&spec_defect_lesson_key(gate, k)),
            Some(std::slice::from_ref(&spec)),
        )?;
        self.emit_keyed(
            &spec_defect_key(gate, k),
            TYPE_SPEC_DEFECT,
            json!({"reason": halt}),
        )?;
        self.emit_keyed(
            &spec_defect_escalated_key(gate, k),
            ledger::TYPE_UNIT_ESCALATED,
            json!({"id": gate, "reason": halt}),
        )?;
        Ok(true)
    }

    /// The build environment for this run (the ONE build-environment authority): the
    /// workflow's declared `build.env` and `build.jobs` with the run's recorded base
    /// ([`run_base_env`](Self::run_base_env), folded once from the store) - a single resolver,
    /// called from every site that needs it, so a gate build
    /// ([`run_gates`](Self::run_gates), [`run_deferred_gates`](Self::run_deferred_gates)) and an
    /// agent-spawn build (every `SpawnOpts.env`) can never derive two disagreeing copies.
    ///
    /// A refused declaration is caught by `Config::validate` at run start for the ordinary CLI
    /// entry points (`config::load` calls it before `self.cfg` can exist), but [`run`] is a
    /// `pub` library entry point too: a caller that builds a `Config` by hand and passes it
    /// straight to [`run`] never goes through `config::load`. This function therefore
    /// PROPAGATES the refusal, so a library caller gets the identical loud failure a CLI caller
    /// does.
    fn build_env(&self) -> Result<gate::BuildEnv, Error> {
        build_env_of(self.cfg, self.run_base_env())
    }

    /// Whether a reviewer spawned at `dir` carries the unit's review cache
    /// ([`reviewer_carries_build_cache`]), read over the workflow's declaration with no run base:
    /// a site's cache rests on a declared `{build_cache}` variable alone, never on the run base
    /// [`build_env`](Self::build_env) layers on, so the flag reads no event stream and still
    /// agrees with the cache the reviewer's spawn carries.
    fn reviewer_has_build_cache(&self, dir: &str) -> Result<bool, Error> {
        Ok(reviewer_carries_build_cache(
            &build_env_of(self.cfg, "")?,
            dir,
        ))
    }

    /// The run's own `$RIGGER_RUN_BASE`: the SINGLE resolution the one build environment
    /// ([`build_env`](Self::build_env), and through [`GateInputs::resolve`] every gate) carries
    /// to every gate and every spawn - never a second, independently re-derived copy. Folded
    /// once, when this context is built, from the run's own `RunStarted` by
    /// [`crate::run::current_run_base_tip`]: the run branch's tip commit sha AT THE MOMENT this
    /// run started, persisted once at mint (`RunStarted::base_tip`) and never re-resolved live -
    /// so a unit that lands mid-run never shifts what a LATER gate diffs against, and the check-in
    /// stage's gates always diff the whole spec's work against the recorded base, never a moving
    /// target.
    ///
    /// Empty (so [`gate::BuildEnv::with_var`] injects nothing) when this run predates the
    /// field - a legacy `RunStarted`; a gate script's own `test -n "$RIGGER_RUN_BASE"` guard then
    /// refuses loud rather than diffing an empty range, the behavior a run with nothing to diff
    /// against needs.
    fn run_base_env(&self) -> &str {
        &self.run_base
    }

    /// What a spawn's OWN process carries: `build_env` resolved at the spawn's site
    /// ([`spawn_site`]) - the vars the workflow's `build.env` exports there, and the site cache a
    /// `{build_cache}` variable rests on, which the spawn's request builds into - PLUS the gate
    /// socket pair of a run serving a gate channel. The site is `dir`'s `cache` sibling
    /// ([`worktree::unit_sibling`]), the SAME per-unit cache [`run_gates`](Self::run_gates)
    /// points a gate's own build at for this `dir` when `cache` is the unit's own, so an agent's
    /// own `cargo build` builds where the unit's gates do rather than inside its throwaway
    /// worktree. A `dir` with no unit sibling (empty, or not a `rigger-wt-*` unit worktree - a
    /// review-only worktree, `re_plan`'s planner) has no site cache, so a `{build_cache}`
    /// variable is left out and every other declared variable is still exported.
    ///
    /// The SINGLE place every `SpawnOpts.env` is assembled from `build_env`, so every spawn
    /// carries `$RIGGER_RUN_BASE` beside every gate: the five spawn call sites
    /// ([`reviewer_spawn_opts`](Self::reviewer_spawn_opts) - and through it
    /// [`spawn_sdet_author`](Self::spawn_sdet_author) - the single-lane implementer in
    /// [`run_single_stage`](Self::run_single_stage), each lane in
    /// [`run_speculation`](Self::run_speculation), [`re_plan`](Self::re_plan) and
    /// [`spawn_conflict_resolution_implementer`](Self::spawn_conflict_resolution_implementer))
    /// each pass their own `dir` through this ONE fn so none can ever derive a disagreeing
    /// copy.
    ///
    /// `cache` names WHICH of the unit's caches the spawn builds into: the unit's own
    /// [`worktree::UNIT_CACHE_PREFIX`] sibling for every spawn that builds the unit's tree (the
    /// implementer, the sdet-author, the planner), or the unit's
    /// [`worktree::UNIT_REVIEW_CACHE_PREFIX`] sibling for a review tier, whose reproductions run
    /// in scratch worktrees at whatever sha they probe and must never swap a binary in the cache
    /// the unit's gates use.
    ///
    /// A run serving a gate channel adds its address as [`GATE_SOCKET_ENV`], the
    /// `SSH_AUTH_SOCK` convention, so `rigger gate` in the spawn asks this driver at the path it
    /// bound, whatever temp directory the spawn's host hands its tools.
    fn spawn_env(&self, build_env: &gate::BuildEnv, dir: &str, cache: &str) -> gate::SiteEnv {
        let mut site = spawn_site(build_env, dir, cache);
        site.vars.extend(
            self.gate_address
                .clone()
                .map(|address| (GATE_SOCKET_ENV.to_string(), address)),
        );
        site
    }

    /// The resolved machine-wide build budget for this run (spec 65): re-derived from the
    /// committed `build.max_concurrent` config each call, just like [`build_env`]
    /// (Self::build_env) - a single resolver, called from every gate-build call site
    /// ([`run_gates`](Self::run_gates), [`run_deferred_gates`](Self::run_deferred_gates)),
    /// so no site ever derives its own disagreeing slot count or directory. The slot
    /// directory itself is [`budget::default_slot_dir`] - the OS temp dir, shared by every
    /// rigger process on the machine, never configurable per-project (the budget spans
    /// every project checked out on the machine, so it cannot live under any one
    /// project's own `.rigger/`).
    fn build_budget(&self) -> BuildBudget {
        build_budget_of(self.cfg)
    }

    /// The shared gate build cache's DIR and guard-lock PATH (spec 77 criterion 5, BOUNDED
    /// SHARED CACHE) - the SAME pair `main.rs`'s `reset_build_cache`/`reclaim_shared_build_cache`
    /// resolve ([`worktree::shared_build_cache_guard_path`] plus the shared
    /// [`worktree::SHARED_BUILD_CACHE_NAME`] constant, the ONE naming authority for each), so a
    /// gate build here and an operator's `rigger reset --build-cache` can never disagree about
    /// which directory is "the shared cache" or which file guards it. Both derived from ONE
    /// `scratch_root_from_env(repo, workdir)` call, just like [`build_env`] (Self::build_env)
    /// and [`build_budget`](Self::build_budget) - never a second, independently-spelled copy.
    /// Returned together (not as two separate methods) so a caller can never thread one
    /// without the other and let them drift out of step.
    ///
    /// Threaded to every gate call whose OWN `target_dir` is empty (the shared/ambient-cache
    /// case); a per-unit build's own `cargo-target-<slug>` cache is never at risk from that
    /// command and passes an empty pair instead (mirroring `target_dir`'s own "empty means
    /// off" convention). The DIR half is that gate's site cache ([`gate::gate_site_cache`]):
    /// `gate::ExecRunner` resolves a declared variable's `{build_cache}` to it, so a workflow
    /// declaring its build tool's target directory over `{build_cache}` builds into exactly the
    /// path the guard protects, wherever RIGGER_TMPDIR or `defaults.workdir` puts it.
    fn shared_build_cache_paths(&self) -> (String, String) {
        shared_build_cache_paths_of(self.cfg, &self.deps.repo)
    }

    /// The path `unit`'s OWN worktree occupies (the SAME `unit_worktree_dir` derivation
    /// `stage_worktree` creates it at) - the one coordinate the post-merge re-gate's throwaway
    /// worktree borrows its unit's cache and gate scratch root from (spec 113). Both the
    /// re-gate's handing ([`Self::run_gates_at`]) and the landing's reclaim of that root
    /// ([`Self::integrate_and_emit`]) read it here, so the root reclaimed is always the root
    /// handed.
    fn postmerge_unit_dir(&self, unit: &str) -> String {
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        unit_worktree_dir(&scratch, unit)
    }

    /// Run a stage's inline gates for its `attempt`, returning whether they all passed
    /// and the compact evidence of any failure. Each gate's verdict is REPLAY-KEYED on
    /// the `(unit, attempt, gate)` coordinate (spec 04, criterion 4): the first step to
    /// reach an unrecorded gate runs its command inline and records a `GateVerdict`;
    /// every later step re-reaching that same gate REPLAYS the recorded verdict without
    /// re-running the command (so a resumed run that re-reaches a cargo gate pays its
    /// duration once, not once per step) and appends no duplicate verdict. Distinct
    /// attempts are distinct gate runs - a re-implementation must re-gate - so only
    /// re-reaching the SAME attempt's gate is a replay. Runs under retry ordinal 0; a unit
    /// stage's infra rerun gates through [`run_gates_at`](Self::run_gates_at).
    fn run_gates(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        selection: GateSelection,
    ) -> Result<GateOutcome, Error> {
        self.run_gates_at(st, dir, attempt, 0, selection)
    }

    /// [`run_gates`](Self::run_gates) for the stage run at `attempt` under infra retry
    /// `ordinal` (F3): the ordinal suffixes every gate key ([`gate_key`]), so an infra rerun
    /// re-runs its gates instead of replaying the reds the outage left. A gate whose guard
    /// probe fails ends the pass there as the [`probe_fault_halt`] `Err` (spec 121 criterion
    /// 19): that gate records no verdict, the gates before it keep theirs, and no gate after it
    /// runs.
    fn run_gates_at(
        &self,
        st: &Stage,
        dir: &str,
        attempt: u32,
        ordinal: u32,
        selection: GateSelection,
    ) -> Result<GateOutcome, Error> {
        let mut outcome = GateOutcome::green();
        // The passes this battery acts on or records, `(event id, position)`, settled once it
        // completes (signed verdicts).
        let mut acted: Vec<(String, u64)> = Vec::new();
        // Every input the attempt's gates read besides their commands, resolved ONCE through the
        // derivation `rigger gate <id>` shares ([`GateInputs::resolve`]). The POST-MERGE re-gate
        // (spec 12, unit 5 / spec 103, criterion 7) runs in its own throwaway worktree yet
        // certifies THIS unit's merged tree, so it borrows the unit's own worktree path
        // ([`Self::postmerge_unit_dir`]) for its cache and gate scratch root.
        let postmerge_unit_dir = matches!(selection, GateSelection::PostMerge)
            .then(|| self.postmerge_unit_dir(&st.name));
        let inputs = GateInputs::resolve(
            self.cfg,
            &self.deps.repo,
            dir,
            postmerge_unit_dir.as_deref(),
            self.run_base_env(),
        )?;
        for gid in &st.gates {
            let gc = self
                .cfg
                .workflow
                .gates
                .get(gid)
                .cloned()
                .unwrap_or_default();
            let kind = gate::parse::<gate::Kind>(&gc.kind);
            // Deferred gates are NOT run inline in the per-unit lifecycle (§4.3): they
            // are held until the run's phase boundary and run ONCE there (see
            // `run_deferred_gates`), so a unit integrates on its inline Core/Elevated
            // gates without paying the expensive deferred check per unit.
            if !kind.runs_inline() {
                continue;
            }
            // The post-merge re-gate (spec 12, unit 5) keys apart from the pre-merge
            // `{unit}/gate:` verdict at the SAME `(unit, attempt)`, so it re-verifies the
            // MERGED tree under its own key instead of REPLAYING the isolation green; every
            // other selection uses the canonical gate-run key.
            let mut key = match selection {
                GateSelection::PostMerge => {
                    gate_key(GateKey::PostMergeVerdict, &st.name, attempt, ordinal, gid)
                }
                _ => gate_key(GateKey::Verdict, &st.name, attempt, ordinal, gid),
            };
            // The tree this gate begins on, after any earlier gate of the battery ran: the commit
            // its result addresses and the baseline it is judged against ([`GateStart`]).
            let start = GateStart::read(dir);
            // REPLAY a recorded verdict (spec 04, criterion 4): this gate already ran in
            // a prior step, so reuse its recorded pass/evidence and re-run NOTHING - not
            // the command, not the GateVerdict emit, not the ratchet. The recorded
            // outcome is authoritative, so the unit's verified/failed decision is
            // identical to the live run's. A recorded pass this driver cannot vouch for
            // (signed verdicts) is not replayed: the gate runs again under the next
            // re-verify key, its evidence saying why.
            let mut why_rerun = String::new();
            match self.recorded_verdict(&key, &start.head) {
                Some(Recorded::Act(v)) => {
                    if v.pass {
                        acted.push((v.id, v.position));
                    } else {
                        outcome.fail(gid, &v.evidence, self.classify_gate_failure(&v.evidence).0);
                    }
                    continue;
                }
                Some(Recorded::Rerun { key: rerun, why }) => {
                    key = rerun;
                    why_rerun = why;
                }
                None => {}
            }
            // Blast-radius gate SELECTION (spec 12, unit 3): in the implement/remediate INNER
            // LOOP, a gate whose `inputs:` globs do not intersect the unit's grounded blast
            // radius verifies nothing this change could have touched, so it is SKIPPED - logged
            // (never silent) and not run. An unscoped gate (no `inputs:`) always runs. This is
            // gated AFTER the exact-key replay above, so a re-step that already recorded this
            // gate's real verdict replays it rather than re-deciding a skip; and it uses the
            // distinct skip key, so the EXHAUSTIVE integrate pass (which selects every gate)
            // still runs the skipped gate below. `Exhaustive` skips nothing.
            if let GateSelection::Narrowed(blast_radius) = selection {
                if !gate_intersects_radius(&gc.inputs, blast_radius) {
                    let reason = format!(
                        "skipped: gate {gid:?} inputs {:?} do not intersect the unit's blast \
                         radius {blast_radius:?}; the inner loop runs only blast-radius gates \
                         (spec 12, unit 3), and the exhaustive integrate pass still runs this gate",
                        gc.inputs
                    );
                    self.emit_gate_skip(GateKey::Skip, &st.name, gid, attempt, &reason)?;
                    continue;
                }
            }
            // A gate the project declares `post_merge: false` judges only the unit's own diff,
            // which the landed tree no longer differs from: the post-merge re-gate would check
            // nothing, so it is SKIPPED and logged (never silent). Only the post-merge pass
            // skips it - the implement, remediate and integrate passes ran it on the diff before
            // the merge. The engine knows no gate by name; the declaration is the project's.
            if matches!(selection, GateSelection::PostMerge) && !gc.post_merge {
                let reason = format!(
                    "skipped: gate {gid:?} declares post_merge: false, so it judges only the \
                     unit's own diff and the post-merge pass over the landed tree would check \
                     nothing; the passes before the merge still run this gate"
                );
                self.emit_gate_skip(GateKey::PostMergeSkip, &st.name, gid, attempt, &reason)?;
                continue;
            }
            // Content-addressed cache-hit (spec 12, unit 1): this gate has not run at THIS
            // (unit, attempt, gate) coordinate, but a prior GREEN verdict may already have
            // proven the SAME command over the SAME commit. If so, answer the gate as a
            // logged cache-hit citing that green's position - the command is not run and the
            // ratchet does not move, exactly like an exact-key replay - so an unchanged commit
            // re-verifies near-free. Failures never enter the cache, so a red is never
            // cache-answered (it must always re-prove). An empty digest (no worktree, or
            // tracked changes no commit records when the gate began, [`GateStart::commit`])
            // disables the hit and the gate runs fresh below.
            //
            // The digest alone decides: it addresses the HEAD commit, so a landing or a new
            // commit that changed anything this gate reads has already changed the digest, and
            // the very commit already proven green (the integrate door's re-check, or a fast-forward
            // landing whose landed commit IS the gated commit) replays here.
            //
            // Before the lookup the cache joins the verdicts appended since its last read, so a
            // green an agent's own `rigger gate <id>` recorded on this commit answers here.
            let digest = input_digest(&gc.run, start.commit());
            // The row this gate's verdict records, its outcome filled in where it is known.
            let unfilled = VerdictRow {
                replay_key: &key,
                unit: &st.name,
                gate: gid,
                pass: false,
                flaky: false,
                evidence: "",
                command: &gc.run,
                commit: &start.head,
            };
            if !digest.is_empty() {
                self.green_digests
                    .join(self.deps.store, &self.verdict_key)?;
                if let Some((pos, cached_unit)) = cached(&self.green_digests.map, &digest) {
                    let evidence = format!(
                        "{why_rerun}cache-hit: gate {gid:?} was proven green at log position \
                         {pos} (unit {cached_unit:?}) for the same command and input digest \
                         {digest}, by a verdict verified under this driver's key; not re-run"
                    );
                    let row = VerdictRow {
                        pass: true,
                        evidence: &evidence,
                        ..unfilled
                    };
                    acted.extend(self.emit_gate_verdict(&row, &digest, Some(pos))?);
                    continue;
                }
            }
            let g = Gate {
                id: gid.clone(),
                run: gc.run.clone(),
                kind,
                autonomy: gate::Autonomy::Manual,
                history: Vec::new(),
            };
            // Run the gate and fold the failure taxonomy's three-way outcome (spec 10,
            // unit 2): a clean pass; a flaky/infra failure that reran and PASSED (a
            // FlakyVerdict pass-with-warning); or a real failure (product/flaky demote,
            // infra hold). A failed guard probe is the halt instead, before any verdict.
            let (pass, flaky, ratchet, evidence, note) =
                run_gate_with_taxonomy(self.deps.gates, &self.taxonomy, &g, dir, &inputs)
                    .map_err(probe_fault_halt)?;
            // A run that edited the tracked tree it began on addresses no commit: a non-pass with
            // no digest, so it answers no later gate, and no ratchet move, since it neither proves
            // nor disproves the gate.
            let (pass, flaky, ratchet, evidence, digest) = match start.refusal(dir, gid)? {
                Some(refusal) => (
                    false,
                    false,
                    GateRatchet::FailNoDemote,
                    format!("{refusal}\n{evidence}"),
                    String::new(),
                ),
                None => (pass, flaky, ratchet, evidence, digest),
            };
            // The compact gate evidence is threaded into the GateVerdict event payload
            // (item 3): a real run otherwise discarded it, so neither the ledger nor the
            // driver ever saw WHY a gate passed or failed. `flaky` rides as the
            // FlakyVerdict annotation (no new event type). Replay-keyed (and cached) so a
            // re-step replays this verdict instead of re-running; the `digest` addresses it
            // by content so a later gate over the same command + tree is a cache-hit (a
            // GREEN populates the content cache; a red records the digest but never caches). The
            // run's notes join the record after the evidence was classified, never before.
            let recorded_evidence = format!("{why_rerun}{}{note}{evidence}", start.unaddressed());
            let row = VerdictRow {
                pass,
                flaky,
                evidence: &recorded_evidence,
                ..unfilled
            };
            let recorded = self.emit_gate_verdict(&row, &digest, None)?;
            if pass {
                acted.extend(recorded);
            }
            let (promoted, demoted, autonomy) = self.record_gate(gid, kind, ratchet, &st.autonomy);
            if promoted {
                self.emit(
                    TYPE_GATE_PROMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            } else if demoted {
                self.emit(
                    TYPE_GATE_DEMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            }
            if !pass {
                // Capture the failing gate's compact summary so the next attempt's
                // prompt names exactly which gate failed and why (item 3 / spec 02), and
                // its persistent class so an all-infra red reruns uncharged (F3).
                outcome.fail(gid, &evidence, self.classify_gate_failure(&evidence).0);
            }
        }
        // The battery completed, so the decision it feeds is next: its passes are history.
        self.settle_battery(&st.name, &acted)?;
        Ok(outcome)
    }

    /// [`classify_gate_failure`] under this run's taxonomy.
    fn classify_gate_failure(
        &self,
        evidence: &str,
    ) -> (failure::FailureClass, u32, failure::Backoff) {
        classify_gate_failure(&self.taxonomy, evidence)
    }

    /// Branch-GC as a projection over the log (spec 38, criterion 1): reclaim the
    /// per-unit `rigger/u/<unit>` branch of every unit `rs` marks `Integrated`, so a
    /// completed run leaves no per-unit debris and a resume-by-replay re-reaches the
    /// same end state.
    ///
    /// It keys off the projected `Status::Integrated` (the durable, event-sourced
    /// signal) rather than the transient `run_stage` return, so it is the REPLAY half
    /// of the one branch-GC rule: run start hands it the PRIOR state so a unit
    /// integrated in an earlier window - never re-entering `run_stage` on resume - is
    /// still reclaimed, closing the accumulation vector the in-window post-integrate
    /// delete cannot reach.
    ///
    /// The teardown is TWO ordered steps, mirroring the FRESH half (`run_stage`'s
    /// `w.remove()` THEN `Worktree::delete_branch` on a live integrate): for each unit,
    /// FIRST remove any worktree still checked out on its branch, THEN delete the branch.
    /// The order is load-bearing - git REFUSES to `branch -D` a branch checked out in a
    /// worktree. A unit whose worktree LINGERS (a conductor process killed between its
    /// `UnitIntegrated` emit and `Worktree::remove`) is the resume case this reclaims: a
    /// branch-only reclaim would fail the delete on the lingering worktree and leave BOTH
    /// the branch and the worktree as debris. Both steps drive the SHARED single-authority
    /// primitives (`worktree::reclaim_worktree_on_branch`, composed from the same teardown
    /// primitives `Worktree::remove` uses; `Worktree::delete_branch`), not a parallel
    /// reconciled implementation.
    ///
    /// An ESCALATED or otherwise un-integrated unit is NOT in the BRANCH/WORKTREE set, so
    /// its branch and worktree are RETAINED as the human's evidence. Both steps are
    /// idempotent (a no-op when the worktree is already gone / the branch already
    /// deleted), so re-reaching this on a further resume re-reaches the SAME end state,
    /// never an error.
    ///
    /// `events` is the SAME current-run-scoped slice the caller resolved `rs` from -
    /// production wires `run`'s own `prior_events` (spec 83, criterion 1: THE FENCE, round
    /// 2). This worktree-reclaim authority re-derives `Integrated` from a `RunState`
    /// FROZEN before this window's own spawns exist, with no liveness signal of its own -
    /// so without a fence a straggler spawn for a unit already read as terminal (the
    /// `u81c1` shape) would lose its worktree here (finding
    /// `sdet-u83c1-gc-integrated-branches-bypasses-fence`, upheld in
    /// `adj-u83c1-constraints-recheck-fails-gc2`). Consulting [`worktree::spawn_fence`]
    /// here closes that gap, reusing the one fence authority rather than a second notion
    /// of liveness.
    fn gc_integrated_branches(&self, rs: &ledger::RunState, events: &[Event]) {
        self.gc_integrated_branches_logged(rs, events, &mut |line| {
            rigger_process::whole_line::say(format_args!("{line}"))
        });
    }

    /// [`Self::gc_integrated_branches`]'s real body, with its evidence lines routed
    /// through an injected `log` sink instead of a hardcoded `eprintln!` (strict DI per this
    /// crate's discipline: no hardcoded I/O a test cannot observe), so a KEPT vs. REMOVED
    /// fence decision is an assertable fact.
    fn gc_integrated_branches_logged(
        &self,
        rs: &ledger::RunState,
        events: &[Event],
        log: &mut dyn FnMut(&str),
    ) {
        if self.deps.repo.is_empty() {
            // No repo => no branch or worktree to collect, and no scratch root to resolve.
            return;
        }
        // The SAME caller-resolved scratch root every other `Worktree::create`/`discard`
        // call site in this file already computes (spec 79 round-2 fix): threaded through
        // to `reclaim_worktree_on_branch` so its reap-before-removal is authorized against
        // the real root, never a re-derivation from the lingering worktree's own dir.
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        for u in rs.units.values() {
            if u.status == ledger::Status::Integrated {
                // Prefer the branch recorded on the unit's `UnitStarted`; fall back to
                // the canonical derivation for any unit whose event carried none.
                let branch = if u.branch.is_empty() {
                    unit_branch(&u.id)
                } else {
                    u.branch.clone()
                };
                // THE FENCE (spec 83, criterion 1): a unit already ledger-`Integrated`
                // may still have a straggler spawn (a slower confirmatory review lens
                // dispatched after the deciding verdict already integrated it) still
                // working the very worktree this loop is about to reclaim.
                // `SpawnFence::NoSpawn` (no spawn ever recorded for this unit) sweeps
                // exactly as before - the fence has nothing to add and must never itself
                // become a reason dead residue lingers.
                let fence = worktree::spawn_fence(events, &u.id);
                let kept = if fence.permits_reclaim() {
                    // Ordered teardown, mirroring the fresh half: remove the lingering worktree
                    // FIRST (or `git branch -D` refuses the checked-out branch and BOTH
                    // survive), THEN delete the branch, best-effort like the fresh half.
                    //
                    // The "removing" evidence fires only when THIS call took a worktree off the
                    // branch, never on ledger status alone: `rs.units` re-folds every
                    // `Integrated` unit on every run, so a status-keyed line would re-claim a
                    // removal an earlier run already made. An orphaned branch a prior removal
                    // left behind is still deleted here, silently. A branch checked out where the
                    // run may not take it - a person's tree, the main checkout, a tree git marks
                    // locked or prunable - is kept, with the reclaim's answer saying where.
                    match worktree::reclaim_worktree_on_branch(&self.deps.repo, &branch, &scratch) {
                        Ok(reclaimed) => {
                            if reclaimed.is_some()
                                && !matches!(fence, worktree::SpawnFence::NoSpawn)
                            {
                                log(&format!(
                                    "rigger: branch-gc: removing branch {branch:?} - {}",
                                    fence.evidence(&u.id)
                                ));
                            }
                            let _ = Worktree::delete_branch(&self.deps.repo, &branch);
                            let _ = worktree::reap_keeps(&self.deps.repo, &branch, &u.keeps);
                            None
                        }
                        Err(e) => Some(e.0),
                    }
                } else {
                    Some(fence.evidence(&u.id))
                };
                if let Some(evidence) = kept {
                    log(&format!(
                        "rigger: branch-gc: kept branch {branch:?} - {evidence}"
                    ));
                }
            }
        }
        // A ref rigger holds aside, kept or orphaned, whose tip HEAD's history holds carries
        // nothing HEAD lacks, so it is reaped: the quarantine's own rule for a branch it would
        // move aside. One holding commits HEAD lacks stays for a person.
        match worktree::reap_held_refs(&self.deps.repo, "HEAD") {
            Ok(reaped) => {
                for name in reaped {
                    log(&format!(
                        "rigger: branch-gc: removed {name:?} - HEAD's history holds its tip"
                    ));
                }
            }
            Err(e) => log(&format!("rigger: branch-gc: held refs not read: {}", e.0)),
        }
    }

    /// Run the workflow's DEFERRED gates ONCE at the run's phase boundary (§4.3).
    ///
    /// Phase-boundary semantics: a deferred gate is held out of every unit's inline
    /// lifecycle (`run_gates` skips it via `Kind::runs_inline`) and run exactly once
    /// here, after the wave loop has converged - i.e. after every unit has integrated
    /// on its inline Core/Elevated gates. This trades per-unit cost for a single
    /// end-of-run check: an expensive, whole-run gate (a full integration test, a
    /// cross-cutting lint) pays once, not once per unit, and it sees the FULLY
    /// integrated tree rather than one unit's partial state.
    ///
    /// We collect the UNIQUE deferred gate ids referenced by ANY stage in the
    /// (possibly planner-extended) workflow, in deterministic stage/gate order, then
    /// run each once via the gate runner (in the base repo, dir ""). Each run emits a
    /// GateVerdict carrying its compact evidence (the same record an inline gate
    /// produces, so the ledger and graph see deferred verdicts too). A FAILING
    /// deferred gate is surfaced TRUTHFULLY: it emits a DeferredGateFailed event
    /// naming the gate and its evidence, which the ledger folds so the run is reported
    /// not-fully-done - a deferred failure never silently passes as success.
    ///
    /// `converged` gates the FIRST (recording) run of each deferred gate on the run
    /// having genuinely converged - every unit settled to a non-parked terminal state.
    /// Under a parking driver an early step empties the wave loop with units still parked
    /// (the tree only partially assembled), and recording the verdict there would lock
    /// in a base/partial-tree result every later step replays (finding
    /// adv-deferred-replay-locks-partial-tree). A non-converged step therefore records
    /// nothing; the step that drains the last park runs the gate once against the fully
    /// integrated tree. A verdict ALREADY recorded is replayed regardless of
    /// `converged`, so re-stepping a completed run stays idempotent.
    ///
    /// A deferred gate whose guard probe fails returns the [`probe_fault_halt`] `Err` with
    /// its marker stripped (spec 121 criterion 19), recording no verdict for that gate and
    /// running no deferred gate after it.
    fn run_deferred_gates(
        &self,
        stages: &BTreeMap<String, Stage>,
        converged: bool,
    ) -> Result<(), Error> {
        // Collect the unique deferred gate ids referenced across all stages, in a
        // deterministic order (stages iterate sorted by name; gates in declared
        // order), so the phase boundary is reproducible run to run.
        let mut seen: HashSet<String> = HashSet::new();
        let mut deferred: Vec<String> = Vec::new();
        for st in stages.values() {
            for gid in &st.gates {
                if seen.contains(gid) {
                    continue;
                }
                let gc = self
                    .cfg
                    .workflow
                    .gates
                    .get(gid)
                    .cloned()
                    .unwrap_or_default();
                if gate::parse::<gate::Kind>(&gc.kind).runs_inline() {
                    continue;
                }
                seen.insert(gid.clone());
                deferred.push(gid.clone());
            }
        }
        // The passes this battery acts on or records, settled once it completes on a converged
        // tree (signed verdicts).
        let mut acted: Vec<(String, u64)> = Vec::new();
        for gid in &deferred {
            // The gate's verdict: REPLAYED from the log when already recorded (spec 04,
            // criterion 4 - a deferred gate runs once per run, then every later re-step
            // replays its outcome with no re-run of the typically expensive whole-tree
            // command and no duplicate GateVerdict), otherwise run fresh - but ONLY once
            // the run has genuinely converged, so the command measures the fully
            // integrated tree rather than a parked frontier's partial/base tree. A recorded
            // pass this driver cannot vouch for (signed verdicts) runs again like an unrecorded
            // gate, under the next re-verify key, its evidence saying why.
            let (key, why_rerun) = match self.recorded_verdict(&deferred_gate_verdict_key(gid), "")
            {
                Some(Recorded::Act(v)) => {
                    if v.pass {
                        acted.push((v.id, v.position));
                    } else {
                        self.surface_deferred_failure(gid, &v.evidence)?;
                    }
                    continue;
                }
                Some(Recorded::Rerun { key, why }) => (key, why),
                None => (deferred_gate_verdict_key(gid), String::new()),
            };
            // Not yet recorded. On a non-converged step (a parked driver
            // frontier, or a unit's dependents left unscheduled behind a
            // parked/escalated dep) the tree is not fully assembled, so DEFER:
            // record nothing and let the step that drains the last park run it.
            if !converged {
                continue;
            }
            let gc = self
                .cfg
                .workflow
                .gates
                .get(gid)
                .cloned()
                .unwrap_or_default();
            let kind = gate::parse::<gate::Kind>(&gc.kind);
            let g = Gate {
                id: gid.clone(),
                run: gc.run.clone(),
                kind,
                autonomy: gate::Autonomy::Manual,
                history: Vec::new(),
            };
            // The deferred gate runs in the base repo (the fully integrated tree).
            // It measures the ONE integrated tree, so its site cache is the shared
            // build cache (empty target_dir) - a per-unit cache would be wrong here
            // (Gap 19). It carries the ONE build-environment authority's declared
            // build environment (spec 65) resolved at that site cache, as every other
            // gate this run's config resolves does at its own - and
            // the same machine-wide build budget, so this phase-boundary gate waits
            // for a slot exactly like every inline gate does. It carries
            // `$RIGGER_RUN_BASE` through that same `build_env`, never a second copy.
            let build_env = self.build_env()?;
            // The deferred gate measures the ONE integrated tree with no worktree
            // dir (empty `target_dir`, matching `run_gates`'s own "empty target"
            // shared-cache case) - so it holds the SAME shared build-cache guard
            // every other ambient-cache gate build holds AND resolves `{build_cache}`
            // to the SAME dir that guard protects (spec 77 criterion 5). It runs for no unit, so
            // its gate scratch is empty too and the runner removes
            // `RIGGER_GATE_SCRATCH` (spec 113).
            let (cache_dir, guard) = self.shared_build_cache_paths();
            // A failed guard probe ends the run here as the halt, its marker stripped
            // through the wave halt arm's own fold so `conductor::run`'s caller reads
            // the same message as an inline halt; nothing below runs, so no deferred
            // verdict and no `DeferredGateFailed` is recorded (spec 121 criterion 19).
            let res = self
                .deps
                .gates
                .run(
                    &g,
                    "",
                    "",
                    "",
                    &cache_dir,
                    &guard,
                    "",
                    &build_env,
                    &self.build_budget(),
                )
                .map_err(|fault| without_halt_markers(probe_fault_halt(fault)))?;
            // The deferred phase-boundary gate keeps its single-run semantics (no
            // taxonomy RERUN): it measures the ONE integrated tree once, so its
            // verdict carries no flaky annotation (a whole-tree deferred rerun is
            // out of this unit's scope). The DEMOTE-vs-HOLD decision, though, is
            // folded through the SAME single classification authority the inline
            // gate uses (self.taxonomy) - one fault earns one demotion policy
            // regardless of gate SITE.
            // A deferred gate runs in the BASE repo with no worktree dir, so there is
            // no per-tree address to compute (dir "" -> empty digest): it keeps its
            // once-per-run replay semantics and is NOT content-addressed by unit 1
            // (the owning unit is empty and the cache is untouched at an empty
            // digest). Its verdict still records normally, on no commit, the run's note beside
            // its evidence.
            let recorded_evidence = format!("{why_rerun}{}{}", res.note, res.evidence);
            let row = VerdictRow {
                replay_key: &key,
                unit: "",
                gate: gid,
                pass: res.pass,
                flaky: false,
                evidence: &recorded_evidence,
                command: &gc.run,
                commit: "",
            };
            let recorded = self.emit_gate_verdict(&row, "", None)?;
            if res.pass {
                acted.extend(recorded);
            }
            // Feed the ratchet the same way an inline gate does, so a deferred
            // gate's trust still moves on its history (its ceiling is Silent,
            // like Core). Only the fresh run feeds it; a replay must not re-emit
            // the (non-keyed) promote/demote events. A clean pass promotes; a
            // FAILURE is classified through self.taxonomy for the demote-vs-hold
            // decision ONLY (still single-run, no rerun): an `infra` class HOLDS
            // the ratchet (FailNoDemote) - an outage must never cost a deferred
            // gate its earned autonomy, exactly as at an inline gate - while a
            // product/flaky class and any UNMATCHED failure demote (FailDemote) as
            // before. Routing through the taxonomy (not a hardcoded FailDemote)
            // keeps ONE failure-classification authority across both gate sites.
            let ratchet = if res.pass {
                GateRatchet::CleanPass
            } else {
                // Classify the single deferred run (an UNMATCHED failure is a
                // plain `product` defect, exactly as the inline site resolves
                // None), then fold demote-vs-hold through the SAME single
                // authority the inline gate uses, so one fault earns one demotion
                // policy regardless of gate SITE.
                let sig = Signal::from_output(res.evidence.clone());
                let class = self
                    .taxonomy
                    .classify(&sig)
                    .map(|rule| rule.class)
                    .unwrap_or(failure::FailureClass::Product);
                GateRatchet::for_persistent_failure(class)
            };
            let (promoted, demoted, autonomy) = self.record_gate(gid, kind, ratchet, "");
            if promoted {
                self.emit(
                    TYPE_GATE_PROMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            } else if demoted {
                self.emit(
                    TYPE_GATE_DEMOTED,
                    json!({"gate": gid, "autonomy": autonomy.as_str()}),
                )?;
            }
            if !res.pass {
                // A lesson records WHY for the next run's grounding. It is
                // advisory (unlike the DeferredGateFailed below, which gates
                // done), so it is emitted only on the fresh run.
                let _ = self.emit_lesson(
                    None,
                    gid,
                    &format!(
                        "deferred gate {gid:?} failed at the phase boundary: {}",
                        res.evidence
                    ),
                    None,
                    None,
                );
                self.surface_deferred_failure(gid, &res.evidence)?;
            }
        }
        // A converged battery completed, so the run's end is next: its passes are history.
        if converged {
            self.settle_battery("deferred", &acted)?;
        }
        Ok(())
    }

    /// Surface deferred gate `gid`'s failure truthfully AND idempotently, whether its verdict was
    /// run fresh or replayed: a DeferredGateFailed naming the gate, folded by the ledger so the run
    /// is reported not-fully-done. Keying it (a SEPARATE append from the GateVerdict) heals a
    /// crash between the two appends - the step after the crash replays the recorded verdict and
    /// re-emits the failure exactly once - so a red deferred gate can never be reported as a
    /// finished run (finding adv-deferred-failed-lost-on-crash).
    fn surface_deferred_failure(&self, gid: &str, evidence: &str) -> Result<(), Error> {
        self.emit_keyed(
            &deferred_gate_failed_key(gid),
            TYPE_DEFERRED_GATE_FAILED,
            json!({"gate": gid, "evidence": evidence}),
        )
    }

    /// Record a gate's run on the ratchet, seeding a newly-tracked gate's starting
    /// autonomy from the stage override (`stage_autonomy`, when non-empty) and
    /// otherwise from `defaults.autonomy` (§3.2, §4.3).
    ///
    /// The `ratchet` argument is the three-way outcome the failure taxonomy resolved for
    /// this gate run (spec 10, unit 2): a clean pass promotes normally; a flaky
    /// pass-with-warning and a persistent infra failure move the autonomy NOWHERE (they
    /// neither demote nor build promotion trust); a believed-real failure demotes exactly
    /// as a gate failure did before.
    fn record_gate(
        &self,
        gid: &str,
        kind: gate::Kind,
        ratchet: GateRatchet,
        stage_autonomy: &str,
    ) -> (bool, bool, gate::Autonomy) {
        let mut tracker = self.gate_tracker.lock().unwrap();
        let raw = if stage_autonomy.is_empty() {
            &self.cfg.workflow.defaults.autonomy
        } else {
            stage_autonomy
        };
        let autonomy = gate::parse::<gate::Autonomy>(raw);
        // Carry the gate's real Kind onto the tracked gate so the ratchet honors
        // its ceiling: an Elevated gate can be promoted to AutoNotify but never
        // proposed for Silent (it always surfaces a notification a human can veto).
        let g = tracker.entry(gid.to_string()).or_insert_with(|| Gate {
            id: gid.to_string(),
            run: String::new(),
            kind,
            autonomy,
            history: Vec::new(),
        });
        // The history entry records whether the gate ultimately passed (a flaky rerun
        // pass counts as a pass for the run's evidence); the promotion/demotion below
        // then applies the class-specific ratchet effect.
        let pass = matches!(ratchet, GateRatchet::CleanPass | GateRatchet::FlakyPass);
        g.history.push(gate::HistoryEntry { pass });
        match ratchet {
            GateRatchet::CleanPass => {
                if gate::propose_promotion(g) {
                    // Promotion is PROPOSED, never auto-applied (§4.3): surface it but
                    // keep the gate at its current autonomy until a human approves. The
                    // proposed step is capped at the gate kind's ceiling.
                    let proposed = gate::next_autonomy(g);
                    g.history.clear();
                    return (true, false, proposed);
                }
                (false, false, g.autonomy)
            }
            GateRatchet::FlakyPass => {
                // A pass-with-warning (a flaky/infra MIXED rerun): it must NEVER demote
                // the ratchet, and it also builds no promotion trust - a flaky green is
                // not a clean green. Reset the clean-pass streak, leave autonomy put.
                g.history.clear();
                (false, false, g.autonomy)
            }
            GateRatchet::FailDemote => {
                // A believed-real failure (a product gate, or a flaky gate that stayed
                // red across every rerun): demote exactly as a gate failure did before.
                let (new_a, demoted) = gate::auto_demote(g, false);
                if demoted {
                    g.autonomy = new_a;
                    g.history.clear();
                    return (false, true, g.autonomy);
                }
                (false, false, g.autonomy)
            }
            GateRatchet::FailNoDemote => {
                // A persistent INFRA failure: it charges a remediation attempt like any
                // failure (the caller still treats the gate as failed), but an outage
                // must not cost the gate its earned autonomy, so it does NOT demote. The
                // pushed fail entry naturally breaks any promotion streak.
                (false, false, g.autonomy)
            }
        }
    }

    /// Merge a unit's worktree into the run branch (spec 88, criterion 1: INTEGRATE-CONFLICT
    /// MERGES) - the run branch's tip merges INTO the unit's own worktree, never the reverse,
    /// so a conflict re-parks the implementer on the SAME branch with every prior commit
    /// intact, and a conflict confined to a registered `regenerate:` path resolves itself with
    /// no spawn at all.
    ///
    /// # THE RECORD -> MUTATE -> RECORD TABLE (round 4, `op-u88c1-round-4-definition-of-done`)
    ///
    /// Operator ruling `op-u88c1-round-3-record-before-mutate-everywhere-in-integration`:
    /// every git mutation this function (or the `Worktree` methods it calls) performs during
    /// integration is preceded by a durable log record a resumed step needs to redo it
    /// idempotently or skip it, and followed by an outcome record - a resumed step re-derives
    /// its position from the log AND the worktree markers, never from what the tree happens to
    /// contain alone. Four rows, each `record-before -> mutation -> record-after`:
    ///
    /// | # | record-before | mutation | record-after |
    /// |---|---|---|---|
    /// | 1 | [`Self::record_merge_attempt`]: the run tip about to be merged | [`Worktree::merge_into_worktree`]: `git merge --no-commit --no-ff` into the unit worktree | [`Self::record_merge_outcome`]: "clean" (ready to land) or the conflicting path list |
    /// | 2 | [`Self::record_regenerate_pending`]: the paths about to be placeholder-staged (mixed-conflict episode) | [`Worktree::accept_incoming`]: `git checkout --theirs` per regenerable path | [`Self::record_placeholder_staged`]: those paths finished staging |
    /// | 3 | [`Self::record_regenerate_pending`]: the regenerate-pending set (identical marker for a mixed episode; its own fresh marker for a confined-to-regenerable conflict, round 4's own gap fix) | [`Self::regenerate_conflicted_paths`]: run the registered regeneration command through the gates interface and commit | [`Self::record_regenerate_commit`]: the regeneration commit's sha |
    /// | 4 | [`Self::record_landing_intent`]: the landing intent (unit tip, run tip) | [`Worktree::land`]: `git merge --no-edit` onto the run branch | [`Self::record_landed`]: the landed sha |
    ///
    /// Row 1's and row 4's OWN git mutations are individually idempotent via worktree state
    /// alone once re-entered (`merge_into_worktree`'s `MERGE_HEAD` / `conflicting_paths`
    /// re-derivation; `land`'s plain `git merge` is a harmless no-op once the branches already
    /// coincide) - confirmed sound reasoning, per `sdet-u88c1r3-verdict-no-blocking-defect` and
    /// the round-3 adjudicator's own trace. The round-4 ruling still requires the explicit
    /// record either way, and round 4's OWN GAP 9 fixtures (the row-1 and row-4 after-record
    /// boundaries specifically) found a SEPARATE, previously unidentified gap ONE LEVEL UP from
    /// those individual mutations: the FUNCTION-LEVEL entry checks that decide whether to even
    /// ATTEMPT them are themselves git-state-only, and suffer the identical blindness.
    /// [`RunCtx::resume_phase`]'s `Worktree::branch_has_work` (`tip == base`) and this
    /// function's own `Worktree::changed_since_base` (diffed against the run branch's CURRENT
    /// tip) both read IDENTICALLY whether a unit's branch never had anything to land at all, OR
    /// its landing already succeeded for real via an earlier, crashed attempt of THIS SAME
    /// function - the CURRENT tip has, in the latter case, already absorbed everything, so
    /// both checks answer "nothing to do" and short-circuit BEFORE the internal,
    /// correctly-idempotent merge/land machinery is ever reached: row 1's or row 4's
    /// after-record is lost, and - for `resume_phase`'s own copy of the gap - the WHOLE unit
    /// silently restarts from implement instead of resuming at the integrate door.
    /// [`RunCtx::integrate_attempted`] (consulted by `resume_phase`) and
    /// [`RunCtx::pending_landing`] (consulted at this function's own entry, just below) close
    /// these two entry-level gaps respectively - both durable, log-derived, seeded once at run
    /// start exactly like [`RunCtx::conflict_regenerate_pending`] already does for row 3. Rows
    /// 2 and 3 are the pair whose MUTATION itself (not merely its outer entry check) has a
    /// REAL, previously-missed crash window (round 3's own fix, `adv-u88c1r2-accept-incoming-
    /// precedes-durable-record-crash-window`; round 4's own fix for row 3's confined variant,
    /// `RunCtx::regenerate_conflicted_paths` now returning the current worktree HEAD instead of
    /// an empty sentinel on an idempotent no-op resume): `accept_incoming`/the regeneration
    /// command are git mutations that can fail outright, so the SAME record must land before
    /// either can run at all.
    ///
    /// THE FIXTURES: `tests/integrate_conflict_merge_periphery.rs` GAP 9 drives all eight
    /// crash points this table implies (one between each row's record-before and mutation, one
    /// between each row's mutation and record-after), each resuming to the same final log and
    /// run branch - see that file's own header for the fixture-by-fixture mapping.
    fn integrate_and_emit(
        &self,
        wt: Option<&Worktree>,
        // The unit being integrated: its name and agent drive the FILE_TOUCHED records, and its
        // gate library drives the post-merge re-gate (spec 12, unit 5), which re-runs the full
        // library `st.gates` against the merged tree.
        st: &Stage,
        // The unit's current attempt: the post-merge re-gate records its verdicts at this
        // attempt under the `postmerge-gate:` key, so a resumed run replays them.
        attempt: u32,
        // The fail-closed merge guard: an `IntegrationApproval` exists ONLY when the
        // unit's review EXPLICITLY APPROVED it (and its gates passed). Taking it by
        // value here makes "approved" a precondition of the merge seam itself, not an
        // implicit property of the call site - a rejected or escalated unit can never
        // call this, because it has no approval to hand over.
        _approval: IntegrationApproval,
    ) -> Result<Integration, Error> {
        let wt = match wt {
            Some(w) => w,
            None => return Ok(Integration::default()),
        };
        // Ensure-on-park, defense in depth (spec 64 criterion 3), centralized: EVERY caller
        // of this function reaches it after a real exhaustive gate run (wall-clock time - a
        // genuine cargo build/test), the exact window in which an out-of-band actor (or a
        // gate's own side effect) could delete the worktree before the read just below
        // consumes it. `run_single_stage` alone has THREE such call sites (the live
        // post-approval integrate door, the `ResumePhase::Reviewed` resumed-merge door, and
        // speculation's winning-candidate door) - re-asserting once HERE, at the one shared
        // mutation authority every dir-touching integrate goes through, covers all of them
        // uniformly instead of duplicating an inline call at each (adj-u3c3 round-2 reject:
        // adv-u3c3-ensure-present-covers-only-one-of-three-same-function-windows). A no-op
        // fast path when nothing disturbed the tree (see [`Worktree::ensure_present`]).
        git_step(wt.ensure_present())?;
        // The unit's changed files span the commit-before-gates seam (§3.2): the
        // implementer's work is now committed, so a plain `git status` is clean -
        // we take the COMMITTED diff vs base unioned with any residual dirty files,
        // so the landing decisions below see whether the unit has anything left to land,
        // whether or not it was pre-committed. The tail after the landing reads the range
        // that actually landed instead (`landed`, below).
        let files = git_step(wt.changed_since_base())?;
        // Round 4 fix (`RunCtx::pending_landing`'s own doc): `changed_since_base` diffs
        // against the run branch's CURRENT tip, so it reads EMPTY both for a stage that
        // genuinely never had anything to land AND for one whose `Worktree::land` already
        // fast-forwarded the run branch to exactly this worktree's tip in an earlier,
        // crashed attempt - before that attempt's process ever durably recorded row 4's
        // after-record. The durable log (never git state) is the one thing that can tell
        // these two apart - but ONLY when `files` itself came back empty: a still-open
        // landing-intent whose `land` genuinely FAILED (a real non-content error, GAP 9's own
        // row-4 before-record fixture) leaves `files` non-empty (the worktree's commit never
        // reached the run branch at all), and that case must still run the merge loop for
        // real, never take this short-circuit.
        let mut already_landed: Option<(u32, String, String)> = None;
        if files.is_empty() {
            match cached(
                &self.pending_landing,
                &conflict_regenerate_key(&st.name, attempt),
            ) {
                None => {
                    // Round 5 fix (sdet-u88c1r4-pending-landing-hides-owed-regeneration):
                    // `None` here means row 4 (landing) is fully closed - but says nothing
                    // about row 3 (the follow-up real regeneration), which this arm used to
                    // treat as implied by "nothing left to land." An ordinary regenerate-
                    // command failure right after an otherwise-successful land is enough to
                    // leave [`Self::regenerate_pending_for`] non-empty here with nothing
                    // further to merge - so check it before declaring the unit done, exactly
                    // mirroring the merge/land loop's own post-land owed-check below.
                    if !self.catch_up_owed_regeneration(wt, &st.name, attempt)? {
                        // Spec 103, criterion 3 (RE-GATE WHAT LANDED): row 4 fully closed
                        // and nothing owed is NOT by itself proof there is nothing left to
                        // GATE. the `pending_landing` lookup stops seeing a landing the instant
                        // `record_landed` closes it - so a crash between that append and
                        // the post-merge re-gate which must follow it (or during that
                        // re-gate) leaves the identical "nothing new" git-state signature
                        // as a unit that never had anything to land at all, and this arm
                        // alone cannot tell the two apart. Consult the durably-recorded
                        // LANDED row itself (never process state, never a re-derived git
                        // heuristic): when one exists, resolve `commit`/`pre_merge` from
                        // it and fall into the SAME shared finalization the crash-before-
                        // `record_landed` path below uses, so the post-merge gate still
                        // runs for real (or content-cache-hits, exactly as a live pass
                        // would) before `UnitIntegrated` is ever emitted. Only a unit with
                        // NO landed row at all - genuinely never landed anything - keeps
                        // the true no-op short circuit.
                        match cached(&self.landed, &conflict_regenerate_key(&st.name, attempt)) {
                            Some((landed_pass, sha, pre_merge)) => {
                                already_landed = Some((landed_pass, sha, pre_merge));
                            }
                            None => return Ok(Integration::default()),
                        }
                    } else {
                        // The catch-up made a real regenerate commit on the worktree's own
                        // branch, still unlanded - fall through to the ordinary merge/land
                        // loop below (`already_landed` stays `None`), which will merge and land
                        // this commit for real (a trivial fast-forward, since nothing else
                        // changed base-side) and re-check owed once more (now empty) before
                        // breaking.
                    }
                }
                Some((pass, unit_tip, run_tip)) => {
                    // Row 5 fix, generalized to this sibling recovery sub-path (the SAME
                    // root cause: "row 4 closed" was treated as "fully integrated" without
                    // ever consulting row 3): `Worktree::land` already fast-forwarded the
                    // run branch for real here too - this branch exists ONLY to finish its
                    // still-open after-record - so row 3 can be owed here exactly as it can
                    // in the `None` arm above (e.g. a crash between `wt.land()` succeeding
                    // and its own `record_landed` append, before regeneration was even
                    // attempted). When nothing is owed this is UNCHANGED from before this
                    // fix: `already_landed` carries `(pass, unit_tip, run_tip)` down to the
                    // shared finalization below, which records row 4's after-record and
                    // resolves `(commit, pre_merge)` to `(unit_tip, run_tip)`. When
                    // something IS owed, finish that same after-record HERE instead (an
                    // idempotently-keyed call - never a duplicate of the shared
                    // finalization's own, since `already_landed` stays `None` and that
                    // finalization is never reached for this call), catch row 3 up, and
                    // fall through to the ordinary merge/land loop below to land the fresh
                    // regenerate commit for real, exactly like the `None` arm above.
                    if self.regenerate_pending_for(&st.name, attempt).is_empty() {
                        already_landed = Some((pass, unit_tip, run_tip));
                    } else {
                        self.record_landed(&st.name, attempt, pass, &unit_tip, &run_tip)?;
                        clear_attempt(&self.pending_landing, &st.name, attempt);
                        self.catch_up_owed_regeneration(wt, &st.name, attempt)?;
                    }
                }
            }
        }
        // spec 12, unit 5 (Gap 21): `pre_merge`, produced by the loop below alongside `commit`
        // (bound just under it), is the run-branch tip BEFORE the merge that ultimately lands -
        // so a RED post-merge re-gate can roll back EXACTLY that merge, never a sibling's own
        // already-integrated work that happened to land earlier. It is captured fresh as the
        // FIRST thing inside EACH loop iteration (spec 88, criterion 1, round 2 fix for
        // adv-u88c1r2-pre-merge-snapshot-races-a-sibling-off-the-lock), never once before the
        // loop starts: a one-time snapshot taken outside the lock (this fn's shape before this
        // fix) races a concurrent sibling's own land - a sibling can merge onto the run branch
        // in the window between that read and `lock.lock()`, or, once the loop itself can span
        // multiple iterations, during ANY later drop/reacquire cycle around a conflict-
        // resolution spawn or a regenerate-through-budget call - leaving the snapshot stale. A
        // post-merge-red rollback then resets the repo to that stale tip, discarding the
        // sibling's already-landed merge along with this unit's own aborted one. Re-capturing
        // it under the lock, immediately before the SPECIFIC `wt.integrate` call whose `commit`
        // the loop ultimately keeps, is the only snapshot the later rollback may trust - it
        // always names "the run branch's tip right before THIS unit's landing," regardless of
        // how many iterations (or sibling merges interleaved between them) it took to get there.
        //
        // The unit's OWN branch tip BEFORE this call's merge attempt (spec 88, criterion 1):
        // `wt.integrate` now merges the run branch INTO the worktree FIRST, so a merge this
        // call does not ultimately land (the post-merge re-gate below goes RED, or the
        // conflict-resolve-bound-exhausted arm below) must roll the unit's branch back to
        // exactly this point too - not just the repo - or its NEXT attempt would fast-forward
        // the repo from a branch still carrying the abandoned merge commit, silently erasing
        // whatever the repo held (a batch-mate's already-integrated work included).
        let unit_head_before_merge = worktree::head_sha_of(&wt.dir);
        // Spec 88, criterion 1 (INTEGRATE-CONFLICT MERGES), round 2: the operator ruling
        // op-u88c1-round-1-conflict-resolution-is-a-parked-spawn-not-an-inline-loop.
        // `integrate_mu` is held ONLY across each fast, bounded, git-only merge attempt -
        // `wt.integrate` itself, which never runs an agent or a gate and is always a
        // handful of local git commands touching this unit's OWN worktree/branch (it reads
        // the run branch's tip but mutates it only at its very last step, the actual land).
        // It is explicitly DROPPED before EITHER of the two things in this loop that can
        // genuinely block for real, open-ended wall-clock time: a conflict-resolution
        // implementer spawn (a real agent turnaround), and a registered regeneration
        // command ([`Self::regenerate_conflicted_paths`], routed through the shared
        // `gate::Runner` interface and [`Self::build_budget`] - spec 65's machine-wide build-
        // concurrency budget, an UNBOUNDED wait when every slot is taken by a sibling's own
        // gate: adv-u88c1r1-budget-fix-worsens-unfixed-lock-span). Neither one touches the
        // shared run branch, so a sibling's concurrent `integrate_and_emit` runs freely for
        // either's whole duration; re-acquiring `lock` just for the next `wt.integrate` retry
        // is cheap and correct regardless, since that call re-reads the run branch's CURRENT
        // tip fresh every time - a sibling that landed meanwhile is picked up automatically,
        // never stale. Once this loop finally lands a clean merge, `lock` stays held
        // (unchanged from before this fix) through the post-merge gate suite below.
        let mut lock = self.integrate_mu.lock().unwrap();
        // The gate scratch root a PASSING post-merge re-gate was handed (spec 113, THE GATE
        // SCRATCH ROOT HAS ONE LIFECYCLE): the `rigger-gate-<slug>` sibling of
        // `unit_worktree_dir`'s path, with the scratch root that authorizes its reap. Set only
        // once that re-gate's outcome passed - whether it ran a gate command or replayed a
        // recorded verdict - and reclaimed after `integrate_mu` is released below.
        let mut postmerge_reclaim: Option<(String, String)> = None;
        // The run branch's tip right before THIS call's first landing: a mixed conflict lands
        // twice (the source resolution, then the owed regeneration), so the range that landed
        // starts there, never at the last pass's `pre_merge`. `None` when the call itself
        // landed nothing new (an already-landed resume), which then reads from `pre_merge`.
        let mut landed_from: Option<String> = None;
        // Round 4 fix (`RunCtx::pending_landing`'s own doc): `already_landed` is set ONLY
        // when `files` came back empty above AND a still-open landing-intent explained it -
        // together, proof `Worktree::land` already completed this exact landing for real in
        // an earlier, crashed attempt. Finish recording row 4's after-record and skip the
        // merge loop ENTIRELY: re-attempting `merge_into_worktree`/`land` here would be a
        // redundant, pointless no-op at best, and - unlike every other row's mutation -
        // `Worktree::land`'s own `git merge` cannot even be safely re-invoked once the
        // branches already coincide (nothing left to merge, not "already up to date" in
        // every git version's exact wording). A still-open landing-intent whose `land`
        // genuinely never ran (or failed) instead leaves `files` non-empty, `already_landed`
        // `None`, and this loop runs for real - it durably re-records row 4 itself once
        // `land` actually succeeds, same as any other resumed pass.
        let (merged, merged_from) = if let Some((landed_pass, unit_tip, run_tip)) = already_landed {
            self.record_landed(&st.name, attempt, landed_pass, &unit_tip, &run_tip)?;
            clear_attempt(&self.pending_landing, &st.name, attempt);
            (unit_tip, run_tip)
        } else {
            let mut retry = 0u32;
            // The `retry` the last mixed-conflict round recorded its regenerate-pending set
            // under: the episode tag the owed regeneration's commit record pairs with, kept
            // apart from `retry` because a resolver re-run after a refused record advances
            // `retry` past it.
            let mut staged = 0u32;
            // Counts EVERY loop iteration (spec 88, criterion 1 round 4 TABLE rows 1 and 4):
            // unlike `retry`, which counts only mixed-conflict-episode ROUNDS, `pass`
            // advances on every single attempt at the merge - a confined-regenerate loop-back
            // and an owed-regenerate loop-back each get their own fresh value too - so the
            // row 1 / row 4 records below always key a genuinely NEW merge/land attempt,
            // never alias a stale earlier one.
            let mut pass = 0u32;
            loop {
                pass += 1;
                // Captured HERE, under `lock`, immediately before the merge attempt it describes -
                // see the doc comment on `pre_merge`'s declaration above for why a snapshot taken
                // anywhere else (before the loop, or before re-acquiring `lock` on a later
                // iteration) can go stale. A fresh local each iteration, escaping only via the
                // `break` that actually lands - never an outer variable a stale earlier iteration
                // could leave behind. It also serves as row 1's before-record content (the run
                // branch tip about to be merged) and row 4's before-record content (the run tip
                // half of "the landing intent").
                let pre_merge = worktree::head_sha_of(&self.deps.repo);
                // TABLE row 1's before-record: "the conflicting path list" - i.e. the merge
                // attempt about to run, whose outcome (row 1's after-record, just below) names
                // that list if it conflicts.
                self.record_merge_attempt(&st.name, attempt, pass, &pre_merge)?;
                match git_step(wt.merge_into_worktree(&format!("rigger: integrate {}", st.name)))? {
                    worktree::MergeOutcome::Ready(c) => {
                        // TABLE row 1's after-record: clean (nothing conflicted).
                        self.record_merge_outcome(&st.name, attempt, pass, &[])?;
                        if c.is_empty() {
                            // A pass that merged nothing new (e.g. the follow-up check after a
                            // confined/owed regenerate round found nothing further to land, or
                            // a resumed catch-up whose regeneration was already committed): the
                            // empty commit is not the result - `Self::landed_at`, below the
                            // loop, resolves it to the attempt's latest recorded landing. The
                            // already-landed-but-unrecorded case this function's OWN entry
                            // special-cases before this loop ever starts (see `pending_landing`
                            // above) never reaches here - a resumed call whose FIRST pass would
                            // otherwise hit this exact branch takes that earlier fast path
                            // instead, recording row 4's after-record without ever re-attempting
                            // `merge_into_worktree`/`land` at all.
                            break (c, pre_merge);
                        }
                        // TABLE row 4: land this pass's resolved commit onto the run branch,
                        // bracketed by its own before/after records - unconditionally, exactly
                        // like the pre-split `Worktree::integrate` always did before this function
                        // ever checked whether a follow-up regeneration is still owed (a mixed
                        // conflict's placeholder-staged version lands now; the real regeneration,
                        // if any, lands as a SEPARATE, later pass's own row 4).
                        self.record_landing_intent(&st.name, attempt, pass, &c, &pre_merge)?;
                        match self.moving_the_run_branch(|| wt.land())? {
                            worktree::LandOutcome::TipMoved => {
                                // The run branch moved after the worktree merge (an operator
                                // commit, a sibling's landing): a fast-forward is impossible
                                // and a real merge would only re-resolve in the wrong place.
                                // Record it and go around again - the next pass merges the NEW
                                // tip into the worktree (regenerable conflicts resolve
                                // themselves there) and lands as a fast-forward. Bounded like
                                // every other pass.
                                self.record_integrate_row(
                                    &format!("{}/tip-moved#{attempt}~{pass}", st.name),
                                    STATUS_INTEGRATE_TIP_MOVED,
                                    &st.name,
                                    attempt,
                                    json!({"run_tip": pre_merge, "unit_tip": c}),
                                )?;
                                if pass >= TIP_MOVED_PASS_BOUND {
                                    return Err(infra_fault(format!(
                                        "integrate {}: the run branch moved under every one of \
                                         {pass} landing passes",
                                        st.name
                                    )));
                                }
                                continue;
                            }
                            // Spec 103, criterion 8 (A REFUSED LANDING NAMES ITS PATHS): local
                            // content in the run checkout (untracked, or a tracked file
                            // dirtied but never committed) blocked the fast-forward. This is
                            // NEVER the unit's fault - its own branch is untouched and still
                            // fast-forwardable once the blocking paths are cleared - so it is
                            // recorded as its own lesson (naming every blocking path and any
                            // unit branch that already carries identical content there) and
                            // surfaced through the dedicated infra-fault arm ([`run_wave`]),
                            // which charges no remediation attempt.
                            worktree::LandOutcome::Blocked(paths) => {
                                return Err(self.land_refused(&st.name, wt, &paths));
                            }
                            worktree::LandOutcome::Landed => {}
                        }
                        self.record_landed(&st.name, attempt, pass, &c, &pre_merge)?;
                        landed_from.get_or_insert_with(|| pre_merge.clone());
                        // Spec 88, criterion 1 round 2 (adv-u88c1r1-crash-resume-permanently-
                        // skips-regeneration): a MIXED conflict's source side can clear (the
                        // implementer's own commit lands, bundling in the ALREADY-staged
                        // placeholder) without `merge_into_worktree` ever re-observing the tree as
                        // conflicted - it short-circuits straight to `Ready` the instant nothing
                        // is unmerged, regardless of whether a follow-up regeneration is still
                        // owed. This is also exactly what a CRASH-RESUMED process's very FIRST
                        // call for this unit sees: the implementer's commit landed pre-crash, so
                        // the worktree already looks entirely clean. Live git state cannot tell
                        // "resolved for real" from "resolved via placeholder" apart - the durable
                        // ledger ([`Self::regenerate_pending_for`], seeded at run start from the
                        // log by [`conflict_regenerate_pending_from_log`]) can, so check it before
                        // trusting this `Ready` as final, on EVERY pass through this arm.
                        let owed = self.regenerate_pending_for(&st.name, attempt);
                        if owed.is_empty() {
                            break (c, pre_merge);
                        }
                        drop(lock);
                        // TABLE row 3's mutation - its before-record (the regenerate-pending set)
                        // is the SAME durable marker `record_regenerate_pending` already wrote
                        // below, keyed by this same mixed-conflict episode's `staged` round (no
                        // new conflict has been detected since that write).
                        self.regenerate_and_record(wt, &st.name, attempt, &owed, |_| {
                            staged.to_string()
                        })?;
                        lock = self.integrate_mu.lock().unwrap();
                        // Loop back: the next pass's `merge_into_worktree` picks up the follow-up
                        // regenerate commit just made and fast-forwards it too, this time with
                        // nothing owed.
                    }
                    worktree::MergeOutcome::Conflict(conflicting) => {
                        // TABLE row 1's after-record: conflicted (names the conflicting paths).
                        self.record_merge_outcome(&st.name, attempt, pass, &conflicting)?;
                        // An unpredicted overlap the scheduler did not keep apart (two
                        // co-scheduled units whose radii missed the region they both edit)
                        // is NOT a defect of this unit. `merge_into_worktree` already merged the
                        // run branch INTO this worktree, leaving conflict markers there and the
                        // unit's branch (every prior commit) untouched.
                        let (regenerable, source): (Vec<String>, Vec<String>) = conflicting
                            .iter()
                            .cloned()
                            .partition(|p| self.regenerate_rule_for(p).is_some());
                        if source.is_empty() {
                            // Confined to registered regenerable paths: the conductor resolves
                            // it itself, no spawn at all - together with any regenerable path a
                            // PRIOR round of THIS SAME episode already placeholder-staged
                            // (durably accumulated, spec 88 criterion 1 round 2) but whose real
                            // regeneration was still pending because THIS round's own partition
                            // no longer sees it as unmerged (`accept_incoming` staged it away).
                            let all_regenerable =
                                self.union_regenerate_pending(&st.name, attempt, &regenerable);
                            // TABLE row 3's before-record (round 4: this branch never recorded
                            // the obligation at all before this diff - the regeneration command
                            // it is about to run through the gates interface/build budget is real,
                            // open-ended wall-clock time, the same class of crash window the
                            // mixed branch's own `record_regenerate_pending` call already closes).
                            let episode = format!("confined{pass}");
                            self.record_regenerate_pending(
                                &st.name,
                                attempt,
                                &episode,
                                &all_regenerable,
                            )?;
                            drop(lock);
                            self.regenerate_and_record(
                                wt,
                                &st.name,
                                attempt,
                                &all_regenerable,
                                |_| episode,
                            )?;
                            lock = self.integrate_mu.lock().unwrap();
                            continue;
                        }
                        // A mixed conflict needs a real implementer to resolve the SOURCE
                        // paths. `retry` counts implementer ROUNDS this ONE conflict episode
                        // has cost (mirroring the historical `CONFLICT_RESOLVE_BOUND` meaning),
                        // regardless of how many merge attempts it took to get here.
                        retry += 1;
                        if retry > CONFLICT_RESOLVE_BOUND {
                            // The bound was reached with a real conflict still unresolved:
                            // abort the in-progress merge by rolling the unit's branch back to
                            // where it stood before this call, so the unit's NEXT
                            // (attempt-charging) remediation round starts from a clean,
                            // uncommitted-merge-free tree.
                            git_step(wt.reset_branch_to(&unit_head_before_merge))?;
                            return Ok(Integration {
                                blocked: Some(vec![format!(
                                    "integrate conflict unresolved after {CONFLICT_RESOLVE_BOUND} \
                                 implementer attempt(s); still unmerged: {}",
                                    conflicting.join(", ")
                                )]),
                                ..Default::default()
                            });
                        }
                        // Durably record the still-owed regeneration BEFORE placeholder-staging
                        // it (round 3 fix for adv-u88c1r2-accept-incoming-precedes-durable-
                        // record-crash-window, upheld round 2 REJECT): the OLD order ran
                        // `accept_incoming` (a real git mutation - `git checkout --theirs`, which
                        // resolves the path's conflict stage on disk) BEFORE this log write, so a
                        // crash in between left the obligation unrecorded forever even once the
                        // source side later cleared for real - `conflicting_paths` no longer sees
                        // the path as unmerged, a resumed retry's own `regenerable` partition
                        // computes it empty, and `record_regenerate_pending`'s own
                        // `paths.is_empty()` early return means the obligation NEVER lands on the
                        // log at all. Recording first closes the window: a crash before this log
                        // write leaves the path genuinely unmerged (this call never ran), so a
                        // resumed retry re-derives `regenerable` non-empty and redoes both steps
                        // from scratch - `record_regenerate_pending`'s own per-path dedup (never a
                        // duplicate log write) and `accept_incoming` (plain `git checkout
                        // --theirs`, idempotent) both tolerate the redo. A crash AFTER both
                        // succeed is unaffected either way - the log already has it. This is the
                        // design's "in that order" for the regeneration ITSELF (the real
                        // regeneration commit still lands strictly after the implementer's own
                        // resolution commit, unchanged) - this ordering is a narrower guarantee,
                        // for the LOG WRITE that must survive a crash purely to unblock `git
                        // commit`, which refuses while ANY path is still unmerged.
                        staged = retry;
                        self.record_regenerate_pending(
                            &st.name,
                            attempt,
                            &staged.to_string(),
                            &regenerable,
                        )?;
                        for p in &regenerable {
                            on_regenerable_paths(git_step(wt.accept_incoming(p)))?;
                        }
                        // TABLE row 2's after-record: the placeholder-staging just above is done.
                        self.record_placeholder_staged(&st.name, attempt, retry, &regenerable)?;
                        // integrate_mu is released HERE, before the spawn, so siblings
                        // integrate meanwhile (the ruling's own words: "returns the unit to
                        // building"). A park, or a store fault before the round's launch (the
                        // spawn crash the integrate door retries), propagates straight through
                        // the `?` below with no lock held at all; any other round's end - a
                        // result or an unmarked error of a launched spawn, from a live session
                        // or the log - re-acquires `lock` and loops
                        // back to re-attempt the merge from scratch, never trusting anything
                        // this iteration observed before the spawn. A resolver whose record the emit
                        // guard refused re-runs once at the next round's id, told why, so the
                        // re-run spends one of the episode's `CONFLICT_RESOLVE_BOUND` rounds.
                        drop(lock);
                        rerun_once_on_refusal(retry..=CONFLICT_RESOLVE_BOUND, |round, refused| {
                            retry = round;
                            self.spawn_conflict_resolution_implementer(
                                st, wt, attempt, round, &source, refused,
                            )
                        })?;
                        // Defense in depth (spec 64 criterion 3): the spawn just above is real
                        // wall-clock time, the window in which an out-of-band actor could
                        // delete the worktree before the next iteration's read consumes it.
                        git_step(wt.ensure_present())?;
                        lock = self.integrate_mu.lock().unwrap();
                    }
                }
            }
        };
        let (commit, pre_merge) = self.landed_at(&st.name, attempt, merged, merged_from);
        // spec 12, unit 5: re-run the FULL gate suite against the MERGED run-branch tree
        // BEFORE emitting UnitIntegrated. A unit's pre-merge gates ran in its OWN worktree, so
        // an UNPREDICTED overlap - two batch-mates the grounder placed together that edit the
        // same region - can auto-merge textually into a broken tree neither unit gated. The
        // re-gate is content-addressed (unit 1): a merge that changed nothing a gate reads (a
        // clean fast-forward) replays the pre-merge green as a cache-hit - near-free - while a
        // merge that combined divergent trees misses the cache and the gate RUNS on the merged
        // tree. A RED here BLOCKS integration: the merge is rolled back - on the repo AND (spec
        // 88 criterion 1: `wt.integrate` may have advanced it) on the unit's own branch - so
        // NOTHING lands (no UnitIntegrated over a broken tree) and the caller re-enters
        // remediation fed the merge-break evidence, exactly like a pre-merge gate failure.
        if !commit.is_empty() {
            // Spec 103, criterion 7 (POST-MERGE GATES RUN ON THE LANDED TREE): the re-gate
            // NEVER runs in `self.deps.repo` - an untracked or locally-modified file sitting
            // in the operator's own checkout must never be able to change this verdict (it
            // used to run there, and it did - 2026-09, an untracked operator file failed a
            // whole-tree test and an approved unit escalated). It runs instead in its own
            // throwaway, scratch-rooted worktree checked out AT `commit` (the exact tree that
            // is about to land) via a deterministic throwaway branch, sharing the unit's own
            // warm build cache (`run_gates`'s PostMerge fallback derives it the same way it
            // derives the unit's gate scratch root), and that worktree - dir and branch both - is
            // reaped the moment the gate suite ends, pass or fail, never left for a later step
            // to find.
            let scratch = crate::worktree::scratch_root_from_env(
                &self.deps.repo,
                &self.cfg.workflow.defaults.workdir,
            );
            let (pm_dir, pm_branch) =
                Throwaway::POSTMERGE.dir_and_branch(&scratch, &st.name, attempt);
            // This dir/branch carry no durable checkpoint (unlike the unit's own `rigger/u/*`
            // branch): a prior process may have crashed between creating them and reaping
            // them, leaving a leftover pinned at a now-stale sha. The safe resume is always
            // discard-then-recreate, exactly like a standalone review's
            // `review_only_worktree` - never adopt a leftover post-merge checkout.
            git_step(Worktree::discard(
                &self.deps.repo,
                &pm_dir,
                &pm_branch,
                &scratch,
            ))?;
            git_step(Worktree::create_branch_at(
                &self.deps.repo,
                &pm_branch,
                &commit,
            ))?;
            // Captured into a local instead of `?`-ed directly (round 3 fix for
            // adv-u103c7-r3-createbranch-then-create-leaks-branch), mirroring the
            // capture-then-cleanup shape `run_gates`'s own call seven lines below already
            // uses: a `?` here would propagate immediately on any Err from `Worktree::
            // create` (a real git operation - a transient worktree-metadata race or disk
            // pressure can fail it) and skip the `pm_branch` this function just minted one
            // line above via `create_branch_at`, permanently leaking that throwaway
            // `rigger/postmerge/<unit>-<attempt>` ref. `pm_dir` is never created on this
            // path (`Worktree::create` erred before returning a live worktree), so only
            // the branch needs reaping here - the dir-and-branch pair `run_gates`'s own
            // cleanup reaps below is for the LATER window, once a real `pm_wt` exists.
            let create_result = git_step(Worktree::create(
                &self.deps.repo,
                &pm_dir,
                &pm_branch,
                &scratch,
            ));
            if create_result.is_err() {
                let _ = Worktree::delete_branch(&self.deps.repo, &pm_branch);
            }
            let pm_wt = create_result?;
            // Captured into a local instead of `?`-ed directly (round 2 fix for
            // adv-u103c7-postmerge-worktree-branch-leak-on-run-gates-err), mirroring
            // `run_fan_out_stage`'s own identical shape around `run_fan_out_review_loop`
            // one function away: a `?` here would skip the two cleanup lines right below
            // it on any Err, permanently leaking this throwaway worktree dir and branch.
            // Unlike that sibling (which keeps its review worktree alive across a PARKED
            // unwind so an out-of-process reviewer can resume in it), this post-merge
            // re-gate never parks - reap it UNCONDITIONALLY before propagating any Err,
            // exactly as this function's own doc comment and spec 103 criterion 7's
            // Design text both already (unconditionally) promise.
            let gate_result = self.run_gates(st, &pm_wt.dir, attempt, GateSelection::PostMerge);
            self.remove_or_say(&pm_wt);
            let _ = Worktree::delete_branch(&self.deps.repo, &pm_branch);
            let merged = gate_result?;
            if !merged.pass {
                self.moving_the_run_branch(|| {
                    Worktree::reset_to(&self.deps.repo, &commit, &pre_merge)
                })?;
                // Defense in depth (spec 64 criterion 3), same as every other post-gate touch
                // of `wt` in this function: the post-merge gate just above is real wall-clock
                // time - a window in which an out-of-band actor (or, as spec 88 criterion 1's
                // own fixture drives, the gate command's own side effect) can delete the
                // unit's worktree dir before this reset consumes it. A no-op fast path when
                // nothing disturbed the tree.
                git_step(wt.ensure_present())?;
                git_step(wt.reset_branch_to(&unit_head_before_merge))?;
                return Ok(Integration {
                    blocked: Some(merged.evidence),
                    ..Default::default()
                });
            }
            // On a speculating unit lane 0's worktree sits at this path and may already have
            // been removed (an implementer error) before the re-gate ran, so no worktree
            // removal reclaims what the re-gate left there: this call does.
            postmerge_reclaim = Some((self.postmerge_unit_dir(&st.name), scratch));
        }
        // The merged tree passed (or there was nothing to merge): the integration LANDS. Only
        // NOW - once the tree the run branch carries is the verified one - advance the code store
        // and record the artifact graph edges. A blocked integration does neither, so a
        // rolled-back merge leaves no phantom FILE_TOUCHED for a unit whose work never landed.
        //
        // The emits read ONE file set: the range that landed, from the run branch's tip
        // before this call's first landing to the landed tip. It holds the unit's own paths AND
        // every path a regeneration committed at landing (which rewrites files beyond the
        // conflicted one), and a fresh landing and a resumed one derive it alike.
        let landed = git_step(wt.diff_names(
            landed_from.as_deref().unwrap_or(&pre_merge),
            crate::worktree::DiffMode::MergeBase,
        ))?;
        if !commit.is_empty() {
            // FRESH ON EVERY INTEGRATION: the code store advances to the head the merge just
            // made, so every reader after it describes the landed tree.
            self.advance_code_store();
        }
        for f in &landed {
            self.emit(
                contextgraph::TYPE_FILE_TOUCHED,
                json!({"path": f, "by": &st.agent}),
            )?;
        }
        // Released before the reclaim so a sibling landing waiting on the lock never waits on
        // a reap. Only the gate scratch root goes here: the unit's `cargo-target-<slug>` cache
        // and store-fence sibling stay for its worktree's removal, so a straggler lens still
        // working the unit keeps its warm cache.
        drop(lock);
        if let Some((unit_dir, scratch)) = postmerge_reclaim {
            crate::worktree::reclaim_gate_scratch_sibling(&unit_dir, &scratch);
        }
        Ok(Integration {
            commit,
            blocked: None,
        })
    }

    /// PLAN AMENDMENTS LAND (spec 88, criterion 4): resolve a producer stage's worktree
    /// at its DAG-terminal integration point, BEFORE the historical no-artifact
    /// integration runs - so a spec amendment the planner committed directly (with its
    /// own git access) reaches the run branch instead of dying with the worktree. This
    /// is the ONE place those commits land: the NEXT plan-critique worktree
    /// ([`Self::review_only_worktree`]) branches from the run branch, so without this a
    /// committed amendment is invisible to it (Goal item 4: the b6a471c amendment
    /// reached no branch, and a fresh critique rejected the plan for the gap that
    /// amendment had already closed).
    ///
    /// `None` when there is no worktree (a repo-less or non-isolated producer): there
    /// is nothing it could have committed into.
    ///
    /// LOG-CARRIED, IDEMPOTENT (operator ruling
    /// `op-u88c4-next-round-plan-commit-landing-is-log-carried-and-idempotent`,
    /// superseding rounds 4-6's git-state heuristics - `commits_since_base` identity
    /// plus the removed `Worktree::already_landed_commits` tree-position walk, both
    /// upheld REJECT for deriving landing state from git instead of the log): item
    /// (1) - before touching git at all, the FULL current intent (every commit the
    /// worktree has ever committed, oldest-first) is recorded durably via
    /// [`Self::record_plan_intent`], a `DecisionMade`-shaped record this conductor
    /// owns (no new event type). Item (2) - the durable, per-original-sha landed-sha
    /// map [`Self::read_plan_landed`] wrote on some PRIOR call (if any) is consulted
    /// FIRST; only a sha this unit has never confirmed before is even considered for
    /// a fresh git mutation, and any such sha found ALREADY on the run branch by
    /// [`Worktree::find_landed_by_patch_id`] (content identity, never tree position -
    /// so an unrelated commit landing on the run branch in between changes nothing)
    /// is confirmed without mutating anything. The outcome always carries every
    /// intended sha's real landed identity - `PlanCommitOutcome::None` is reachable
    /// only when `shas` itself is empty (a genuinely review-only producer), matching
    /// item (2) literally.
    ///
    /// EVERY hard Err this produces is an infra-fault marked with
    /// [`PLAN_LANDING_MARKER`] (adv-u88c4-r7-plan-commit-errors-still-carry-no-infra-
    /// fault-marker): this is a thin boundary wrapper over
    /// [`Self::integrate_plan_commits_inner`], which does the actual work - wrapping
    /// ONCE here, rather than at each of that function's several internal `?` sites,
    /// is what guarantees no failure path is left un-marked by omission. See
    /// [`plan_landing_failed`]'s doc comment for why this is a conductor-side fault,
    /// never the unit's own.
    fn integrate_plan_commits(
        &self,
        unit: &str,
        wt: Option<&Worktree>,
    ) -> Result<PlanCommitOutcome, Error> {
        self.integrate_plan_commits_inner(unit, wt)
            .map_err(|e| plan_landing_failed(unit, e))
    }

    fn integrate_plan_commits_inner(
        &self,
        unit: &str,
        wt: Option<&Worktree>,
    ) -> Result<PlanCommitOutcome, Error> {
        let Some(w) = wt else {
            return Ok(PlanCommitOutcome::None);
        };
        // Work of the stage's output the session left outside a commit fails the stage before
        // anything lands, so the retry commits it beside whatever it already committed and all
        // of it lands once. Work outside the output never lands, so it fails nothing alone.
        let output = self.deps.spawn_host.producer_output.as_str();
        let refusals = git_step(worktree::own_commits_refusals(&w.dir, output))?;
        if !refusals.is_empty() {
            return Ok(PlanCommitOutcome::Uncommitted {
                refusals,
                status: worktree::tree_status(&w.dir),
            });
        }
        let shas = git_step(w.commits_since_base())?;
        if shas.is_empty() {
            return Ok(PlanCommitOutcome::None);
        }
        // Validate scope BEFORE landing anything, at TWO granularities: the aggregate
        // three-dot diff (`committed_since_base`) catches the common case, but nets a
        // path to NOTHING when a LATER commit in this SAME sequence reverts an EARLIER
        // commit's own touch outside the output to it - so also walk every commit in `shas`
        // INDIVIDUALLY (`adv-u88c4-scope-check-nets-the-diff-not-each-commit`). A
        // producer's git access must never let a transient write outside the output ride the
        // run branch just because a later commit in the same batch undid it - either
        // source flags a violation, and both feed the SAME offending-paths list so the
        // remediation feedback names every path either check caught.
        // Only the commits land, so only they are judged: work the tree holds outside a
        // commit and outside the output never lands (the one predicate the `Stop` hook and the
        // refusals above share, `in_producer_output`).
        let touched = git_step(w.committed_since_base())?;
        let mut offending: Vec<String> = touched
            .into_iter()
            .filter(|p| !in_producer_output(p, output))
            .collect();
        for sha in &shas {
            let per_commit = git_step(w.files_touched_by_commit(sha))?;
            offending.extend(
                per_commit
                    .into_iter()
                    .filter(|p| !in_producer_output(p, output)),
            );
        }
        if !offending.is_empty() {
            offending.sort();
            offending.dedup();
            return Ok(PlanCommitOutcome::OutOfScope(offending));
        }

        // RULING ITEM 1: durable, log-carried intent BEFORE any git mutation - a
        // resumed call (a crash anywhere after this point) always has a durable
        // record of exactly what this worktree meant to land, never re-derived from
        // git tree state alone.
        self.record_plan_intent(unit, &shas)?;

        // The SAME mutation authority every other write to the run branch checkout
        // serializes through (`integrate_and_emit`'s merge above, `revert_on_base`'s
        // rollback): a cherry-pick mutates `self.deps.repo` exactly like those do -
        // and so does the patch-id recovery search just below, so a concurrent
        // writer can never land between "what's already there" and "cherry-pick the
        // rest".
        let _lock = self.integrate_mu.lock().unwrap();

        // RULING ITEM 2: resume compares against intent, never against "nothing
        // new". The durable landed-map from a PRIOR call is the fast, authoritative
        // path; only a sha this unit has never confirmed is even considered pending.
        let prior_landed = self.read_plan_landed(unit)?;
        let mut landed_map: HashMap<String, String> = HashMap::new();
        let mut pending: Vec<String> = Vec::new();
        for s in &shas {
            match prior_landed.get(s) {
                Some(l) => {
                    landed_map.insert(s.clone(), l.clone());
                }
                None => pending.push(s.clone()),
            }
        }

        // A pending sha may ALREADY be on the run branch by CONTENT (a crash between
        // a prior call's real git success and that call's own confirmation write) -
        // confirm by patch-id over the run branch's history since the run's recorded
        // base, before deciding anything still needs a fresh cherry-pick. `never a guess`:
        // an entry this cannot confirm stays pending for the cherry-pick below.
        let mut still_pending: Vec<String> = Vec::new();
        for s in &pending {
            match git_step(w.find_landed_by_patch_id(s, self.run_base_env()))? {
                Some(l) => {
                    landed_map.insert(s.clone(), l);
                }
                None => still_pending.push(s.clone()),
            }
        }

        if !still_pending.is_empty() {
            match self.moving_the_run_branch(|| w.cherry_pick_onto_run_branch(&still_pending))? {
                worktree::CherryPickOutcome::Conflict(detail) => {
                    return Ok(PlanCommitOutcome::Conflict(detail));
                }
                worktree::CherryPickOutcome::Picked(landed) => {
                    if landed.len() == still_pending.len() {
                        // The common, fast path: a clean cherry-pick of N genuinely
                        // new commits lands N new commits in the SAME order.
                        for (orig, sha) in still_pending.iter().zip(landed.iter()) {
                            landed_map.insert(orig.clone(), sha.clone());
                        }
                    } else {
                        // A coincidental empty pick (content identical to something
                        // ALREADY on the run branch under a commit this call's own
                        // pre-check did not find - e.g. a duplicate amendment)
                        // shifted `landed` shorter than requested. Recover every
                        // entry by CONTENT, never by position - the SAME never-a-
                        // guess contract as the pre-check above, now over the run
                        // branch's state AFTER this call's own mutation.
                        for orig in &still_pending {
                            if let Some(sha) =
                                git_step(w.find_landed_by_patch_id(orig, self.run_base_env()))?
                            {
                                landed_map.insert(orig.clone(), sha);
                            }
                        }
                    }
                }
            }
        }

        // RULING ITEM 2: "the outcome always carries the FULL landed list from
        // intent" - record the durable confirmation BEFORE returning, then emit
        // exactly the ordered list every entry this call could confirm carries.
        self.record_plan_landed(unit, &landed_map, &shas)?;
        let full_landed: Vec<String> = shas
            .iter()
            .filter_map(|s| landed_map.get(s).cloned())
            .collect();
        Ok(PlanCommitOutcome::Landed(full_landed))
    }

    /// RULING ITEM 1 (`op-u88c4-next-round-plan-commit-landing-is-log-carried-and-
    /// idempotent`): the durable, auditable record of the FULL ordered list of
    /// plan-stage commits `unit`'s worktree intends to land, written on a
    /// `DecisionMade`-shaped record this conductor owns (no new event type) BEFORE
    /// any git mutation - so a crash anywhere after this call leaves a log-carried
    /// trail of exactly what was meant, never only git tree state. Idempotent to
    /// re-record (a later call with a GROWN `shas` simply appends a fresh record);
    /// outcome decisions are driven by [`Self::read_plan_landed`], never by reading
    /// this one back - this exists as the durable intent trail itself.
    fn record_plan_intent(&self, unit: &str, shas: &[String]) -> Result<(), Error> {
        self.emit(
            contextgraph::TYPE_DECISION_MADE,
            json!({
                "id": format!("plan-intent:{unit}"),
                "summary": format!(
                    "plan-stage commit landing intent for {unit}: {} commit(s) queued to land \
                     on the run branch, oldest-first: {}",
                    shas.len(),
                    shas.join(", ")
                ),
                "governs": [],
                "unit": unit,
                "shas": shas,
            }),
        )
    }

    /// RULING ITEM 2: the durable record of what `unit`'s plan-stage commits have
    /// ACTUALLY landed on the run branch so far, keyed by each ORIGINAL commit's own
    /// sha (the producer worktree's identity, stable across resumes) to the real
    /// run-branch commit that carries its content - "resume compares against
    /// intent, not against nothing new". Scans the CURRENT run's stream
    /// ([`crate::run::current_run`]) for the `DecisionMade`-shaped `plan-landed:
    /// <unit>` record and keeps only the LATEST one (a later call's confirmation
    /// simply supersedes an earlier, smaller map) - the same latest-position-wins
    /// idiom every other log-derived state in this file already reads by.
    fn read_plan_landed(&self, unit: &str) -> Result<HashMap<String, String>, Error> {
        let events = self.read_current_run()?;
        let id = format!("plan-landed:{unit}");
        let mut map = HashMap::new();
        for e in events
            .iter()
            .filter(|e| e.type_ == contextgraph::TYPE_DECISION_MADE)
        {
            let Ok(v) = serde_json::from_slice::<Value>(&e.data) else {
                continue;
            };
            if v.get("id").and_then(Value::as_str) != Some(id.as_str()) {
                continue;
            }
            if let Some(arr) = v.get("landed").and_then(Value::as_array) {
                map.clear();
                for entry in arr {
                    if let (Some(o), Some(l)) = (
                        entry.get("sha").and_then(Value::as_str),
                        entry.get("landed_sha").and_then(Value::as_str),
                    ) {
                        map.insert(o.to_string(), l.to_string());
                    }
                }
            }
        }
        Ok(map)
    }

    /// Write this call's confirmed `landed_map` (a subset, possibly all, of `shas`)
    /// as the new `plan-landed:<unit>` record [`Self::read_plan_landed`] reads back
    /// on a resumed call - BEFORE this call's own `PlanCommitOutcome` is even
    /// returned to the caller, let alone before the caller's `UnitIntegrated` emit,
    /// so a crash immediately after this write still leaves the confirmation
    /// durable. Ordered by `shas` (the intent order), not map iteration order.
    fn record_plan_landed(
        &self,
        unit: &str,
        landed_map: &HashMap<String, String>,
        shas: &[String],
    ) -> Result<(), Error> {
        let landed: Vec<Value> = shas
            .iter()
            .filter_map(|s| {
                landed_map
                    .get(s)
                    .map(|l| json!({"sha": s, "landed_sha": l}))
            })
            .collect();
        self.emit(
            contextgraph::TYPE_DECISION_MADE,
            json!({
                "id": format!("plan-landed:{unit}"),
                "summary": format!(
                    "plan-stage commit landing confirmed for {unit}: {}/{} intended commit(s) \
                     landed",
                    landed.len(),
                    shas.len()
                ),
                "governs": [],
                "unit": unit,
                "landed": landed,
            }),
        )
    }

    /// The registered regenerate rule matching `path` (spec 88, criterion 1), via the SAME
    /// glob authority [`Gate::inputs`](crate::config::Gate::inputs) matches against - or
    /// `None` when no rule's `paths` matches, i.e. `path` must be resolved by a real edit.
    fn regenerate_rule_for(&self, path: &str) -> Option<&RegenerateRule> {
        self.cfg
            .workflow
            .regenerate
            .iter()
            .find(|r| r.paths.iter().any(|p| glob_matches(p, path)))
    }

    /// Run a registered regeneration command inside a unit's worktree, routed through the
    /// SAME [`gate::Runner`] interface ([`Self::deps`]`.gates`) every OTHER command execution in
    /// this crate answers to - never a second, un-injected `std::process::Command` shell-out
    /// (a Clean-Architecture/DI violation on its own: one mutation authority per concern,
    /// never a parallel implementation reconciled after the fact). Fixed for
    /// arch-u88c1-regenerate-bypasses-runner-port-and-build-budget: the raw shell-out this
    /// superseded called neither the injected interface nor [`Self::build_budget`], so a
    /// `regenerate:` rule's command (this diff's own `.rigger/workflow.yml` registers a full
    /// `cargo test` recompile) ran completely outside `build.max_concurrent`, the one
    /// authority spec 65 established to bound concurrent cargo/rustc load - letting
    /// concurrent conflict resolutions across sibling units each stack an unbudgeted build
    /// alongside every budgeted gate build.
    ///
    /// [`gate::Runner::run`] acquires the machine-wide budget slot ITSELF (held for exactly
    /// its own duration), so this needs no separate `self.build_budget()` call around it -
    /// threading `&self.build_budget()` straight into the same call this fn already makes is
    /// the ONE gating point, exactly like every gate-build call site
    /// ([`Self::run_gates`], [`Self::run_deferred_gates`]). The SAME per-unit `target`/
    /// `build_cache_dir`/`build_cache_guard`/`store_fence` signals [`Self::run_gates`]
    /// derives for a gate running in this exact worktree `dir` (Gap 19, spec 70 criterion 3)
    /// give this command the identical site cache, which a declared `{build_cache}` resolves
    /// to, and store fence, so a regenerate build shares its unit's gate cache and never walks
    /// into the live event store. A failed guard probe is returned as the [`probe_fault_halt`] `Err`, not
    /// as this command's own failure, so it ends the step as a halt (spec 121 criterion 19). A
    /// pass answers its run's note ([`gate::GateResult::note`]), which the regeneration commit's
    /// row records ([`Self::record_regenerate_commit`]).
    fn run_regenerate_command(&self, dir: &str, run: &str) -> Result<String, Error> {
        let target = crate::worktree::unit_cache_sibling(dir).unwrap_or_default();
        let gate_scratch =
            crate::worktree::unit_sibling(dir, crate::worktree::UNIT_GATE_SCRATCH_PREFIX)
                .unwrap_or_default();
        let (build_cache_dir, build_cache_guard) = if target.is_empty() {
            self.shared_build_cache_paths()
        } else {
            (String::new(), String::new())
        };
        let store_fence = crate::worktree::review_fence_sibling(dir).unwrap_or_default();
        let build_env = self.build_env()?;
        let budget = self.build_budget();
        let g = Gate {
            id: "regenerate".to_string(),
            run: run.to_string(),
            kind: gate::Kind::Core,
            autonomy: gate::Autonomy::Manual,
            history: Vec::new(),
        };
        let res = self
            .deps
            .gates
            .run(
                &g,
                dir,
                &target,
                &gate_scratch,
                &build_cache_dir,
                &build_cache_guard,
                &store_fence,
                &build_env,
                &budget,
            )
            .map_err(probe_fault_halt)?;
        if !res.pass {
            return Err(Error(format!(
                "regenerate command {run:?} failed:\n{}{}",
                res.note, res.evidence
            )));
        }
        Ok(res.note)
    }

    /// Resolve conflicting paths CONFINED to registered regenerable rules (spec 88,
    /// criterion 1): run each DISTINCT matching command once in the worktree - a rule's
    /// command may cover several of the conflicting paths - then commit the regenerated,
    /// now-conflict-free tree, completing the merge with NO implementer spawn at all.
    /// `paths` must already be verified (by the caller) to be entirely regenerable. Returns
    /// the regeneration commit's sha (round 4, TABLE row 3's after-record content) - the
    /// CURRENT worktree HEAD when the regenerated tree was already identical to what was
    /// staged (nothing NEW to commit, `u88c1-nothing-to-commit-guard-justified`'s established
    /// idempotent no-op), never an empty sentinel: that HEAD already IS the regenerate
    /// commit, whether this call just made it or an earlier one did, so the caller's
    /// [`Self::record_regenerate_commit`] durably records the SAME real sha either way. Round
    /// 4's own fix (its previous "" contract silently and PERMANENTLY lost row 3's after-
    /// record on exactly the resume this idempotent no-op exists to make safe: a crash right
    /// after this call's real mutation but before that record left the durable regenerate-
    /// pending marker un-cleared, so a resumed call re-enters here, finds nothing new to
    /// commit, and - under the old "" contract - never re-recorded the after-record for the
    /// mutation that already, genuinely happened). Beside the sha it answers the commands' notes,
    /// in the order they ran ([`Self::run_regenerate_command`]).
    fn regenerate_conflicted_paths(
        &self,
        wt: &Worktree,
        unit: &str,
        paths: &[String],
    ) -> Result<(String, String), Error> {
        let mut commands: Vec<&str> = Vec::new();
        for p in paths {
            if let Some(rule) = self.regenerate_rule_for(p) {
                if !commands.contains(&rule.run.as_str()) {
                    commands.push(&rule.run);
                }
            }
        }
        let mut notes = String::new();
        for cmd in commands {
            notes.push_str(&self.run_regenerate_command(&wt.dir, cmd)?);
        }
        let committed = on_regenerable_paths(git_step(wt.commit_checkpoint(&format!(
            "rigger: regenerate conflicting artifacts for {unit}"
        ))))?;
        if committed.is_empty() {
            Ok((worktree::head_sha_of(&wt.dir), notes))
        } else {
            Ok((committed, notes))
        }
    }

    /// Round 5 fix for sdet-u88c1r4-pending-landing-hides-owed-regeneration: the shared
    /// catch-up mutation a resumed [`Self::integrate_and_emit`] call runs when it discovers
    /// row 4 (landing) is ALREADY closed - by either of its own two recovery sub-paths,
    /// the [`pending_landing`](RunCtx::pending_landing) lookup returning `None` (an earlier attempt's land AND its own
    /// after-record both completed) or returning `Some` (the land completed for real but only
    /// its after-record was still open, now finished by the caller just before this runs) -
    /// while [`Self::regenerate_pending_for`] still names paths nobody ever regenerated for
    /// real. An ordinary regenerate-command failure (or a store failure on its own after-
    /// record) right after an otherwise-successful land is enough to reach here, no crash
    /// required: both recovery sub-paths used to treat "row 4 closed" as "fully integrated,"
    /// mirroring only the merge/land loop's OWN post-land owed-check (`conductor.rs` around
    /// the loop's `Ready(c)` arm) rather than ALSO running it here - so the durable
    /// `conflict_regenerate_pending` marker sat orphaned and the `accept_incoming` placeholder
    /// content shipped permanently. Mirrors that same loop check exactly (regenerate, record,
    /// clear) but does NOT land the resulting commit itself - the caller must still let the
    /// ordinary merge/land loop run once more (trivially, a fast-forward) to land it for real.
    /// The episode tag
    /// (`record_regenerate_commit`'s pairing key with the ORIGINAL `record_regenerate_pending`
    /// before-record) can never be recovered here - the pending map holds only paths, not the
    /// episode string that produced them, and by construction this call is reached only from
    /// a DIFFERENT, later invocation than the one that wrote it - so a fresh tag scoped to
    /// this catch-up's own real regenerate commit (guaranteed unique; a repeated idempotent
    /// no-op naturally reuses the same sha and so the same, correctly-deduplicated tag) is
    /// used instead of trying to reconstruct a value this call structurally cannot know.
    /// Returns whether anything was actually owed (and thus regenerated) so the caller can
    /// decide whether anything is left to land.
    fn catch_up_owed_regeneration(
        &self,
        wt: &Worktree,
        unit: &str,
        attempt: u32,
    ) -> Result<bool, Error> {
        let owed = self.regenerate_pending_for(unit, attempt);
        if owed.is_empty() {
            return Ok(false);
        }
        self.regenerate_and_record(wt, unit, attempt, &owed, |sha| format!("resume-{sha}"))?;
        Ok(true)
    }

    /// The ONE regenerate / record / clear sequence every conflict-regeneration path runs:
    /// regenerate `paths` in `wt`, record the resulting commit under the episode tag `tag`
    /// derives from its sha (pairing it with its `record_regenerate_pending` before-record),
    /// then clear the LIVE (in-process) pending entry. Without that clear
    /// `regenerate_pending_for` would keep reporting the same paths owed forever THIS process
    /// (the durable log marker itself is deliberately never retracted - re-running the
    /// regenerate command on an already-regenerated, unchanged tree is an established
    /// idempotent no-op, see `u88c1-nothing-to-commit-guard-justified`), spinning
    /// `integrate_and_emit`'s own loop forever on a `Merged` outcome that never stops looking
    /// "owed".
    fn regenerate_and_record(
        &self,
        wt: &Worktree,
        unit: &str,
        attempt: u32,
        paths: &[String],
        tag: impl FnOnce(&str) -> String,
    ) -> Result<(), Error> {
        let (regen_sha, note) = self.regenerate_conflicted_paths(wt, unit, paths)?;
        self.record_regenerate_commit(unit, attempt, &tag(&regen_sha), &regen_sha, &note)?;
        clear_attempt(&self.conflict_regenerate_pending, unit, attempt);
        Ok(())
    }

    /// The regenerable paths recorded so far (durably, [`STATUS_INTEGRATE_CONFLICT_REGEN`])
    /// for `unit`'s conflict-resolution episode at `attempt` - see
    /// [`conflict_regenerate_pending_from_log`] and [`RunCtx::conflict_regenerate_pending`].
    fn regenerate_pending_for(&self, unit: &str, attempt: u32) -> Vec<String> {
        cached(
            &self.conflict_regenerate_pending,
            &conflict_regenerate_key(unit, attempt),
        )
        .unwrap_or_default()
    }

    /// [`Self::regenerate_pending_for`] unioned with `fresh` (this round's own regenerable
    /// partition) - the full set [`Self::regenerate_conflicted_paths`] must cover once a
    /// mixed conflict's source side finally clears, so a path a PRIOR round staged (whose
    /// real regeneration was deferred because a LATER round's own partition no longer sees
    /// it as unmerged) is never dropped.
    fn union_regenerate_pending(&self, unit: &str, attempt: u32, fresh: &[String]) -> Vec<String> {
        let mut all = self.regenerate_pending_for(unit, attempt);
        for p in fresh {
            if !all.iter().any(|q| q == p) {
                all.push(p.clone());
            }
        }
        all
    }

    /// Durably record (spec 88, criterion 1 round 2; round 4 TABLE row 3's before-record,
    /// "the regenerate-pending set") that `paths` still owe a REAL regeneration for `unit`'s
    /// episode at `attempt`, keyed by the caller's `episode` tag so a replayed step never
    /// re-emits it (spec 04, criterion 4) yet a genuinely new episode's paths still get their
    /// own entry. `episode` distinguishes the two DISTINCT callers so their keys can never
    /// collide even when their numeric counters coincide: the mixed-conflict branch (round 2)
    /// passes its `retry` counter verbatim (`"{retry}"` - the pre-existing, byte-identical key
    /// shape `sdet-u88c1r3-gap8-crosscall-dedup`'s test already pins), where this is ALSO row
    /// 2's before-record - the paths are about to be placeholder-staged via
    /// [`Worktree::accept_incoming`] before a real regeneration can run, and no separate row-3
    /// write is needed at regeneration time since it is the identical obligation. The
    /// confined-to-regenerable branch (round 4, closing a gap the mixed branch alone used to
    /// cover: this path never recorded the obligation at all before running the regeneration
    /// command, relying solely on `conflicting_paths()` staying non-empty until the real
    /// commit lands - true, but round 4's ruling wants the same explicit record either way)
    /// passes `"confined{pass}"` - a disjoint literal prefix, so its own per-pass counter can
    /// never alias the mixed branch's per-retry counter for the same unit+attempt. Rides the
    /// existing `TYPE_UNIT_STATUS` vocabulary ([`STATUS_INTEGRATE_CONFLICT_REGEN`], fold-
    /// neutral - `ledger::Status::parse` rejects it) - no new event type, mirroring spec 12
    /// unit 4's `STATUS_COMPENSATION_QUEUED` precedent. Fixes
    /// adv-u88c1r1-crash-resume-permanently-skips-regeneration: called BEFORE the mutation
    /// that can fail (the mixed branch's `accept_incoming`, or the confined branch's
    /// regeneration command itself), so the marker is on the log even if this process crashes
    /// before the real regeneration commit ever runs - a fresh process's
    /// [`Self::regenerate_pending_for`] then still finds it.
    fn record_regenerate_pending(
        &self,
        unit: &str,
        attempt: u32,
        episode: &str,
        paths: &[String],
    ) -> Result<(), Error> {
        if paths.is_empty() {
            return Ok(());
        }
        {
            let mut live = self.conflict_regenerate_pending.lock().unwrap();
            let entry = live
                .entry(conflict_regenerate_key(unit, attempt))
                .or_default();
            for p in paths {
                if !entry.iter().any(|q| q == p) {
                    entry.push(p.clone());
                }
            }
        }
        self.record_integrate_row(
            &format!("{unit}/conflict-regen#{attempt}~{episode}"),
            STATUS_INTEGRATE_CONFLICT_REGEN,
            unit,
            attempt,
            json!({"regenerate": paths.join(",")}),
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 2's after-record, "staged") that
    /// `paths` finished [`Worktree::accept_incoming`] placeholder-staging for `unit`'s mixed-
    /// conflict episode at `attempt`/`retry` - the mutation the row's before-record
    /// ([`Self::record_regenerate_pending`], already durable by construction before this runs)
    /// brackets. Keyed identically to that before-record's episode tag so the pair is
    /// unambiguously one row's before/after, idempotent across a resume exactly like every
    /// other keyed emit here.
    fn record_placeholder_staged(
        &self,
        unit: &str,
        attempt: u32,
        retry: u32,
        paths: &[String],
    ) -> Result<(), Error> {
        self.record_integrate_row(
            &format!("{unit}/placeholder-staged#{attempt}~{retry}"),
            STATUS_INTEGRATE_PLACEHOLDER_STAGED,
            unit,
            attempt,
            json!({"staged": paths.join(",")}),
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 3's after-record, "the
    /// regeneration commit sha") that the real regeneration for `unit`'s episode at
    /// `attempt`/`episode` landed as `sha` on the unit's own branch - the mutation
    /// [`Self::record_regenerate_pending`]'s before-record (same `episode` tag) brackets.
    /// [`Self::regenerate_conflicted_paths`] never returns an empty sha (round 4's own fix:
    /// it falls back to the current worktree HEAD when there was nothing NEW to commit,
    /// since that HEAD already IS the regenerate commit either way) - the empty-sha guard
    /// below is kept purely defensive, never expected to fire in real operation. The row carries
    /// the regenerate commands' `note`, when they gave one.
    fn record_regenerate_commit(
        &self,
        unit: &str,
        attempt: u32,
        episode: &str,
        sha: &str,
        note: &str,
    ) -> Result<(), Error> {
        if sha.is_empty() {
            return Ok(());
        }
        let mut evidence = json!({"sha": sha});
        if !note.is_empty() {
            evidence["note"] = json!(note);
        }
        self.record_integrate_row(
            &format!("{unit}/regenerate-commit#{attempt}~{episode}"),
            STATUS_INTEGRATE_REGENERATE_COMMIT,
            unit,
            attempt,
            evidence,
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 1's before-record, "the
    /// conflicting path list" - i.e. the merge about to be attempted, whose outcome names that
    /// list when it conflicts) that `unit` is about to merge the run branch's tip `run_tip`
    /// into its own worktree, at `attempt`/`pass` (`pass` counts EVERY loop iteration of
    /// `integrate_and_emit`'s merge-attempt loop for this call, so a confined-regenerate or
    /// owed-regenerate loop-back gets its own fresh pass and record, never reusing a stale
    /// one). Brackets [`Worktree::merge_into_worktree`]; the after-record is
    /// [`Self::record_merge_outcome`].
    fn record_merge_attempt(
        &self,
        unit: &str,
        attempt: u32,
        pass: u32,
        run_tip: &str,
    ) -> Result<(), Error> {
        self.record_integrate_row(
            &format!("{unit}/merge-attempt#{attempt}~{pass}"),
            STATUS_INTEGRATE_MERGE_ATTEMPT,
            unit,
            attempt,
            json!({"run_tip": run_tip}),
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 1's after-record, "merge-in-
    /// progress outcome (conflicts or clean)") the result of the [`Worktree::merge_into_worktree`]
    /// call [`Self::record_merge_attempt`] bracketed for `unit`'s `attempt`/`pass`: `conflicts`
    /// is empty for a clean/ready outcome, or names the conflicting paths.
    fn record_merge_outcome(
        &self,
        unit: &str,
        attempt: u32,
        pass: u32,
        conflicts: &[String],
    ) -> Result<(), Error> {
        let evidence = if conflicts.is_empty() {
            json!({"outcome": "clean"})
        } else {
            json!({"outcome": "conflict", "paths": conflicts.join(",")})
        };
        self.record_integrate_row(
            &format!("{unit}/merge-outcome#{attempt}~{pass}"),
            STATUS_INTEGRATE_MERGE_OUTCOME,
            unit,
            attempt,
            evidence,
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 4's before-record, "the landing
    /// intent (unit tip, run tip)") that `unit` is about to land `unit_tip` (its own,
    /// already-resolved-and-committed branch head) onto the run branch currently at `run_tip`,
    /// at `attempt`/`pass`. Brackets [`Worktree::land`]; the after-record is
    /// [`Self::record_landed`].
    fn record_landing_intent(
        &self,
        unit: &str,
        attempt: u32,
        pass: u32,
        unit_tip: &str,
        run_tip: &str,
    ) -> Result<(), Error> {
        self.record_integrate_row(
            &format!("{unit}/landing-intent#{attempt}~{pass}"),
            STATUS_INTEGRATE_LANDING_INTENT,
            unit,
            attempt,
            json!({"unit_tip": unit_tip, "run_tip": run_tip}),
        )
    }

    /// Durably record (spec 88, criterion 1 round 4, TABLE row 4's after-record, "the landed
    /// sha") that `sha` landed on the run branch for `unit`'s `attempt`/`pass` - the mutation
    /// [`Self::record_landing_intent`]'s before-record brackets. `pre_merge` (spec 103,
    /// criterion 3) is the run branch's tip BEFORE this landing - the SAME value the paired
    /// `integrate-landing-intent` recorded as `run_tip` - carried here too so a LATER resume,
    /// after the `pending_landing` lookup has stopped seeing this landing (matched, no longer
    /// pending), can still recover both the landed sha AND the pre-landing tip from this row
    /// alone via [`landed`](RunCtx::landed), never from live process state. The live
    /// [`landed`](RunCtx::landed) entry is updated in the same step, so this process reads the
    /// landing exactly as a resumed one folds it from the log.
    fn record_landed(
        &self,
        unit: &str,
        attempt: u32,
        pass: u32,
        sha: &str,
        pre_merge: &str,
    ) -> Result<(), Error> {
        self.record_integrate_row(
            &format!("{unit}/landed#{attempt}~{pass}"),
            STATUS_INTEGRATE_LANDED,
            unit,
            attempt,
            json!({"sha": sha, "pre_merge": pre_merge}),
        )?;
        self.landed.lock().unwrap().insert(
            conflict_regenerate_key(unit, attempt),
            (pass, sha.to_string(), pre_merge.to_string()),
        );
        Ok(())
    }

    /// The ONE place that decides the `(commit, pre_merge)` `unit`'s `attempt` integrates at:
    /// the commit `UnitIntegrated` records, the post-merge re-gate covers and a red re-gate
    /// rolls back to `pre_merge` from. `merged`/`merged_from` are what the merge loop's final
    /// pass produced; when that pass landed something they stand. When it merged nothing new
    /// (`merged` empty: the follow-up pass after an owed regeneration whose tree the
    /// resolver's own commit already carried, or a resumed catch-up's), the attempt's latest
    /// recorded landing ([`landed`](RunCtx::landed)) is what the unit landed at, never an
    /// empty commit that reads as a unit that landed nothing. An attempt with no landing at
    /// all keeps the empty commit: a stage with nothing to land.
    ///
    /// The fallback's `pre_merge` is safe to roll back to: an empty pass means the worktree's
    /// HEAD equals the run branch's tip ([`Worktree::merge_into_worktree`]), so nothing landed
    /// after the recorded landing, and a reset to its `pre_merge` undoes this unit alone. A
    /// sibling that landed while the lock was dropped for the regeneration makes that pass
    /// merge its tip, a non-empty commit that lands and stands.
    fn landed_at(
        &self,
        unit: &str,
        attempt: u32,
        merged: String,
        merged_from: String,
    ) -> (String, String) {
        if !merged.is_empty() {
            return (merged, merged_from);
        }
        match cached(&self.landed, &conflict_regenerate_key(unit, attempt)) {
            Some((_, sha, pre_merge)) => (sha, pre_merge),
            None => (merged, merged_from),
        }
    }

    /// The ONE mutation authority every spec 88 criterion 1 round 4 TABLE row-record above
    /// funnels through: a `TYPE_UNIT_STATUS` marker keyed for idempotent replay
    /// ([`Self::emit_keyed`]), carrying `status` (which of the six fold-neutral row tokens this
    /// is) and `evidence` (the row-specific payload). Factored out once the six near-identical
    /// wrappers made the shared envelope a real duplication cluster - one shared composer,
    /// never six parallel
    /// copies of the same `emit_keyed(..., json!({"id":..,"status":..,"attempt":..,
    /// "evidence":..}))` shape (mirrors [`Self::record_regenerate_pending`]'s own pre-existing
    /// key/status/evidence envelope, which now composes the same way).
    fn record_integrate_row(
        &self,
        key: &str,
        status: &str,
        unit: &str,
        attempt: u32,
        evidence: Value,
    ) -> Result<(), Error> {
        self.emit_keyed(
            key,
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": unit,
                "status": status,
                "attempt": attempt,
                "evidence": evidence,
            }),
        )
    }

    /// Issue ONE implementer spawn to resolve an integrate-conflict's SOURCE paths (spec 88,
    /// criterion 1). Charges NO remediation attempt: it reuses the SAME `attempt` a
    /// [`spawn_retry_id`] `~retry{n}` suffix, never [`safety::remediate`]'s bump - mirroring
    /// [`Self::run_reviewer`]'s identical free-respawn pattern for a degenerate reviewer
    /// result (spec 07), the established precedent for "infrastructure, not a defect" in
    /// this loop. `refused` carries the refusal a re-run after the emit guard refused the
    /// previous round's record puts after the prompt ([`rerun_once_on_refusal`]).
    ///
    /// Operator ruling op-u88c1-round-1-conflict-resolution-is-a-parked-spawn-not-an-inline-
    /// loop (round 1 REJECT): the caller ([`Self::integrate_and_emit`]) drops `integrate_mu`
    /// BEFORE calling this - never held across it - so a park propagates with no lock held at
    /// all, and a real (non-parked) result never blocks a sibling's concurrent integration
    /// behind an open-ended agent turnaround.
    ///
    /// RESUME BY SESSION (spec 105): only a marked error returns `Err` - a park, an emit
    /// refusal [`rerun_once_on_refusal`] re-runs, or a store fault ([`is_store_fault`]): a store
    /// read failing before the round launched, returned as a [`spawn_crash`] the integrate door
    /// retries under the infra limit, so it spends no round and blocks nothing. An unmarked error
    /// of a launched spawn, from a live session or answered from the log, spends the round like
    /// one that resolved nothing: the caller re-merges and, still conflicting, moves to the next
    /// `~retry` with no attempt charged, blocking past [`CONFLICT_RESOLVE_BOUND`].
    fn spawn_conflict_resolution_implementer(
        &self,
        st: &Stage,
        wt: &Worktree,
        attempt: u32,
        retry: u32,
        source: &[String],
        refused: &RefusedRecord,
    ) -> Result<(), Error> {
        let id = spawn_retry_id(&st.name, ROLE_IMPLEMENTER, attempt, retry);
        let agent_def = self.stage_agent(st, "agent", &st.agent, attempt)?;
        if self.agent_isolated(&st.agent) {
            self.assert_isolated_cwd("implementer", &st.agent, &wt.dir)
                .map_err(|refused| infra_fault(refused.0))?;
        }
        let site = self.spawn_env(
            &self.build_env()?,
            &wt.dir,
            crate::worktree::UNIT_CACHE_PREFIX,
        );
        let prompt = conflict_resolution_prompt(&st.name, source);
        let prompt = refused.task(&prompt);
        let emit = |t: &str, v: Value| {
            self.emit_agent(
                t,
                v,
                &[
                    (contextgraph::META_ACTOR, st.agent.as_str()),
                    (META_SPAWN, id.as_str()),
                ],
            )
        };
        let spawned = self.deps.driver.spawn(
            &agent_def,
            &prompt,
            &SpawnOpts {
                system_prompt: self.build_system_prompt(&agent_def),
                dir: wt.dir.clone(),
                isolation: true,
                parallel: false,
                blast_radius: source.to_vec(),
                id: id.clone(),
                unit: st.name.clone(),
                stage: st.name.clone(),
                title: format!("resolve integrate conflict: {}", st.name),
                attempt,
                run_id: self.run_id.clone(),
                env: site.vars,
                build_cache: site.cache,
                reviews: Vec::new(),
                settings_json: String::new(),
                resumed_from: String::new(),
                resume_task: String::new(),
                // The resolver concludes the merge, as its task asks, and the checkpoint after it
                // commits this tree onto the unit's branch once the session ends, so the session
                // is asked before it stops whether the merge is still unfinished or that commit
                // would be refused.
                tree_duty: TreeDuty::Checkpoint {
                    branch: wt.branch.clone(),
                },
                ..SpawnOpts::new(self.spawn_host())
            },
            &emit,
        );
        // The merge the caller re-attempts, never this round's outcome, decides what follows.
        match spawned {
            Err(e) if is_parked_or_refused(&e) => Err(e),
            Err(e) if is_store_fault(&e) => Err(spawn_crash_of(&st.name, "conflict resolver", &e)),
            _ => Ok(()),
        }
    }

    /// Build the SYSTEM prompt the conductor threads into every spawn: the agent's
    /// PERSONA (its role - the markdown body of its definition) followed by the built-in
    /// layer (the communication discipline among it) and the operator layer
    /// (`cfg.instructions`), exactly as [`crate::instructions::compose`] prints them, with
    /// nothing appended. Every conductor spawn site builds the system prompt here, so BOTH
    /// drivers (the cli `--system-prompt-file`, the workflow shim's `options.systemPrompt`)
    /// receive an identical prompt and cannot diverge.
    fn build_system_prompt(&self, agent: &AgentDef) -> String {
        crate::instructions::compose(&agent.prompt, &self.cfg.instructions)
    }

    /// The grounding QUERY for a stage. A normal unit grounds on its `coverage` (now
    /// the real criterion text), falling back to its name when it has none. A PLANNER
    /// (`produces`) stage must NOT ground on its `coverage` label (the `coverage:
    /// required` bug grep-matched the word "required" in LICENSE): it decomposes the
    /// WHOLE spec, so it grounds on the spec's acceptance criteria, joined into one
    /// query. With no criteria a producer falls back to its name. This is the single
    /// source of the query, so `grounded_seed` and `build_prompt_with_failure` ground
    /// the same way.
    fn ground_query(&self, st: &Stage) -> String {
        if is_producer(st) {
            if !self.deps.criteria.is_empty() {
                return self.deps.criteria.join(" ");
            }
            return st.name.clone();
        }
        if st.coverage.is_empty() {
            st.name.clone()
        } else {
            st.coverage.clone()
        }
    }

    /// The implementer agent id the conductor assigns each baseline unit: the fan-out
    /// implement template's `agent` (read from the ORIGINAL workflow, since the template
    /// is removed from the live `stages` once expanded). The planner is told this id so
    /// its refinements assign the same implementer. Empty when there is no template.
    fn implementer_agent(&self) -> String {
        self.template_shape().agent
    }

    /// The planner's refine protocol, with the run's acceptance criteria, the implementer agent id,
    /// the agent ids of a unit the fan-out template shapes and the models the spawn host offers
    /// filled in. Empty for a non-producer stage.
    fn plan_protocol(&self, st: &Stage) -> String {
        if !is_producer(st) {
            return String::new();
        }
        let unit_agents = self.cfg.workflow.unit_agent_ids(&self.template_shape());
        format!(
            "\n\n{}\n",
            render_plan_protocol(
                &self.implementer_agent(),
                &unit_agents,
                self.deps.spawn_host.offered.as_deref(),
                &self.deps.criteria,
            )
        )
    }

    /// The unit's TWO-VIEW blast radius (spec 16 unit 3, architecture 5.5.1): computed from the
    /// grounder over the unit's grounding query. The
    /// `.safe`-superset view is what every SAFETY consumer keys on: `run_wave` and
    /// `route_review_tier` (spec 16 unit 3), plus rule-6 conflict detection
    /// (`dag_unit_blast_radii`) (spec 17 unit 3, 3b) - over-inclusion is the safe error (a
    /// missed reference could co-schedule two conflicting units or route a wide/high-risk
    /// change to the light panel). The `.safe` view is the `BlastRadiusComputed` audit's
    /// payload; the audit's `precise` is instead the actual prompt SEED
    /// ([`grounded_seed`](Self::grounded_seed)), because this radius's `.precise` - the
    /// structural rank, definers then referencers - DIVERGES from the seed (the grounder's
    /// `seed`, whose tail is the text match) (spec 17, 4b), so `record_blast_radius` records the seed the agent actually saw and
    /// `.precise` here has no production reader. `grounded_seed` stays the cheap `seed` path so the
    /// many per-unit / per-reviewer seed calls never pay for the uncapped safe walk. With no grounder
    /// configured this is the empty fail-safe (`BlastRadius::default()`). On the symbols-INACTIVE
    /// path the default [`Grounder::blast_radius`] returns every `ground` hit's file as BOTH views,
    /// so `.safe == .precise ==` the seed.
    ///
    /// Spec 29c criterion 2: when a unified graph is injected, the two views are re-derived as TWO
    /// confidence-tier filters ([`confidence_tier_radius`]) over the subgraph seeded from the
    /// grounder's structural view - `.precise` becomes the EXTRACTED sub-graph and `.safe` is
    /// UNIONED with the grounder's own safe view so it only ever WIDENS (addendum 2.4). A criterion
    /// naming no code keeps the empty radius. With no graph the grounder radius is returned
    /// verbatim (the fallback above).
    fn grounded_blast_radius(&self, st: &Stage) -> BlastRadius {
        self.grounded_blast_radius_stamped(st, None).radius
    }

    /// [`grounded_blast_radius`](Self::grounded_blast_radius) with the provenance stamp of the
    /// grounder read that grounded it ([`Grounder::blast_radius_stamped`]), which
    /// [`record_blast_radius`](Self::record_blast_radius) records, of `unit_tree`: the worktree
    /// the unit works in when it has one, else the checkout the run lands on.
    fn grounded_blast_radius_stamped(&self, st: &Stage, unit_tree: Option<&Path>) -> StampedRadius {
        self.grounded_blast_radius_at(st, unit_tree, BLAST_RADIUS_GRAPH_DEPTH)
    }

    /// [`grounded_blast_radius`](Self::grounded_blast_radius) with the graph arm expanding the seed
    /// `depth` hops; production passes [`BLAST_RADIUS_GRAPH_DEPTH`] alone. Depth 0 expands nothing:
    /// the radius is the seed, the named code's files.
    ///
    /// The grounder and the graph read ONE open of the head ([`OpenGraph::head`]): a store
    /// advanced between two opens would otherwise record a radius whose graph part describes
    /// another tree than its seed and its stamp. A unit's open compares the head with the unit's
    /// own worktree ([`OpenGraph::head_in`]), so the radius describes what the unit has built so
    /// far; with no context the grounder reads its own worktree.
    fn grounded_blast_radius_at(
        &self,
        st: &Stage,
        unit_tree: Option<&Path>,
        depth: i64,
    ) -> StampedRadius {
        let Some(grounder) = self.deps.grounder else {
            return StampedRadius::default();
        };
        let query = self.ground_query(st);
        let Some(context) = self.deps.context else {
            return grounder.blast_radius_stamped(&query);
        };
        let head = match unit_tree {
            Some(tree) => context.head_in(tree),
            None => context.head(),
        };
        let StampedRadius {
            seed,
            radius: base,
            stamp,
        } = grounder.blast_radius_stamped_over(head.as_ref().map_err(String::as_str), &query);
        let radius = match &head {
            Ok(head) => self.graph_tiered(context, head, base, depth),
            Err(_) => base,
        };
        StampedRadius {
            seed,
            radius,
            stamp,
        }
    }

    /// The grounder's radius `base` re-derived through the unified graph `context` composes over
    /// `head`, the open that grounded `base`, by its confidence tiers, expanding its structural
    /// seed `depth` hops.
    fn graph_tiered(
        &self,
        context: &dyn OpenGraph,
        head: &rigger_domain::code_view::Head,
        base: BlastRadius,
        depth: i64,
    ) -> BlastRadius {
        // Spec 29c criterion 2: when the unified graph is present, the two-view radius is TWO
        // confidence-tier filters over the ONE subgraph (addendum 6.2) - [`confidence_tier_radius`].
        // The subgraph is seeded from the grounder's own STRUCTURAL view - the files the code a
        // criterion names resolves to - never from the prompt seed, whose whole-text match would let
        // a prose word widen the radius; a criterion naming no code keeps the empty radius.
        // `precise` becomes the EXTRACTED sub-graph (it has no production reader - the audit records
        // `grounded_seed`); `safe` is UNIONED with the grounder's safe view so it can only widen
        // (addendum 2.4). With no graph (or a graph read error) this returns the grounder radius
        // byte-for-byte.
        if base.safe.is_empty() {
            return base;
        }
        let seed = base.precise.clone();
        let sub = match context
            .open_on(head, Default::default())
            .and_then(|graph| graph.subgraph(&seed, depth))
        {
            Ok(sub) => sub,
            Err(_) => return base,
        };
        let tiers = confidence_tier_radius(&sub, &seed);
        let mut safe: BTreeSet<String> = base.safe.into_iter().collect();
        safe.extend(tiers.safe);
        BlastRadius {
            precise: tiers.precise,
            safe: safe.into_iter().collect(),
        }
    }

    /// The stage's PRECISE grounded seed: the grounder's [`Grounder::seed`] of the stage's
    /// grounding query (its `coverage`/name, or the spec criteria for a planner), whole: every file
    /// it seeds reaches the prompt (whose sections render through their capped writers, with an
    /// elision note) and the gate narrowing. For the `symbols` grounder that is the code the criterion
    /// names, resolved to its definition files, before any whole-text match, which never matches
    /// test code. It is the same grounding `build_prompt` seeds the graph
    /// context from, the spawn's `blast_radius` field carries, and the blast-radius-narrowed gate
    /// loop selects on - so the side-car filters peer decisions against exactly the files the agent
    /// was grounded on. The SAFETY consumers do NOT read this precise seed: rule-6 conflict
    /// detection keys off the safe-superset view (spec 17 unit 3, 3b), alongside partitioning and
    /// tier routing. Kept on the cheap `seed` path (NOT the uncapped safe walk)
    /// because it is called per-unit and per-reviewer; unit 3's safe-superset view rides only the
    /// partition / tier / audit / rule-6-conflict consumers via
    /// [`grounded_blast_radius`](Self::grounded_blast_radius). Empty when no grounder is configured
    /// (best-effort but real, not always empty).
    fn grounded_seed(&self, st: &Stage) -> Vec<String> {
        let gr = match self.deps.grounder {
            Some(g) => g,
            None => return Vec::new(),
        };
        gr.seed(&self.ground_query(st))
    }

    /// Record a unit's computed blast radius as a `BlastRadiusComputed` audit event (spec 16 unit
    /// 3, architecture 5.5.9), keyed per unit + `attempt` so a resumed run appends it exactly
    /// once. It rides ONLY when a STRUCTURAL grounder is active - detected by a non-empty stamp
    /// on the radius ([`Grounder::blast_radius_stamped`], from the same read that grounded it),
    /// the same signal that provides the provenance - so a grep /
    /// nop / no-grounder path emits nothing new and stays byte-for-byte unchanged. When
    /// structural, it is emitted on EVERY path INCLUDING the empty-radius fail-safe (the index, and
    /// so the stamp, is present even when a query grounds to nothing), so "why the full panel?" is
    /// always answerable. The payload carries the unit, both views, and the index provenance -
    /// enough to reconstruct the partition and drive the runtime
    /// parallelism-retention metric offline (`metrics::project`). It is pure audit: the
    /// context-graph projector matches no fold arm for it, so it folds to no node/edge idempotently.
    ///
    /// The recorded `precise` is the actual prompt `seed` - the grounder's `seed(query, k)` files
    /// that seed the agent, from the same read as the radius and the stamp - NOT the radius's
    /// `precise` view (spec 17, 4b). The two DIVERGE past the cap:
    /// `grounded_seed`'s fill truncates at k LINES then dedups to distinct files, while the radius's
    /// `precise` is a k-FILE structural rank, so beyond the cap the recorded files would otherwise
    /// name files the prompt was never seeded on. The same `seed` seeds the spawn and is recorded
    /// here (derive-both-from-one-pass), so the audit provenance always matches what the agent saw.
    /// The `safe` view still comes from the two-view `radius`, and
    /// `metrics::project` reads only those - so recording the seed as `precise` does not perturb the
    /// retention metric.
    fn record_blast_radius(
        &self,
        st: &Stage,
        attempt: u32,
        stamped: &StampedRadius,
    ) -> Result<(), Error> {
        let StampedRadius {
            seed,
            radius,
            stamp,
        } = stamped;
        if stamp.is_empty() {
            // Non-structural grounder (or none): no audit, no retention metric - the shipped
            // default path is byte-for-byte unchanged.
            return Ok(());
        }
        self.emit_keyed(
            &format!("{}/blast-radius#{attempt}", st.name),
            TYPE_BLAST_RADIUS_COMPUTED,
            json!({
                "id": st.name,
                "unit": st.name,
                "precise": seed,
                "safe": radius.safe,
                "index_stamp": stamp,
                "partitioned": self.partitions_by_blast(st),
            }),
        )
    }

    fn build_prompt(&self, st: &Stage) -> Result<String, Error> {
        // Every caller of `build_prompt` assembles a NON-implement prompt: the three review tiers
        // (via `build_review_prompt`) and the planner re-spawn (`re_plan`). Spec 36 trims ONLY the
        // implement stage, so `build_prompt` renders the FULL grounding slice - the review tiers and
        // the producer/planner keep the decisions/lessons/findings bulk the implement slice drops.
        self.build_prompt_with_failure(st, &PriorFailure::default(), 0, GroundingSlice::Full)
    }

    /// Build a REVIEW agent's prompt: the grounded base prompt (which already
    /// surfaces, via `graph_context`, the decisions, lessons, AND findings other
    /// reviewers raised about the unit's files) with the gate evidence of the tree in `dir`
    /// ([`Self::review_base_prompt`]), plus the [`review_protocol`] telling this
    /// reviewer to emit each finding it raises as a ReviewFinding attributed to `actor`
    /// (its ROLE token). This is how the three tiers communicate THROUGH the graph: a lens
    /// emits findings, the adversary and adjudicator (which ground after it) read them back
    /// from the graph, and a reviewer who emits its own findings feeds the next tier the
    /// same way; the `by`-carried `actor` also lets the review-quality folds attribute the
    /// finding on the out-of-process path (see [`review_protocol`]). On a later review round
    /// it ends with that round's block ([`ReviewRound::block`]). `packet` is the round's review
    /// packet ([`Self::review_packet`]), read after the gate evidence.
    fn build_review_prompt(
        &self,
        st: &Stage,
        dir: &str,
        actor: &str,
        round: Option<&ReviewRound>,
        packet: &str,
    ) -> Result<String, Error> {
        Ok(format!(
            "{}{}{}",
            self.review_base_prompt(st, dir, packet)?,
            review_protocol(actor, self.reviewer_has_build_cache(dir)?),
            round.map(ReviewRound::block).unwrap_or_default()
        ))
    }

    /// The base every review tier's prompt opens with - the lenses and the adversary through
    /// [`Self::build_review_prompt`], the adjudicator in [`Self::run_adjudicator`]: the grounded
    /// [`Self::build_prompt`] followed by the [`gate_evidence_block`] of the commit the reviewer
    /// judges - the HEAD of `dir`, addressed by the same [`worktree::head_sha_of`] the gates'
    /// digests are ([`Self::run_gates_at`]) - read from this run's log, and the round's review
    /// `packet` ([`Self::review_packet`]): the change that commit makes.
    fn review_base_prompt(&self, st: &Stage, dir: &str, packet: &str) -> Result<String, Error> {
        Ok(format!(
            "{}{}{packet}",
            self.build_prompt(st)?,
            self.review_gate_evidence(st, dir)?
        ))
    }

    /// The [`gate_evidence_block`] of the commit a review tier judges in `dir` - its HEAD,
    /// addressed by the same [`worktree::head_sha_of`] the gates' digests are
    /// ([`Self::run_gates_at`]) - read from this run's log. The one source of the block for a
    /// fresh review prompt ([`Self::review_base_prompt`]) and a resumed one
    /// ([`Self::review_resume_task`]).
    fn review_gate_evidence(&self, st: &Stage, dir: &str) -> Result<String, Error> {
        let commit = crate::worktree::head_sha_of(dir);
        Ok(gate_evidence_block(
            &self.read_current_run()?,
            &st.name,
            &commit,
        ))
    }

    /// Build a stage's prompt. Sections, in order: the first-class prior-failure block
    /// (spec 02 / item 3 + 5; empty on the first attempt, and on a retry it names exactly
    /// the gates that failed with their compact evidence and the adjudicator's rejection
    /// reasoning, so the next attempt addresses the specific failure instead of a blind
    /// re-grounded restart - it leads so "fix exactly these" is read first); the unit's
    /// [`task_block`] (its name and verbatim acceptance criterion, for every non-producer
    /// stage that owns one - implementers and the review tiers alike); the grounding
    /// context; the emit protocol; and, for the producer/planner only, the refine protocol
    /// carrying every criterion. `attempt` is the attempt the prompt is for, which names the
    /// audit record a REQUIRED pattern item asks for ([`audit_id`]).
    fn build_prompt_with_failure(
        &self,
        st: &Stage,
        prior: &PriorFailure,
        attempt: u32,
        slice: GroundingSlice,
    ) -> Result<String, Error> {
        let mut b = String::new();
        b.push_str(&prior.block(&st.name, attempt));
        b.push_str(&task_block(st));
        // Spec 29c criterion 1: structural grounding is ONE seeded traversal over the UNIFIED
        // graph, not a separate structural-grounder call stitched together with a graph read. The
        // grounder still ANSWERS the grounding query and its result SEEDS the traversal (the
        // seeding the spec retains - the grounder resolves the query to the files to start
        // from), but those refs are no longer rendered as a parallel "Relevant locations" block:
        // the code neighborhood now comes from the ONE `graph_context` traversal below, alongside
        // the decisions/findings and design-intent nodes about the SAME files. `grounded_seed`
        // derives the seed from the SAME `seed(query)` pass the spawn's blast
        // radius and audit already use, so the seed is unchanged - only the render collapses from
        // two stitched sources onto the single unified traversal.
        let seed = self.grounded_seed(st);
        b.push_str(&self.graph_context(&seed, slice));
        b.push_str(&emit_protocol());
        // A planner stage carries the refine protocol + the spec's acceptance criteria,
        // so it knows the baseline already exists and refines it, never re-decomposing.
        b.push_str(&self.plan_protocol(st));
        Ok(b)
    }

    /// The unified graph two hops around `seed` - the ONE seeded traversal every grounding
    /// render reads - or `None` with no graph, an empty seed, or a failed read. Its depth is the
    /// prompt render's own, independent of the blast radius's [`BLAST_RADIUS_GRAPH_DEPTH`].
    fn seeded_subgraph(&self, seed: &[String]) -> Option<Graph> {
        match self.deps.context {
            Some(context) if !seed.is_empty() => context
                .open(Default::default())
                .and_then(|graph| graph.subgraph(seed, 2))
                .ok(),
            _ => None,
        }
    }

    /// The task a RESUMED review tier is sent on a later round: the findings now recorded about
    /// the unit's files (this round's earlier tiers' among them, which the session has not
    /// seen), the gate evidence of the commit this round judges in `dir` (the session saw only
    /// an earlier round's), the round's review `packet` ([`Self::review_packet`]), and the
    /// round's block - its delta and REQUIRED list. The session already holds the criterion,
    /// the grounding and its review protocol.
    fn review_resume_task(
        &self,
        st: &Stage,
        dir: &str,
        round: &ReviewRound,
        packet: &str,
    ) -> Result<String, Error> {
        let seed = self.grounded_seed(st);
        let mut b = String::new();
        if let Some(g) = self.seeded_subgraph(&seed) {
            write_capped_findings(&mut b, &g, &seed);
        }
        b.push_str(&self.review_gate_evidence(st, dir)?);
        b.push_str(packet);
        b.push_str(&round.block());
        Ok(b)
    }

    fn graph_context(&self, seed: &[String], slice: GroundingSlice) -> String {
        let Some(g) = self.seeded_subgraph(seed) else {
            return String::new();
        };
        let mut b = String::new();
        // Spec 29c criterion 1: the CODE NEIGHBORHOOD the run's 29a extraction folded around the
        // touched files, rendered from the SAME `subgraph` result the decisions/lessons/findings
        // sections read below - so this ONE seeded traversal returns the code neighborhood, the
        // decisions/findings about the files, and their design-intent nodes together. This replaces
        // the separate structural-grounder "Relevant locations" block `build_prompt_with_failure`
        // used to stitch in front of the graph read.
        write_code_neighborhood(&mut b, &g, seed);
        // Spec 29c criterion 3: the DESIGN INTENT that governs the touched files - the handbook
        // rule that GOVERNS a file, the RA/architecture section that SPECIFIES it, the load-bearing
        // decision that CONSTRAINS it, and the local rationale that explains it (spec 29b) - rendered
        // from the SAME `subgraph` result as the code neighborhood and the decisions/findings below.
        // Criterion 1 proved the one traversal RETURNS these design-intent nodes; this render is the
        // deterministic design-intent grounding criterion 3 owns (d29c-c1-designintent-render-is-c3),
        // reaching the agent BY GRAPH TRAVERSAL - the grounder only seeds it. Placed with the code
        // neighborhood (both "of these files", read-first orienting context) ahead of the dev-loop
        // decisions/lessons/findings sections.
        write_design_intent(&mut b, &g, seed);
        // Spec 36 (Workstream A of the grounding-as-tool addendum): split grounding by stage HERE,
        // at the single assembly seam, AFTER the code neighborhood and design intent (which BOTH
        // slices keep - the deterministic intent layer an agent must be guaranteed to see without
        // knowing to ask). The capped decisions/lessons/findings bulk is the large, ~85%
        // recency-truncated pool; the IMPLEMENT slice replaces its push with a one-line pointer to
        // the pull tools (retrieve precisely on demand), while every OTHER spawn - the REVIEW tiers
        // and the producer/planner - keeps the FULL bulk unchanged.
        match slice {
            // The trimmed doer slice: OMIT the capped bulk, point at the lookup verbs instead. The
            // reference history stays retrievable through `rigger peers` (the best-ranked records
            // under one budget), with `rigger graph --around` (structure) and `rigger graph
            // --show` (text, any record by id) for the rest; the store keeps everything, the
            // implement prompt just stops pushing the truncated blob.
            GroundingSlice::Implement => write_peers_pointer(&mut b),
            // The full slice: every prompt slice is budgeted (Gap 15's principle, extended to all
            // sections by Gap 17): the decisions, lessons, and findings sections each render through
            // ONE shared budgeted-section writer (recent-N verbatim under a hard per-section byte
            // budget, the older remainder collapsed into a visible elision note that names the count
            // and reading an elided record by id through the graph). So no single section - not even findings, the
            // LARGER contributor on a hot file (measured ~95KiB ABOUT conductor.rs, ~187KiB ABOUT
            // main.rs, 4-8x the 24KiB decisions cap) - can blow the prompt; the store keeps the full
            // history, only the prompt slice narrows. The findings subgraph is seeded on the unit's
            // files and a ReviewFinding folds ABOUT those files, so the same traversal that returns
            // the GOVERNING decisions returns the findings too: this is the graph path by which the
            // adversary and adjudicator (grounding AFTER the lenses) retrieve the lenses' findings,
            // replacing the conductor hand-threading one agent's stdout into another's prompt.
            GroundingSlice::Full => {
                write_capped_decisions(&mut b, &g, seed);
                write_capped_lessons(&mut b, &g, seed);
                write_capped_findings(&mut b, &g, seed);
                // Spec 58: the review context (and the producer/planner) keep the full bulk AND
                // gain the three-verb lookup pointer - the fallback ledger shows reviewers grep
                // too, so every spawn's grounding names the graph verbs, not just the trimmed
                // implement slice.
                write_lookup_pointer(&mut b);
            }
        }
        b
    }

    /// Advance the code store to the tip this integration just landed (addendum 5.3), so every
    /// later spawn, lookup and dash view describes it. The store lists the landed tree itself, so
    /// a file the unit touched but did not name is re-extracted too. A failed advance is said
    /// through [`Deps::log`] and fails nothing: the merge has landed, and the next reader to open
    /// the store finds it behind the head and advances it.
    fn advance_code_store(&self) {
        if let Some(Err(e)) = self.deps.code_store.map(|c| c.advance_to_head()) {
            (self.deps.log)(&format!(
                "the code store was not advanced to the landed merge ({e}); the next reader \
                 advances it"
            ));
        }
    }

    /// Handle [`worktree::LandOutcome::Blocked`] (spec 103, criterion 8: A REFUSED LANDING
    /// NAMES ITS PATHS): `Worktree::land` refused `unit`'s fast-forward because local content
    /// in the run checkout sits at `paths`. For each path, read the LOCAL blocking bytes
    /// straight off `self.deps.repo`'s own working tree and cross-reference them against
    /// every unit branch's tip ([`worktree::unit_branches`] + [`worktree::blob_at`]) - a
    /// match means the blocked content is not lost work, it is already durably captured on
    /// that branch. Records ONE lesson (through the shared [`Self::emit_lesson`] authority,
    /// same as every other lesson this conductor emits) whose summary names every blocking
    /// path and any matching branch, then returns the [`LAND_REFUSED_MARKER`]-tagged
    /// infra-fault [`run_wave`](RunCtx::run_wave) routes through its own no-attempt-charged
    /// arm.
    fn land_refused(&self, unit: &str, wt: &Worktree, paths: &[String]) -> Error {
        let repo = &self.deps.repo;
        let branches = worktree::unit_branches(repo);
        let named: Vec<String> = paths
            .iter()
            .map(|p| {
                // A blocking path is git's report of what SITS there, never a promise of what
                // KIND of thing it is: a FIFO, socket, or device blocks a merge exactly like a
                // regular file does, and `std::fs::read` on one of those blocks the calling
                // thread until some other process opens the other end - which for a stray FIFO
                // left in the checkout is NEVER, hanging this lesson (and the whole conductor)
                // forever. Reading is only ever meaningful for a REGULAR file's byte content
                // against a branch's blob, so every other kind is reported un-matched without
                // opening it at all.
                let full = std::path::Path::new(repo).join(p);
                let is_regular_file = std::fs::metadata(&full)
                    .map(|m| m.is_file())
                    .unwrap_or(false);
                let local = is_regular_file.then(|| std::fs::read(&full).ok()).flatten();
                let matching_branch = local.as_ref().and_then(|local| {
                    branches
                        .iter()
                        .find(|b| worktree::blob_at(repo, b, p).as_ref() == Some(local))
                });
                match matching_branch {
                    Some(b) => format!("{p} (identical to {b}'s tip)"),
                    None => p.clone(),
                }
            })
            .collect();
        let summary = format!(
            "landing {unit:?} was refused: local content at {} would be overwritten by the \
             merge - clear it (or confirm it is already captured on the named branch) and \
             the unit's own branch lands unchanged",
            named.join(", ")
        );
        let _ = self.emit_lesson(Some(wt), unit, &summary, None, None);
        landing_refused(unit, paths)
    }

    /// Whether the named agent runs in an isolated worktree (its `isolation` is
    /// not `none`). An unknown agent defaults to isolated, matching the prior
    /// repo-only behavior.
    fn agent_isolated(&self, agent_id: &str) -> bool {
        self.cfg
            .agents
            .get(agent_id)
            .map(|a| a.isolated())
            .unwrap_or(true)
    }

    /// Every run's lifecycle events, read by type ([`crate::run::read::ADOPTION_TYPES`]): the
    /// history the cross-run criterion reads ([`prior_criterion_unit`], [`recorded_adoption`],
    /// [`landed_criterion_unit`]) fold, and never a prior run's other events (spec 101).
    fn read_lifecycle(&self) -> Result<Vec<Event>, Error> {
        self.deps
            .store
            .read_stream_typed(
                STREAM,
                0,
                crate::eventstore::TypeSelection::Only(&crate::run::read::ADOPTION_TYPES),
            )
            .map_err(infra_fault)
    }

    /// Land stage `st` with no spawn when an earlier run of this run's spec already integrated
    /// its criterion ([`landed_criterion_unit`]) and every commit of that attempt is on the
    /// branch this run integrates into ([`on_run_branch`]): record its `UnitStarted` and a
    /// `UnitIntegrated` whose commit is [`REVIEW_ONLY_NO_ARTIFACT`] - no worktree, implementer,
    /// gates, review or merge, the way a producer stage integrates - and whose `landed_from`
    /// names the earlier unit, its run, this run's spec path and that unit's commit, which a
    /// later run checks in place of the marker. Both are replay-keyed and appended together, so
    /// a resumed step records nothing again and a crash never leaves one without the other.
    /// Returns whether it landed; a stage that did not keeps the full lifecycle, branch adoption
    /// included.
    ///
    /// `lifecycle` is the caller's one read of every run's lifecycle events, made at the first
    /// stage that serves a criterion and reused for the rest.
    fn land_if_landed(
        &self,
        st: &Stage,
        lifecycle: &mut Option<Vec<Event>>,
    ) -> Result<bool, Error> {
        if st.criterion_id.is_empty() {
            return Ok(false);
        }
        if lifecycle.is_none() {
            *lifecycle = Some(self.read_lifecycle()?);
        }
        let events = lifecycle.as_deref().unwrap_or_default();
        let Some(landed) = landed_criterion_unit(events, &st.criterion_id, &st.name) else {
            return Ok(false);
        };
        if !on_run_branch(&self.deps.repo, &landed.commits) {
            return Ok(false);
        }
        let name = st.name.as_str();
        self.emit_keyed_together(vec![
            (
                format!("{name}/started"),
                ledger::TYPE_UNIT_STARTED,
                unit_started_payload(name, st, "", None),
            ),
            (
                format!("{name}/landed"),
                ledger::TYPE_UNIT_INTEGRATED,
                json!({
                    "id": name,
                    "commit": REVIEW_ONLY_NO_ARTIFACT,
                    "landed_from": {
                        "unit": landed.unit,
                        "run": landed.run,
                        "spec": crate::run::current_run_spec_path(events),
                        "commit": landed.commits.last(),
                    },
                }),
            ),
        ])?;
        Ok(true)
    }

    /// ADOPTION KEYS ON THE CRITERION (spec 88, decided; round 4 corrects the crash
    /// durability per operator ruling
    /// `op-u88c2-round-4-adoption-keys-corrected-escalated-baselines-are-always-
    /// candidates`): look across the WHOLE event log for a prior unit
    /// ([`prior_criterion_unit`]) that served the SAME (spec, criterion) as this unit
    /// (`st.criterion_id`) and has not integrated - regardless of the planner's slug, so
    /// a fresh run's differently-named unit still continues a prior run's abandoned
    /// attempt instead of discarding it. Found: seed THIS unit's branch as a NEW ref at
    /// that prior branch's CURRENT tip ([`Worktree::create_branch_at`], pinned to the
    /// exact sha rather than the moving branch name) - a new ref, never a rename, so the
    /// prior branch name stays resolvable - and [`Self::stage_worktree`]'s ordinary
    /// `Worktree::create` call (which the caller runs right after this) then reuses it
    /// exactly as it reuses this unit's OWN prior work on any other resume, via its
    /// existing adopt-by-path-lookup machinery.
    ///
    /// PROVENANCE IS LOG STATE FIRST (round 4, closing
    /// `sdet-u88c2-adopted-from-lost-on-crash-between-branch-create-and-unitstarted`,
    /// upheld three rounds running): the decision `{unit, tip, spec}` is stamped via
    /// [`STATUS_ADOPTION_RECORDED`] the MOMENT it is made - BEFORE the git side effect
    /// below, which itself lands BEFORE the caller's `UnitStarted` (the only OTHER place
    /// this triple would otherwise be recorded). This closes the crash window from
    /// EITHER side: [`recorded_adoption`] is consulted FIRST, before anything else, so a
    /// resumed call whose prior incarnation died after writing the mark - whether or not
    /// it reached the git side effect - reads the SAME already-decided triple back and
    /// merely ensures the branch exists (a no-op if it already does), rather than
    /// re-deriving fresh (which could, in principle, compute a different answer if
    /// intervening log state changed) or silently returning `None` and losing the
    /// provenance. Once decided, the decision is authoritative and this call never
    /// mutates the git side effect a second time.
    ///
    /// SCOPED TO `(unit, criterion_id, spec)` (round 5, closing
    /// arch-u88c2-r4-recorded-adoption-bare-id-crosses-specs): the durable mark and its
    /// replay key are keyed on this unit's full identity, never its bare id alone -
    /// round 4's bare-id key let a later, wholly unrelated unit reusing the same literal
    /// planner slug replay an earlier unit's decision regardless of criterion or spec, a
    /// real content-contamination bug, not merely a missed exclusion.
    ///
    /// Returns `Some((prior_unit_id, tip_sha, spec))` when a decision exists (freshly
    /// made this call, or recovered from a crash-resumed prior call), for the caller to
    /// stamp on `UnitStarted` as `adopted_from`. Returns `None` for: a repo-less run; a
    /// stage that serves no criterion at all (`st.criterion_id` empty - plan,
    /// plan-critique, check-in), which is never adopted across runs and only ever passes
    /// the foreign-owner check below; no recorded decision AND no prior
    /// un-integrated attempt for this (spec, criterion); a prior candidate whose own
    /// branch is already gone (nothing to adopt - the unit simply starts fresh, exactly
    /// as before this feature existed); or - the common repeat case - a unit whose
    /// branch carries only its OWN prior work, with no adoption ever decided for it.
    ///
    /// PRIMARY BLOCKER FIX (round 6, closing
    /// sdet-u88c2-r5-stage-worktree-branch-reuse-crosses-specs /
    /// adv-u88c2-r5-independently-confirms-branch-reuse-crosses-specs /
    /// arch-u88c2-r5-branch-exists-fallback-still-bare-id-crosses-specs): `unit_branch`
    /// derives purely from the planner's bare slug, so a wholly unrelated unit under a
    /// wholly unrelated (criterion, spec) can coincidentally reuse the same literal
    /// name. The `branch_exists` check below used to trust that unconditionally as "this
    /// unit's own prior work" - but `stage_worktree`'s own later `Worktree::create` call
    /// (its own `branch_exists` fallback, src/worktree.rs) then checks out and reuses
    /// whatever REAL content sits on that name, with no criterion/spec check of its own:
    /// real cross-spec content contamination that never shows up as a wrong
    /// `adopted_from` (which correctly reads `Null` the whole time - this is not an
    /// adoption at all, sanctioned or otherwise). [`branch_owner`] answers WHOSE
    /// (criterion_id, spec) the branch's most recent identity actually is, off the same
    /// durable `UnitStarted` provenance every unit already writes; a mismatch means the
    /// literal name is a coincidence, not this unit's own history, so the foreign
    /// occupant is quarantined aside (never destroyed - Operator rule, spec 88 Goal:
    /// "a unit's reviewed history is never discarded by the harness"), or deleted when HEAD
    /// already holds its tip (NOTHING TO MOVE below), so the caller's own
    /// `Worktree::create` recomputes `branch_exists` as false and starts this unit
    /// genuinely fresh, off HEAD.
    ///
    /// QUARANTINE IS A RECORD, NOT JUST A RENAME (round 7, operator ruling
    /// `op-u88c2-round-7-definition-of-done-after-resume` item 1, closing
    /// `adv-u88c2-r6-quarantine-orphans-the-criterions-own-future-adoption`): round 6's
    /// quarantine correctly stopped the cross-spec content contamination but left the
    /// move entirely unrecorded, so a LATER, genuine retry of the EXACT criterion/spec the
    /// quarantined content was itself started under - `prior_criterion_unit` still
    /// (correctly) names the same bare unit id for it - resolved `unit_branch(prior)` to
    /// the now-DELETED canonical name and silently gave up (`Ok(None)`), discarding real
    /// reviewed history the harness's own quarantine had just moved aside. Fixed two ways:
    /// the quarantine path now stamps [`STATUS_BRANCH_QUARANTINED`] (via
    /// [`quarantine_record_key`]) keyed on the FOREIGN content's own `(unit, criterion_id,
    /// spec)` identity - never the colliding unit's `st.criterion_id`/spec - naming the
    /// quarantine ref it moved to; and the prior-candidate fallback below, when the
    /// canonical branch is absent, consults [`quarantined_branch`] for that identity
    /// before giving up, so a `branch_tip` failure on a ref this call POSITIVELY KNOWS
    /// should exist (either the canonical name it just checked, or a recorded quarantine
    /// ref) surfaces as a real `Error` - with a lesson recorded by the ordinary per-stage
    /// error path - never another silent `Ok(None)`. Only the genuinely-never-existed case
    /// (no canonical branch AND no quarantine record for this identity) still returns
    /// `Ok(None)`, unchanged from before this fix.
    ///
    /// CRASH-WINDOW GUARD (round 7, operator ruling item 2, closing
    /// `sdet-u88c2-r6-quarantine-crash-window-permanent-wedge`): `create_branch_at` the
    /// orphaned ref is keyed on the SAME deterministic `(unit_id, tip)` pair every retry
    /// of this exact collision recomputes, so a process that crashes right after it lands
    /// must never have a resumed retry redo it and hard-error on git's own "branch already
    /// exists" refusal - a permanent wedge, since every subsequent retry would fail
    /// identically. A `branch_exists` guard before `create_branch_at`, mirroring the
    /// sibling adoption call site's own `!branch_exists` guard a few lines above it in this
    /// same function, makes a resumed retry skip the already-done rename and complete only
    /// whatever of the two steps below still hasn't landed.
    ///
    /// RECORD BEFORE DELETE, NOT AFTER (round 8, operator ruling
    /// `op-u88c2-round-8-definition-of-done-record-between-create-and-delete`, closing
    /// `arch-u88c2-r7-quarantine-record-write-ordered-after-git-not-before` /
    /// `sdet-u88c2-r6-record-emit-crash-window-orphans-quarantine`): round 7 wrote the
    /// durable [`STATUS_BRANCH_QUARANTINED`] mark LAST, after `delete_branch` had already
    /// cleared this whole block's own re-entry gate (`branch_exists(branch)` above). A
    /// crash - or any `emit_keyed_meta` failure, not only an OS-level crash - landing
    /// between that delete succeeding and the emit completing left the canonical branch
    /// gone, the orphaned ref real and resolvable, and NO record ever naming it; because
    /// the gate that re-enters this whole block was already cleared, a resumed retry of
    /// the SAME collision never even looks here again, so nothing ever retries the
    /// dropped emit - a permanent, silent loss of the quarantined content's own future
    /// adoptability, indistinguishable from the criterion having never been attempted.
    /// Fixed by moving the record BEFORE the delete that clears the gate, mirroring this
    /// same function's own record-before-mutate convention at
    /// [`STATUS_ADOPTION_RECORDED`](Self::adopt_prior_criterion_branch)'s emit a few lines
    /// below: a crash or failure before the record persists leaves the gate open, so a
    /// resumed retry re-enters this block and redoes only what's still pending (the
    /// already-guarded create is a no-op, the emit is idempotent under its replay key, and
    /// the delete is idempotent) - closing the create-then-delete window above AND the
    /// delete-then-emit window, with the one existing gate and no new durable state.
    ///
    /// NOTHING TO MOVE: a foreign occupant whose tip HEAD already holds carries no commit HEAD
    /// lacks, so the unit starting off HEAD discards nothing by its going. It is deleted from
    /// the canonical name with no quarantine ref and no record - the delete is idempotent and
    /// is the step that clears the `branch_exists(branch)` re-entry gate, so a crash before it
    /// leaves a retry to redo it. Only an occupant with commits HEAD lacks is quarantined. A
    /// quarantine ref already at the occupant's tip means an earlier call crashed partway
    /// through its quarantine, so the retry finishes that quarantine, and the ref never stands
    /// unrecorded. Branch collection reaps such a ref as the run starts once HEAD has gained
    /// its tip ([`worktree::reap_held_refs`]), so the occupant then goes as one HEAD holds; a
    /// ref that reap could not remove is still finished and recorded.
    ///
    /// A STAGE THAT SERVES NO CRITERION SHARES ONE NAME ACROSS RUNS: plan, plan-critique and
    /// check-in carry no criterion id, so [`unit_branch`] maps each to the same bare ref under
    /// every run and every spec. Such a stage is never adopted across runs - adoption is keyed
    /// on (spec, criterion) - so it skips [`recorded_adoption`] and the prior-candidate
    /// fallback, but its existing branch passes the same foreign-owner check and quarantine
    /// below: a branch [`branch_owner`] shows last started under another spec is that run's
    /// work, and the stage starts off HEAD rather than have its gates judge a stale tree.
    fn adopt_prior_criterion_branch(
        &self,
        st: &Stage,
    ) -> Result<Option<(String, String, String)>, Error> {
        if self.deps.repo.is_empty() {
            return Ok(None);
        }
        let branch = unit_branch(&st.name);
        let serves_criterion = !st.criterion_id.is_empty();
        // A stage that serves no criterion has only the foreign-owner check below, which
        // reads an existing branch alone; with none there is nothing to read the log for
        // (and `prior_criterion_unit` names no candidate for an empty criterion id). A kept
        // ref of this name with no branch beside it is no lineage this unit continues: it is
        // set aside first ([`worktree::set_kept_aside`]), so this unit's keep and its
        // integration's reap never touch it.
        if !serves_criterion && !git_step(worktree::branch_present(&self.deps.repo, &branch))? {
            git_step(worktree::set_kept_aside(&self.deps.repo, &branch))?;
            return Ok(None);
        }
        // Adoption is decided across runs by contract (spec 88: a criterion's abandoned attempt
        // from an earlier run is adopted), so it reads every run's LIFECYCLE events by type -
        // the only ones its rules consult - and never a prior run's other events (spec 101).
        let events = self.read_lifecycle()?;
        let spec = current_run_spec(&events);
        if serves_criterion {
            if let Some((prior, tip, prior_spec)) =
                recorded_adoption(&events, &st.name, &st.criterion_id, &spec)
            {
                if !git_step(worktree::branch_present(&self.deps.repo, &branch))? {
                    git_step(Worktree::create_branch_at(&self.deps.repo, &branch, &tip))?;
                }
                return Ok(Some((prior, tip, prior_spec)));
            }
        }
        if git_step(worktree::branch_present(&self.deps.repo, &branch))? {
            // No decision was ever recorded for this EXACT (unit, criterion, spec)
            // triple (checked above; a stage that serves no criterion never has one).
            // Before trusting this as "this branch carries only its own prior work",
            // confirm it actually IS this unit's own history: a literal slug or stage
            // name collision with an unrelated (criterion, spec) must never let
            // that unrelated content ride into THIS unit's tree (the primary blocker
            // fix above).
            let owner = branch_owner(&events, &st.name);
            if branch_is_foreign(&owner, &st.criterion_id, &spec) {
                // `branch_is_foreign` returns `false` for `None` (see its own doc
                // comment), so a foreign verdict proves `owner` is `Some` - this is the
                // (criterion_id, spec) the QUARANTINED content actually belongs to,
                // never this call's own st.criterion_id/spec.
                let (owner_criterion, owner_spec) = owner.unwrap_or_default();
                // The earlier unit's kept tree ([`Worktree::keep_tree_aside`]) is its own, never
                // this unit's: it moves to the quarantine namespace first, so this unit's keep
                // and its integration's reap never touch it.
                git_step(worktree::set_kept_aside(&self.deps.repo, &branch))?;
                let tip = git_step(worktree::branch_tip(&self.deps.repo, &branch))?;
                let quarantine = quarantine_branch_name(&st.name, &tip);
                let quarantine_begun =
                    git_step(worktree::branch_present(&self.deps.repo, &quarantine))?;
                // NOTHING TO MOVE: a foreign tip HEAD already holds carries no commit HEAD
                // lacks, so a quarantine ref would only be a second name for history HEAD
                // keeps. The canonical name is deleted (idempotent; it clears the
                // `branch_exists(branch)` re-entry gate) with no ref and no record, and the
                // unit starts off HEAD. A quarantine ref already at this tip means an earlier
                // call crashed partway through the quarantine below, which this call finishes
                // instead, so that ref never stands unrecorded.
                if !quarantine_begun
                    && git_step(worktree::in_history(&self.deps.repo, &tip, "HEAD"))?
                {
                    git_step(Worktree::delete_branch(&self.deps.repo, &branch))?;
                    return Ok(None);
                }
                // CRASH-WINDOW GUARD (round 7): a resumed retry recomputes the identical
                // (unit_id, tip) pair, so a prior incarnation that crashed after this
                // create but before the record/delete below must never hard-error on
                // "branch already exists" - it completes whatever's still pending instead.
                if !quarantine_begun {
                    git_step(Worktree::create_branch_at(
                        &self.deps.repo,
                        &quarantine,
                        &tip,
                    ))?;
                }
                // QUARANTINE IS A RECORD, NOT JUST A RENAME (round 7), WRITTEN BEFORE THE
                // DELETE THAT CLEARS THIS BLOCK'S OWN RE-ENTRY GATE (round 8): keyed on the
                // quarantined content's OWN identity so a later genuine retry of that exact
                // criterion/spec can find it again via `quarantined_branch` below. Ordered
                // before `delete_branch` so a crash or emit failure here leaves the gate
                // (`branch_exists(branch)` above) open for a resumed retry to redo this
                // idempotent emit and complete the still-pending delete - never a git
                // mutation with no durable record surviving it.
                self.emit_keyed_meta(
                    &quarantine_record_key(&st.name, &owner_criterion, &owner_spec),
                    ledger::TYPE_UNIT_STATUS,
                    json!({
                        "id": st.name,
                        "status": STATUS_BRANCH_QUARANTINED,
                        "criterion_id": owner_criterion,
                        "spec": owner_spec,
                        "quarantined_to": {"branch": quarantine, "tip": tip},
                    }),
                    &[],
                )?;
                // Deferred to LAST: this is the ONLY step that clears the top-level
                // `branch_exists(branch)` re-entry gate a few lines above, and it is
                // already idempotent (a no-op once its target is gone) - so every step
                // before it can be safely redone by a resumed retry, but this one must
                // never run before the record it depends on has durably landed.
                git_step(Worktree::delete_branch(&self.deps.repo, &branch))?;
            }
            return Ok(None);
        }
        // No branch of this name and no adoption of this exact triple: a kept ref of this
        // name is no lineage this unit continues, so it is set aside as above.
        git_step(worktree::set_kept_aside(&self.deps.repo, &branch))?;
        let Some(prior) = prior_criterion_unit(&events, &st.criterion_id, &st.name) else {
            return Ok(None);
        };
        let prior_branch = unit_branch(&prior);
        let tip = if git_step(worktree::branch_present(&self.deps.repo, &prior_branch))? {
            git_step(worktree::branch_tip(&self.deps.repo, &prior_branch))?
        } else if let Some((quarantine, recorded)) =
            quarantined_branch(&events, &prior, &st.criterion_id, &spec)
        {
            // The candidate's canonical branch was moved aside by a LATER, unrelated
            // slug collision (the quarantine path above) - the durable record proves
            // this criterion's real reviewed work still exists, so failing to find it
            // here is a genuine defect (a failed git step: the run halts and is held for
            // a person), never another silent "nothing to adopt" - spec 88's own
            // Operator rule: "a unit's reviewed history is never discarded by the
            // harness." A quarantine ref gone while HEAD's history holds the tip its record
            // names (branch collection reaps such a ref, [`worktree::reap_held_refs`]) held
            // nothing HEAD lacks: NOTHING TO MOVE, as above, so nothing is adopted and the unit
            // starts off HEAD, which holds every commit of that tip.
            let reaped = !recorded.is_empty()
                && !git_step(worktree::branch_present(&self.deps.repo, &quarantine))?
                && git_step(worktree::in_history(&self.deps.repo, &recorded, "HEAD"))?;
            if reaped {
                return Ok(None);
            }
            git_step(worktree::branch_tip(&self.deps.repo, &quarantine))?
        } else {
            // The prior unit's durable branch is gone with no quarantine trail either
            // (manually pruned, or the prior process never actually committed one
            // despite starting) - nothing to adopt; the unit starts fresh exactly as
            // before this feature existed.
            return Ok(None);
        };
        self.emit_keyed_meta(
            &adoption_provenance_key(&st.name, &st.criterion_id, &spec),
            ledger::TYPE_UNIT_STATUS,
            json!({
                "id": st.name,
                "status": STATUS_ADOPTION_RECORDED,
                "criterion_id": st.criterion_id,
                "spec": spec,
                "adopted_from": {"unit": prior, "tip": tip, "spec": spec},
            }),
            &[],
        )?;
        git_step(Worktree::create_branch_at(&self.deps.repo, &branch, &tip))?;
        Ok(Some((prior, tip, spec)))
    }

    /// Decide how a unit ENTERS its lifecycle on this run (resume-continuity).
    ///
    /// A unit whose deterministic branch carries committed work AND whose last
    /// recorded status proves how far it got CONTINUES from that phase instead of
    /// restarting from implement:
    /// - last status `reviewed` (the adjudicator approved, only the merge was
    ///   interrupted), or last status `green`/`verified` on a stage carrying no review whose
    ///   log records an integrate attempt at the unit's current attempt
    ///   ([`RunCtx::integrate_attempted`]: its gates passed, its empty panel approved
    ///   trivially, and only the merge was interrupted) -> [`ResumePhase::Reviewed`]: skip
    ///   implement AND review, integrate.
    /// - last status `green`/`verified` otherwise (implemented + maybe gated, not yet
    ///   approved) -> [`ResumePhase::Implemented`]: skip the implementer spawn, re-run the sdet seam
    ///   only when this attempt's gates never started
    ///   ([`RunCtx::attempt_gates_started`]), then gates + the three-tier review on the
    ///   committed code.
    /// - anything below `green`, or no committed work on the branch, or a non-isolated
    ///   / repo-less run -> [`ResumePhase::Fresh`]: the full lifecycle, unchanged.
    ///
    /// Both the recorded status AND real committed work on the branch are required:
    /// the status alone could be stale (e.g. the prior worktree was lost), so we never
    /// skip implement unless the branch actually holds the code to build on - UNLESS the
    /// log itself already proves the integrate door was reached (round 4 fix,
    /// [`RunCtx::integrate_attempted`]'s own doc): `branch_has_work`'s `tip == base` check
    /// alone cannot tell "never had work" apart from "already fast-forward-landed", and a
    /// unit routed to `Reviewed` with a durably-recorded integrate attempt is never the former.
    /// A branch read git cannot answer is the error ([`git_step`]), never a fresh run over the
    /// work the branch may hold.
    fn resume_phase(&self, st: &Stage) -> Result<ResumePhase, Error> {
        // A repo-less or non-isolated unit has no branch to checkpoint on, so there is
        // never reusable prior work - it always runs fresh.
        if self.deps.repo.is_empty() || st.agent.is_empty() || !self.agent_isolated(&st.agent) {
            return Ok(ResumePhase::Fresh);
        }
        let prior = match self.prior_status.get(&st.name) {
            Some(s) => *s,
            None => return Ok(ResumePhase::Fresh),
        };
        let attempts = self.prior_attempts.get(&st.name).copied().unwrap_or(0);
        // Whether the log durably records an integrate attempt at THIS attempt: the merge
        // door was reached, past the unit's approve.
        let integrating = self
            .integrate_attempted
            .contains(&conflict_regenerate_key(&st.name, attempts));
        let phase = match prior {
            // Approved last window; only the merge was interrupted -> integrate.
            ledger::Status::Reviewed => ResumePhase::Reviewed,
            // A stage carrying no review approves trivially and records no `reviewed`, so
            // its last status stays `verified` through the merge: an integrate attempt at
            // this attempt is its approval reaching the merge -> integrate, never back
            // through gates on a tree the merge left mid-conflict.
            ledger::Status::Green | ledger::Status::Verified
                if integrating && self.cfg.workflow.effective_review_panel(st).is_empty() =>
            {
                ResumePhase::Reviewed
            }
            // Implemented (and possibly gated) last window, not yet approved -> re-run
            // gates + review on the committed code, skip the implementer.
            ledger::Status::Green | ledger::Status::Verified => ResumePhase::Implemented,
            // Below green (pending/grounding/red), or a terminal status that should not
            // have reached the lifecycle: run fresh.
            _ => return Ok(ResumePhase::Fresh),
        };
        // Round 4 fix: a unit routed to `Reviewed` whose log already durably proves an
        // integrate attempt was made for THIS attempt is never the "prior worktree's commits were
        // lost" case `branch_has_work` exists to catch - it is the OTHER git state that
        // check cannot tell apart from that: the unit's own merge already fast-forward-
        // landed onto the run branch (GAP 9's row-4 after-record fixture: a crash between
        // `Worktree::land` and the durable landed/`UnitIntegrated` record leaves exactly
        // `tip == base` behind), so the integrate door must still run to finish recording
        // and reporting it - never restart the whole unit from implement.
        let already_integrating = phase == ResumePhase::Reviewed && integrating;
        // The unit's branch must actually carry committed work to build on; a recorded
        // status with an empty/missing branch (the prior worktree's commits were lost)
        // falls back to a fresh run rather than skipping a non-existent implementation.
        if !already_integrating
            && !git_step(Worktree::branch_has_work(
                &self.deps.repo,
                &unit_branch(&st.name),
            ))?
        {
            return Ok(ResumePhase::Fresh);
        }
        Ok(phase)
    }

    fn stage_worktree(&self, st: &Stage) -> Result<Option<Worktree>, Error> {
        if self.deps.repo.is_empty() || st.agent.is_empty() {
            return Ok(None);
        }
        // An agent declaring `isolation: none` runs in the current dir, no
        // worktree, even when a repo is set (§3.1, §6).
        if !self.agent_isolated(&st.agent) {
            return Ok(None);
        }
        // Both the BRANCH and the DIR are DETERMINISTIC, derived purely from the unit id
        // (Gap 12, spec 06): the branch is `rigger/u/<unit-slug>` and the dir is
        // `<scratch-root>/rigger-wt-<unit-slug>` (never the OS temp dir - Gap 14). The
        // same unit uses the same branch AND the same dir on every run, so:
        // - the git branch ref (which survives process death and worktree removal) is the
        //   unit's DURABLE checkpoint - a prior window's committed work is reused, not
        //   thrown away; and
        // - because the dir no longer carries a per-process UUID, a resume - or a step that
        //   SUPERSEDES a prior one that died - computes the SAME path, so `Worktree::create`
        //   ADOPTS that prior process's worktree with a direct path lookup instead of a
        //   porcelain parse. (This is sequential resume/supersede, not concurrent
        //   processes: one `rigger run` holds the step lock for its whole life.)
        // `Worktree::create` handles a fresh branch (create off HEAD), an existing branch
        // with prior commits (check it out, reusing the work), adopt-or-prune of a stale
        // registration whose dir was deleted, and self-heal of a populated leftover dir at
        // the deterministic path (deregister/remove it, then re-add).
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        let dir = unit_worktree_dir(&scratch, &st.name);
        let wt = git_step(Worktree::create(
            &self.deps.repo,
            &dir,
            &unit_branch(&st.name),
            &scratch,
        ))?;
        Ok(Some(wt))
    }

    /// A throwaway read-only worktree of the base HEAD for a STANDALONE review stage
    /// (one that integrates no code and so has no unit worktree). Its reviewers run IN
    /// it - reading the integrated code under review - so they never run in the live
    /// main checkout (where a stray Bash/Edit would corrupt the repo). Unlike the unit
    /// worktree, this carries NO durable checkpoint: it is created off a throwaway branch
    /// and removed (dir + branch) when the stage ends. A repo-less run has no checkout to
    /// protect, so it returns None (reviewers run in the project cwd, which is the
    /// workspace; `assert_isolated_cwd` is a no-op there).
    ///
    /// Both the dir and the throwaway branch derive DETERMINISTICALLY from the stage id
    /// AND the review `attempt` (Gap 12, spec 06) - no per-process UUID - so a resumed
    /// review step recomputes the same path and reclaims it instead of leaking a fresh
    /// worktree each process.
    fn review_only_worktree(&self, st: &Stage, attempt: u32) -> Result<Option<Worktree>, Error> {
        if self.deps.repo.is_empty() {
            return Ok(None);
        }
        let scratch = crate::worktree::scratch_root_from_env(
            &self.deps.repo,
            &self.cfg.workflow.defaults.workdir,
        );
        // A throwaway branch (NOT the deterministic unit branch): this worktree is
        // read-only scaffolding, never a checkpoint, so its branch must not collide with -
        // or survive as - a unit's durable branch.
        let (dir, branch) = Throwaway::REVIEW.dir_and_branch(&scratch, &st.name, attempt);
        // A review worktree must reflect the CURRENT base HEAD. Since it carries no durable
        // work, DISCARD any deterministic leftover (a crashed prior review step left the
        // branch+dir pinned at a now-STALE HEAD) before creating, so we recreate off the
        // current HEAD rather than ADOPT the stale checkout and review stale code
        // (adv-u4det-review-adopt-staleness). This is the opposite of the unit worktree,
        // whose durable branch is exactly what `create` reuses.
        git_step(Worktree::discard(&self.deps.repo, &dir, &branch, &scratch))?;
        let wt = git_step(Worktree::create(&self.deps.repo, &dir, &branch, &scratch))?;
        Ok(Some(wt))
    }

    /// The fan-out implement template's [`inherited_shape`], read from the ORIGINAL workflow
    /// definition (`self.cfg.workflow.stages`): the template itself is removed from the live
    /// runtime `stages` once expanded into per-criterion baseline units, so the pinned static
    /// definition is the only place left carrying it. Every unit [`harvest_proposed`] adds starts
    /// from it, as every baseline does; GATE INHERITANCE (spec 103, decided) makes its gate list
    /// THE base a proposal's own named gates are unioned onto, never the reverse. Re-derived
    /// fresh from `self.cfg` on every call (never cached on `self` or on a `Stage`), so a resumed
    /// window's fresh `RunCtx` reaches the identical shape a live window already recorded. The
    /// empty stage when the workflow has no fan-out template.
    fn template_shape(&self) -> Stage {
        first_stage_named(&self.cfg.workflow.stages, is_fan_out_template)
            .and_then(|name| self.cfg.workflow.stages.get(&name))
            .map(inherited_shape)
            .unwrap_or_default()
    }

    fn harvest_proposed(
        &self,
        stages: &mut BTreeMap<String, Stage>,
        proposed: &mut HashSet<String>,
        integrated: &mut HashSet<String>,
        terminal: &mut HashSet<String>,
    ) -> Result<(), Error> {
        let events = self.read_current_run()?;
        // Every run's lifecycle events, read once, at the first added stage that serves a
        // criterion ([`RunCtx::land_if_landed`]).
        let mut lifecycle = None;
        // The fan-out template's inherited shape, the base every proposed unit's stage
        // carries below, as every baseline does. GATE INHERITANCE (spec 103, decided): a
        // proposal's own `gates` field is accepted for compatibility and UNIONED in
        // ([`union_gates`]), so a proposal can ADD a gate but never remove one the template
        // already runs. Computed once per call (like `gate` just below): a proposal's
        // coverage never changes which fan-out it belongs to within one harvest pass.
        let template = self.template_shape();
        // The plan-critique gate (Unit 1, spec 10) that HOLDS the fan-out until it
        // releases, if the workflow wires one. Computed once over the static gate stage
        // (always present) so it is stable as the loop mutates `stages`; None when no
        // gate is wired (the historical no-gate shape, untouched).
        let gate = critique_gate_name(stages);
        // PLAN-EPISODE ordering (spec 72, STATE PLACEMENT): the ONLY authority for
        // which episode is "later" is the log itself - the order each DISTINCT episode
        // identity is FIRST seen while folding THIS SAME forward pass. Built fresh on
        // every call (never a per-process/`RunCtx` field - round 5 proved any such
        // stand-in wrong on resume: a fresh process's pre-wave catch-up folds the WHOLE
        // run history through one call, so re-deriving the order from that one pass,
        // every time, is what makes a live incremental fold and a cold resume agree).
        let mut episode_order: HashMap<String, usize> = HashMap::new();
        // FINAL episode identity per unit id (spec 72 round-3 REJECT fix:
        // adv-u72c1r2-restamp-order-dependent-refine-still-dropped). A pre-pass over the
        // SAME events, mirroring the `episode_order` pre-registration above: for every id
        // that ever names a `UnitProposed`, resolve the episode of its LAST occurrence in
        // log order - i.e. exactly what `Stage.episode` reads once the whole forward pass
        // has finished folding every same-id refine. Without this, the ADD path's
        // `prior_owners` scan (below) read the STAGE's `episode` field, which the fold
        // branch mutates only at the moment ITS OWN same-id event is walked - so whether a
        // same-episode sibling's ADD correctly saw a refined unit's NEW episode depended on
        // which of the two same-episode events (the refine, or the sibling's ADD) the log
        // happened to order first. `render_plan_protocol` never constrains a planner's emit order
        // within one re_plan spawn, so both orders are production-reachable; THE SUPERSEDE
        // RULE is unconditional on event order ("never a stage from its OWN episode, in
        // any event order"). Resolving every id's FINAL episode BEFORE any prior_owners
        // scan runs removes the dependency entirely: the scan below now always compares
        // against the same value regardless of walk order, so the ADD-before-refine order
        // reads the refined unit's episode exactly as correctly as refine-before-ADD does.
        let mut final_episode: HashMap<String, String> = HashMap::new();
        for e in &events {
            if e.type_ != TYPE_UNIT_PROPOSED {
                continue;
            }
            let mut u: UnitProposed = match serde_json::from_slice(&e.data) {
                Ok(u) => u,
                Err(_) => continue,
            };
            if u.id.is_empty() {
                continue;
            }
            if let Some(spawn) = e.meta.get(META_SPAWN).filter(|s| !s.is_empty()) {
                u.episode = spawn.clone();
            }
            final_episode.insert(u.id, u.episode);
        }
        // Run-scoped (Gap 11, completing spec-06 unit-1): only THIS run's proposals
        // fold. A prior run's UnitProposed must never resurrect as live work - its
        // terminal states are (correctly) scoped OUT of `terminal`, so an unscoped
        // harvest here re-parks ancient units at attempt #0. Observed live: the first
        // run under the scoped binary rose u-metrics-mod from a weeks-dead aborted
        // run, a second time, BECAUSE of the scoping it evaded.
        for e in &events {
            if e.type_ != TYPE_UNIT_PROPOSED {
                continue;
            }
            let mut u: UnitProposed = match serde_json::from_slice(&e.data) {
                Ok(u) => u,
                Err(_) => continue,
            };
            // PLAN-EPISODE IDENTITY, the authoritative source (spec 72 round-2 REJECT
            // fix: f-c1-episode-writeside-unwired / sdet-c1-episode-writeside-unwired-
            // test-blindspot / adv-u72c1-writeside-unwired-independently-confirmed).
            // `render_plan_protocol` (below) never asks the planner to echo an `episode` value in
            // its UnitProposed JSON, so trusting `u.episode` from the DATA payload alone
            // left every REAL planner proposal's episode permanently empty - every real
            // proposal shared rank 0 and THE SUPERSEDE RULE could never fire in
            // production. META_SPAWN is already the authoritative, server-stamped
            // per-spawn identity (the spawn-bound MCP server's bound id, and the id
            // `rigger emit --spawn` names) - and one planner PASS
            // is exactly one spawn (`plan/implementer#0` for the initial wave,
            // `plan/replan#N` per critique-reject re-plan; see `re_plan`), so it is
            // already the conforming value PLAN-EPISODE IDENTITY calls for ("the planner
            // spawn's id is the natural choice") without asking the planner to author
            // anything. Prefer it when present; `u.episode` (the data field) stays the
            // FALLBACK - never removed, since the constraint requires the additive field
            // to keep working - so a hand-authored/seam-tested event, or a future
            // producer with its own reason to author an identity, with no META_SPAWN
            // stamp still resolves exactly as before.
            let stamp = e.meta.get(META_SPAWN).filter(|s| !s.is_empty());
            if let Some(spawn) = stamp {
                u.episode = spawn.clone();
            }
            // Register this proposal's episode's rank the moment its FIRST event is
            // seen (spec 72: "a proposal whose episode is LATER, by log order of the
            // episodes' first events, supersedes"). Every `UnitProposed` this episode
            // ever emits marks its arrival, whether it goes on to the same-id fold path,
            // the ADD path, or is skipped outright - so the rank reflects the episode's
            // true first appearance, not just its surviving proposals'.
            let u_episode_rank = {
                let next = episode_order.len();
                *episode_order.entry(u.episode.clone()).or_insert(next)
            };
            if u.id.is_empty() {
                continue;
            }
            // By the stamp alone: `u.episode` falls back to the payload, which names no chooser.
            let run_at = RunAt::read_map(&u.run_at, stamp.map_or(PROPOSAL_CHOOSER, String::as_str));
            // Update-in-place on a same-id re-emit (spec 31 crit 1). A `UnitProposed`
            // whose id already names a stage is a REFINEMENT, never a second unit: FOLD
            // its re-emitted text, `needs` (with the plan-critique gate-hold re-applied),
            // `run_at` and gates into that ONE stage instead of skipping. Before this, the
            // re-emit hit the `proposed.contains` short-circuit and was dropped, so a same-id
            // refine never "took" and the planner had to mint a NEW id, ADDING a second unit
            // per criterion - the rule-7 duplicate-ownership the loop could not clear.
            //
            // We fold ONLY when the id names an actual PROPOSED unit (already in
            // `proposed`) that this harvest holds neither integrated nor terminal. Two
            // guards, both load-bearing:
            //   - `proposed.contains(&u.id)`: a same-id proposal can only REFINE a unit
            //     that came from a prior `UnitProposed` this run. A collision with a
            //     RESERVED/infrastructure stage - the `plan`/`plan-critique` gate or a
            //     synthesized baseline, NONE of which are in `proposed` - must be skipped
            //     exactly as the pre-spec-31 `stages.contains_key -> continue` did: folding
            //     into the gate would clobber its fan-out hold (`with_gate_hold` adds
            //     nothing when the id IS the gate), and the add path below must never
            //     `stages.insert` over a reserved stage.
            //   - `!integrated && !terminal`: a late refinement never changes a unit whose
            //     work is over, nor one a wave of this process ran. A unit an earlier process
            //     started and did not end is in neither set, so this process's first harvest,
            //     run before any wave, takes its refine and the unit reads it when it is next
            //     entered. A unit a compensation clears re-enters at the choice harvested
            //     before the compensation: the next wave can admit it before any harvest runs,
            //     and a later refine reaches it only at a harvest that finds it in neither
            //     set. No harvest runs inside a wave, so none changes a unit while it runs.
            //
            // THE TEXT FOLD: the refine's text resolves exactly as a first proposal's does
            // ([`RunCtx::resolve_served_criterion`]; unmatched text stays raw, the add
            // path's genuinely-new sub-unit shape), and replaces the unit's coverage ONLY
            // when it resolves to the criterion the unit already serves. A RETARGET (text
            // resolving to a DIFFERENT criterion) keeps the unit's text and criterion: moving
            // `existing.coverage` WITHOUT also re-running the add path's baseline
            // re-supersession would orphan the vacated criterion (its baseline was already
            // removed) and double-own the new one - breaking the one-unit-per-criterion
            // invariant THIS criterion owns. The refused retarget records a `ScopeCreep`
            // signal, keyed on the refining event's log position so every later harvest and
            // a resume's cold fold record it once (the key carries no `/gate:`, so
            // [`unit_of_gate_key`] never reads it as a gate key). A refine with no text keeps
            // the unit's text.
            //
            // Re-folding on a later harvest is idempotent: it REPLACES `needs`, the text and
            // each agent's `run_at` entry with the same values (never appends), and the log's
            // later refine is folded last, so an identical event sequence rebuilds an identical
            // DAG.
            if stages.contains_key(&u.id) {
                if proposed.contains(&u.id)
                    && !integrated.contains(&u.id)
                    && !terminal.contains(&u.id)
                {
                    let refined_needs = with_gate_hold(u.needs, &u.id, gate.as_ref());
                    let refined_text = (!u.coverage.trim().is_empty()).then(|| {
                        self.resolve_served_criterion(&u.coverage, &u.criterion_id)
                            .unwrap_or_else(|| (String::new(), u.coverage.clone()))
                    });
                    if let Some(existing) = stages.get_mut(&u.id) {
                        existing.needs = refined_needs;
                        existing.run_at.lay_over(run_at);
                        match refined_text {
                            Some((served, text)) if served == existing.criterion_id => {
                                existing.coverage = text;
                            }
                            Some(_) => self.emit_keyed(
                                &format!("{}/refine-retarget#{}", u.id, e.position),
                                TYPE_SCOPE_CREEP,
                                json!({
                                    "unit": u.id,
                                    "reason": "same-id refine resolves to a criterion its unit does not serve; the unit keeps its text and criterion",
                                }),
                            )?,
                            None => {}
                        }
                        // GATE INHERITANCE (spec 103, decided): a same-id refine is one
                        // of the three ways a proposal reaches the DAG, so its own
                        // named gates (if any) are unioned onto the existing list too -
                        // never overwritten, never dropped. `existing.gates` already
                        // carries the template's list (stamped by the add path below on
                        // this unit's FIRST proposal), so unioning onto IT rather than
                        // a freshly-read template gate list preserves every earlier
                        // proposal's additions as well - monotonic growth only.
                        existing.gates = union_gates(&existing.gates, &u.gates);
                        // spec 72 round-2 REJECT fix (sdet-c1-refine-branch-never-
                        // restamps-episode / adv-u72c1-refine-staleness-order-
                        // independent-confirmed): without this, a stage refined in a
                        // LATER episode than the one that first added it kept its
                        // ORIGINAL, stale episode rank forever - so that SAME later
                        // episode's own genuinely-new sibling for the same criterion
                        // read it as "from an earlier episode" and wrongly reaped it,
                        // in either event order (episode_order is a pure function of
                        // first-seen log order, so no ordering within the call can
                        // rescue a stale stamp). THE SUPERSEDE RULE is unconditional on
                        // this point ("never a stage from its OWN episode, in any event
                        // order"), so the refining event's own episode must ride along
                        // with its needs. Guarded off a baseline (which carries no
                        // episode identity of its own - `st.baseline` is the always-
                        // earliest sentinel instead) for defense in depth; structurally
                        // unreachable today since a baseline's id is never in
                        // `proposed`, so this branch can never be entered for one.
                        if !existing.baseline {
                            existing.episode = u.episode.clone();
                        }
                    }
                }
                continue;
            }
            // Seen once already but not in the DAG (a prior scope-creep refusal, which
            // records its signal and adds no stage): keep skipping, never re-emit it.
            if proposed.contains(&u.id) {
                continue;
            }
            proposed.insert(u.id.clone());
            // Anti-fragmentation (§8): in a spec-driven run, a proposed unit with no
            // spec criterion is scope creep - refuse it and record the event, never
            // silently add it to the DAG.
            if !self.deps.criteria.is_empty() && u.coverage.trim().is_empty() {
                self.emit(
                    TYPE_SCOPE_CREEP,
                    json!({"unit": u.id, "reason": "proposed unit has no spec_criterion"}),
                )?;
                continue;
            }
            // Supersede the deterministic baseline (the duplication fix): the planner,
            // told to REFINE, re-proposes one unit per criterion - exactly the baselines
            // the conductor already synthesized. Without this, a criterion would get TWO
            // units doing the same work (the baseline AND the planner's unit), colliding
            // at integrate and doubling the work. So a planner unit that serves a
            // criterion SUPERSEDES that criterion's baseline: we remove the baseline so
            // the planner's unit replaces it (one unit per criterion).
            //
            // The match is on the STABLE ID the planner echoes (spec 18 §3.3), not on
            // re-normalized prose: a planner that PARAPHRASES or TRUNCATES a long
            // criterion it was told to copy verbatim used to produce a proposal that no
            // longer prose-matched its baseline, so both ran (the highest-risk failure).
            // With the id echoed, a paraphrase still resolves to its criterion. The
            // whitespace-normalized prose comparison is kept as a FALLBACK so a
            // hand-authored proposal (or an older planner) that copies the criterion
            // VERBATIM with no id still supersedes. We resolve the served criterion
            // against the run's CRITERIA (not the surviving baselines), so a real split
            // whose sibling already removed the shared baseline still resolves and is
            // never mis-flagged as genuinely-new.
            //
            // THE STAMP (spec 72): the resolved criterion's stable id, carried onto the
            // Stage this proposal becomes below. Stays empty (never participates in a
            // future supersede match, per the global constraint) unless `served`
            // resolves just below - an empty coverage or a genuinely-new unmatched
            // proposal never gets one, exactly like a non-baseline stage always has.
            let mut resolved_criterion_id = String::new();
            // Spec 103, criterion 2 (adv-u103c2-guard-blind-to-unmatched-subunit): set
            // ONLY in the unmatched-proposal branch just below, so
            // `assert_no_ungated_fanout_unit` can tell a genuinely-new sub-unit apart
            // from every other empty-`criterion_id` stage. See the field's own doc
            // comment on `Stage`.
            let mut unmatched_fanout_proposal = false;
            if !u.coverage.trim().is_empty() {
                // Resolve the served criterion through `resolve_served_criterion`: the
                // echoed stable id FIRST, then a whitespace-normalized prose fallback
                // (spec 18 §3.3). This is the ADD path: it both resolves coverage AND
                // supersedes the served criterion's baseline as one coupled step - the two
                // are inseparable, which is exactly why the same-id fold path above takes a
                // refine's text only on the criterion its unit already serves.
                let served = self.resolve_served_criterion(&u.coverage, &u.criterion_id);
                if let Some((criterion_id, coverage)) = served {
                    // Enforce ONE LIVE UNIT PER CRITERION (the dual-chain fix): remove
                    // every stage, neither integrated nor terminal, already serving this
                    // criterion FROM AN EARLIER EPISODE (spec 72, THE SUPERSEDE RULE) -
                    // the conductor-synthesized baseline AND any EARLIER planner unit for
                    // it - so this unit REPLACES whatever an earlier episode left owning
                    // the criterion. Removing only the baseline (the pre-spec-72 fix) let
                    // a SECOND planner unit, re-emitted with a new id after the baseline
                    // was already consumed by the first, be ADDED as a duplicate: an
                    // unwinnable dual-chain (two units per criterion) the plan-critique
                    // rejects on rule 7 and no later emission can undo.
                    //
                    // EARLIER, never merely "present": a baseline always counts as earlier
                    // than every episode (it predates the planner entirely, hence no
                    // episode rank of its own - `st.baseline` is the sentinel). A
                    // planner-added stage's owning episode is compared by RANK - the log
                    // order its first event was seen in THIS pass - against `u`'s own
                    // episode, so a SAME-episode stage (a real split, or this exact
                    // proposal seen again) is NEVER removed, in any event order (round 2's
                    // probe): `u_episode_rank`, not `<=`, keeps a stage's own rank from
                    // ever comparing less than itself. We GUARD on neither integrated nor
                    // terminal, so a unit a wave of this process ran, or whose work ended
                    // in a prior window, is never removed; matched by the stored criterion
                    // id. Removing ALL earlier owners (not just one) collapses even a
                    // pre-existing dual-chain to a single owner in one harvest.
                    let prior_owners: Vec<String> = stages
                        .iter()
                        .filter(|(name, st)| {
                            if integrated.contains(*name)
                                || terminal.contains(*name)
                                || st.criterion_id != criterion_id
                            {
                                return false;
                            }
                            if st.baseline {
                                return true;
                            }
                            // Consult the pre-pass FINAL episode for this id (never the
                            // mid-walk-mutated `st.episode`) so the answer is stable
                            // regardless of whether this id's own same-id refine has been
                            // walked yet in THIS pass (round-3 REJECT fix, see the
                            // `final_episode` pre-pass above). `st.episode` stays the
                            // fallback for defense in depth - unreachable for any real
                            // non-baseline stage, which is always seeded from a
                            // `UnitProposed` this same pre-pass also walked.
                            let owner_episode = final_episode.get(*name).unwrap_or(&st.episode);
                            // THE LEGACY TIER (spec 72 BACK-COMPAT, u72-resume-catchup-
                            // legacy): a stage whose owning proposal carried NO logged
                            // episode (the empty-string identity every pre-spec-72
                            // `UnitProposed` deserializes to) belongs to one implicit
                            // LEGACY episode, FIXED between the baseline and every
                            // identified episode - never ranked by first-occurrence like
                            // a real episode's `episode_order` rank. Two legacy owners
                            // are mutual siblings (neither supersedes the other); an
                            // identified (non-empty-episode) proposal supersedes ANY
                            // legacy owner unconditionally; and a legacy proposal never
                            // supersedes an identified owner. Comparing legacy by
                            // first-seen rank instead (the pre-spec-72-shape default,
                            // before this unit) reads correctly ONLY because production
                            // legacy events happen to predate every identified one in the
                            // log - a coincidence of chronology, not a guarantee - and
                            // gets a hand-authored or out-of-order history backwards (see
                            // `a_legacy_proposal_never_supersedes_an_identified_episodes_
                            // owner_even_when_logged_later`). Only once BOTH sides are
                            // identified does the rank comparison (unchanged from c1)
                            // decide who is earlier.
                            if owner_episode.is_empty() {
                                !u.episode.is_empty()
                            } else if u.episode.is_empty() {
                                false
                            } else {
                                let st_rank =
                                    *episode_order.get(owner_episode).unwrap_or(&usize::MAX);
                                st_rank < u_episode_rank
                            }
                        })
                        .map(|(name, _)| name.clone())
                        .collect();
                    for owner in prior_owners {
                        stages.remove(&owner);
                    }
                    // The superseding unit's coverage OPENS with the EXACT criterion text,
                    // so it grounds on and records the real criterion even when the planner
                    // paraphrased, and keeps whatever ownership sentence a split part
                    // carries past it, so two parts of one criterion never become twins
                    // and each part's contract names the half it owns ([`part_coverage`],
                    // applied by the resolution above).
                    u.coverage = coverage;
                    // THE STAMP (spec 72, outcome-level): carry the criterion's own
                    // stable id onto the stage this proposal becomes - not only a
                    // conductor-synthesized baseline gets one from here on. Without this
                    // a LATER episode's supersede scan above could only ever find a
                    // baseline (long superseded by the time a second episode replans),
                    // never a planner-added stage - exactly the defect spec 72's Problem
                    // describes and this unit's test pins.
                    resolved_criterion_id = criterion_id;
                } else if !self.deps.criteria.is_empty() {
                    // A proposal that maps to NO acceptance criterion is a genuinely-new
                    // sub-unit (a real split the planner intends). It STILL runs - the
                    // existing behavior for real splits - but is made LEGIBLE, not silent,
                    // by a visible `unmatched-proposal` signal recorded on the EXISTING
                    // decision surface (no new event type, per the global constraint), so
                    // the extra unit shows up in the current-blocker line (§4) instead of
                    // appearing unexplained.
                    //
                    // Stamp the positive marker (spec 103, criterion 2) so
                    // `assert_no_ungated_fanout_unit` can hold THIS stage to its fan-out
                    // template's gates without also catching the plan/plan-critique
                    // infrastructure or an unrelated authored stage, both of which share
                    // this same empty `criterion_id` but are never a fan-out proposal.
                    unmatched_fanout_proposal = true;
                    self.emit(
                        contextgraph::TYPE_DECISION_MADE,
                        json!({
                            "id": format!("unmatched-proposal:{}", u.id),
                            "summary": format!(
                                "unmatched-proposal: proposed unit {} maps to no baseline criterion id; running it as a genuinely-new sub-unit",
                                u.id
                            ),
                            "governs": [],
                        }),
                    )?;
                }
            }
            // Hold the fan-out behind the plan-critique gate (the resume-safety fix, spec
            // 10 done-when 1: ONLY an approve releases the wave). A conductor-synthesized
            // baseline inherits `[plan-critique, plan]` from the implement template, so it
            // is naturally held; a PLANNER-proposed unit's `needs` (`render_plan_protocol`) name
            // only sibling unit ids, NEVER the gate, so without this it would be scheduled
            // the moment `plan` integrates - and on a RESUME the pre-gate planning wave
            // fans it out BEFORE the gate renders (or replays) its verdict, implementing a
            // decomposition three reviews may reject. Give every proposed fan-out unit the
            // gate as a dependency so `ready_stages` holds it - in the pre-gate wave AND
            // the main loop - until the gate INTEGRATES (an adjudicator approve); a
            // terminal-but-unintegrated (escalated) or still-parked (mid-review) gate never
            // surfaces it. The single hold the baselines already carry, now uniform - and
            // the SAME `with_gate_hold` authority the same-id fold path re-applies, so a
            // refined re-emit stays held behind the gate exactly as its first proposal was.
            let needs = with_gate_hold(u.needs, &u.id, gate.as_ref());
            let id = u.id.clone();
            stages.insert(
                u.id.clone(),
                Stage {
                    name: u.id,
                    // A proposal naming no implementer (`agent` is optional on the wire) is
                    // implemented by the template's agent, as its baseline would be: an empty
                    // agent would run the unit's gates with no implementer spawn.
                    agent: if u.agent.is_empty() {
                        template.agent.clone()
                    } else {
                        u.agent
                    },
                    needs,
                    coverage: u.coverage,
                    // GATE INHERITANCE (spec 103, decided): the template's gates are
                    // the base for BOTH branches that reach this insert - a proposal
                    // that supersedes a baseline (`resolved_criterion_id` set above)
                    // and a genuinely-new unmatched sub-unit (left empty) - unioned
                    // with any the proposal itself names, never overwritten by them.
                    gates: union_gates(&template.gates, &u.gates),
                    criterion_id: resolved_criterion_id,
                    // Record the episode that proposed this stage (spec 72), so a LATER
                    // episode's own supersede scan can compare against it - the read half
                    // of the same rank this proposal was just ranked by above.
                    episode: u.episode,
                    unmatched_fanout_proposal,
                    run_at,
                    // The rest of the template's inherited shape (its `on_pass`,
                    // `partition`, `review`, `autonomy`, `speculation_width` and
                    // `max_retries`), on both branches, as a baseline carries it.
                    ..template.clone()
                },
            );
            // A LANDED CRITERION IS NOT BUILT AGAIN: a unit whose criterion an earlier run of
            // this spec already integrated reaches Integrated here, as it enters the DAG, with
            // no spawn, so its dependents are ready at once. Decided here, where a resumed step
            // and a fresh step both add the unit, so the two agree; a unit already terminal in
            // this run (landed by an earlier step, or built) is left as it stands.
            if !terminal.contains(&id) && self.land_if_landed(&stages[&id], &mut lifecycle)? {
                integrated.insert(id.clone());
                terminal.insert(id);
            }
        }
        // THE DAG IS RECORDED: this is the one place the DAG's membership
        // changes once the run built it (the template's removal and the baselines come before the
        // first call; the supersede removal and every added proposal happen above), so the units
        // it now holds are recorded here whenever they differ from the latest record in the slice
        // read at the start. Every key of `stages` is a stage the conductor starts as a unit, so
        // the record is what the run owes ([`ledger::RunState::owed`]). Comparing with the log
        // keeps a repeated harvest, a replay and a resume over an unchanged DAG from appending,
        // and lets a process that died before the emit leave its record to the next one's
        // catch-up harvest; an empty DAG equals the empty set no record means.
        let recorded = ledger::recorded_dag(&events).map_err(|e| Error(e.to_string()))?;
        if stages.keys().ne(recorded.iter()) {
            let body = serde_json::to_value(ledger::DagRecorded::of(stages.keys()))
                .map_err(|e| Error(e.to_string()))?;
            self.emit(ledger::TYPE_DAG_RECORDED, body)?;
        }
        Ok(())
    }

    /// Resolve the acceptance criterion a proposal SERVES: match the planner-echoed
    /// stable id FIRST (spec 18 §3.3), then fall back to whitespace-normalized prose, so
    /// the id strictly takes precedence and a proposal that echoes a valid id never
    /// resolves to a different criterion whose text it happened to paste. Returns the
    /// served criterion's stable id and the coverage the proposal carries for it - the
    /// EXACT criterion text plus any ownership sentence past it ([`part_coverage`]) - or
    /// `None` when the proposal maps to no criterion (an empty coverage, or a
    /// genuinely-new split the planner intends).
    ///
    /// The criteria are DISPLAYED to the planner as `- [<id>] <text>` (`plan_protocol`),
    /// so a planner that echoes "the id shown next to that criterion" naturally copies
    /// the surrounding display brackets and emits `[c<pos>-<hex>]` while the baseline
    /// stores the UN-bracketed id; [`normalize_criterion_id`] strips the brackets so a
    /// compliant echo (either form) resolves. The prose fallback keeps a hand-authored
    /// proposal (or an older planner) that copies a criterion VERBATIM with no id working:
    /// it resolves to the longest criterion the text opens with ([`criterion_remainder`]),
    /// so a split part carrying its ownership sentence past the criterion still resolves.
    ///
    /// This is the ONE resolution authority for both of `harvest_proposed`'s paths. The
    /// ADD path resolves a proposal's coverage AND supersedes the served criterion's
    /// baseline as one coupled step. The same-id fold path (spec 31) resolves a refine's
    /// text the same way but takes it only when it resolves to the criterion the unit
    /// already serves: a retarget without that paired re-supersession would orphan the
    /// vacated criterion and double-own the retarget target.
    fn resolve_served_criterion(
        &self,
        coverage: &str,
        criterion_id: &str,
    ) -> Option<(String, String)> {
        if coverage.trim().is_empty() {
            return None;
        }
        let echoed_id = normalize_criterion_id(criterion_id);
        self.deps
            .criteria
            .iter()
            .enumerate()
            .find(|(i, c)| !echoed_id.is_empty() && echoed_id == criterion_stable_id(i + 1, c))
            .or_else(|| {
                self.deps
                    .criteria
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| criterion_remainder(c, coverage).is_some())
                    .min_by_key(|(_, c)| std::cmp::Reverse(normalize_ws(c).len()))
            })
            .map(|(i, c)| (criterion_stable_id(i + 1, c), part_coverage(c, coverage)))
    }
}

/// The coverage a proposal that resolved to `criterion` carries: the exact criterion text,
/// followed after a blank line by whatever `proposed` carries past it when `proposed` opens
/// with the criterion ([`criterion_remainder`]) - a split part's ownership sentence. A
/// verbatim copy, a paraphrase or a truncation carries the exact criterion alone. The one
/// authority for a proposal's coverage text, so every part of a split stays distinct while
/// the criterion stays the prefix every reader grounds and matches on.
fn part_coverage(criterion: &str, proposed: &str) -> String {
    match criterion_remainder(criterion, proposed) {
        Some(rest) if !rest.is_empty() => format!("{criterion}\n\n{rest}"),
        _ => criterion.to_string(),
    }
}

/// Re-apply the plan-critique gate-hold to a proposed unit's `needs` (spec 10 done-when
/// 1): a PLANNER-proposed unit's `needs` name only sibling unit ids, never the gate, so
/// without this hold it would be scheduled the moment `plan` integrates - fanning out a
/// decomposition three reviews may reject. Append the gate (idempotently - never twice,
/// and never to the gate itself) so `ready_stages` holds the unit until the gate
/// INTEGRATES. The ONE gate-hold authority shared by `harvest_proposed`'s add path and
/// its same-id fold path (spec 31), so a refined re-emit stays held exactly as its first
/// proposal was.
fn with_gate_hold(mut needs: Vec<String>, id: &str, gate: Option<&String>) -> Vec<String> {
    if let Some(g) = gate {
        if id != g && !needs.iter().any(|n| n == g) {
            needs.push(g.clone());
        }
    }
    needs
}

/// GATE INHERITANCE (spec 103, decided): `base` (the fan-out template's gate list, or
/// an already-unioned existing stage's) unioned with `additional` (a proposal's own
/// named gates) - `base`'s order preserved, then any of `additional` not already
/// present appended in the order given. Never drops an entry of `base`, so a proposal
/// can ADD a gate but never remove one: "a `gates` field on a proposal is accepted for
/// compatibility and unioned in."
fn union_gates(base: &[String], additional: &[String]) -> Vec<String> {
    let mut gates = base.to_vec();
    for g in additional {
        if !gates.contains(g) {
            gates.push(g.clone());
        }
    }
    gates
}

/// Normalize a planner-echoed `criterion_id` for the supersede match. The acceptance
/// criteria are DISPLAYED to the planner as `- [<id>] <text>` (`plan_protocol`), so a
/// planner that echoes "the id shown next to that criterion" naturally copies the
/// surrounding display brackets and emits `[c<pos>-<hex>]`, while the baseline stores
/// (and [`criterion_stable_id`] derives) the UN-bracketed `c<pos>-<hex>`. Strip the
/// surrounding brackets and incidental whitespace so the matcher tolerates the exact
/// form the display invites: a compliant echo then supersedes its one baseline instead
/// of re-opening the paraphrase duplicate this unit exists to kill (spec 18 §3.3). A
/// stable id never contains `[`/`]`, so trimming them from both ends is loss-free, and
/// `render_plan_protocol` tells the planner the brackets are display delimiters, so the prompt
/// and the matcher agree that either form (with or without brackets) resolves.
fn normalize_criterion_id(id: &str) -> &str {
    id.trim().trim_matches(|c| c == '[' || c == ']').trim()
}

/// The evidence map folded into a unit's `verified` status (item 4): the gates that
/// governed the unit, under the `verified` key, so the ledger records WHAT verified
/// it. Empty when the unit ran no gates.
fn verified_evidence(gates: &[String]) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if !gates.is_empty() {
        m.insert(
            "verified".to_string(),
            format!("gates passed: {}", gates.join(", ")),
        );
    }
    m
}

/// The evidence map folded into a unit's `reviewed` status (item 4): the
/// adjudicator's verdict reason under the `review` key. An empty reason still
/// records that review approved, so the ledger's per-unit evidence is never empty
/// after a reviewed run.
fn review_evidence(reason: &str) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    let r = reason.trim();
    if r.is_empty() {
        m.insert("review".to_string(), "approved".to_string());
    } else {
        m.insert("review".to_string(), r.to_string());
    }
    m
}

/// The cause wire's (spec 69, criterion 3) closed vocabulary: every `UnitFailed` this
/// conductor emits carries exactly one of these, stamped from the branch that actually
/// failed it - never inferred downstream (status/watch just read it). `gate:<name>` (via
/// [`gate_failure_cause`]) and `infra:<kind>` carry a dynamic suffix; the other two are
/// the fixed tags below.
///
/// - [`CAUSE_REJECT`]: an adjudicator/review verdict rejected the unit - the direct
///   per-unit reject, a standalone/fan-out review reject, a plan-critique DAG-critique
///   reject (which runs no gates at all), a compensation revert (a LATER unit's review
///   proved this one wrong - a deferred reject, since the disqualifying signal is itself
///   a review verdict), and a producer's own commit touching a path outside its output
///   (spec 88 criterion 4: the conductor's OWN scope check refuses the unit's output,
///   the same kind of refusal a review verdict is), and a record the implementer emitted
///   that the emit guard refused ([`Deps::check_emit`]: the guard refuses the unit's output
///   the same way).
/// - [`CAUSE_INTEGRATE_CONFLICT`]: the merge landed cleanly but the POST-MERGE re-gate
///   went red - a batch-mate's already-integrated change combined into a broken tree -
///   or a producer's cherry-pick of its output conflicted with a concurrent operator
///   commit there (spec 88 criterion 4: the same "a conflict blocked landing
///   this unit's work" shape, textual git conflict either way). Distinguished from a
///   plain gate failure at the BRANCH POINT where it is detected (`integration.blocked`
///   or [`PlanCommitOutcome::Conflict`]), never inferred from the shared evidence
///   accumulator both cases populate for the retry prompt.
/// - The `infra:<kind>` causes ([`is_infra_cause`]) name an infrastructure failure of a
///   unit's stage, which is never charged (F3): the stage reruns at the same attempt and
///   records the cause on an [`STATUS_INFRA_RETRY`] mark, never on a `UnitFailed`.
///   [`CAUSE_INFRA_SPAWN`] is a mid-spawn driver crash (a non-zero exit, a non-usage-limit
///   error, a live host's wall-clock stop) of the implementer, the sdet-author or a review
///   tier ([`SPAWN_CRASH_MARKER`]) - the usage-limit case never reaches here at all
///   (spec 06 unit 6: wait-until-reset + re-spawn); [`CAUSE_INFRA_GATE`] a gate red whose
///   every failing gate is of the taxonomy's `infra` class ([`GateOutcome::infra`]);
///   [`CAUSE_INFRA_REVIEW`] an adjudicator reject blaming infrastructure
///   ([`spawn::Adjudication::is_infra_fault`]); [`CAUSE_INFRA_HANDOVER`] an author session (the
///   implementer or the sdet-author) that ended without its handover line
///   ([`RunCtx::handover_miss`]), whose rerun continues that session.
/// - [`CAUSE_GIT_REFUSED`]: a content step refused the unit's own work after its session ended
///   (git refusing a checkpoint commit or the merge of the run branch into its worktree, or
///   the conflict-marker guard refusing the commit before git ran): the unit's failure,
///   charged with the refusal as its evidence ([`RunCtx::charge_refused_work`]), never an
///   outage.
const CAUSE_REJECT: &str = "reject";
const CAUSE_INTEGRATE_CONFLICT: &str = "integrate-conflict";
const CAUSE_INFRA_SPAWN: &str = "infra:spawn";
const CAUSE_INFRA_GATE: &str = "infra:gate";
const CAUSE_INFRA_REVIEW: &str = "infra:review";
const CAUSE_INFRA_HANDOVER: &str = "infra:handover";
const CAUSE_GIT_REFUSED: &str = "git-refused";

/// The most characters of a missed hand-over's last line its evidence records.
const HANDOVER_LAST_LINE_CHARS: usize = 200;

/// Whether a stage failure's `cause` is an infrastructure failure (F3): the ONE predicate a
/// unit's stage asks before it charges a remediation attempt, over every infra source the
/// cause wire names.
fn is_infra_cause(cause: &str) -> bool {
    [
        CAUSE_INFRA_SPAWN,
        CAUSE_INFRA_GATE,
        CAUSE_INFRA_REVIEW,
        CAUSE_INFRA_HANDOVER,
    ]
    .contains(&cause)
}

/// The cause a review reject stamps: [`CAUSE_INFRA_REVIEW`] when the adjudicator's verdict
/// line (`reason`, its raw output) blames infrastructure, else [`CAUSE_REJECT`].
fn review_failure_cause(reason: &str) -> String {
    if spawn::Adjudication::parse(reason).is_some_and(|a| a.is_infra_fault()) {
        CAUSE_INFRA_REVIEW.to_string()
    } else {
        CAUSE_REJECT.to_string()
    }
}

/// The `gate:<name>` cause (spec 69, criterion 3) for a plain gate-suite failure: the
/// FIRST failing gate's id, parsed off the `"{gate}: {evidence}"` convention
/// [`RunCtx::run_gates`] already formats every evidence string with. Falls back to
/// `gate:unknown` on empty evidence - defensive; `run_gates` never returns a failing
/// [`GateOutcome`] with none.
fn gate_failure_cause(evidence: &[String]) -> String {
    let name = evidence
        .first()
        .and_then(|e| e.split_once(": "))
        .map(|(name, _)| name)
        .unwrap_or("unknown");
    format!("gate:{name}")
}

/// The decision protocol every stage's prompt carries: how it records a decision
/// ([`EMIT_PROTOCOL`]) and what the record does ([`EMIT_LIVE`]).
fn emit_protocol() -> String {
    format!("{EMIT_PROTOCOL}{EMIT_LIVE}")
}

/// The protocol a PLANNER (a `produces: dag`) stage follows: what the conductor does with the
/// planner's output and the `UnitProposed` shape it reads, never how to plan - the planning
/// policy lives in the planner's persona. The conductor has ALREADY created one deterministic
/// baseline implement unit per acceptance criterion, which the planner REFINES; each
/// refinement is a `UnitProposed` carrying the spec criterion it serves. Its groups' `{criteria}`
/// slot holds the run's acceptance `criteria`, one line each ([`PLAN_NO_CRITERIA`] when there is
/// none), `{implementer}` the `implementer` agent id the conductor assigned the baseline and
/// `{agents}` the agent ids of a unit, `agents`, whose group is left out when there is none.
/// After that group, a `{models}` slot holds what is stated of the `offered` models
/// ([`host_models_block`]).
fn render_plan_protocol(
    implementer: &str,
    agents: &[String],
    offered: Option<&[HostModel]>,
    criteria: &[String],
) -> String {
    let criteria = if criteria.is_empty() {
        PLAN_NO_CRITERIA.to_string()
    } else {
        // Prefix each criterion with the SAME stable id its baseline carries
        // (spec 18 section 3.3): 1-based position, matching `baseline_units`, so the id
        // the planner echoes equals the id `harvest_proposed` matches against.
        criteria
            .iter()
            .enumerate()
            .map(|(i, c)| format!("- [{}] {c}", criterion_stable_id(i + 1, c)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let unit_agents = if agents.is_empty() {
        ""
    } else {
        PLAN_UNIT_AGENTS
    };
    fill(
        &[
            PLAN_ROLE,
            PLAN_SPLIT_ID_ECHO,
            PLAN_PAIRING,
            PLAN_COPY_TEXT,
            PLAN_REAL_SPLIT,
            PLAN_UNIT_PROPOSED,
            unit_agents,
            "{models}",
            PLAN_UNMATCHED,
            PLAN_CRITERIA_LEAD,
        ]
        .concat(),
        &[
            ("implementer", implementer),
            ("agents", &agents.join(", ")),
            ("models", &host_models_block(offered)),
            ("criteria", &criteria),
        ],
    )
}

/// What a prompt states of the models the session host offers: [`HOST_MODELS_LEAD`] and one
/// [`HOST_MODEL_ROW`] per model in the host's order, its text escaped so that it stays on its
/// row, with [`HOST_MODEL_NO_EFFORTS`] for an empty effort list. [`HOST_MODELS_UNKNOWN`] where
/// `offered` is None.
fn host_models_block(offered: Option<&[HostModel]>) -> String {
    let Some(models) = offered else {
        return HOST_MODELS_UNKNOWN.to_string();
    };
    let mut block = HOST_MODELS_LEAD.to_string();
    for model in models {
        let efforts = if model.efforts.is_empty() {
            HOST_MODEL_NO_EFFORTS.to_string()
        } else {
            escaped_list(&model.efforts)
        };
        block.push_str(&fill(
            HOST_MODEL_ROW,
            &[
                ("value", &debug_escaped(&model.value)),
                ("description", &debug_escaped(&model.description)),
                ("efforts", &efforts),
            ],
        ));
    }
    block
}

/// A unit's `choices` as a prompt states them: each agent's [`DAG_CHOICE`] in agent-id order,
/// its values escaped, joined by `; `. [`DAG_NO_CHOICE`] stands for an empty `choices` and for
/// each value a choice leaves unstated.
fn choices_text(choices: &RunAtMap) -> String {
    let stated = |text: String| {
        if text.is_empty() {
            DAG_NO_CHOICE.to_string()
        } else {
            text
        }
    };
    let agents = choices.0.iter().map(|(agent, choice)| {
        fill(
            DAG_CHOICE,
            &[
                ("agent", &debug_escaped(agent)),
                ("models", &stated(escaped_list(&choice.models))),
                ("effort", &stated(debug_escaped(&choice.effort))),
                ("why", &stated(debug_escaped(&choice.why))),
            ],
        )
    });
    stated(agents.collect::<Vec<_>>().join("; "))
}

/// Build the plan-critique reviewer prompt (Unit 1, spec 10): the task framing and the
/// output contract, never the method, which stands in each reviewer's persona. It names
/// those decomposition rules, lists the proposed unit DAG, each unit with what its agents were
/// chosen to run at ([`choices_text`]), and the deterministic rule-6
/// blast-radius analysis, `overlap`, whose overlap header says the listed units are serialized
/// only when `serialized` (the partition rule is in force for each of them) and otherwise that
/// they run side by side unless one `needs` the other. Every file list is bounded and the overlap
/// block is under its byte budget ([`DagOverlap`]); when either leaves anything out, a sentence
/// says how to read it through the lookup verbs. It closes with the verdict paragraph, whose cause contract tells a
/// defect in a criterion's own text (`spec-ambiguity`, which can stop the run - spec 112,
/// criterion 5) from one a re-plan can fix. On a re-review it
/// leads with the prior rejection so the reviewer judges the DAG against what was wrong before,
/// saying the planner revised it only when `revised` (a re-plan proposed at the round's
/// attempt). The same prompt feeds the adversary (which appends the
/// review_protocol and emits findings) and the adjudicator (whose stdout verdict gates the
/// fan-out).
fn build_dag_critique_prompt(
    stages: &BTreeMap<String, Stage>,
    radii: &[(String, Vec<String>)],
    overlap: &DagOverlap,
    serialized: bool,
    prior_reason: &str,
    revised: bool,
) -> String {
    let mut b = String::new();
    if !prior_reason.trim().is_empty() {
        b.push_str(&fill(
            DAG_PRIOR_REJECT,
            &[("prior_reason", prior_reason.trim())],
        ));
        b.push_str(if revised {
            DAG_REVISED_SINCE_REJECT
        } else {
            DAG_UNCHANGED_SINCE_REJECT
        });
    }
    b.push_str(DAG_CRITIQUE_OPENER);
    b.push_str(DAG_UNITS_HEADER);
    let mut left_out = false;
    for (name, files) in radii {
        let st = &stages[name];
        let criterion = if st.coverage.trim().is_empty() {
            DAG_NO_CRITERION
        } else {
            st.coverage.trim()
        };
        let needs = if st.needs.is_empty() {
            DAG_NO_NEEDS.to_string()
        } else {
            st.needs.join(", ")
        };
        let radius = if files.is_empty() {
            DAG_NO_RADIUS.to_string()
        } else {
            let (list, capped) = overlap.file_list(files);
            left_out |= capped;
            list
        };
        b.push_str(&fill(
            DAG_UNIT_ROW,
            &[
                ("name", name),
                ("criterion", &debug_escaped(criterion)),
                ("needs", &needs),
                ("radius", &radius),
                ("choice", &choices_text(&st.run_at)),
            ],
        ));
    }
    let (block, block_left_out) = overlap.block(serialized, DAG_OVERLAP_BUDGET_BYTES);
    b.push_str(&block);
    if left_out || block_left_out {
        b.push_str(&fill(
            DAG_OVERLAP_RECOVERY,
            &[("named", &DAG_FILES_NAMED.to_string())],
        ));
        b.push_str(LOOKUP_VERBS);
    }
    // The verdict paragraph and its cause contract (spec 112, criterion 5): the gate stops
    // the run on a `spec-ambiguity` reject a re-plan did not clear, so the cause must tell
    // a defect in a criterion's own text from one a re-plan can fix.
    b.push_str(&fill(
        DAG_CRITIQUE_CONTRACT,
        &[("spec_ambiguity", spawn::CAUSE_SPEC_AMBIGUITY)],
    ));
    b
}

/// How many files a plan-critique file list names, those the fewest proposed units hold first; it
/// counts the rest.
const DAG_FILES_NAMED: usize = 3;

/// The plan critique's byte budget for its overlap block.
const DAG_OVERLAP_BUDGET_BYTES: usize = 64 * 1024;

/// Rule 6's overlap over the critiqued units' blast radii, as the plan critique shows it: how many
/// units hold each file, the files so many units hold that they stand once in one common row, and
/// the pairs that share a file and run side by side.
struct DagOverlap {
    /// How many units hold each file.
    holders: HashMap<String, usize>,
    /// How many units the plan proposes.
    units: usize,
    /// The fewest units a common file is held by: more than half of them, and at least three, so
    /// a file only two units share stays their pair's own.
    least: usize,
    /// The files at least `least` units hold.
    common: Vec<String>,
    /// Whether any two units share a file.
    shares: bool,
    /// The pairs `(a, other, shared)` that share a file and that no `needs` orders, directly or
    /// through other units, each `shared` holding the files it shares outside `common`; the pairs
    /// sharing the most such files come first, so a budget elides those sharing the fewest.
    pairs: Vec<(String, String, Vec<String>)>,
}

impl DagOverlap {
    /// The overlap of the units of `stages` whose blast radii are `radii`.
    fn new(stages: &BTreeMap<String, Stage>, radii: &[(String, Vec<String>)]) -> Self {
        let mut holders: HashMap<String, usize> = HashMap::new();
        for (_, files) in radii {
            for file in files.iter().collect::<BTreeSet<_>>() {
                *holders.entry(file.clone()).or_default() += 1;
            }
        }
        let units = radii.len();
        let least = (units / 2 + 1).max(3);
        let common: Vec<String> = holders
            .iter()
            .filter(|(_, held)| **held >= least)
            .map(|(file, _)| file.clone())
            .collect();
        let conflicts = blast_radius_conflicts(radii);
        let shares = !conflicts.is_empty();
        let after: HashMap<&str, BTreeSet<&str>> = radii
            .iter()
            .map(|(name, _)| (name.as_str(), needs_closure(stages, name)))
            .collect();
        let mut pairs: Vec<(String, String, Vec<String>)> = conflicts
            .into_iter()
            .filter(|(a, other, _)| {
                !after[a.as_str()].contains(other.as_str())
                    && !after[other.as_str()].contains(a.as_str())
            })
            .map(|(a, other, shared)| {
                let outside = shared.into_iter().filter(|f| holders[f] < least).collect();
                (a, other, outside)
            })
            .collect();
        pairs.sort_by_key(|(_, _, shared)| std::cmp::Reverse(shared.len()));
        DagOverlap {
            holders,
            units,
            least,
            common,
            shares,
            pairs,
        }
    }

    /// `files` as one file list ([`DAG_FILE_LIST`]): their count and at most [`DAG_FILES_NAMED`]
    /// of them, those the fewest units hold first, the rest counted ([`DAG_FILES_MORE`]); and
    /// whether it left any out.
    fn file_list(&self, files: &[String]) -> (String, bool) {
        let mut ranked: Vec<&String> = files.iter().collect::<BTreeSet<_>>().into_iter().collect();
        ranked.sort_by_key(|f| self.holders.get(*f).copied().unwrap_or(0));
        let rest = ranked.len().saturating_sub(DAG_FILES_NAMED);
        let named: Vec<&str> = ranked
            .iter()
            .take(DAG_FILES_NAMED)
            .map(|f| f.as_str())
            .collect();
        let more = if rest > 0 {
            fill(DAG_FILES_MORE, &[("rest", &rest.to_string())])
        } else {
            String::new()
        };
        let list = fill(
            DAG_FILE_LIST,
            &[
                ("count", &ranked.len().to_string()),
                ("files", &named.join(", ")),
                ("more", &more),
            ],
        );
        (list, rest > 0)
    }

    /// The overlap block: [`DAG_OVERLAP_DISJOINT`] when no two units share a file,
    /// [`DAG_OVERLAP_ORDERED`] when `needs` orders every pair that does, else its header, which
    /// says the listed pairs are serialized only when `serialized`, the common row when any file
    /// is common, and one row per side-by-side pair while the block stays under `budget_bytes`,
    /// the pairs over it counted in one row. Also whether it left any file or pair out.
    fn block(&self, serialized: bool, budget_bytes: usize) -> (String, bool) {
        if !self.shares {
            return (DAG_OVERLAP_DISJOINT.to_string(), false);
        }
        if self.pairs.is_empty() {
            return (DAG_OVERLAP_ORDERED.to_string(), false);
        }
        let mut b = String::from(if serialized {
            DAG_OVERLAP_HEADER
        } else {
            DAG_OVERLAP_UNSERIALIZED_HEADER
        });
        let mut left_out = false;
        if !self.common.is_empty() {
            let (files, capped) = self.file_list(&self.common);
            left_out |= capped;
            b.push_str(&fill(
                DAG_OVERLAP_COMMON_ROW,
                &[
                    ("least", &self.least.to_string()),
                    ("units", &self.units.to_string()),
                    ("files", &files),
                ],
            ));
        }
        let elided_row =
            |elided: usize| fill(DAG_OVERLAP_ELIDED, &[("elided", &elided.to_string())]);
        let rows = self.pairs.iter().map(|(a, other, shared)| {
            let (files, capped) = if shared.is_empty() {
                (DAG_OVERLAP_ONLY_COMMON.to_string(), false)
            } else {
                self.file_list(shared)
            };
            let row = fill(
                DAG_OVERLAP_ROW,
                &[("a", a), ("other", other), ("shared", &files)],
            );
            (row, capped)
        });
        let room = budget_bytes.saturating_sub(b.len() + elided_row(self.pairs.len()).len());
        let kept = within_budget(rows, usize::MAX, room, |(row, _)| row.len());
        let elided = self.pairs.len() - kept.len();
        for (row, capped) in &kept {
            left_out |= capped;
            b.push_str(row);
        }
        if elided > 0 {
            b.push_str(&elided_row(elided));
        }
        (b, left_out || elided > 0)
    }
}

/// The stages `name` needs, directly or through other stages of `stages`; a need no stage is named
/// by ends its step.
fn needs_closure<'a>(stages: &'a BTreeMap<String, Stage>, name: &str) -> BTreeSet<&'a str> {
    let mut reached = BTreeSet::new();
    let mut todo: Vec<&str> = stages
        .get(name)
        .map(|st| st.needs.iter().map(String::as_str).collect())
        .unwrap_or_default();
    while let Some(next) = todo.pop() {
        if let Some((key, st)) = stages.get_key_value(next) {
            if reached.insert(key.as_str()) {
                todo.extend(st.needs.iter().map(String::as_str));
            }
        }
    }
    reached
}

/// The lead a re-plan's prompt opens with, ahead of the planner's own prompt: the plan
/// critique's rejection `feedback` ([`REPLAN_LEAD`]), then how the re-plan's ids refine or replace
/// the units an earlier pass proposed ([`REPLAN_ID_CONTRACT`]).
fn re_plan_lead(feedback: &str) -> String {
    format!(
        "{}{REPLAN_ID_CONTRACT}",
        fill(REPLAN_LEAD, &[("feedback", feedback.trim())])
    )
}

/// The protocol a REVIEW agent (a lens or the adversary) follows so its findings
/// reach the shared context graph - the cross-agent memory the three tiers
/// communicate THROUGH. A reviewer records each finding by calling rigger_emit; the
/// projector folds it ABOUT the files it concerns, and the later tiers (and concurrent
/// lenses) retrieve it via grounding + rigger_peers, never via the conductor splicing one
/// agent's stdout into another's prompt. When to record a finding, and what to do with one
/// another reviewer already raised, are guidance the communication and working-discipline
/// built-ins state, so the protocol carries, for a finding, only the tool, its data and what the
/// record reaches ([`REVIEW_FINDING_PROTOCOL`] and [`REVIEW_FINDING_LIVE`]), then the reviewer
/// discipline.
///
/// `actor` is the reviewer's ROLE token, its step's [`review_step_role`] (`lens:<agent>` or
/// `adversary`, with `@<k>` from a kind's second step on), that the finding's `by` field carries.
/// This is what makes finding attribution reach the SAME log the adjudicator's `SpawnResult` lands
/// on: the emit callback stamps [`contextgraph::META_ACTOR`] on the finding for us, but
/// an OUT-OF-PROCESS reviewer (a hosted session) emits its finding
/// through `rigger_emit` or `rigger emit`, which stamp no actor - so on THAT path, where the
/// adjudicator's upheld/cause `SpawnResult` is the only place the verdict is recorded, the `by`
/// field is the sole attribution
/// the review-quality folds (finding survival, adversary precision, per-tier cost) can key an
/// upheld finding on. Carrying the role token (not the raw agent id) keeps it consistent with the
/// [`spawn_id`] role the per-tier `SpawnResult` cost fold reads, so both driver paths attribute a
/// finding the same single way. See [`crate::metrics`].
///
/// `pub(crate)` so the canary runner (spec 13, unit 5) appends the SAME finding-emission
/// protocol to its reviewer prompts, so a canary reviewer attributes each finding by the
/// same `by` role token the live review-quality folds key on - one protocol, not two.
///
/// `carries_cache` is whether the reviewer's spawn environment carries the unit's review
/// cache ([`reviewer_carries_build_cache`]); the protocol ends with
/// [`reviewer_discipline`] of it, so the build cache sentence reaches only a reviewer that has
/// one.
pub fn review_protocol(actor: &str, carries_cache: bool) -> String {
    format!(
        "{}{REVIEW_FINDING_LIVE}{}",
        fill(REVIEW_FINDING_PROTOCOL, &[("actor", actor)]),
        reviewer_discipline(carries_cache)
    )
}

/// The reviewer contract a review-tier prompt ends with: [`REVIEWER_DISCIPLINE`], followed by
/// [`REVIEWER_BUILD_CACHE`] when `carries_cache` - the spawn's environment carries the unit's
/// review cache ([`reviewer_carries_build_cache`]).
///
/// It carries only what the harness enforces or provides, never a method of review. A REVIEW
/// ROUND LEAVES THE TREE IT REVIEWED (spec 103, criterion 6): [`REVIEWER_DISCIPLINE`]'s two
/// sentences spell out in prose what [`RunCtx::guard_review_round_tree`] enforces at runtime - a
/// reviewer that behaves like an implementer and edits the unit's own worktree leaves exactly the
/// residue that guard exists to catch, name in a lesson, and restore. The cache the harness
/// provides, [`REVIEWER_BUILD_CACHE`], which [`RunCtx::spawn_env`] resolves in the reviewer's
/// environment, is held apart because a reviewer whose tree has no unit sibling (a standalone
/// review stage, a plan critique), or whose workflow's `build.env` declares no variable over
/// `{build_cache}`, carries no such cache, and a sentence naming one would be false there. The review method - never re-running the battery or a gate its [`gate_evidence_block`]
/// shows green, the one targeted reproduction in a scratch worktree, and never running a gate's
/// command as the gate runs it - is guidance, so it sits under the working-discipline body's
/// `## When you review` section, which reaches a reviewer through [`crate::instructions::compose`].
/// Shared by [`review_protocol`] (the lens and adversary tiers, which also record findings through
/// it) and [`adjudicator_contract`] (whose stdout is a verdict, never a finding, so its prompt
/// never reaches `review_protocol` at all) - ONE contract, so all three tiers carry identical
/// wording rather than three hand-copied near-duplicates.
fn reviewer_discipline(carries_cache: bool) -> String {
    let cache = if carries_cache {
        REVIEWER_BUILD_CACHE
    } else {
        ""
    };
    format!("{REVIEWER_DISCIPLINE}{cache}")
}

/// What an adjudicator is told of its attempt's choice ([`adjudicator_contract`]): the choice
/// in force for its unit, the agent ids a reject's `run_at` may key, and the models the host
/// offers, `None` when they were not read.
type ChoiceTold<'a> = (&'a RunAtMap, &'a [String], Option<&'a [HostModel]>);

/// The contract every adjudicator's prompt carries after its review base
/// ([`RunCtx::run_adjudicator`]): the [`reviewer_discipline`] of `carries_cache`, then what its
/// verdict line names beside the verdict, approve or reject - the id of every finding it agrees
/// is real, a note among them ([`UPHELD_PROTOCOL`]), which is how a workflow's check-in stage
/// learns the notes it fixes ([`UPHELD_NOTES`], [`run_notes`]) - and, on a reject, its REQUIRED
/// list ([`REQUIRED_PROTOCOL`], [`RequiredItem`]), which the next attempt is handed
/// ([`PriorFailure::block`]) and the next review round holds it to ([`ReviewRound::block`]).
/// When it is `told` the choice this attempt ran at, its unit's agent ids and the models the
/// host offers, it closes with how a reject states what those ids run at from the next attempt
/// on ([`NEXT_PROTOCOL`]), then the choice ([`CHOICE_THIS_ATTEMPT`], [`choices_text`]) and the
/// models ([`host_models_block`]).
fn adjudicator_contract(carries_cache: bool, told: Option<ChoiceTold<'_>>) -> String {
    let next = told.map(|(choice, agents, offered)| {
        fill(
            &[NEXT_PROTOCOL, CHOICE_THIS_ATTEMPT, "{models}"].concat(),
            &[
                ("agents", &agents.join(", ")),
                ("choice", &choices_text(choice)),
                ("models", &host_models_block(offered)),
            ],
        )
    });
    format!(
        "{}{UPHELD_PROTOCOL}{UPHELD_NOTES}{REQUIRED_PROTOCOL}{}",
        reviewer_discipline(carries_cache),
        next.unwrap_or_default()
    )
}

/// The block the check-in stage's first prompt ends with when the run's review upheld any
/// finding (`notes`, from [`run_notes`]): each note once, with its locations and text, each
/// escaped ([`debug_escaped`]) as a reviewer wrote it, and what the stage does with them. Empty
/// for no note, so the stage's prompt is then unchanged.
fn notes_block(notes: &[RunNote]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let mut block = String::from(RUN_NOTES_HEADER);
    for note in notes {
        let at = if note.about.is_empty() {
            String::new()
        } else {
            format!(" ({})", escaped_list(&note.about))
        };
        block.push_str(&format!(
            "- {}{at}: {}\n",
            debug_escaped(&note.id),
            debug_escaped(&note.summary)
        ));
    }
    block.push_str(RUN_NOTES_CLOSING);
    block
}

/// `items` joined by `, `, each escaped ([`debug_escaped`]), so a newline in one cannot end
/// the line that lists them.
fn escaped_list(items: &[String]) -> String {
    items
        .iter()
        .map(|item| debug_escaped(item))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A LATER REVIEW ROUND: an earlier round judged the unit at `base` and sent it back, its
/// worktree has since changed `delta` ([`RunCtx::round_delta`]), and `required` is the
/// REQUIRED list that round left open - the one this attempt's implementer was handed. A
/// round no earlier round of the same branch preceded is a first round and has none.
struct ReviewRound {
    base: String,
    delta: Vec<String>,
    required: Vec<RequiredItem>,
    /// The DecisionMade id ([`audit_id`]) each REQUIRED pattern item's line names as this
    /// attempt's implementer's audit record.
    audit: String,
}

impl ReviewRound {
    /// Whether `item` holds the unit back on this round: a correctness defect anywhere, or any
    /// finding whose path names a file of the delta this round reviewed ([`required_names`]).
    /// Every other item is the operator's.
    fn blocks(&self, item: &RequiredItem) -> bool {
        item.correctness
            || self
                .delta
                .iter()
                .any(|path| required_names(&item.path, path))
    }

    /// The block every review tier's prompt ends with on this round: what it reviews (the
    /// delta, each path escaped ([`debug_escaped`]), and the REQUIRED list) and the rule that
    /// splits what it finds outside the delta.
    fn block(&self) -> String {
        let delta = if self.delta.is_empty() {
            DELTA_NONE.to_string()
        } else {
            escaped_list(&self.delta)
        };
        let required = if self.required.is_empty() {
            ROUND_REQUIRED_NONE.to_string()
        } else {
            format!(
                "{ROUND_REQUIRED_HEADER}{}",
                required_lines(
                    &self.required,
                    &fill(ROUND_PATTERN, &[("audit", &self.audit)])
                )
            )
        };
        format!(
            "{}{required}{ROUND_OUTSIDE_DELTA}",
            fill(ROUND_LEAD_IN, &[("base", &self.base), ("delta", &delta)])
        )
    }
}

/// The review packet's count cap: the most files whose hunks it carries ([`packet_hunks`]); every
/// file after them is listed as elided.
const PACKET_VERBATIM_N: usize = 64;

/// The review packet's byte cap: a hard bound on the hunks it carries ([`packet_hunks`]), so a
/// large change never blows a reviewer's prompt; every file past it is listed with the read that
/// fetches it.
const PACKET_BUDGET_BYTES: usize = 96 * 1024;

/// The review packet's count cap on each of its row lists, the commits and the changed files: the
/// most rows it lists before one row counts the rest.
const PACKET_ROWS_N: usize = 64;

/// The review packet's byte cap on each of its row lists, beside [`PACKET_ROWS_N`].
const PACKET_ROWS_BYTES: usize = 8 * 1024;

/// THE REVIEW PACKET a review round's every step reads ([`ReviewPacket::block`]): the change from
/// `base` to `head`, the round-start sha the round judges, read from git once when the round
/// starts ([`RunCtx::review_packet`]), so no reviewer spends a read fetching it.
struct ReviewPacket {
    /// Where the commits and the hunks start: the unit's fork point on a first round, the
    /// round-start sha of the round that sent the unit back on a later one.
    base: String,
    /// The round-start sha: the commit the round judges and the one an approve lands.
    head: String,
    /// What git read, or `None` when a read failed.
    change: Option<PacketChange>,
    /// The paths the REQUIRED items of the round that sent the unit back name; empty on a first
    /// round.
    required: Vec<String>,
}

/// The change a [`ReviewPacket`] carries, as git read it.
struct PacketChange {
    /// Every commit `base..head` adds, oldest first.
    commits: Vec<CommitLine>,
    /// The range the file list reads over: the unit's whole change, from its fork point.
    whole: String,
    /// Every file `whole` changed, by path.
    files: Vec<FileDiff>,
    /// Every file `base..head` changed: the files whose hunks the packet carries, the same as
    /// `files` on a first round.
    delta: Vec<FileDiff>,
}

impl ReviewPacket {
    /// The packet, in order: its header naming the range; then, when git read the change, the
    /// commits, the whole unit's files with their line counts, each list capped by
    /// [`packet_rows`], each REQUIRED item's path the round's change left untouched, the hunks
    /// [`packet_hunks`] keeps, a row for each binary file of the round's change, and the files it
    /// elides with the read that fetches each - or, when a read failed, that read for the whole
    /// range. Every path is escaped ([`debug_escaped`]), so no path forges a row.
    fn block(&self) -> String {
        let range = [("base", self.base.as_str()), ("head", self.head.as_str())];
        let mut b = fill(REVIEW_PACKET_HEADER, &range);
        let Some(change) = &self.change else {
            b.push_str(&fill(PACKET_UNREADABLE, &range));
            return b;
        };
        b.push_str(&fill(
            PACKET_COMMITS_HEADER,
            &[("count", &change.commits.len().to_string())],
        ));
        b.push_str(&packet_rows(
            change.commits.iter().map(|commit| {
                fill(
                    PACKET_COMMITS_ROW,
                    &[("sha", &commit.sha), ("subject", &commit.subject)],
                )
            }),
            change.commits.len(),
            |rest| {
                fill(
                    PACKET_COMMITS_ELIDED,
                    &[("count", &rest.to_string()), range[0], range[1]],
                )
            },
        ));
        let (added, removed) = change
            .files
            .iter()
            .filter_map(|f| f.lines)
            .fold((0u64, 0u64), |(a, r), (x, y)| {
                (a + u64::from(x), r + u64::from(y))
            });
        b.push_str(&fill(
            PACKET_FILES_HEADER,
            &[
                ("range", &change.whole),
                ("count", &change.files.len().to_string()),
                ("added", &added.to_string()),
                ("removed", &removed.to_string()),
            ],
        ));
        b.push_str(&packet_rows(
            change.files.iter().map(|file| {
                let (status, path) = (file.status.to_string(), packet_path(file));
                match file.lines {
                    Some((added, removed)) => fill(
                        PACKET_FILES_ROW,
                        &[
                            ("status", &status),
                            ("path", &path),
                            ("added", &added.to_string()),
                            ("removed", &removed.to_string()),
                        ],
                    ),
                    None => packet_binary_row(file),
                }
            }),
            change.files.len(),
            |rest| {
                fill(
                    PACKET_FILES_ELIDED,
                    &[("count", &rest.to_string()), ("range", &change.whole)],
                )
            },
        ));
        let required: BTreeSet<&str> = self.required.iter().map(String::as_str).collect();
        for path in required {
            if required_path(path).is_some()
                && !change.delta.iter().any(|f| packet_file_is(f, path))
            {
                b.push_str(&fill(
                    PACKET_REQUIRED_UNCHANGED,
                    &[("path", &debug_escaped(path)), ("base", &self.base)],
                ));
            }
        }
        let (kept, elided) = packet_hunks(&change.delta, &self.required);
        let binary: Vec<&FileDiff> = change.delta.iter().filter(|f| f.lines.is_none()).collect();
        if !kept.is_empty() || !binary.is_empty() {
            b.push_str(PACKET_HUNKS_HEADER);
            for file in kept {
                b.push_str(&file.patch);
            }
            for file in binary {
                b.push_str(&packet_binary_row(file));
            }
        }
        if !elided.is_empty() {
            b.push_str(&fill(PACKET_ELIDED_HEADER, &range));
            for file in elided {
                let (added, removed) = file.lines.unwrap_or_default();
                b.push_str(&fill(
                    PACKET_ELIDED_ROW,
                    &[
                        ("path", &packet_path(file)),
                        ("added", &added.to_string()),
                        ("removed", &removed.to_string()),
                    ],
                ));
            }
        }
        b
    }
}

/// How a review packet names `file`: its path, or `old -> new` for a rename or copy, each path
/// escaped ([`debug_escaped`]) so a newline in a path cannot forge a row.
fn packet_path(file: &FileDiff) -> String {
    let path = debug_escaped(&file.path);
    match &file.old_path {
        Some(old) => format!("{} -> {path}", debug_escaped(old)),
        None => path,
    }
}

/// The review packet's row for the binary file `file`: its status letter and its path.
fn packet_binary_row(file: &FileDiff) -> String {
    fill(
        PACKET_BINARY_ROW,
        &[
            ("status", &file.status.to_string()),
            ("path", &packet_path(file)),
        ],
    )
}

/// The rows of one of the review packet's lists, `rows` of `total`, rendered lazily: the leading
/// ones [`within_budget`] keeps under [`PACKET_ROWS_N`] rows and [`PACKET_ROWS_BYTES`], then, when
/// it left any out, the row `rest` renders counting them.
fn packet_rows(
    rows: impl Iterator<Item = String>,
    total: usize,
    rest: impl Fn(usize) -> String,
) -> String {
    let kept = within_budget(rows, PACKET_ROWS_N, PACKET_ROWS_BYTES, String::len);
    let left_out = total - kept.len();
    let mut b = kept.concat();
    if left_out > 0 {
        b.push_str(&rest(left_out));
    }
    b
}

/// Whether `file` is a change the REQUIRED item path `required` names ([`required_names`]): its
/// path, or the path a rename or copy left.
fn packet_file_is(file: &FileDiff, required: &str) -> bool {
    required_names(required, &file.path)
        || file
            .old_path
            .as_deref()
            .is_some_and(|old| required_names(required, old))
}

/// The repository path the REQUIRED item path `required` spells, in each spelling an
/// adjudicator writes one: trimmed, without a leading `./`, without the line or range it points
/// at (`:12`, `:12-14`) and without a trailing `/`. `None` when nothing is left, as for a
/// pattern item's empty path: such a path names nothing.
fn required_path(required: &str) -> Option<&str> {
    let mut plain = required.trim();
    while let Some(rest) = plain.strip_prefix("./") {
        plain = rest;
    }
    while let Some((file, at)) = plain.rsplit_once(':') {
        let line = at.starts_with(|c: char| c.is_ascii_digit())
            && at.chars().all(|c| c.is_ascii_digit() || c == '-');
        if !line {
            break;
        }
        plain = file;
    }
    Some(plain.trim_end_matches('/')).filter(|plain| !plain.is_empty())
}

/// Whether the REQUIRED item path `required` names the repository path `path`: the path
/// [`required_path`] spells is `path`, or a directory holding it.
fn required_names(required: &str, path: &str) -> bool {
    required_path(required).is_some_and(|plain| {
        path.strip_prefix(plain)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

/// The files of `delta` whose hunks a review packet carries, and the files its caps leave out,
/// each in the order the packet lists them: the files `required` names first, then the rest, each
/// group smallest patch first and then by path. Each file is kept when its [`Budget`] of
/// [`PACKET_VERBATIM_N`] files and [`PACKET_BUDGET_BYTES`] admits it beside the files kept
/// before it, so a file over the bytes left is elided alone and filling goes on; every file past
/// the count cap is elided. A binary file has no hunk, so it is in neither list.
fn packet_hunks<'a>(
    delta: &'a [FileDiff],
    required: &[String],
) -> (Vec<&'a FileDiff>, Vec<&'a FileDiff>) {
    let order = |f: &'a FileDiff| {
        let named = required.iter().any(|path| packet_file_is(f, path));
        (!named, f.patch.len(), f.path.as_str())
    };
    let mut text: Vec<&'a FileDiff> = delta.iter().filter(|f| f.lines.is_some()).collect();
    text.sort_by(|a, b| order(a).cmp(&order(b)));
    let mut budget = Budget::new(PACKET_VERBATIM_N, PACKET_BUDGET_BYTES);
    text.into_iter().partition(|f| budget.admit(f.patch.len()))
}

/// Whether an adjudicator's `output` rejects without naming a single item it requires fixed:
/// a reject a later review round cannot hold the next attempt to. A reject blaming
/// infrastructure judged no code, so it requires nothing and is never this (F3).
fn rejects_without_required(output: &str) -> bool {
    !verdict_approves(output)
        && spawn::Adjudication::parse(output)
            .is_some_and(|a| a.verdict.is_some() && a.required.is_empty() && !a.is_infra_fault())
}

/// The first line of the `reviewed` evidence of a later round's reject that converged: every
/// item it required was a finding outside its delta and no correctness defect, so each went to
/// the operator. The verdict text follows it.
const CONVERGED: &str = "converged";

/// The first line of the `reviewed` evidence of a later round that reused the approve recorded
/// under `key` ([`RunCtx::reuse_approve`]) of the tree at `sha`, which it judged again unchanged.
/// The reused verdict's own evidence follows it.
fn approve_reused(key: &str, sha: &str) -> String {
    format!("approve reused from {key}: tree unchanged since {sha}")
}

/// One `- <path>: <finding>` line per REQUIRED item, followed for a pattern item by its
/// [`PATTERN_LABEL`] line, the trimmed shape and then `record`, the block's record sentence:
/// the one rendering the implementer's prior-failure block and a later round's review block
/// share, each passing its own record sentence. The adjudicator wrote the path, the finding
/// and the shape, so each is escaped ([`debug_escaped`]) and a newline in one cannot forge a
/// line.
fn required_lines(items: &[RequiredItem], record: &str) -> String {
    items
        .iter()
        .map(|item| {
            let mut line = format!(
                "- {}: {}\n",
                debug_escaped(&item.path),
                debug_escaped(&item.finding)
            );
            let shape = item.pattern.trim();
            if !shape.is_empty() {
                line.push_str(&fill(PATTERN_LABEL, &[("shape", &debug_escaped(shape))]));
                line.push_str(record);
            }
            line
        })
        .collect()
}

/// The DecisionMade id unit `unit`'s attempt `attempt` records its whole-tree audit of a
/// REQUIRED pattern item under: the one id the implementer's `PATTERN:` line asks for and the
/// next review round's names.
fn audit_id(unit: &str, attempt: u32) -> String {
    format!("audit-{unit}-{attempt}")
}

/// Gap-15 prompt budget: the most-recent governing decisions kept VERBATIM in a
/// prompt. Older ones collapse into a single visible elision note. The store keeps
/// the full history; only this prompt slice narrows.
pub const DECISIONS_VERBATIM_N: usize = 12;

/// Gap-15 prompt budget: a hard byte cap on the verbatim body of the
/// decisions-that-govern section. Verbatim rendering stops as soon as the next
/// entry would cross this budget (whichever of it and [`DECISIONS_VERBATIM_N`]
/// binds first), so a pile of chunky rejection verdicts can never blow the prompt.
pub const DECISIONS_BUDGET_BYTES: usize = 24 * 1024;

/// Gap-17 prompt budget: the most-recent lessons kept VERBATIM in a prompt. Lessons
/// are terse one-liners recorded once per escalation, so the count that keeps the
/// section actionable matches the decisions count.
pub const LESSONS_VERBATIM_N: usize = 12;

/// Gap-17 prompt budget: a hard byte cap on the verbatim body of the lessons section.
/// Lessons are the smallest of the three sections (short summaries, few of them), so
/// this is the tightest budget; the older remainder collapses into a visible note.
pub const LESSONS_BUDGET_BYTES: usize = 12 * 1024;

/// Gap-17 prompt budget: the most-recent findings kept VERBATIM in a prompt. Findings
/// are the PRIMARY cross-tier review channel (a later tier addresses or refutes them),
/// so a larger count survives verbatim than for decisions or lessons before the byte
/// budget takes over.
pub const FINDINGS_VERBATIM_N: usize = 24;

/// Gap-17 prompt budget: a hard byte cap on the verbatim body of the findings section.
/// Findings were measured 4-8x larger than decisions on a hot file (~95KiB about
/// conductor.rs, ~187KiB about main.rs, spec 07 line 11), so this is the LARGEST of the
/// three per-section budgets - still hard-bounded so an unbounded review history can
/// never blow the prompt, but generous enough to carry the findings a later tier weighs.
pub const FINDINGS_BUDGET_BYTES: usize = 48 * 1024;

/// Spec 29c criterion 1 prompt budget: how many code-entity DEFINITIONS the code-neighborhood
/// section keeps verbatim - the code half of the unified graph the ONE seeded traversal surfaces
/// around the touched files, ordered by (file, line, id) so the earliest-in-file definitions
/// render first. Sized like the findings count so a broad neighborhood still lists the definitions
/// an agent reads first, with the remainder collapsed into a visible note.
const CODE_NEIGHBORHOOD_VERBATIM_N: usize = 24;

/// Spec 29c criterion 1 prompt budget: a hard byte cap on the verbatim body of the
/// code-neighborhood section, so a large file's extracted definitions can never blow the prompt.
/// The store keeps the full graph; only this prompt slice narrows.
const CODE_NEIGHBORHOOD_BUDGET_BYTES: usize = 24 * 1024;

/// The unit's task block: its name and its acceptance criterion, verbatim. A worker's prompt is
/// its whole assignment, so the criterion it owns - the exact text the reviewer judges the unit
/// against - is stated in the prompt itself rather than left for the worker to infer from the
/// grounding context. Empty for the producer/planner (its refine protocol already lists every
/// criterion) and for a stage that owns no criterion (a plan-critique gate or conflict-resolution
/// spawn), whose prompts are unchanged.
fn task_block(st: &Stage) -> String {
    let criterion = st.coverage.trim();
    if is_producer(st) || criterion.is_empty() {
        return String::new();
    }
    fill(TASK_BLOCK, &[("name", &st.name), ("criterion", criterion)])
}

/// The design-intent node kinds (spec 29b) the design-intent grounding section surfaces (spec 29c
/// criterion 3): the RA / architecture doc / addendum that SPECIFIES a file, the load-bearing
/// decision / ADR that CONSTRAINS it, the handbook rule that GOVERNS it, and the local rationale
/// that explains it. A candidate is a node of one of these kinds that BINDS a touched file through
/// a code-binding design-intent edge - so the design half of the one graph reaches the agent
/// exactly when it is about to touch the ground the design intent covers.
const DESIGN_INTENT_KINDS: [&str; 4] = [
    contextgraph::KIND_DESIGN_DOC,
    contextgraph::KIND_ARCH_DECISION,
    contextgraph::KIND_HANDBOOK_RULE,
    contextgraph::KIND_RATIONALE,
];

/// The code-binding design-intent relations (spec 29b) that make a design-intent node "govern
/// these files": a doc SPECIFIES code, a decision CONSTRAINS code, a handbook rule GOVERNS code
/// (reusing [`contextgraph::REL_GOVERNS`]), a rationale explains code. A doc-to-doc / doc-to-code
/// CITATION ([`contextgraph::REL_DOC_REFERENCES`]) is deliberately EXCLUDED: a mere citation is not
/// design intent that governs or specifies the file, so the section stays honest to its header.
/// `REL_GOVERNS` is shared with the dev-loop `DECISION -> file` edge, but this section only ever
/// treats a node of a [`DESIGN_INTENT_KINDS`] kind as a candidate, so a `decision` node (rendered
/// by the decisions section) can never leak in through the shared relation.
const DESIGN_INTENT_RELS: [&str; 4] = [
    contextgraph::REL_SPECIFIES,
    contextgraph::REL_CONSTRAINS,
    contextgraph::REL_GOVERNS,
    contextgraph::REL_EXPLAINS,
];

/// Spec 29c criterion 3 prompt budget: how many design-intent nodes the section keeps verbatim,
/// ordered by id. Design intent is read from the tree, so no binding carries a log position to
/// date it by; id is a deterministic total order, NOT an authored-priority ranking - the section
/// carries the whole verbatim slice for the agent to honor, it does not rank them. Sized like the code-neighborhood / findings counts so a file with a broad design-intent footprint
/// still keeps a bounded, deterministic verbatim slice, with the remainder collapsed into a visible
/// recover-the-rest note.
const DESIGN_INTENT_VERBATIM_N: usize = 24;

/// Spec 29c criterion 3 prompt budget: a hard byte cap on the verbatim body of the design-intent
/// section, so a file with a large governing footprint can never blow the prompt. The store keeps
/// the full graph; only this prompt slice narrows.
const DESIGN_INTENT_BUDGET_BYTES: usize = 24 * 1024;

/// The ONE budget rule every capped record surface shares - the prompt sections (through
/// [`render_capped_section`]) and `rigger peers` / the `rigger_peers` tool alike: walking
/// `entries` in their ranked order (newest first for a prompt section, best-ranked first for
/// peers), keep the leading ones while fewer than `verbatim_n` are kept AND the next entry's
/// `size` still fits under `budget_bytes`; the first entry that crosses either cap ends the
/// slice, so the kept prefix is the best-ranked slice the caps allow and everything after it is
/// left out. Entries are produced lazily, so nothing past
/// the cut is rendered.
pub fn within_budget<T>(
    entries: impl IntoIterator<Item = T>,
    verbatim_n: usize,
    budget_bytes: usize,
    size: impl Fn(&T) -> usize,
) -> Vec<T> {
    let mut budget = Budget::new(verbatim_n, budget_bytes);
    entries
        .into_iter()
        .take_while(|entry| budget.admit(size(entry)))
        .collect()
}

/// The ONE admission rule behind every capped slice: an entry is admitted while fewer than
/// `verbatim_n` are admitted AND its bytes fit under `budget_bytes` beside every entry admitted
/// before it. [`within_budget`] stops at the first entry it refuses; [`packet_hunks`] walks on.
struct Budget {
    verbatim_n: usize,
    budget_bytes: usize,
    kept: usize,
    used: usize,
}

impl Budget {
    /// A budget of `verbatim_n` entries and `budget_bytes`, nothing admitted yet.
    fn new(verbatim_n: usize, budget_bytes: usize) -> Self {
        Self {
            verbatim_n,
            budget_bytes,
            kept: 0,
            used: 0,
        }
    }

    /// Whether an entry of `bytes` fits beside the entries admitted so far, counting it in when it
    /// does.
    fn admit(&mut self, bytes: usize) -> bool {
        let fits = self.kept < self.verbatim_n && self.used + bytes <= self.budget_bytes;
        if fits {
            self.kept += 1;
            self.used += bytes;
        }
        fits
    }
}

/// The SINGLE recent-N + byte-budget + elision-note core behind EVERY budgeted prompt section -
/// the three node sections (through [`write_capped_section`]) AND the code-neighborhood section
/// ([`write_code_neighborhood`]). Given the already-ranked, already-deduped `candidates` and a
/// `line` renderer, it writes `header`, renders the leading slice that stays under BOTH the count
/// cap (`verbatim_n`) and the byte cap (`budget_bytes`, whichever binds first), lets the caller
/// STRUCTURALLY restore any dependency of that slice (`restore` returns the extra entries - in the
/// caller's one ranked order - whose absence would dangle a rendered reference; the code section
/// restores nothing), renders and accounts for them HERE so restore never grows a second render
/// path, then collapses every candidate that is neither rendered nor restored into ONE visible
/// elision note built by `note`. Factoring it here means no section grows a divergent second
/// capping mechanism (the bespoke code-neighborhood cap loop is gone, resolving
/// arch-u29c-1-code-neighborhood-parallel-cap-writer) and the byte arm is the SAME code every
/// section's tests exercise.
#[allow(clippy::too_many_arguments)]
fn render_capped_section<'a>(
    b: &mut String,
    header: &str,
    candidates: &[&'a contextgraph::Node],
    verbatim_n: usize,
    budget_bytes: usize,
    line: &dyn Fn(&contextgraph::Node) -> String,
    restore: impl FnOnce(&BTreeSet<&'a str>) -> Vec<&'a contextgraph::Node>,
    note: impl Fn(usize) -> String,
) {
    if candidates.is_empty() {
        return;
    }
    b.push_str(header);
    b.push('\n');

    // The verbatim slice under the count / byte caps (the one [`within_budget`] rule), tracking
    // the ids actually rendered so dependency-restore can seed from them and the elision note can
    // exclude anything restored.
    let mut rendered_ids: BTreeSet<&'a str> = BTreeSet::new();
    let slice = within_budget(
        candidates.iter().map(|&n| (n, line(n))),
        verbatim_n,
        budget_bytes,
        |(_, entry)| entry.len(),
    );
    for (n, entry) in slice {
        b.push_str(&entry);
        rendered_ids.insert(n.id.as_str());
    }

    // Structural dependency-restore appends the entries the caller computed to keep the slice
    // fact-complete; rendering + accounting stay HERE so recall stays a SAFE SUPERSET and every
    // restored item leaves the elided count.
    for n in restore(&rendered_ids) {
        rendered_ids.insert(n.id.as_str());
        b.push_str(&line(n));
    }

    // Only candidates neither rendered under the cap nor restored count as elided-under-budget.
    let elided = candidates
        .iter()
        .filter(|n| !rendered_ids.contains(n.id.as_str()))
        .count();
    if elided > 0 {
        b.push_str(&note(elided));
    }
    b.push('\n');
}

/// Render ONE kind-filtered graph section (decisions, lessons, or findings) under the
/// shared Gap-17 prompt budget: the most-recent `verbatim_n` nodes render verbatim AND
/// stay under `budget_bytes` (whichever binds first), and the older remainder collapses
/// into ONE visible elision note naming the elided count and [`RECORD_RECOVERY`], reading an
/// elided record by id through the graph. This is the SINGLE budgeted-section writer behind all three
/// `graph_context` sections (the three thin wrappers below name each section's config),
/// so no section gets a divergent second capping mechanism and the earlier triplicated
/// node-section render loop (arch-u5) is collapsed into one. The store keeps the FULL
/// history - only this prompt slice narrows, and the trim is never silent.
///
/// `recency_rel` names the edge relation whose max source position dates each node so the
/// freshest survive the trim (ties break on id for a deterministic prompt): a decision is
/// dated by its own `GOVERNS` edge, a lesson or finding by its own `ABOUT` edge (all point
/// node -> file, so key on the `from` side). A superseded decision's `GOVERNS` edge is
/// invalidated (excluded from the subgraph), so it can reach a section only via the still
/// valid `SUPERSEDES` edge that carries its superseder's position; dating off the node's
/// OWN `recency_rel` edge alone denies it that inherited freshness, so a stale verdict
/// never crowds a current one out of the verbatim slice (sdet-u5 / arch-u5). `line` renders
/// one entry's body (the sections differ: findings name the raising reviewer, the rest do
/// not); `noun` names the unit in the elision note.
///
/// `by_relevance` selects the SINGLE lessons-slice divergence (spec 13b unit 2,
/// d13b-u2-injection-relevance-seam): when set, nodes rank by blast-radius RELEVANCE
/// (how many of the node's `recency_rel` targets fall inside the agent's grounded `seed`)
/// as the PRIMARY key, with recency the deterministic tie-break - so a lesson whose trigger
/// scope covers more of what the agent is about to touch outranks a merely-newer one. It is
/// added as a primary sort key rather than a forked writer so the one capping path stays
/// shared; the decisions and findings sections pass `false`, making relevance uniformly 0,
/// which collapses the order back to (recency, id) BYTE-IDENTICALLY to before (spec exclusion:
/// only the lessons slice gains relevance ranking).
/// The recency-dating core shared by every recency-ranked graph reader (spec 92 u92c6):
/// a node's recency is the max `source` position of its OWN edges whose `rel` equals
/// `recency_rel`, keyed on the `from` (node) side ONLY - never an edge that merely touches
/// the node as `to`. A decision's `GOVERNS` edge and a lesson/finding's `ABOUT` edge both
/// point node -> file, so `from` is always the narrative node itself; a `SUPERSEDES` edge
/// runs superseder -> superseded (`from` = the NEW decision), so keying on `from` alone
/// means a superseded decision is dated off its own (invalidated) `GOVERNS` edge, never off
/// the inbound `SUPERSEDES` edge carrying its superseder's fresh position. Dating off any
/// edge touching the node as EITHER endpoint would let a stale/superseded node inherit its
/// superseder's recency and crowd a genuinely live node out of a newest-N cap - the exact
/// bug this core exists to make impossible in more than one place. Shared by
/// [`write_capped_section`]'s budgeted prompt sections and `main`'s `rigger graph --around`
/// governance cap, so every reader of a subgraph dates "newest" the same one way (this is
/// `pub`, not `pub(crate)`, because the binary crate that calls it - `src/main.rs` - links
/// against this library crate as an external consumer, same as [`is_parked`]).
pub fn recency_by_own_edge<'a>(g: &'a Graph, recency_rel: &str) -> BTreeMap<&'a str, u64> {
    let mut recency: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &g.edges {
        if e.rel != recency_rel {
            continue;
        }
        let slot = recency.entry(e.from.as_str()).or_insert(0);
        *slot = (*slot).max(e.source);
    }
    recency
}

#[allow(clippy::too_many_arguments)]
fn write_capped_section<'g>(
    b: &mut String,
    g: &'g Graph,
    seed: &[String],
    kind: &str,
    recency_rel: &str,
    header: &str,
    noun: &str,
    verbatim_n: usize,
    budget_bytes: usize,
    by_relevance: bool,
    line: impl Fn(&contextgraph::Node) -> String,
) {
    // Recency per node id: the max source position of its own `recency_rel` edges, via the
    // shared core above. When `by_relevance`, a second walk over the SAME edges tallies how
    // many DISTINCT seed files each node is `recency_rel` to - its blast-radius relevance (0
    // for every node when the flag is off); kept as its own pass so the recency core stays
    // one thing, reused as-is rather than parameterized for a second, unrelated tally.
    let seed_set: BTreeSet<&str> = seed.iter().map(String::as_str).collect();
    let recency = recency_by_own_edge(g, recency_rel);
    let mut relevance: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    if by_relevance {
        for e in &g.edges {
            if e.rel != recency_rel {
                continue;
            }
            if seed_set.contains(e.to.as_str()) {
                relevance
                    .entry(e.from.as_str())
                    .or_default()
                    .insert(e.to.as_str());
            }
        }
    }
    let relevance_of = |id: &str| relevance.get(id).map(BTreeSet::len).unwrap_or(0);
    // The nodes of this kind with a non-empty summary, ranked most-RELEVANT first (when
    // `by_relevance`) then most-recent, id breaking any remaining tie for determinism.
    let mut nodes: Vec<&contextgraph::Node> = g
        .nodes
        .iter()
        .filter(|n| n.kind == kind)
        .filter(|n| n.attrs.get("summary").is_some_and(|s| !s.is_empty()))
        .collect();
    nodes.sort_by(|a, c| {
        let ra = recency.get(a.id.as_str()).copied().unwrap_or(0);
        let rc = recency.get(c.id.as_str()).copied().unwrap_or(0);
        relevance_of(&c.id)
            .cmp(&relevance_of(&a.id))
            .then_with(|| rc.cmp(&ra))
            .then_with(|| a.id.cmp(&c.id))
    });

    // The full ranked candidate pool BEFORE dedup narrows it: the dependency-restore
    // pass below recovers referenced items from here, so an item dedup drops is still
    // restorable (criterion 2 restores what "dedup OR the byte cap would have dropped").
    // A `Vec<&Node>` clone copies pointers only.
    let ranked = nodes.clone();

    // Normalize-and-dedup (spec 26, section 1): collapse entries whose CONTENT is
    // identical after whitespace normalization so a near-identical duplicate does not
    // consume the byte budget a second time. This runs BEFORE the recent-N / byte-budget
    // truncation below, on the assembled slice only - it never emits an event nor mutates
    // the graph/store (recall stays a safe superset applied at render). Key on the node's
    // normalized `summary` (the substantive text), NOT on the rendered line, whose id /
    // `by` provenance differs between the same entry recorded on two runs - keying on the
    // content is what collapses that cross-run duplication. `normalize_ws` is the SAME
    // single whitespace-folding authority the grounding / supersede path uses, so
    // "identical after normalization" means the same fold everywhere. Deterministic by
    // construction: `nodes` is already sorted, and `retain` keeps the FIRST occurrence per
    // key (its provenance is retained) while a `BTreeSet` of seen keys drops the
    // byte-identical remainder, so the kept entry is stable across identical runs.
    let mut seen: BTreeSet<String> = BTreeSet::new();
    nodes.retain(|n| {
        let summary = n.attrs.get("summary").map(String::as_str).unwrap_or("");
        seen.insert(normalize_ws(summary))
    });

    // Delegate the count / byte cap and the elision note to the SINGLE budgeted-section core,
    // supplying the restore closure that keeps THIS section's slice fact-complete and the note
    // naming [`RECORD_RECOVERY`] - reading an elided decision / lesson / finding by id through the
    // graph, since `rigger peers` keeps only its best-ranked records under a budget.
    render_capped_section(
        b,
        header,
        &nodes,
        verbatim_n,
        budget_bytes,
        &line,
        // Dependency-restore (spec 26, section 2): keep every rendered entry fact-complete. If a
        // rendered entry references another item of THIS kind through a graph edge in the SAME
        // `subgraph` result - a decision that SUPERSEDES another, say - and that referenced item
        // was dropped by the dedup pass or by the byte/count cap, restore it so the kept entry
        // carries no dangling reference. Restore is STRUCTURAL: it follows the edges the projection
        // recorded (never a text heuristic), and it only ever ADDS, so recall stays a SAFE SUPERSET
        // (section 2.4) - it never drops an item the un-restored slice contained.
        //
        // `by_id` maps every candidate of this kind (the PRE-dedup `ranked` pool, so an item dedup
        // dropped is still restorable) to its node; `refs` holds the same-kind reference edges among
        // those candidates. The worklist closes the rendered set under those edges - a restored
        // item's own references are followed too - so the whole slice is fact-complete; `seen`
        // doubles as the visited set (seeded with the already-rendered ids), so each item is
        // restored at most once, which bounds and determinizes the walk. The restored items return
        // in the ONE ranked order computed above, so identical input yields an identical slice.
        |rendered_ids: &BTreeSet<&'g str>| -> Vec<&'g contextgraph::Node> {
            let by_id: BTreeMap<&str, &contextgraph::Node> =
                ranked.iter().map(|n| (n.id.as_str(), *n)).collect();
            let mut refs: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
            for e in &g.edges {
                if by_id.contains_key(e.from.as_str()) && by_id.contains_key(e.to.as_str()) {
                    refs.entry(e.from.as_str())
                        .or_default()
                        .insert(e.to.as_str());
                }
            }
            let mut seen: BTreeSet<&str> = rendered_ids.iter().copied().collect();
            let mut restored_ids: BTreeSet<&str> = BTreeSet::new();
            let mut work: Vec<&str> = rendered_ids.iter().copied().collect();
            while let Some(from) = work.pop() {
                if let Some(targets) = refs.get(from) {
                    for &to in targets {
                        if seen.insert(to) {
                            restored_ids.insert(to);
                            work.push(to);
                        }
                    }
                }
            }
            ranked
                .iter()
                .copied()
                .filter(|n| restored_ids.contains(n.id.as_str()))
                .collect()
        },
        |elided: usize| {
            fill(
                ELISION_NOTE_RECORDS,
                &[
                    ("elided", &elided.to_string()),
                    ("noun", noun),
                    ("recover", RECORD_RECOVERY),
                ],
            )
        },
    );
}

/// Render one node's `- {id}: {summary}` line - the plain body shared by the decisions
/// and lessons sections.
fn plain_node_line(n: &contextgraph::Node) -> String {
    let summary = n.attrs.get("summary").map(String::as_str).unwrap_or("");
    record_line(&n.id, "", summary)
}

/// One record's line: `- {by} ({id}): {summary}` naming the reviewer `by` that raised it, or the
/// plain `- {id}: {summary}` when it names none. The one shape every record list renders.
fn record_line(id: &str, by: &str, summary: &str) -> String {
    if by.is_empty() {
        format!("- {id}: {summary}\n")
    } else {
        format!("- {by} ({id}): {summary}\n")
    }
}

/// A finding's [`record_line`], its `id`, its reviewer `by` and its `summary` each escaped
/// ([`debug_escaped`]): a reviewer writes all three, so a newline in one cannot forge a row.
fn finding_line(id: &str, by: &str, summary: &str) -> String {
    record_line(
        &debug_escaped(id),
        &debug_escaped(by),
        &debug_escaped(summary),
    )
}

/// Render the "Code neighborhood" section (spec 29c criterion 1): the code-entity DEFINITIONS the
/// unified `subgraph` traversal surfaces around the touched files - the code half of the one graph
/// (spec 29a) the run extracted. It is rendered from the SAME `Graph` the decisions / lessons /
/// findings sections read, so a single seeded traversal returns the code neighborhood, the
/// decisions/findings about the files, and the design-intent nodes together - replacing the
/// separate structural-grounder "Relevant locations" call `build_prompt_with_failure` used to
/// stitch in. Only call-target DEFINITION entities render (a member by [`member_files`], a
/// `code-entity` node carrying a `name` attr, whose kind passes `is_call_target`): a bare reference node folded from an `EdgeInferred`
/// event has no line/kind, so it is not a "read-first" location, and a field, a property or a
/// declaration takes no slot.
///
/// The file each definition lives in is its `query::member_file` (spec 119, THE MEMBER RULE), read
/// through [`member_files`], NEVER by string-parsing the node id here: the id format
/// `<file>::<path>` is the domain's (spec 119), `query::split_id` its one cut, so a render-layer
/// parse would be a second cut beside it. A definition whose file node is outside this seeded
/// subgraph is not a neighborhood "of these files", so it does not render.
///
/// Deterministic by construction: entities sort by (file, line, id) - a total order - and render
/// through the SHARED [`render_capped_section`] core under the count / byte cap, with the remainder
/// collapsed into ONE visible elision note. The note names `rigger graph --around <file>` - the
/// command that actually returns a code neighborhood (its subgraph nodes include code entities) -
/// per seed file, since `--around` takes a single id; NOT `rigger peers`, which prints only
/// decisions / lessons / findings and could never recover an elided definition.
/// The honest recovery command for an elided graph-sourced section (the code neighborhood AND the
/// design intent): `rigger graph --around <file>`, whose subgraph nodes INCLUDE the elided entries,
/// named per seed file since `--around` takes a single id. This is the ONE authority both `--around`
/// sections render their recovery text through, so the two elision notes can never drift apart
/// (resolving arch-u29c-3-around-recovery-duplicated-not-single-authority) - NEVER `rigger peers`,
/// which prints only decisions / lessons / findings and could recover neither an elided code
/// definition nor an elided design-intent node.
fn graph_around_recovery(seed: &[String]) -> String {
    match seed {
        [] => GRAPH_AROUND_ANY.to_string(),
        [one] => fill(GRAPH_AROUND_ONE, &[("seed", one)]),
        _ => fill(GRAPH_AROUND_EACH, &[("seeds", &seed.join(" "))]),
    }
}

/// Render the code neighborhood: the seeded subgraph's definitions a call resolves onto, by
/// file and line. A field, a property or a declaration takes no slot of the capped list.
fn write_code_neighborhood(b: &mut String, g: &Graph, seed: &[String]) {
    // Each definition's file, keyed by the definition's id: only a definition whose file node
    // this subgraph holds is in it.
    let file_of = member_files(g);
    let line_of = |n: &contextgraph::Node| -> u32 {
        n.attrs
            .get("line")
            .and_then(|l| l.parse::<u32>().ok())
            .unwrap_or(0)
    };
    let mut defs: Vec<&contextgraph::Node> = g
        .nodes
        .iter()
        .filter(|n| contextgraph::is_call_target(n.attrs.get("kind").map(String::as_str)))
        .filter(|n| file_of.contains_key(n.id.as_str()))
        .collect();
    defs.sort_by(|a, c| {
        let file_a = file_of.get(a.id.as_str()).copied().unwrap_or_default();
        let file_c = file_of.get(c.id.as_str()).copied().unwrap_or_default();
        file_a
            .cmp(file_c)
            .then_with(|| line_of(a).cmp(&line_of(c)))
            .then_with(|| a.id.cmp(&c.id))
    });

    let line = |n: &contextgraph::Node| -> String {
        let name = n.attrs.get("name").map(String::as_str).unwrap_or("");
        let kind = n.attrs.get("kind").map(String::as_str).unwrap_or("");
        let file = file_of.get(n.id.as_str()).copied().unwrap_or_default();
        format!("- {}:{}  {kind} {name}\n", file, line_of(n))
    };

    render_capped_section(
        b,
        CODE_NEIGHBORHOOD_HEADER,
        &defs,
        CODE_NEIGHBORHOOD_VERBATIM_N,
        CODE_NEIGHBORHOOD_BUDGET_BYTES,
        &line,
        // A code definition carries no same-section reference edge to another definition, so the
        // code neighborhood restores nothing (its slice is already fact-complete).
        |_rendered_ids| Vec::new(),
        |elided: usize| {
            fill(
                ELISION_NOTE_DEFINITIONS,
                &[
                    ("elided", &elided.to_string()),
                    ("recover", &graph_around_recovery(seed)),
                ],
            )
        },
    );
}

/// The file of each member `g` holds, keyed by the member's id: its `query::member_file` (spec
/// 119, THE MEMBER RULE) when `g` also holds that file's node, so a member whose file the loaded
/// subgraph does not reach maps to none, as a placeholder, a bare parent and every other node do.
/// The one file-of-a-definition read [`write_code_neighborhood`] and [`files_reachable`] share.
fn member_files(g: &Graph) -> BTreeMap<&str, &str> {
    let held: BTreeSet<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    g.nodes
        .iter()
        .filter_map(|n| Some((n.id.as_str(), contextgraph::query::member_file(n)?)))
        .filter(|(_, file)| held.contains(file))
        .collect()
}

/// How many hops the graph arm of a blast radius expands the named code's files (addendum 2.4);
/// independent of the prompt render's depth in `seeded_subgraph`.
const BLAST_RADIUS_GRAPH_DEPTH: i64 = 2;

/// The CONFIDENCE-TIER blast radius (spec 29c criterion 2, addendum 6.2): TWO filters over the ONE
/// tiered edge set a seeded [`ContextGraph::subgraph`](crate::contextgraph::ContextGraph::subgraph)
/// traversal returns, replacing the hand-rolled `BlastRadius{precise,safe}` two-view split.
///
/// - `precise` is the EXTRACTED sub-graph: the files reachable from the seed crossing ONLY
///   [`TIER_EXTRACTED`](crate::contextgraph::TIER_EXTRACTED) edges - the confident, resolved
///   neighborhood that seeds a prompt.
/// - `safe` is `EXTRACTED u INFERRED`: the files reachable crossing STRUCTURAL edges - the
///   over-inclusive set the safety consumers need. A
///   [`TIER_AMBIGUOUS`](crate::contextgraph::TIER_AMBIGUOUS) edge is a text-only mention (a
///   reference resolving to no known definition), which the blast radius never grounds on
///   (addendum 2.4), so it is never crossed.
///
/// Neither view crosses a module declaration's `CONTAINS` onto its file (spec 117,
/// [`files_reachable`]), though `g` itself may hold the module file: the subgraph the radius is
/// computed over is walked across every edge, a declaration's included, so another edge of `g`
/// can still reach that file.
///
/// It is a REACHABILITY filter, not a flat edge scan: a file is EXTRACTED-tier only when the seed
/// reaches it across EXTRACTED edges the whole way. A file whose own definitions fold EXTRACTED
/// `CONTAINS` edges but which the seed reaches ONLY across an INFERRED reference is INFERRED-tier -
/// its EXTRACTED self-edges never promote it into `precise`. Files map STRUCTURALLY: a
/// [`KIND_FILE`](crate::contextgraph::KIND_FILE) node is its own path, a member (a named
/// [`KIND_CODE_ENTITY`](crate::contextgraph::KIND_CODE_ENTITY)) maps to its file by
/// [`member_files`] (the read [`write_code_neighborhood`] shares, spec 119's
/// `query::member_file`), never by parsing the `<file>::<path>` id here. The seed files are
/// always in both tiers (a touched file is in its own radius). Deterministic by construction: the
/// views are `BTreeSet`-collected, so the returned lists are sorted regardless of traversal order.
///
/// This filter owns only the precise/safe tier split.
fn confidence_tier_radius(g: &Graph, seed: &[String]) -> BlastRadius {
    let precise = files_reachable(g, seed, &[contextgraph::TIER_EXTRACTED]);
    let safe = files_reachable(
        g,
        seed,
        &[contextgraph::TIER_EXTRACTED, contextgraph::TIER_INFERRED],
    );
    BlastRadius {
        precise: precise.into_iter().collect(),
        safe: safe.into_iter().collect(),
    }
}

/// Counts one edge a radius walk read, so a test sees how many edges a walk reads.
fn read_radius_edge() {
    #[cfg(test)]
    tests::RADIUS_EDGES_READ.with(|read| read.set(read.get() + 1));
}

/// The files reachable from `seed` within `g` crossing ONLY edges whose confidence tier is in
/// `allowed` - the one edge set, filtered (spec 29c criterion 2). A breadth-first reachability over
/// the (undirected) edge set: an allowed edge extends the reached set from either endpoint, but a
/// module declaration's `CONTAINS` onto its file ([`contextgraph::declares_a_module`], spec 117),
/// which this walk never crosses; a file `g` holds stays reachable across its other edges. Every
/// reached node is then mapped to its file - a
/// [`KIND_FILE`](crate::contextgraph::KIND_FILE) node is its own path, a member (a named [`KIND_CODE_ENTITY`](crate::contextgraph::KIND_CODE_ENTITY))
/// maps to its file by [`member_files`] when `g` holds that file's node, and any other node (a
/// placeholder, a bare parent, a decision / finding / doc) maps to no file and is skipped. The walk
/// crosses `g.edges` alone, so a nested definition reached at the depth bound adds its file but
/// never transits through it. The seed files themselves are always included (a touched file is in
/// its own blast radius even when the graph holds no node for it).
fn files_reachable(g: &Graph, seed: &[String], allowed: &[&str]) -> BTreeSet<String> {
    let member_file = member_files(g);
    let kind_of = g.kinds();
    // A file node is its own path; a member its file ([`member_files`]); any other node none.
    let file_of = |id: &str| -> Option<String> {
        match kind_of.get(id).copied() {
            Some(k) if k == contextgraph::KIND_FILE => Some(id.to_string()),
            _ => member_file.get(id).map(|f| f.to_string()),
        }
    };
    let allowed: BTreeSet<&str> = allowed.iter().copied().collect();
    // Each node's neighbours either way across the edges the walk may cross, indexed once, so the
    // walk reads each edge once to index it and once from each end.
    let mut adjacent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in &g.edges {
        read_radius_edge();
        let declaration =
            contextgraph::declares_a_module(&e.rel, kind_of.get(e.to.as_str()).copied());
        if declaration || !allowed.contains(e.tier.as_str()) {
            continue;
        }
        for (near, far) in [(&e.from, &e.to), (&e.to, &e.from)] {
            adjacent
                .entry(near.as_str())
                .or_default()
                .push(far.as_str());
        }
    }
    let mut reached: BTreeSet<&str> = seed.iter().map(String::as_str).collect();
    let mut frontier: Vec<&str> = reached.iter().copied().collect();
    while let Some(cur) = frontier.pop() {
        for &next in adjacent.get(cur).into_iter().flatten() {
            read_radius_edge();
            if reached.insert(next) {
                frontier.push(next);
            }
        }
    }
    // The seed files are always in the radius; every reached node contributes its file, if it has
    // one (members and file nodes do; placeholders, decisions / docs / findings do not).
    let mut files: BTreeSet<String> = seed.iter().cloned().collect();
    for id in &reached {
        if let Some(f) = file_of(id) {
            files.insert(f);
        }
    }
    files
}

fn write_design_intent(b: &mut String, g: &Graph, seed: &[String]) {
    let seed_set: BTreeSet<&str> = seed.iter().map(String::as_str).collect();
    let kind_of = g.kinds();

    // Per design-intent node, the code-binding (relation, seed-file) pairs it holds. A node is bound to the touched files only through a DESIGN_INTENT_RELS edge whose target is a
    // seed file AND whose source is itself a design-intent node - so a `decision -> file` GOVERNS
    // edge (shared relation, non-design-intent source) and a `references` citation are both excluded
    // structurally.
    let mut binds: BTreeMap<&str, BTreeSet<(&str, &str)>> = BTreeMap::new();
    for e in &g.edges {
        if !DESIGN_INTENT_RELS.contains(&e.rel.as_str()) || !seed_set.contains(e.to.as_str()) {
            continue;
        }
        if !kind_of
            .get(e.from.as_str())
            .is_some_and(|k| DESIGN_INTENT_KINDS.contains(k))
        {
            continue;
        }
        binds
            .entry(e.from.as_str())
            .or_default()
            .insert((e.rel.as_str(), e.to.as_str()));
    }

    let mut nodes: Vec<&contextgraph::Node> = g
        .nodes
        .iter()
        .filter(|n| binds.contains_key(n.id.as_str()))
        .collect();
    // The cap keeps the intents that bind the most seed files: most first, ties by id.
    let bound = |n: &contextgraph::Node| {
        binds[n.id.as_str()]
            .iter()
            .map(|(_, file)| *file)
            .collect::<BTreeSet<_>>()
            .len()
    };
    nodes.sort_by(|a, c| bound(c).cmp(&bound(a)).then_with(|| a.id.cmp(&c.id)));

    let line = |n: &contextgraph::Node| -> String {
        let title = n.attrs.get("title").map(String::as_str).unwrap_or("");
        // The distinct relations and seed files this node binds, each set iterated in the
        // BTreeSet's sorted order so the rendered line is deterministic for a given node.
        let pairs = binds.get(n.id.as_str());
        let mut rels: BTreeSet<&str> = BTreeSet::new();
        let mut files: BTreeSet<&str> = BTreeSet::new();
        if let Some(p) = pairs {
            for (rel, file) in p {
                rels.insert(rel);
                files.insert(file);
            }
        }
        let rels_s = rels.into_iter().collect::<Vec<_>>().join("/");
        let files_s = files.into_iter().collect::<Vec<_>>().join(" ");
        format!("- {rels_s} {files_s}  {}: {title}\n", n.id)
    };

    render_capped_section(
        b,
        DESIGN_INTENT_HEADER,
        &nodes,
        DESIGN_INTENT_VERBATIM_N,
        DESIGN_INTENT_BUDGET_BYTES,
        &line,
        // A design-intent node carries no same-section reference edge that would dangle if a peer
        // design-intent node were dropped, so the section restores nothing (its slice is already
        // fact-complete). The one edge kind among design-intent nodes is a doc `references`
        // citation, which this section deliberately does not render.
        |_rendered_ids| Vec::new(),
        |elided: usize| {
            fill(
                ELISION_NOTE_DESIGN_INTENT,
                &[
                    ("elided", &elided.to_string()),
                    ("recover", &graph_around_recovery(seed)),
                ],
            )
        },
    );
}

/// Render the "Decisions that govern these files" section (Gap 15, spec 06 unit 5) via
/// the shared [`write_capped_section`] writer. Preserved as the decisions entry point so
/// the Gap-15 cap tests bind the exact rendered behavior unchanged; it only names the
/// decision-specific config (GOVERNS recency, the decisions header and budgets).
fn write_capped_decisions(b: &mut String, g: &Graph, seed: &[String]) {
    write_capped_section(
        b,
        g,
        seed,
        contextgraph::KIND_DECISION,
        contextgraph::REL_GOVERNS,
        DECISIONS_HEADER,
        "decision",
        DECISIONS_VERBATIM_N,
        DECISIONS_BUDGET_BYTES,
        // Decisions keep pure recency (spec exclusion: only the lessons slice gains relevance).
        false,
        plain_node_line,
    );
}

/// Render the "Lessons already learned" section (Gap 17) via the shared
/// [`write_capped_section`] writer. Lessons fold ABOUT the files they concern, so their
/// recency is dated off the `ABOUT` edge.
fn write_capped_lessons(b: &mut String, g: &Graph, seed: &[String]) {
    write_capped_section(
        b,
        g,
        seed,
        contextgraph::KIND_LESSON,
        contextgraph::REL_ABOUT,
        LESSONS_HEADER,
        "lesson",
        LESSONS_VERBATIM_N,
        LESSONS_BUDGET_BYTES,
        // The ONE relevance-ranked slice (spec 13b unit 2): a lesson whose trigger scope
        // covers more of the agent's grounded seed outranks a merely-newer one, recency the
        // tie-break, all within the unchanged lessons budget.
        true,
        plain_node_line,
    );
}

/// Render the "Findings other reviewers have already raised" section (Gap 17) via the
/// shared [`write_capped_section`] writer: the graph path by which a later review agent
/// retrieves the findings the lenses already emitted (each line names the raising reviewer
/// `by` so the agent can address or refute it). Findings fold ABOUT the files they
/// concern, so their recency is dated off the `ABOUT` edge; they run 4-8x larger than
/// decisions, so they carry the largest per-section byte budget ([`FINDINGS_BUDGET_BYTES`]).
fn write_capped_findings(b: &mut String, g: &Graph, seed: &[String]) {
    write_capped_section(
        b,
        g,
        seed,
        contextgraph::KIND_FINDING,
        contextgraph::REL_ABOUT,
        FINDINGS_HEADER,
        "finding",
        FINDINGS_VERBATIM_N,
        FINDINGS_BUDGET_BYTES,
        // Findings keep pure recency (spec exclusion: only the lessons slice gains relevance).
        false,
        |n| {
            let attr = |k: &str| n.attrs.get(k).map(String::as_str).unwrap_or("");
            finding_line(&n.id, attr("by"), attr("summary"))
        },
    );
}

/// The note the TRIMMED implement slice renders IN PLACE OF the capped decisions/lessons/findings
/// sections (spec 36): the implement prompt stops PUSHING the large, ~85%-truncated reference blob
/// and says the history is retrievable, not inlined. The verbs that retrieve it are named by
/// the shared [`write_lookup_pointer`] appended right after (spec 58), so this note and the pointer
/// stay one story - `rigger peers` is the memory verb that returns the newest omitted decisions /
/// lessons / findings scoped to the files, and `rigger graph --show` reads any one by id. A fixed
/// string with no seed/graph data, so it is deterministic by construction. Hyphens only (a gate
/// rejects U+2014), and it names only first-party tools.
fn write_peers_pointer(b: &mut String) {
    b.push_str(PEERS_POINTER);
    write_lookup_pointer(b);
}

/// The LOOKUP pointer EVERY grounding slice carries (spec 58): one framing paragraph naming the
/// knowledge graph's four verbs with their one-line jobs. `rigger graph --lookup` answers each
/// term at once from the graph, a live scan of the spawn's own working tree and the project's
/// ranked prose, and leads as the one call most lookups need; `rigger graph --around`
/// answers STRUCTURE (who-calls-X and the caller/callee neighborhood), `rigger graph --show`
/// answers TEXT (an entity's definition site, doc, referrers and body), and `rigger peers` answers MEMORY (the
/// prior decisions, findings, and lessons about the files). It names the tools and one worked
/// example each of the two commonest questions, who calls a name and where it is defined, with a
/// `<name>` placeholder so it names no language; the lookup method - the graph before grep, and
/// the `grep-fallback:` progress line a grep over the project's sources owes - is the
/// `working-discipline` built-in's, which the built-in layer carries into every spawn's system
/// prompt unless the operator switches it off or shadows it. Rendered on the IMPLEMENT slice (after the bulk-not-inlined note) and the
/// FULL/review slice (after the capped bulk) alike, so every spawn's grounding names the verbs. A
/// fixed string with no seed/graph data, so it is deterministic by construction; hyphens only (a
/// gate rejects U+2014), and it names only first-party tools.
fn write_lookup_pointer(b: &mut String) {
    b.push_str(LOOKUP_LEAD_IN);
    b.push_str(LOOKUP_VERBS);
}

/// The DETERMINISTIC branch a unit's worktree uses across runs (resume-continuity):
/// `rigger/u/<unit-id>`. Derived purely from the unit id, so the SAME unit reuses the
/// SAME branch on every run - the git ref persists the unit's committed work across
/// process death and worktree removal, making the branch the unit's durable
/// checkpoint. The id is sanitized to the bytes git accepts in a ref component, so an
/// id with spaces or other ref-illegal characters still yields a valid, stable branch.
///
/// The one authority for the `rigger/u/<slug>` convention (spec 89, criterion 1): a caller
/// that needs a unit's branch derives it here rather than re-deriving the convention a
/// second time.
pub fn unit_branch(unit_id: &str) -> String {
    format!("{}{}", worktree::UNIT_BRANCHES, sanitize_for_path(unit_id))
}

/// The DETERMINISTIC worktree dir for a unit (Gap 12, spec 06): `<scratch-root>/
/// rigger-wt-<unit-slug>`, with NO per-process UUID. Because it derives purely from the
/// scratch root and the (sanitized) unit id, a resume - or a step that supersedes a prior
/// one that died - computes the SAME path, so adoption of that prior process's worktree is
/// a direct path lookup rather than a `git worktree list` porcelain parse. (Sequential
/// resume/supersede, not concurrent processes: one `rigger run` holds the step lock for its
/// whole life.) Pairs with [`unit_branch`], which derives the
/// unit's durable branch from the same id.
///
/// One derivation (spec 104 criterion 6, STOP): the supervisor start-up reconciliation in
/// `driver::claude_code` derives a spawn's worktree dir the SAME way every other caller in
/// this module already does - purely from the run's scratch root and the spawn's unit (via
/// [`crate::spawn::unit_of`]) - rather than a second, divergent path-assembly. No event
/// needs to carry a `dir` field: this function's own purity is what makes "the log and the
/// progress store are the only state" (spec 104's CONSTRAINTS WALK, cold start) hold for
/// the worktree location too. Public so an integration fixture pre-seeds a worktree at the
/// exact path production derives.
pub fn unit_worktree_dir(scratch_root: &str, unit_id: &str) -> String {
    format!(
        "{scratch_root}/{}{}",
        crate::worktree::UNIT_WORKTREE_PREFIX,
        sanitize_for_path(unit_id)
    )
}

/// A minimal, local decode shape for the fields [`prior_criterion_unit`] and [`branch_start`]
/// need off a [`ledger::TYPE_UNIT_STARTED`] event - mirroring [`UnitProposed`]'s own local shape
/// rather than depending on `ledger`'s private fold struct. `#[serde(default)]` on
/// `criterion_id` so a `UnitStarted` predating this feature (spec 88) decodes with an
/// empty id rather than erroring, and an empty id never matches (guarded at the call
/// site) - a legacy unit is simply never an adoption candidate.
#[derive(Deserialize)]
struct StartedCriterionProbe {
    id: String,
    #[serde(default)]
    criterion_id: String,
    /// The branch the start recorded: empty on a start that recorded none, which [`branch_start`]
    /// reads as its id's [`unit_branch`].
    #[serde(default)]
    branch: String,
}

/// This run's OWN owning spec identity (spec 88 round 3, factored out round 4 so
/// [`RunCtx::adopt_prior_criterion_branch`]'s durable provenance record and
/// [`prior_criterion_unit`]'s match use the exact SAME derivation - never two parallel
/// ones that could drift apart): the LAST `RunStarted` in the whole stream, stemmed
/// through [`ledger::spec_stem`] (the same authority [`pr_head_branch`] uses). Both conductor
/// callers run live within the current, still-open run; the run-start orphan sweep reads it
/// over every run's lifecycle after the start that run minted or adopted, so the last
/// `RunStarted` is still the current run's. Empty (never
/// `None`) on a store with no `RunStarted` at all (a legacy pre-spec-82 log, or a bare
/// unit test), so every comparison against it degrades to "always equal" there rather
/// than refusing every match.
pub fn current_run_spec(events: &[Event]) -> String {
    ledger::spec_stem(&crate::run::current_run_spec_path(events))
}

/// The MOST RECENT prior unit, OF THE SAME SPEC, that served `criterion_id` and either
/// never reached [`ledger::TYPE_UNIT_INTEGRATED`] or had that integration later REVERTED
/// by a compensation (spec 88, ADOPTION KEYS ON THE CRITERION - decided; round 3 fix for
/// `adv-u88c2-r2-criterion-id-unscoped-crosses-specs` and
/// `adv-u88c2-r2-exclusion-set-permanent-blocks-a-genuine-redo-after-integration`; its
/// tie-break: two prior units sharing a criterion, a replanned run, resolve to the most
/// recent tip).
///
/// SPEC-SCOPED (round 3, criterion-id-unscoped-crosses-specs): a candidate counts only when
/// its own run's spec is `this_unit`'s - the LAST `RunStarted` in `events`, since this call
/// always runs live within the current (still-open) run - for the reason
/// [`criterion_history`] gives.
///
/// The candidate is the most recent start [`criterion_history`] walks for this criterion under
/// this spec (deliberately over the WHOLE stream, not [`crate::run::current_run`] - a prior run's
/// `UnitStarted` lives BEFORE the current run's boundary by construction, and that is exactly the
/// history this looks for), returned only when it is not standing integrated at the end of the
/// fold - so a compensation that reverted its integrate makes it adoptable again (TEMPORAL, round
/// 3, exclusion-set-permanent-blocks-a-genuine-redo), and an ORDINARY remediation `UnitFailed`
/// reopens nothing.
///
/// This deliberately does NOT re-search for an OLDER non-integrated unit when the most
/// recent one for this criterion already integrated: a criterion whose latest attempt
/// landed is satisfied on the base, and adopting an older, abandoned sibling's stale,
/// superseded work back over it would be actively wrong, not a fallback rescue.
///
/// `this_unit` is excluded so a unit's own `UnitStarted` (already recorded, on a resumed
/// step of the SAME run) is never read as a prior unit to adopt from; an empty
/// `criterion_id` never matches anything (the plan/plan-critique infrastructure stages,
/// and any unit whose own criterion is unset, serve no criterion and so adopt nothing).
fn prior_criterion_unit(events: &[Event], criterion_id: &str, this_unit: &str) -> Option<String> {
    if criterion_id.is_empty() {
        return None;
    }
    let history = criterion_history(events, criterion_id, &current_run_spec(events));
    let (candidate, _) = history
        .starts
        .into_iter()
        .rev()
        .find(|(id, _)| id != this_unit)?;
    (!history.standing.contains_key(&candidate)).then_some(candidate)
}

/// One criterion's lifecycle under one spec, across every run [`criterion_history`] folds: the
/// ONE fold both [`prior_criterion_unit`] (which abandoned attempt a fresh unit adopts) and
/// [`landed_criterion_unit`] (whether an earlier run already landed the criterion) read, so the
/// two can never disagree on which attempts integrated.
struct CriterionHistory {
    /// Every `UnitStarted` that served the criterion under the target spec, in log order, as
    /// `(unit id, id of the run it started in)`.
    starts: Vec<(String, String)>,
    /// The units whose integration of the criterion under the target spec stands - integrated,
    /// and not reverted by a compensation since - each with the commit it put on its run branch
    /// ([`IntegratedProbe::branch_commit`]).
    standing: HashMap<String, String>,
}

/// The fields [`criterion_history`] reads from a [`ledger::TYPE_UNIT_INTEGRATED`] event: the unit,
/// the commit it records and, for a unit that landed with no spawn ([`RunCtx::land_if_landed`]),
/// the earlier commit its `landed_from` carries.
#[derive(Deserialize)]
struct IntegratedProbe {
    id: String,
    #[serde(default)]
    commit: String,
    #[serde(default)]
    landed_from: Option<LandedFromProbe>,
}

/// The commit an [`IntegratedProbe`]'s `landed_from` carries.
#[derive(Deserialize)]
struct LandedFromProbe {
    #[serde(default)]
    commit: String,
}

impl IntegratedProbe {
    /// The commit this integrate put on its run branch: its own, or, behind the no-artifact
    /// marker, the earlier commit its `landed_from` carries - empty when it carries none, so a
    /// unit with no real commit is never on any branch ([`on_run_branch`]).
    fn branch_commit(self) -> String {
        if self.commit == REVIEW_ONLY_NO_ARTIFACT {
            self.landed_from.map(|from| from.commit).unwrap_or_default()
        } else {
            self.commit
        }
    }
}

/// The [`CriterionHistory`] of `criterion_id` under `target_spec` (a spec stem,
/// [`current_run_spec`]'s shape): a single forward fold over `events` in LOG order.
///
/// Each `RunStarted` opens a `[RunStarted, next RunStarted)` window whose spec
/// ([`crate::run::RunStarted::spec`], stemmed through the SAME [`ledger::spec_stem`] authority
/// `pr_head_branch` uses) and run id every start inside it carries. A start counts only when its
/// OWN `criterion_id` matches AND its window's spec is the target spec (SPEC-SCOPED, round 3,
/// criterion-id-unscoped-crosses-specs): [`criterion_stable_id`] is only `position` + a content
/// hash of the criterion TEXT, so two unrelated specs whose criterion at the same position is
/// byte-for-byte identical text (this repo's own corpus has several sharing the boilerplate "both
/// feature lanes green..." as their 3rd Done-when item) mint the IDENTICAL id, and without the
/// scope one spec's attempt would read as the other's. A store with no `RunStarted` at all (a
/// legacy pre-spec-82 log, or a bare unit test) resolves every spec identity to the same empty
/// string, so matching is unchanged there.
///
/// `UnitIntegrated` and a compensating `UnitFailed` (spec 12, unit 4 - [`META_COMPENSATED`]
/// metadata, never a new event type) carry only an id, so what they act on is that id's most
/// recently walked `UnitStarted` - a unit cannot integrate before it starts, so its start always
/// precedes its integrate in the log, however many resumed processes wrote the two. An integrate
/// makes the id standing when that start served this criterion under the target spec, and a
/// compensation clears it again; a planner id carries no cross-run uniqueness guarantee, so an
/// integrate of the SAME id for a DIFFERENT criterion or spec never masks this criterion's
/// attempt. An ORDINARY remediation `UnitFailed` touches nothing.
fn criterion_history(events: &[Event], criterion_id: &str, target_spec: &str) -> CriterionHistory {
    let mut history = CriterionHistory {
        starts: Vec::new(),
        standing: HashMap::new(),
    };
    let (mut spec, mut run) = (String::new(), String::new());
    // Whether each id's most recently walked start served this criterion under the target spec.
    let mut serves: HashMap<String, bool> = HashMap::new();
    let unit = |e: &Event| {
        serde_json::from_slice::<StartedCriterionProbe>(&e.data)
            .ok()
            .filter(|u| !u.id.is_empty())
    };
    for e in events {
        match e.type_.as_str() {
            crate::run::TYPE_RUN_STARTED => {
                if let Ok(rs) = serde_json::from_slice::<crate::run::RunStarted>(&e.data) {
                    spec = ledger::spec_stem(&rs.spec);
                    run = rs.run;
                }
            }
            ledger::TYPE_UNIT_STARTED => {
                if let Some(u) = unit(e) {
                    let served = u.criterion_id == criterion_id && spec == target_spec;
                    if served {
                        history.starts.push((u.id.clone(), run.clone()));
                    }
                    serves.insert(u.id, served);
                }
            }
            ledger::TYPE_UNIT_INTEGRATED => {
                if let Some(u) = serde_json::from_slice::<IntegratedProbe>(&e.data)
                    .ok()
                    .filter(|u| serves.get(&u.id) == Some(&true))
                {
                    history.standing.insert(u.id.clone(), u.branch_commit());
                }
            }
            ledger::TYPE_UNIT_FAILED
                if e.meta.get(META_COMPENSATED).is_some_and(|c| !c.is_empty()) =>
            {
                if let Some(u) = unit(e).filter(|u| serves.get(&u.id) == Some(&true)) {
                    history.standing.remove(&u.id);
                }
            }
            _ => {}
        }
    }
    history
}

/// An earlier run's landing of a criterion ([`landed_criterion_unit`]).
struct LandedCriterion {
    /// The attempt's most recent unit, the one a new unit's `landed_from` names.
    unit: String,
    /// The run that attempt ran in.
    run: String,
    /// The commit each unit of the attempt put on its run branch, in start order, so the last
    /// is `unit`'s.
    commits: Vec<String>,
}

/// The earlier landing `this_unit` rests on when an EARLIER run of this run's spec already landed
/// `criterion_id` in the log - so the unit reaches Integrated with no spawn
/// ([`RunCtx::land_if_landed`]) once its commits are on this run's branch ([`on_run_branch`]) -
/// or `None`, and it takes the full lifecycle.
///
/// `events` are every run's lifecycle events ([`crate::run::read::ADOPTION_TYPES`]); only the
/// slice BEFORE the current run's `RunStarted` is folded ([`criterion_history`]), never the whole
/// stream minus `this_unit` by id: a planner mints the same slug for the same criterion text in
/// every run, so excluding by id would hide the very integrate this looks for. The latest attempt
/// decides, as it does for [`prior_criterion_unit`]: the run of the most recent start that served
/// the criterion under this spec is its latest attempt, and the criterion is landed only when
/// every unit of that attempt (each part of a split) stands integrated - one a compensation
/// reverted, or one that never integrated, leaves it open. The unit named is that attempt's most
/// recent start, beside the commit of every unit of the attempt.
///
/// Never landed: an empty `criterion_id` (the plan, plan-critique and check-in stages), an empty
/// spec identity (a run that recorded no spec cannot be shown to be the same spec), and a unit
/// that already started in the current run (it is on its own path).
fn landed_criterion_unit(
    events: &[Event],
    criterion_id: &str,
    this_unit: &str,
) -> Option<LandedCriterion> {
    let spec = current_run_spec(events);
    if criterion_id.is_empty() || spec.is_empty() {
        return None;
    }
    let this_run = crate::run::current_run(events);
    let started_here = this_run.iter().any(|e| {
        e.type_ == ledger::TYPE_UNIT_STARTED
            && serde_json::from_slice::<StartedCriterionProbe>(&e.data)
                .is_ok_and(|u| u.id == this_unit)
    });
    if started_here {
        return None;
    }
    let earlier = &events[..events.len() - this_run.len()];
    let history = criterion_history(earlier, criterion_id, &spec);
    let (unit, run) = history.starts.last()?.clone();
    let commits = history
        .starts
        .iter()
        .filter(|(_, started_in)| *started_in == run)
        .map(|(id, _)| history.standing.get(id).cloned())
        .collect::<Option<Vec<String>>>()?;
    Some(LandedCriterion { unit, run, commits })
}

/// Whether every one of `commits` is in the history of the branch checked out in `repo`: the run
/// branch every integrate lands on ([`Worktree::land`]) and every compensation reverts on. The
/// log alone never lands a criterion, since a run branch deleted, recreated or reset after the
/// earlier run no longer holds its work. `false` with no repository, with no commit, and for an
/// empty commit or one git cannot place in that history ([`worktree::is_ancestor`]), so a unit
/// with nothing to check is built again: the guard only ever errs toward a rebuild.
fn on_run_branch(repo: &str, commits: &[String]) -> bool {
    !repo.is_empty()
        && !commits.is_empty()
        && commits
            .iter()
            .all(|commit| !commit.is_empty() && worktree::is_ancestor(repo, commit, "HEAD"))
}

/// The `(criterion_id, spec)` THIS BARE unit id's branch was most recently started under,
/// anywhere in the whole log (spec 88 round 6, closing the PRIMARY BLOCKER round 5 left
/// open: `sdet-u88c2-r5-stage-worktree-branch-reuse-crosses-specs` /
/// `adv-u88c2-r5-independently-confirms-branch-reuse-crosses-specs` /
/// `arch-u88c2-r5-branch-exists-fallback-still-bare-id-crosses-specs`). [`unit_branch`]
/// derives purely from the planner's bare slug, so two wholly unrelated units under two
/// unrelated (criterion, spec) pairs can coincidentally resolve to the SAME git ref;
/// [`RunCtx::adopt_prior_criterion_branch`]'s own `branch_exists` guard used to trust that
/// unconditionally as "this unit's own prior work", with no check of whose work it
/// actually is. This answers exactly that, off the same durable [`ledger::TYPE_UNIT_
/// STARTED`] provenance every unit already writes on every start - read the same way
/// [`prior_criterion_unit`]'s own `started_criterion`/`started_spec` maps are (a plain
/// forward fold, last write wins, so a unit that started more than once always resolves
/// to its MOST RECENT identity), for THIS unit's own bare id instead of a different
/// candidate's.
///
/// `None` when this bare id has never started before anywhere in the log - nothing to
/// compare against, so the caller preserves the historical behavior (every call site
/// already checks `branch_exists` first, so a `None` here only ever arises for a branch
/// with no recorded provenance at all, e.g. a pre-spec-88 legacy branch - never touched,
/// exactly as before this feature existed).
fn branch_owner(events: &[Event], unit_id: &str) -> Option<(String, String)> {
    last_start(events, |u| u.id == unit_id).map(|start| (start.criterion_id, start.spec))
}

/// The run id and stemmed spec ([`ledger::spec_stem`]) of the last unit start in `events` that
/// recorded `branch` (a start that recorded none counts as recording its id's [`unit_branch`]),
/// or `None` when no start did. The run id is empty for a start no `RunStarted` precedes.
pub fn branch_start(events: &[Event], branch: &str) -> Option<(String, String)> {
    last_start(events, |u| match u.branch.as_str() {
        "" => unit_branch(&u.id) == branch,
        recorded => recorded == branch,
    })
    .map(|start| (start.run, start.spec))
}

/// A unit start as [`last_start`] reads it: the criterion it served, and the run id and stemmed
/// spec of the `RunStarted` before it (both empty when none is).
struct RecordedStart {
    criterion_id: String,
    run: String,
    spec: String,
}

/// The last [`ledger::TYPE_UNIT_STARTED`] in `events` that `matches`, read with the run it
/// started under: a plain forward fold, last write wins, so a unit started more than once
/// resolves to its most recent start.
fn last_start(
    events: &[Event],
    matches: impl Fn(&StartedCriterionProbe) -> bool,
) -> Option<RecordedStart> {
    let mut run = crate::run::RunStarted::default();
    let mut found = None;
    for e in events {
        if e.type_ == crate::run::TYPE_RUN_STARTED {
            if let Ok(rs) = serde_json::from_slice::<crate::run::RunStarted>(&e.data) {
                run = rs;
            }
        } else if e.type_ == ledger::TYPE_UNIT_STARTED {
            if let Ok(u) = serde_json::from_slice::<StartedCriterionProbe>(&e.data) {
                if matches(&u) {
                    found = Some(RecordedStart {
                        criterion_id: u.criterion_id,
                        run: run.run.clone(),
                        spec: ledger::spec_stem(&run.spec),
                    });
                }
            }
        }
    }
    found
}

/// Whether `owner` ([`branch_owner`]'s answer for the bare unit id about to reuse a
/// literal branch name) proves that branch's real content belongs to an UNRELATED
/// (criterion_id, spec) - extracted as its own pure predicate (spec 88 round 6, closing
/// a test-coverage gap: in the inline `||` this replaces, either single `!=` could have
/// read `==` without failing any test, because every periphery fixture that reaches
/// this check happens to differ on BOTH axes at once, never isolating either alone -
/// mirroring `recorded_adoption`'s own identical round-5 gap and fix, one axis at a
/// time) so each axis is directly, cheaply unit-testable without a real repo. `None`
/// (no recorded provenance at all - a pre-spec-88 legacy branch) is never foreign - the
/// caller preserves the historical behavior.
///
/// A stage that serves no criterion (`criterion_id` empty: plan, plan-critique, check-in)
/// has no criterion axis to compare, so the spec alone decides: its branch is foreign
/// exactly when the owner was started under another spec than this run's.
fn branch_is_foreign(owner: &Option<(String, String)>, criterion_id: &str, spec: &str) -> bool {
    match owner {
        Some((_, owner_spec)) if criterion_id.is_empty() => owner_spec != spec,
        // For a criterion unit, a recorded start with NO criterion id is UNKNOWN
        // provenance, never proof of a foreign occupant: every `UnitStarted` written before
        // this feature landed (the whole live run it landed in, 2026-09-13) carries none, and
        // treating "" as "a different criterion" quarantined a unit's own live branch out from
        // under its worktree (u88c5, spec 88). Unknown resolves like `None`: historical reuse.
        Some((owner_criterion, _)) if owner_criterion.is_empty() => false,
        Some((owner_criterion, owner_spec)) => {
            owner_criterion != criterion_id || owner_spec != spec
        }
        None => false,
    }
}

/// The deterministic name a FOREIGN occupant of a unit's canonical branch is preserved
/// under when [`branch_owner`] proves its content belongs to an unrelated (criterion,
/// spec) and it carries commits HEAD lacks (spec 88 round 6, primary blocker fix; an
/// occupant whose tip HEAD holds is only deleted): `rigger/orphaned/<sanitized-id>-
/// <short-tip>`. Never a destructive `Worktree::delete_branch` alone - the branch is
/// first re-pointed here (via [`Worktree::create_branch_at`], a new ref, exactly the
/// "never a rename" pattern the legitimate adoption path already uses to keep an old name
/// resolvable) so its commits stay reachable under a real name, honoring spec 88's own
/// Goal-level Operator rule ("a unit's reviewed history is never discarded by the
/// harness") even for this collision case. Keyed on the branch's own tip sha, never a
/// random/uuid discriminator, so the derivation stays pure and reproducible - a repeat
/// collision against a DIFFERENT foreign tip on a later run lands at a DIFFERENT
/// quarantine name instead of colliding with an earlier quarantine of the same literal id.
fn quarantine_branch_name(unit_id: &str, tip: &str) -> String {
    worktree::orphaned_ref(&sanitize_for_path(unit_id), tip)
}

/// Every durable [`STATUS_REVIEW_ROUND_START`] mark [`RunCtx::review_round_start_sha`]
/// stamped for `unit`, in log order, as `(attempt, sha, mark)` - matching on the event's own
/// `id`/`status`/`attempt` fields rather than trusting a caller's replay key alone, the
/// read shape [`recorded_adoption`] shares. A mark carrying no sha is skipped.
fn review_round_starts<'a>(
    events: &'a [Event],
    unit: &'a str,
) -> impl Iterator<Item = (u64, String, &'a Event)> + 'a {
    unit_status_marks(events, unit, &[STATUS_REVIEW_ROUND_START])
        .filter_map(|(_, attempt, e)| Some((attempt, e.meta.get(META_WORKTREE_SHA).cloned()?, e)))
}

/// Every attempt-stamped `UnitStatus` mark `unit` recorded with one of `statuses`, in log
/// order, as `(status, attempt, event)`: the one parse the log-carried per-unit marks share
/// (a review round's start sha, a stage's infra reruns). A mark missing its `attempt` is not
/// one of these and is skipped.
fn unit_status_marks<'a>(
    events: &'a [Event],
    unit: &'a str,
    statuses: &'a [&'a str],
) -> impl Iterator<Item = (&'a str, u64, &'a Event)> + 'a {
    events.iter().filter_map(move |e| {
        if e.type_ != ledger::TYPE_UNIT_STATUS {
            return None;
        }
        let v: Value = serde_json::from_slice(&e.data).ok()?;
        if v.get("id").and_then(Value::as_str) != Some(unit) {
            return None;
        }
        let recorded = v.get("status").and_then(Value::as_str)?;
        let status = statuses.iter().copied().find(|s| *s == recorded)?;
        let attempt = v.get("attempt").and_then(Value::as_u64)?;
        Some((status, attempt, e))
    })
}

/// The durable [`STATUS_REVIEW_ROUND_START`] sha [`RunCtx::review_round_start_sha`]
/// stamped the FIRST time `review_unit` was entered for this EXACT `(unit, attempt)`, if
/// any (spec 103, criterion 6, round 3). `None` when this exact `(unit, attempt)` was
/// never stamped - the caller's own first-entry path handles that case by stamping fresh
/// rather than calling this at all.
fn recorded_review_round_start_sha(events: &[Event], unit: &str, attempt: u32) -> Option<String> {
    review_round_starts(events, unit)
        .find_map(|(stamped, sha, _)| (stamped == u64::from(attempt)).then_some(sha))
}

/// The session `role`'s latest spawn on `unit` at an attempt before `attempt` ran as, read
/// from its [`STATUS_SPAWN_SESSION`] mark; `None` when no such spawn recorded one. Only a
/// spawn that ran in `dir` counts: a session is the persona's memory of one worktree, so one
/// that ran elsewhere (a speculation lane's worktree, a worktree since reclaimed) is never
/// continued here - Claude Code would resume it from any cwd, so the check is this one.
fn recorded_session(
    events: &[Event],
    unit: &str,
    role: &str,
    attempt: u32,
    dir: &str,
) -> Option<String> {
    unit_status_marks(events, unit, &[STATUS_SPAWN_SESSION])
        .filter(|(_, stamped, e)| {
            *stamped < u64::from(attempt)
                && serde_json::from_slice::<Value>(&e.data)
                    .is_ok_and(|v| v.get("dir").and_then(Value::as_str) == Some(dir))
                && e.meta
                    .get(META_SPAWN)
                    .is_some_and(|id| crate::spawn::spawn_role(id) == role)
        })
        // The latest attempt wins, and within it the LAST mark in log order (`max_by_key`
        // keeps the last of equal keys): a `~retry{n}` respawn's mark follows the round's
        // first spawn's, and the respawn - not the degenerate or verdict-less spawn before it -
        // produced the output the round was judged on, so its session is the one to continue.
        .max_by_key(|(_, stamped, _)| *stamped)
        .and_then(|(_, _, e)| e.meta.get(META_SESSION_ID).cloned())
}

/// The base of `unit`'s ROUND DELTA at `attempt` (see [`RunCtx::round_delta`]): the
/// round-start sha of its latest review round at an EARLIER attempt - the round whose
/// verdict sent the unit back to build again. `None` when no review round judged the unit
/// before `attempt`, or the latest one recorded no sha (a repo-less unit).
fn round_delta_base(events: &[Event], unit: &str, attempt: u32) -> Option<String> {
    prior_review_round(events, unit, attempt)
        .map(|(_, sha, _)| sha)
        .filter(|sha| !sha.is_empty())
}

/// The latest review round that judged `unit` at an attempt before `attempt` - the round whose
/// verdict sent the unit back to build again - as its [`review_round_starts`] entry.
fn prior_review_round<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
) -> Option<(u64, String, &'a Event)> {
    review_round_starts(events, unit)
        .filter(|(stamped, _, _)| *stamped < u64::from(attempt))
        .max_by_key(|(stamped, _, _)| *stamped)
}

/// The earlier review round a later `round` of `unit` at `attempt` reviews from, as its attempt
/// and start mark: the [`prior_review_round`], when its start sha is `round`'s base.
fn round_reviewed_from<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
    round: &ReviewRound,
) -> Option<(u64, &'a Event)> {
    prior_review_round(events, unit, attempt)
        .filter(|(_, base, _)| *base == round.base)
        .map(|(k, _, mark)| (k, mark))
}

/// The bodies of `unit`'s `UnitFailed` events logged after the event `after` and before the
/// start of its review round at `attempt`, or to the log's end when that round has not started:
/// what sent the unit back between an earlier round and this one.
fn failures_since<'a>(
    events: &'a [Event],
    unit: &'a str,
    after: &'a Event,
    attempt: u32,
) -> impl Iterator<Item = Value> + 'a {
    let until = review_round_starts(events, unit)
        .find(|(stamped, _, _)| *stamped == u64::from(attempt))
        .map(|(_, _, e)| e.position);
    events
        .iter()
        .filter(move |e| e.position > after.position && until.is_none_or(|end| e.position < end))
        .filter(|e| e.type_ == ledger::TYPE_UNIT_FAILED)
        .filter_map(Event::decode::<Value>)
        .filter(move |v| v["id"] == unit)
}

/// The review tier `unit`'s review round at `attempt` recorded under its [`review_tier_key`], or
/// `None` when it recorded none: a panel with no depth policy.
fn recorded_review_tier(events: &[Event], unit: &str, attempt: u32) -> Option<String> {
    logged_under(events, &review_tier_key(unit, attempt))
        .and_then(Event::decode::<Value>)
        .and_then(|v| v["evidence"]["review-tier"].as_str().map(str::to_string))
}

/// The approve a later review `round` of `unit` at `attempt` reuses
/// ([`RunCtx::reuse_approve`]), as its replay key and event: the `reviewed` status of the round
/// `round` reviews from, when that round approved the very tree this one judges. Every
/// condition must hold, so reuse fails closed: the tree this round judges is the tree of the
/// round's base (`same_tree`), so it is the one the earlier round judged; that round's approve
/// records its start sha as the sha it judged; it recorded the review tier `tier` this round
/// routes to (`None` for both with no depth policy); and what sent the unit back since is one
/// or more merges the post-merge gates blocked ([`CAUSE_INTEGRATE_CONFLICT`]), never a reject
/// or a red gate, which condemns the approve.
fn reusable_approve<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
    round: &ReviewRound,
    tier: Option<&str>,
    same_tree: bool,
) -> Option<(String, &'a Event)> {
    if !same_tree {
        return None;
    }
    let (k, _) = round_reviewed_from(events, unit, attempt, round)?;
    let k = u32::try_from(k).ok()?;
    let key = reviewed_key(unit, k);
    let approve = logged_under(events, &key).filter(|e| {
        e.type_ == ledger::TYPE_UNIT_STATUS
            && e.meta.get(META_WORKTREE_SHA) == Some(&round.base)
            && e.decode::<Value>()
                .is_some_and(|v| v["id"] == unit && v["status"] == "reviewed")
    })?;
    let recorded = recorded_review_tier(events, unit, k);
    let blocked: Vec<bool> = failures_since(events, unit, approve, attempt)
        .map(|v| v["cause"] == CAUSE_INTEGRATE_CONFLICT)
        .collect();
    let sent_back_by_blocked_merges = !blocked.is_empty() && blocked.iter().all(|b| *b);
    (recorded.as_deref() == tier && sent_back_by_blocked_merges).then_some((key, approve))
}

/// The role tokens of the members of `steps` a later review `round` of `unit` at `attempt`
/// re-runs under `later_rounds: finders` ([`LaterRounds::Finders`]): each member that recorded,
/// in that round or any round before it ([`round_findings`]), a finding the round that sent the
/// unit back upheld, and the adjudicator. That round's verdict is its reject: the first
/// `UnitFailed` of the unit logged between that round's start and this one's that carries a
/// review reason, which only a review reject records. `None`, so every member runs, when that
/// round is not the one `round` reviews from, when it recorded a review tier other than `tier`,
/// the one this round routes to (`None` for both with no depth policy), so a member of this
/// round's panel may never have reviewed the unit, when no such reject upheld a finding a
/// member recorded, or when the round's delta reaches a file none of its REQUIRED items names
/// ([`required_names`]).
fn later_round_finders(
    events: &[Event],
    unit: &str,
    attempt: u32,
    round: &ReviewRound,
    steps: &[ReviewStep],
    tier: Option<&str>,
) -> Option<Vec<String>> {
    let required = |path: &String| {
        round
            .required
            .iter()
            .any(|item| required_names(&item.path, path))
    };
    if !round.delta.iter().all(required) {
        return None;
    }
    let (k, mark) = round_reviewed_from(events, unit, attempt, round)?;
    let k = u32::try_from(k).ok()?;
    if recorded_review_tier(events, unit, k).as_deref() != tier {
        return None;
    }
    let upheld = failures_since(events, unit, mark, attempt)
        .find_map(|v| spawn::Adjudication::parse(v["review_reason"].as_str()?))?
        .upheld;
    let found: Vec<RoundFinding> = (0..=k)
        .flat_map(|earlier| round_findings(events, unit, earlier))
        .collect();
    let finder = |member: &String| {
        member != ROLE_ADJUDICATOR
            && found
                .iter()
                .any(|f| f.role == *member && upheld.contains(&f.id))
    };
    let members = step_roster(steps, steps.len(), review_step_role);
    if !members.iter().any(finder) {
        return None;
    }
    Some(
        members
            .into_iter()
            .filter(|member| member == ROLE_ADJUDICATOR || finder(member))
            .collect(),
    )
}

/// Whether a round delta's `paths` changed documentation only: at least one path, and every
/// one a `*.md` file or under `docs/`.
fn is_documentation_only(paths: &[String]) -> bool {
    !paths.is_empty()
        && paths
            .iter()
            .all(|p| p.ends_with(".md") || p.starts_with("docs/"))
}

/// The task a RESUMED sdet-author is sent on a later attempt, naming what sent the unit back:
/// the review round's `delta` (the round-start `base` it was judged at and the paths changed
/// since, each escaped by [`escaped_list`]), the `gate_evidence` of the gates the previous
/// attempt failed, and git's `refusal` of a step on that attempt's work. Empty when none names
/// anything - a first attempt - so the spawn stays fresh. Its session already holds the
/// criterion and the tests it authored.
fn later_attempt_block(
    delta: Option<&(String, Vec<String>)>,
    gate_evidence: &[String],
    refusal: &str,
) -> String {
    let mut causes: Vec<String> = Vec::new();
    if let Some((base, paths)) = delta {
        let changed = if paths.is_empty() {
            DELTA_NONE.to_string()
        } else {
            escaped_list(paths)
        };
        causes.push(fill(
            LATER_ATTEMPT_REVIEW_CAUSE,
            &[("base", base), ("changed", &changed)],
        ));
    }
    for ev in gate_evidence {
        causes.push(fill(LATER_ATTEMPT_GATE_CAUSE, &[("evidence", ev)]));
    }
    if !refusal.trim().is_empty() {
        causes.push(fill(
            LATER_ATTEMPT_REFUSED_CAUSE,
            &[("refusal", refusal.trim())],
        ));
    }
    if causes.is_empty() {
        return String::new();
    }
    fill(LATER_ATTEMPT, &[("causes", &causes.join("; and "))])
}

/// The handover contract every author spawn's prompt and resumed task end with: the single-lane
/// implementer that is not a producer, each speculation lane's implementer and the test author.
/// [`author_handed_over`] reads the line it names off the session's result.
fn author_handover() -> String {
    fill(AUTHOR_HANDOVER, &[("line", AUTHOR_HANDOVER_LINE)])
}

/// Whether an author spawn's `result` handed its work over: its driver ran no session (an empty
/// `session_id`: the workflow and replay drivers and the in-process doubles, which have no
/// session to end early), the prompt of the request the run `recorded` for the spawn carries no
/// [`AUTHOR_HANDOVER_LINE`] (a session recorded before the contract existed was never told it,
/// so it cannot miss it; every request recorded since carries it), or its output's last
/// non-blank line, trimmed, is [`AUTHOR_HANDOVER_LINE`]. A told session that ended without the
/// line (a denied command, a turn that ended mid-work) stopped before its work was done, so its
/// arm takes its crash disposition before any `green` stamp or checkpoint commit.
fn author_handed_over(result: &AgentResult, recorded: Option<&str>) -> bool {
    result.session_id.is_empty()
        || recorded.is_some_and(|prompt| !prompt.contains(AUTHOR_HANDOVER_LINE))
        || result
            .output
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty())
            == Some(AUTHOR_HANDOVER_LINE)
}

/// An author session that ended without handing over its work ([`RunCtx::handover_miss`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct HandoverMiss {
    /// The author, as its arm names it.
    who: String,
    /// The spawn that missed: the id its infra-retry mark names ([`META_SPAWN`]).
    id: String,
    /// The result's last non-blank line, bounded ([`bounded_last_line`]).
    last_line: String,
    /// The tool calls the session was denied, from the run's recorded result for the spawn
    /// ([`spawn::META_PERMISSION_DENIALS`]); `None` when none was recorded.
    denials: Option<u64>,
}

impl HandoverMiss {
    /// What the miss failed with: the author, the missing line, the session's last line and its
    /// denial count, so an operator tells a refused tool call from a forgotten line.
    fn evidence(&self) -> String {
        let denials = self
            .denials
            .map_or_else(|| "unknown".to_string(), |n| n.to_string());
        format!(
            "{}: the session ended without handing over (no {AUTHOR_HANDOVER_LINE} line); its \
             last line {:?}; permission denials: {denials}",
            self.who, self.last_line
        )
    }
}

/// The last non-blank line of an author's `output`, trimmed, cut to [`HANDOVER_LAST_LINE_CHARS`]
/// characters with `...` when longer: model output the log records, so its length is bounded.
fn bounded_last_line(output: &str) -> String {
    let line = output
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    if line.chars().count() <= HANDOVER_LAST_LINE_CHARS {
        return line.to_string();
    }
    let mut cut: String = line.chars().take(HANDOVER_LAST_LINE_CHARS).collect();
    cut.push_str("...");
    cut
}

/// The session to continue `role`'s rerun at `attempt` of `unit` with after a missed handover:
/// `Some` when `unit`'s latest infra-retry mark at `attempt` records a miss of a `role` spawn
/// ([`META_SPAWN`]), holding the session that spawn ran as, or empty when it recorded none (a
/// rerun that cannot be continued, whose fresh prompt then says the tree holds that session's
/// partial work); `None` when the latest rerun at `attempt` was no miss of `role`'s.
fn missed_handover(events: &[Event], unit: &str, role: &str, attempt: u32) -> Option<String> {
    let missed = unit_status_marks(events, unit, &[STATUS_INFRA_RETRY])
        .filter(|(_, at, _)| *at == u64::from(attempt))
        .last()?
        .2
        .meta
        .get(META_SPAWN)
        .filter(|id| crate::spawn::spawn_role(id) == role)?
        .clone();
    Some(
        unit_status_marks(events, unit, &[STATUS_SPAWN_SESSION])
            .filter(|(_, _, e)| e.meta.get(META_SPAWN) == Some(&missed))
            .last()
            .and_then(|(_, _, e)| e.meta.get(META_SESSION_ID).cloned())
            .unwrap_or_default(),
    )
}

/// What an author rerun's fresh prompt says after a `missed` handover ([`missed_handover`]):
/// [`PRIOR_PARTIAL_WORK`], read when the session that missed cannot be continued, else nothing.
fn missed_handover_note(missed: Option<&str>) -> &'static str {
    if missed.is_some() {
        PRIOR_PARTIAL_WORK
    } else {
        ""
    }
}

/// `opts` continuing `session`, the author session that missed its handover, sent
/// [`MISSED_HANDOVER`] and the `handover` contract: the rerun finishes that session's work.
fn resume_missed(opts: SpawnOpts, session: &str, handover: &str) -> SpawnOpts {
    SpawnOpts {
        resumed_from: session.to_string(),
        resume_task: format!("{MISSED_HANDOVER}{handover}"),
        ..opts
    }
}

/// The fact the sdet-author's fresh prompt and a resumed session's task state on a round
/// whose `delta` changed documentation only ([`is_documentation_only`]): [`DOC_ONLY_ROUND`],
/// else nothing - on any other round, and with no delta. It is the round's fact alone: what
/// such a round asks of the periphery tests is the sdet-author persona's guidance, never this
/// prompt's.
fn doc_only_round(delta: Option<&(String, Vec<String>)>) -> &'static str {
    if delta.is_some_and(|(_, paths)| is_documentation_only(paths)) {
        DOC_ONLY_ROUND
    } else {
        ""
    }
}

/// The adoption decision [`RunCtx::adopt_prior_criterion_branch`] already recorded for
/// the EXACT `(unit, criterion_id, spec)` triple, if any (spec 88 round 4, rescoped
/// round 5) - the durable [`STATUS_ADOPTION_RECORDED`] mark its crash-window fix writes
/// as log state BEFORE its git side effect. Folds the WHOLE stream (a `UnitStatus`
/// predates no run-boundary concept the way `UnitStarted` does, and a unit's adoption
/// for a given criterion/spec is decided at most once in its whole lifetime, never
/// per-run) for the mark carrying this EXACT triple.
///
/// SCOPED (round 5, closing arch-u88c2-r4-recorded-adoption-bare-id-crosses-specs /
/// sdet-u88c2-r4-confirms-recorded-adoption-bare-id-crosses-criteria /
/// adv-u88c2-r4-independently-live-reproduced-bare-id-collision): round 4 matched on
/// bare `unit` id alone, so a later, wholly unrelated unit reusing the same literal
/// planner slug for a DIFFERENT criterion or spec silently replayed an earlier,
/// unrelated unit's decision - real cross-spec content contamination via the git side
/// effect ([`Worktree::create_branch_at`]), not merely a missed exclusion. `criterion_id`
/// and `spec` are read off the SAME event's own top-level fields (stamped by
/// [`RunCtx::adopt_prior_criterion_branch`] at write time from `st.criterion_id` and
/// [`current_run_spec`] - the adopting unit's OWN identity, distinct from the nested
/// `adopted_from.spec`, which names the PRIOR unit's spec for display/provenance and is
/// never used for matching), never re-derived from `unit` alone. `None` when this exact
/// triple never had an adoption decided for it (this unit's branch, if it has one, is
/// its own prior work, or belongs to an unrelated earlier unit that only happens to
/// share its bare id).
fn recorded_adoption(
    events: &[Event],
    unit: &str,
    criterion_id: &str,
    spec: &str,
) -> Option<(String, String, String)> {
    events.iter().find_map(|e| {
        if e.type_ != ledger::TYPE_UNIT_STATUS {
            return None;
        }
        let v: Value = serde_json::from_slice(&e.data).ok()?;
        let own_criterion_id = v
            .get("criterion_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let own_spec = v.get("spec").and_then(Value::as_str).unwrap_or_default();
        if v.get("id").and_then(Value::as_str) != Some(unit)
            || v.get("status").and_then(Value::as_str) != Some(STATUS_ADOPTION_RECORDED)
            || own_criterion_id != criterion_id
            || own_spec != spec
        {
            return None;
        }
        let from = v.get("adopted_from")?;
        Some((
            from.get("unit")?.as_str()?.to_string(),
            from.get("tip")?.as_str()?.to_string(),
            from.get("spec")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        ))
    })
}

/// The quarantine ref a unit's canonical `rigger/u/<id>` branch was moved to when
/// [`branch_owner`] proved a LATER, unrelated (criterion, spec) reusing the same literal
/// id was about to inherit its real content (spec 88 round 7, closing
/// `adv-u88c2-r6-quarantine-orphans-the-criterions-own-future-adoption`): the durable
/// [`STATUS_BRANCH_QUARANTINED`] mark [`RunCtx::adopt_prior_criterion_branch`]'s quarantine
/// path writes for the EXACT `(unit, criterion_id, spec)` identity the quarantined content
/// was itself started under - so a genuine LATER retry of that same criterion/spec, which
/// [`prior_criterion_unit`] still (correctly) names this bare unit id for, resolves its
/// real reviewed work here instead of reading the deleted canonical name as "never
/// existed". Mirrors [`recorded_adoption`]'s own read shape and matching rules exactly
/// (whole-stream fold, `(id, status, criterion_id, spec)` all required to agree). Answers the
/// ref and the tip it was quarantined at (empty when the record names none); `None` when this
/// exact triple was never quarantined.
fn quarantined_branch(
    events: &[Event],
    unit: &str,
    criterion_id: &str,
    spec: &str,
) -> Option<(String, String)> {
    events.iter().find_map(|e| {
        if e.type_ != ledger::TYPE_UNIT_STATUS {
            return None;
        }
        let v: Value = serde_json::from_slice(&e.data).ok()?;
        let own_criterion_id = v
            .get("criterion_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let own_spec = v.get("spec").and_then(Value::as_str).unwrap_or_default();
        if v.get("id").and_then(Value::as_str) != Some(unit)
            || v.get("status").and_then(Value::as_str) != Some(STATUS_BRANCH_QUARANTINED)
            || own_criterion_id != criterion_id
            || own_spec != spec
        {
            return None;
        }
        let to = v.get("quarantined_to")?;
        let branch = to.get("branch")?.as_str()?.to_string();
        let tip = to.get("tip").and_then(Value::as_str).unwrap_or_default();
        Some((branch, tip.to_string()))
    })
}

/// A THROWAWAY scratch worktree kind: read-only scaffolding that carries no durable checkpoint
/// and never survives its own stage, so its dir and branch derive DETERMINISTICALLY from the
/// owning id and attempt (no per-process uuid) - a resumed step recomputes the same pair and
/// reclaims it instead of leaking a fresh worktree each process. The kind's tag names both.
#[derive(Clone, Copy)]
struct Throwaway(&'static str);

impl Throwaway {
    /// A STANDALONE review stage's worktree (spec 06), keyed by the stage id and the review
    /// attempt. [`RunCtx::review_only_worktree`] discards any leftover and recreates it off the
    /// current HEAD (never adopting a stale checkout); [`RunCtx::run_fan_out_stage`] removes both
    /// the dir and its branch when the stage ends. Its branch is NOT a unit's durable `rigger/u/*`
    /// checkpoint, so it must never collide with, or survive as, a unit branch.
    const REVIEW: Throwaway = Throwaway("review");

    /// A unit's post-merge re-gate worktree (spec 12, unit 5 / spec 103, criterion 7), keyed by
    /// the unit id and the integrate attempt. The post-merge re-gate certifies the MERGED
    /// run-branch tree right before `UnitIntegrated` - running it in the operator's own checkout
    /// let a stray untracked file there change the verdict, and running it in the unit's own
    /// (already-landed-out-of) `rigger-wt-<slug>` dir would race whatever that worktree does
    /// next - so it gets its own scratch-rooted, throwaway location instead.
    /// [`RunCtx::integrate_and_emit`] discards any leftover, points the branch at the exact
    /// landed sha via [`Worktree::create_branch_at`] (so the worktree checks out precisely the
    /// tree `UnitIntegrated` is about to certify) and removes both the instant its gate suite
    /// ends, pass or fail.
    const POSTMERGE: Throwaway = Throwaway("postmerge");

    /// The worktree dir `<scratch-root>/rigger-<kind>-<id-slug>-<attempt>` and its branch
    /// `rigger/<kind>/<id-slug>-<attempt>`.
    fn dir_and_branch(self, scratch_root: &str, id: &str, attempt: u32) -> (String, String) {
        let slug = format!("{}-{attempt}", sanitize_for_path(id));
        (
            format!("{scratch_root}/rigger-{}-{slug}", self.0),
            format!("rigger/{}/{slug}", self.0),
        )
    }
}

/// Whether two filesystem paths name the same location. Used by the cwd-isolation
/// guard to refuse spawning an agent directly in the main repo checkout. Compares
/// the canonicalized paths when both resolve (so `.`, `..`, symlinks, and a trailing
/// slash do not let an alias of the repo root slip past); falls back to a trimmed
/// byte comparison when a path does not yet exist on disk (canonicalize would error).
fn same_path(a: &str, b: &str) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a.trim_end_matches('/') == b.trim_end_matches('/'),
    }
}

/// Map an arbitrary unit id to a stable token safe for a git ref component and a
/// filesystem path: ASCII alphanumerics kept, every other run of characters collapsed
/// to a single hyphen, leading/trailing hyphens trimmed. Deterministic - the same id
/// always yields the same token - so the derived branch and dir are stable run to run.
/// An id that sanitizes to empty falls back to a fixed token so the ref stays valid.
fn sanitize_for_path(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for ch in id.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "unit".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Whether a stage integrates its work when its gates pass (§3.2). `on_pass` is
/// empty (the default - integrate) or `merge`; any other value (e.g. `none`) runs
/// the gates but lands nothing.
fn integrates(st: &Stage) -> bool {
    st.on_pass.is_empty() || st.on_pass.eq_ignore_ascii_case("merge")
}

pub use crate::metrics::partition_by_blast_radius;

pub use crate::metrics::radii_conflict;

/// The safe radius of each unit a wave's co-scheduling rule is in force for
/// ([`RunCtx::wave_radii`]).
type WaveRadii = HashMap<String, Vec<String>>;

/// The rule that says which stages may run next: the plan-critique gate no wave schedules and
/// the fan-out tables [`wave_ready`] and [`assert_no_ungated_fanout_unit`] read. The run loop
/// asks it before each wave, and [`RunCtx::run_wave`] asks it again after each landing, so a
/// stage a landing makes ready is found by the one rule either way.
struct Frontier<'a> {
    critique_gate: Option<&'a str>,
    fanout_criteria: &'a HashMap<String, HashSet<String>>,
    fanout_template_gates: &'a HashMap<String, Vec<String>>,
}

impl Frontier<'_> {
    /// The stages whose needs are met and that are not yet terminal, in name order.
    fn ready(
        &self,
        stages: &BTreeMap<String, Stage>,
        integrated: &HashSet<String>,
        terminal: &HashSet<String>,
    ) -> Vec<String> {
        wave_ready(
            stages,
            integrated,
            terminal,
            self.critique_gate,
            self.fanout_criteria,
        )
    }

    /// Refuse to start any of `ready` that is a fan-out unit missing its template's gates.
    fn check(&self, stages: &BTreeMap<String, Stage>, ready: &[String]) -> Result<(), Error> {
        assert_no_ungated_fanout_unit(
            stages,
            ready,
            self.fanout_criteria,
            self.fanout_template_gates,
        )
    }
}

/// Whether a wave may start `name` now (§3.2, §8, spec 102 criterion 1): either `name` already
/// holds a slot (it is in `in_flight` - started earlier, by this process or a crashed one) or a slot is free
/// under `width` (`0` = unbounded) AND its radius conflicts with no unit in flight that
/// `holds_apart` says the partition holds it apart from - every such one, including a unit
/// parked in an earlier wave, and one with no radius in `radii` counts as conflicting. An
/// in-flight unit that already holds its slot is admitted without the check, since it started
/// under it.
fn admissible(
    name: &str,
    width: usize,
    in_flight: &HashSet<String>,
    radii: &WaveRadii,
    holds_apart: impl Fn(&str, &str) -> bool,
) -> bool {
    if in_flight.contains(name) {
        return true;
    }
    if width != 0 && in_flight.len() >= width {
        return false;
    }
    in_flight.iter().all(|other| {
        !holds_apart(name, other)
            || radii
                .get(other)
                .is_some_and(|other| !radii_conflict(&radii[name], other))
    })
}

/// Which grounding slice a spawn's prompt renders (spec 36). It is an INJECTED discriminator chosen
/// by the call site, NOT derivable from the `Stage` alone: the SAME `Stage` assembles both an
/// IMPLEMENT-stage doer prompt (trimmed) and, when that unit is reviewed, a REVIEW prompt (full), so
/// the seam that renders the context must be told which one it is building.
#[derive(Clone, Copy)]
enum GroundingSlice {
    /// The trimmed doer slice for an IMPLEMENT-stage spawn (the implementer role and the SDET-author
    /// build seam): code neighborhood + design intent + a one-line pointer to the pull tools, with
    /// the capped decisions/lessons/findings bulk OMITTED (spec 36 Workstream A).
    Implement,
    /// The full slice - code neighborhood + design intent + the capped decisions/lessons/findings
    /// sections + the shared three-verb lookup pointer (spec 58). Every non-implement spawn renders
    /// it: the REVIEW tiers (lens/adversary/adjudicator) AND the producer/planner. The capped bulk
    /// is byte-unchanged from before spec 36; spec 58 only APPENDS the lookup pointer, so the
    /// review context names the graph verbs the same as the trimmed implement slice does.
    Full,
}

/// The grounding slice for a DOER spawn built from the shared implement block in `run_single_stage`.
/// Spec 36 trims ONLY the implement stage to the deterministic intent layer, so the trim is keyed on
/// the IMPLEMENT stage SPECIFICALLY, never on "not review": a PRODUCER (the planner) SHARES the
/// implementer spawn block, so a naive not-review predicate would trim the planner's first-wave
/// prompt and blind it to the prior-decomposition decisions it must not re-litigate - and that would
/// be internally inconsistent, since the planner's own re-spawn after a plan-critique reject grounds
/// through `build_prompt` -> [`GroundingSlice::Full`]. So a producer keeps the FULL context here too,
/// and only a true implement stage is trimmed (resolving adv-u36c1-planner-first-spawn-trimmed).
fn implement_slice(st: &Stage) -> GroundingSlice {
    if is_producer(st) {
        GroundingSlice::Full
    } else {
        GroundingSlice::Implement
    }
}

/// NO UNGATED FAN-OUT UNIT (spec 103, criterion 2): a conductor invariant, checked
/// against exactly the units about to spawn in THIS wave (`ready`) before `run_wave`
/// runs them. A unit whose `criterion_id` names a criterion `fanout_criteria` records
/// as belonging to some fan-out template, and whose OWN `gates` list is empty, while
/// that SAME template's captured `gates` (`fanout_template_gates`) is non-empty, is a
/// defect a future edit introduced - never a normal outcome - so the step fails loudly,
/// naming both the unit and the template, rather than letting the unit spawn ungated.
/// The SAME check also catches a genuinely-new unmatched-proposal sub-unit
/// (`st.unmatched_fanout_proposal`, spec 18 §3.3c): its `criterion_id` is always empty
/// (it names no baseline criterion, by definition), so it can never match a
/// `fanout_criteria` entry the loop above resolves against - it is checked separately,
/// against whichever template `fanout_template_gates` tracks (a run tracks at most
/// one, per [`first_stage_named`]'s single `.find`), so it is unambiguous which
/// template's gates it was meant to inherit.
///
/// Criterion 1 owns gate INHERITANCE (`harvest_proposed`'s union of a proposal's gates
/// with its template's), which is supposed to make this violation unreachable in
/// practice; this guard is the backstop that keeps a future regression in that path
/// loud instead of silent. A stage whose `criterion_id` names no tracked template AND
/// is not an unmatched-proposal sub-unit (the plan/plan-critique infrastructure, or
/// any other workflow-authored stage outside the fan-out mechanism entirely) is out of
/// scope regardless of gates - it was never a fan-out unit to begin with, so it is
/// never this guard's business. An unmatched-proposal sub-unit under a template that
/// itself declares no gates is ALSO out of scope - an authored ungated workflow keeps
/// running ungated (the Design's own carve-out) - which is exactly why the check below
/// only ever fires against a template `fanout_template_gates` records NON-empty gates
/// for.
fn assert_no_ungated_fanout_unit(
    stages: &BTreeMap<String, Stage>,
    ready: &[String],
    fanout_criteria: &HashMap<String, HashSet<String>>,
    fanout_template_gates: &HashMap<String, Vec<String>>,
) -> Result<(), Error> {
    for name in ready {
        let Some(st) = stages.get(name) else {
            continue;
        };
        if !st.gates.is_empty() {
            continue;
        }
        for (template_name, criteria) in fanout_criteria {
            if !criteria.contains(&st.criterion_id) {
                continue;
            }
            let Some(template_gates) = fanout_template_gates.get(template_name) else {
                continue;
            };
            if template_gates.is_empty() {
                continue;
            }
            return Err(Error(format!(
                "conductor invariant violated: fan-out unit '{name}' has an empty gate \
                 list but its template '{template_name}' declares gates ({}) - refusing \
                 to spawn it ungated",
                template_gates.join(", ")
            )));
        }
        if st.unmatched_fanout_proposal {
            if let Some((template_name, template_gates)) =
                fanout_template_gates.iter().find(|(_, g)| !g.is_empty())
            {
                return Err(Error(format!(
                    "conductor invariant violated: fan-out unit '{name}' (an unmatched-\
                     proposal sub-unit) has an empty gate list but its template \
                     '{template_name}' declares gates ({}) - refusing to spawn it \
                     ungated",
                    template_gates.join(", ")
                )));
            }
        }
    }
    Ok(())
}

/// validate_acyclic checks that the stage DAG has no dependency cycle; a residual
/// cycle is a hard error (the config is already validated acyclic, so this is
/// defense in depth). It is a CYCLE CHECK, not a scheduler: the conductor schedules
/// waves with [`ready_stages`] (which selects every stage whose `needs` are all
/// integrated), so the Kahn-style topological order computed here is used ONLY to
/// detect a cycle - if every node can be peeled off in dependency order the graph is
/// acyclic, otherwise it is not. It therefore returns no order (item 10: the name
/// now matches the behavior - it does not compute an order anyone consumes).
fn validate_acyclic(stages: &BTreeMap<String, Stage>) -> Result<(), Error> {
    let mut indeg: HashMap<String, usize> = HashMap::new();
    let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
    for (name, st) in stages {
        indeg.insert(name.clone(), st.needs.len());
        for need in &st.needs {
            dependents
                .entry(need.clone())
                .or_default()
                .push(name.clone());
        }
    }
    let mut queue: Vec<String> = indeg
        .iter()
        .filter(|(_, d)| **d == 0)
        .map(|(n, _)| n.clone())
        .collect();
    // The count of nodes successfully peeled off in dependency order: if it reaches
    // the stage count the graph is acyclic, otherwise a cycle blocked some nodes.
    let mut peeled = 0usize;
    while let Some(n) = queue.pop() {
        peeled += 1;
        if let Some(deps) = dependents.get(&n) {
            for dep in deps {
                if let Some(d) = indeg.get_mut(dep) {
                    *d -= 1;
                    if *d == 0 {
                        queue.push(dep.clone());
                    }
                }
            }
        }
    }
    if peeled != stages.len() {
        return Err(Error("workflow has a dependency cycle".into()));
    }
    Ok(())
}

mod attempts;
mod lessons;

#[cfg(test)]
mod tests;
