//! The conductor executes a workflow: it walks the stage DAG in dependency order,
//! runs each stage's agent through the AgentDriver interface and its gates through the
//! gate::Runner interface, advances units under the safety rails, and emits the event
//! stream that both the ledger and the context graph project from. It is the
//! top-level use case; it depends only on interfaces and domain, never on an adapter.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::RecvTimeoutError;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::{AgentDef, Config, LaterRounds, RegenerateRule, ReviewStep, Stage};
#[cfg(test)]
use crate::config_store;
use crate::contextgraph::{self, Graph, OpenGraph, RecordFold};
#[cfg(test)]
use crate::eventstore::Direction;
use crate::eventstore::{Appended, Event, EventStore, Position};
use crate::failure::{self, Signal};
use crate::gate::{self, BuildBudget, Gate};
use crate::grounder::{BlastRadius, Grounder, StampedRadius};
use crate::ledger::{
    self, deferred_gate_verdict_key, RequiredItem, RunState, REVERIFY_INFIX, STATUS_CHECKS_START,
    STATUS_DOOR_CHECKS_START, STATUS_INTEGRATE_LANDED,
};
use crate::playbooks::fnv1a_64;
use crate::prompt_surface::{
    ACCOUNT_FILES, ACCOUNT_SHAPE, AUTHOR_ACCOUNT, AUTHOR_HANDOVER, AUTHOR_HANDOVER_LINE,
    CHECK_IN_ACCOUNT, CHECK_IN_ALONE, CHOICE_THIS_ATTEMPT, CLOSING_ACCOUNT, CLOSING_SHAPE,
    CODE_NEIGHBORHOOD_HEADER, CONFLICT_RESOLUTION, DAG_CHOICE, DAG_CRITIQUE_CONTRACT,
    DAG_CRITIQUE_OPENER, DAG_FILES_MORE, DAG_FILE_LIST, DAG_LEAVINGS_CUT, DAG_NO_CHOICE,
    DAG_NO_CRITERION, DAG_NO_NEEDS, DAG_NO_RADIUS, DAG_OVERLAP_COMMON_ROW, DAG_OVERLAP_DISJOINT,
    DAG_OVERLAP_ELIDED, DAG_OVERLAP_HEADER, DAG_OVERLAP_ONLY_COMMON, DAG_OVERLAP_ORDERED,
    DAG_OVERLAP_RECOVERY, DAG_OVERLAP_ROW, DAG_OVERLAP_UNKNOWN, DAG_OVERLAP_UNSERIALIZED_HEADER,
    DAG_PRIOR_REJECT, DAG_REVISED_SINCE_REJECT, DAG_UNCHANGED_SINCE_REJECT, DAG_UNITS_HEADER,
    DAG_UNIT_ROW, DECISIONS_HEADER, DELTA_NONE, DESIGN_INTENT_HEADER, DOC_ONLY_ROUND,
    ELISION_NOTE_DEFINITIONS, ELISION_NOTE_DESIGN_INTENT, ELISION_NOTE_RECORDS, EMIT_LIVE,
    EMIT_PROTOCOL, FILES_ASK, FILES_KNOWN, FILES_SHAPE, FILES_SILENT, FILE_ANSWERED_BEFORE,
    FILE_ON_RECORD, FINDINGS_HEADER, GATE_EVIDENCE_HEADER, GATE_EVIDENCE_ROW, GRAPH_AROUND_ANY,
    GRAPH_AROUND_EACH, GRAPH_AROUND_ONE, HOST_MODELS_LEAD, HOST_MODELS_UNKNOWN,
    HOST_MODEL_NO_EFFORTS, HOST_MODEL_ROW, LATER_ATTEMPT, LATER_ATTEMPT_GATE_CAUSE,
    LATER_ATTEMPT_REFUSED_CAUSE, LATER_ATTEMPT_REVIEW_CAUSE, LESSONS_HEADER, LOOKUP_LEAD_IN,
    LOOKUP_VERBS, MISSED_ACCOUNT, MISSED_ANSWERS, MISSED_CLOSING_ACCOUNT, MISSED_HANDOVER,
    NEXT_PROTOCOL, PACKET_BINARY_ROW, PACKET_COMMITS_ELIDED, PACKET_COMMITS_HEADER,
    PACKET_COMMITS_ROW, PACKET_ELIDED_HEADER, PACKET_ELIDED_ROW, PACKET_FILES_ELIDED,
    PACKET_FILES_HEADER, PACKET_FILES_ROW, PACKET_HUNKS_HEADER, PACKET_REQUIRED_UNCHANGED,
    PACKET_UNREADABLE, PARTS_ASK, PARTS_KNOWN, PATTERN_LABEL, PEERS_POINTER, PLAN_COPY_TEXT,
    PLAN_CRITERIA_LEAD, PLAN_NO_CRITERIA, PLAN_PAIRING, PLAN_REAL_SPLIT, PLAN_ROLE,
    PLAN_SPLIT_ID_ECHO, PLAN_UNIT_AGENTS, PLAN_UNIT_PROPOSED, PLAN_UNMATCHED, PRIOR_CONTRADICTION,
    PRIOR_GATE, PRIOR_HALTED, PRIOR_PARTIAL_WORK, PRIOR_PATTERN, PRIOR_REFUSED,
    PRIOR_REQUIRED_LEAD, PRIOR_RETRY_HEADER, PRIOR_REVIEW, PRIOR_UNANSWERED, QUESTION_ASK,
    RECORD_RECOVERY, RED_GATES_CLOSING, RED_GATES_HEADER, REFUSED_RECORD_NOTE,
    REPLAN_FILES_DO_NOT_LAND, REPLAN_ID_CONTRACT, REPLAN_LEAD, REPLAN_LEAVINGS, REQUIRED_PROTOCOL,
    REVIEWER_BUILD_CACHE, REVIEWER_DISCIPLINE, REVIEW_ACCOUNT, REVIEW_ACCOUNT_ALL_DONE,
    REVIEW_ANSWER, REVIEW_ANSWERS, REVIEW_ANSWER_UNTOLD, REVIEW_CLOSING_ACCOUNT,
    REVIEW_FINDING_LIVE, REVIEW_FINDING_PROTOCOL, REVIEW_PACKET_HEADER, REVIEW_PART, REVIEW_PARTS,
    REVIEW_PARTS_NONE, ROUND_CHECK_IN, ROUND_FINDINGS_ALL, ROUND_FINDINGS_YOURS, ROUND_LEAD_IN,
    ROUND_NO_FINDING, ROUND_OUTSIDE_DELTA, ROUND_PATTERN, ROUND_REQUIRED_HEADER,
    ROUND_REQUIRED_NONE, RUN_NOTES_CLOSING, RUN_NOTES_HEADER, RUN_PLAN, RUN_PLAN_ACCOUNT,
    RUN_PLAN_NO_ACCOUNT, RUN_PLAN_PIECE, SPEC_LINE, TASK_BLOCK, UPHELD_NOTES, UPHELD_PROTOCOL,
    WAITED, WAITED_APPROVED, WAITED_CONFLICT, WAITED_LEFT, WAITED_LEFT_NOTHING,
    WAITED_NOT_APPROVED,
};
use crate::run::{accounts, fault_text, landing, Definition};
use crate::safety;
use crate::spawn::{
    self, implementer_retry, review_retry_window, review_step_role, spawn_id, spawn_retry_id,
    speculation_group_id, ReviewKind, CONFLICT_RESOLVE_BOUND, REVIEWER_RESPAWN_BOUND,
    ROLE_ADJUDICATOR, ROLE_ADVERSARY, ROLE_IMPLEMENTER, ROLE_SDET_AUTHOR,
};
#[cfg(test)]
use crate::spawn_files;
#[cfg(test)]
use crate::spawn_store;
use crate::verdict_mac::{VerdictFields, VerdictKey};
use crate::worktree::{self, CommitLine, FileDiff, History, Trees, UnitTree};
use rigger_domain::code_view::{AdvanceCodeStore, Head};
use rigger_domain::glob::any_glob_matches;
use rigger_domain::liveness::SpawnMarkers;
pub use rigger_domain::review::verdict_approves;
pub use rigger_domain::review::VERDICT_APPROVE;
use rigger_domain::review::{
    adjudicator_roster, emitted_verdict_approves, has_verdict_line, review_roster,
    route_review_tier, run_notes, step_adjudicator, step_ordinal, step_roster, verdict_compensates,
    RunNote, TierRouting,
};
#[cfg(test)]
use rigger_domain::review::{path_is_high_risk, TIER_FULL, TIER_LIGHT};
use rigger_domain::wave::{
    baseline_units, coverage_gap, criterion_remainder, criterion_stable_id, critique_gate_name,
    fan_out_lenses, first_stage_named, inherited_shape, is_built, is_check_in, is_fan_out,
    is_fan_out_template, is_producer, planning_stages, recorded_workflow, served_criterion,
    units_needed, wave_ready,
};
pub use rigger_domain::wave::{blast_radius_conflicts, normalize_ws, ungated_fan_out_templates};
// The agent-host interface, moved inward to `rigger-domain` (workspace split) so the driver adapters
// implement it without naming the conductor; re-exported so every `conductor::` path holds.
pub use rigger_domain::agent::{
    classify_failure, is_parked, no_result_error, parked_spawn, spawn_request, store_fault,
    strip_failure_marker, AgentDriver, AgentFailure, AgentResult, Error, HelperCopy, RunSpec,
    SpawnHost, SpawnOpts, TreeDuty, STORE_FAULT_MARKER, TYPE_UNIT_PROPOSED,
};
use rigger_domain::agent::{
    in_producer_output, HostModel, RunDefinition, EMIT_REFUSED_MARKER, INTERRUPTED_MARKER,
};
use rigger_domain::gate_channel::{GateChannel, GateReply, GateRequest, GATE_SOCKET_ENV};
use rigger_domain::message_store;
use rigger_domain::prompt_surface::{debug_escaped, fill};
use rigger_domain::reply::{escaped_list, within_budget, Budget};
use rigger_domain::run::part_accounts::MainLine;
use rigger_domain::run_at::{RunAt, RunAtMap};
use rigger_domain::run_store::{CloneIsGone, Starting};
#[cfg(test)]
use rigger_domain::wave::{ready_stages, unit_slug};

/// The run's event stream name. Defined in [`crate::run`] (spec 93, criterion 1) rather
/// than here: `run.rs` is a `core` module and needs this constant, while `conductor` is
/// `store`-gated (the impure orchestration use case) and excluded from `core`.
/// Re-exported so this module's own ~150 call sites are unaffected.
pub use crate::run::STREAM;

pub use crate::ledger::{META_COMPENSATED, REVIEW_ONLY_NO_ARTIFACT};

/// A gate's trust moving up or down, as older records hold it: neither is emitted. The strings
/// live in the ledger as the single source and these are re-exports.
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
/// truthfully: the ledger folds it (`RunState::gates_to_pass`) so the run is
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
/// ignore it (like [`contextgraph::META_ACTOR`]); only [`RunCtx::emit_keyed`], the gate-verdict
/// replay and the ledger's fold of a deferred gate's verdict read it.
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

/// The replay-key infix of a settle record ([`settle_record`]): `{scope}/gates-settled:{hash}`.
const GATES_SETTLED_INFIX: &str = "/gates-settled:";

pub use crate::ledger::META_CONTRADICTION;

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

pub use crate::spawn::META_SPEC_WINNER;

/// The metadata key naming a speculation group's CANCELLED candidates (spec 13, unit 3) on
/// the winner's `UnitIntegrated`: a comma-separated list of the losing candidates'
/// implementer spawn ids - every parked candidate the winner displaced.
pub const META_SPEC_LOSERS: &str = "speculation_losers";

/// The metadata key on a speculation group's `UnitEscalated` carrying why the group escalated,
/// one line ([`LostLanes::escalation_reason`]): what failed when a lane lost on its work, the files each
/// lane that lost for a missing answer left unanswered, and, when none lost on its work, the outage the
/// others lost to; the last two teach no lesson and record no failure. A group handed back for a question
/// that holds its unit carries none (spec 202).
pub const META_ESCALATION_REASON: &str = "escalation_reason";

/// The `UnitStatus.status` token a CANCELLED speculation candidate carries (spec 13, unit 3).
/// Like [`STATUS_COMPENSATION_QUEUED`] it is deliberately NOT a [`ledger::Status`] variant, so
/// the ledger fold leaves the unit's real status (driven by the WINNER's lifecycle) untouched
/// and the metrics fold ignores it: a cancelled candidate is a recorded fact about the losing
/// lane, never the unit's terminal state.
const STATUS_SPECULATION_CANCELLED: &str = "speculation-cancelled";

/// The `UnitStatus.status` token of the mark that a speculation lane's hand-back was judged, with what it
/// lacked ([`RunCtx::lane_hand_back`]). Like [`STATUS_COMPENSATION_QUEUED`] it is deliberately NOT a
/// [`ledger::Status`] variant, so the ledger fold and the metrics fold ignore it: a lane's `green` is the
/// winner's alone to record.
const STATUS_LANE_HAND_BACK: &str = "lane-hand-back";

use crate::metrics::STATUS_MEETING_SETTLED;
pub use crate::metrics::STATUS_SPECULATION_REJECTED;

use crate::ledger::STATUS_REVIEW_TIER;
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
///
/// In a unit's meeting (spec 234) each turn of its builder's records one more
/// ([`turn_mark_key`]), once every gate is green on what the turn left: from then on that commit is
/// the one the round judges, so the attempt's LAST mark is the round's baseline.
const STATUS_REVIEW_ROUND_START: &str = "review-round-start";

/// The `UnitStatus` token of a SPAWN SESSION mark: spawn [`META_SPAWN`] of the unit, at the
/// mark's `attempt` and in its `dir`, ran as the Claude Code session [`META_SESSION_ID`] names (continuing
/// [`META_RESUMED_FROM`] when it was resumed). A later attempt or review round of the same
/// role on the same unit reads it back ([`recorded_session`]) and continues that session
/// instead of starting a cold one, so the record is log-carried: a driver relaunched by
/// adoption continues the same sessions. A seat of a unit's meeting (spec 234) is read from the result of
/// its last turn too, which is on record while its session is still open. Like [`STATUS_REVIEW_ROUND_START`] it is deliberately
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

/// The replay key of the mark `status` that `unit` records once at `attempt`: the start of its
/// checks ([`STATUS_CHECKS_START`], [`STATUS_DOOR_CHECKS_START`]), its landing's start and end, that
/// it ended unmerged ([`ledger::STATUS_ENDED_UNMERGED`]), that it goes on at `attempt` with an answer
/// ([`ledger::STATUS_ANSWERED`]), or, of a lane, that its meeting settled ([`STATUS_MEETING_SETTLED`]) or
/// ended with nobody ruling ([`ledger::STATUS_SPECULATION_UNJUDGED`]).
fn mark_key(unit: &str, status: &str, attempt: u32) -> String {
    format!("{unit}/{status}#{attempt}")
}

/// The replay key of the mark `status` recorded of what the `turn`-th turn of `unit`'s builder left in
/// the unit's meeting at `attempt` (spec 234): that the gates started on it ([`STATUS_CHECKS_START`]),
/// or that they are green and the round judges it ([`STATUS_REVIEW_ROUND_START`]).
fn turn_mark_key(unit: &str, status: &str, attempt: u32, turn: u32) -> String {
    spawn::spawn_turn_id(unit, status, attempt, turn)
}

/// The replay key of the `green` status `unit`'s builder handing its work over at `attempt`
/// records (a speculation winner's at its lane).
fn green_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/green#{attempt}")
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
/// speculation winner's at its lane): the end of the attempt's checks ([`RunCtx::go`]), and, for
/// an attempt whose gate selection ran no gate and whose driver recorded no start of its checks,
/// the proof that they started ([`RunCtx::attempt_gates_started`]).
fn verified_key(unit: &str, attempt: u32) -> String {
    format!("{unit}/verified#{attempt}")
}

/// The replay key of the gate's `UnitEscalated` a plan-critique `gate`'s spec-defect stop records
/// for its reject at `attempt` (spec 112, criterion 5): the last of the stop's three records and
/// its completion key, which [`spec_defect_stop_completed`] reads to tell a completed stop from one
/// a crash interrupted.
fn spec_defect_escalated_key(gate: &str, attempt: u32) -> String {
    format!("{gate}/spec-defect-escalated#{attempt}")
}

/// Whether the plan-critique `gate`'s spec-defect stop completed for its reject at `attempt`: the
/// stop's completion key ([`spec_defect_escalated_key`]) is logged in `run`.
fn spec_defect_stop_completed(run: &[Event], gate: &str, attempt: u32) -> bool {
    logged_under(run, &spec_defect_escalated_key(gate, attempt)).is_some()
}

/// Whether `run` holds the request of `unit`'s `role` at `attempt`, under any id of its first
/// round's [`review_retry_window`].
fn seat_requested(run: &[Event], unit: &str, role: &str, attempt: u32) -> bool {
    review_retry_window(0)
        .any(|retry| spawn::is_recorded(run, &spawn_retry_id(unit, role, attempt, retry)))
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
/// set. The `/adopted-from` suffix carries no `/gate:` substring, so [`unit_of_gate_key`]
/// never mis-parses it as a gate key.
fn adoption_provenance_key(unit: &str, criterion_id: &str, spec: &str) -> String {
    format!("{unit}/{criterion_id}/{spec}/adopted-from")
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
    blast_radius.iter().any(|f| any_glob_matches(inputs, f))
}

/// The producing UNIT of a gate-verdict replay key (`{unit}/gate:{gate}#{attempt}`), used
/// when seeding the content-address cache from prior GREEN verdicts so the cache value
/// carries which unit earned the green (provenance the cache-hit evidence cites). A deferred
/// key (`deferred/gate:{gate}`) yields `"deferred"`; a key with no
/// `/gate:` marker, any other gate record's, yields `None`. Pure string parse; the domain's
/// `ledger::scope_of_gate_record` reads the unit of every kind of gate record's key.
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
/// different commits re-runs. One input the address does not cover is the run's branch
/// (`$RIGGER_RUN_BRANCH`, which a content gate may diff from), sound while every run drives
/// `rigger-run`. The verbatim commit sha is kept so two different commits never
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

/// The payload of a `GateVerdict` event, for seeding the gate-verdict replay cache. `gate` and
/// `evidence` default so a legacy verdict without them decodes.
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

/// Everything a gate run at a worktree reads besides its command: the build cache, gate scratch
/// root, shared-cache pair, store fence, build environment and budget it is handed. Resolved by
/// [`GateInputs::resolve`], the one derivation the driver's
/// inline gates ([`RunCtx::run_gates_at`]) and `rigger gate <id>` ([`gate_once`]) both use, so
/// an agent's own run of a gate builds where, and under what, the driver's run would. The one
/// difference is `rigger gate <id>` with no driver serving ([`run_gate_for_information`]): it
/// reads the run's base from the run's log but hands no run branch, so such a gate carries
/// `$RIGGER_RUN_BRANCH` only from its caller's environment.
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
    /// run's `$RIGGER_RUN_BASE` and `run_branch` its `$RIGGER_RUN_BRANCH`. `postmerge_unit_dir`
    /// is the unit worktree path a post-merge re-gate borrows its cache and scratch root from,
    /// `None` for every other run.
    fn resolve(
        trees: &dyn Trees,
        cfg: &Config,
        repo: &str,
        dir: &str,
        postmerge_unit_dir: Option<&str>,
        run_base: &str,
        run_branch: &str,
        log: &dyn Fn(&str),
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
        let target = crate::spawn::unit_cache_sibling(dir)
            .or_else(|| postmerge_unit_dir.and_then(crate::spawn::unit_cache_sibling))
            .unwrap_or_default();
        // The unit's gate scratch root (spec 113, THE GATE SCRATCH ROOT IS HANDED
        // GENERICALLY): the `rigger-gate-<slug>` sibling of the SAME `dir`, the SAME sibling
        // shape as `target` immediately above, handed to every gate as `RIGGER_GATE_SCRATCH`.
        // rigger never creates it; a gate that uses it does. Empty for a standalone review
        // worktree or a worktree-less run, so the runner removes the variable there. Shares
        // `postmerge_unit_dir`'s fallback with `target` for the post-merge re-gate.
        let gate_scratch = crate::spawn::unit_sibling(dir, crate::spawn::UNIT_GATE_SCRATCH_PREFIX)
            .or_else(|| {
                postmerge_unit_dir.and_then(|d| {
                    crate::spawn::unit_sibling(d, crate::spawn::UNIT_GATE_SCRATCH_PREFIX)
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
            shared_build_cache_paths_of(trees, cfg, repo, log)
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
        let store_fence = worktree::review_fence_sibling(dir).unwrap_or_default();
        Ok(GateInputs {
            target,
            gate_scratch,
            build_cache_dir,
            build_cache_guard,
            store_fence,
            // The ONE build-environment authority, carrying `$RIGGER_RUN_BASE` and
            // `$RIGGER_RUN_BRANCH`: the SAME declaration every gate command receives resolved at
            // its site cache (`gate::ExecRunner::run`) and every spawn's environment is built from.
            build_env: build_env_of(cfg, run_base, run_branch)?,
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
/// fails immediately. A `flaky` or `infra` failure is rerun up to the matched rule's `limit` with
/// its `backoff`: the FIRST rerun that passes makes the outcome MIXED - a `FlakyVerdict`
/// pass-with-warning - while a failure that stays red across every rerun is believed real.
///
/// Returns `(recorded_pass, flaky_annotation, evidence, note)`, the note being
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
) -> Result<(bool, bool, String, String), gate::ProbeFault> {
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
        return Ok((true, false, res.evidence, note));
    }
    // Classify the failure. `FailureClass` is Copy and `Backoff` cheap to clone, so we
    // hold no borrow of the taxonomy across the rerun loop below.
    let (class, limit, backoff) = classify_gate_failure(taxonomy, &res.evidence);
    let first_evidence = res.evidence;
    if !class.reruns() || limit == 0 {
        // A failure that is never rerun (a `product` defect, or a rerunnable class
        // authored with a zero/omitted limit): believed real on its first run.
        return Ok((false, false, first_evidence, note));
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
            return Ok((true, true, evidence, note));
        }
    }
    // Stayed red across every rerun: a believed-real failure.
    Ok((false, false, first_evidence, note))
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
fn worktree_changed(trees: &dyn History, dir: &str, commit: &str, gate_id: &str) -> Option<String> {
    if trees.head(dir) == commit && !tree_is_dirty(trees, dir) {
        return None;
    }
    let changed = trees
        .paths_changed_since(dir, commit)
        .map_err(|e| e.to_string());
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
    fn read(trees: &dyn History, dir: &str) -> Self {
        GateStart {
            head: trees.head(dir),
            changes: trees.tracked_changes(dir).map_err(|e| e.to_string()),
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
    fn refusal(
        &self,
        trees: &dyn History,
        dir: &str,
        gate_id: &str,
    ) -> Result<Option<String>, Error> {
        let Ok(before) = &self.changes else {
            return Ok(None);
        };
        if self.head.is_empty() || trees.head(dir) != self.head {
            return Ok(None);
        }
        let made: Vec<String> = git_step(trees.tracked_changes(dir))?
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
fn tree_is_dirty(trees: &dyn History, dir: &str) -> bool {
    trees.is_dirty(dir).unwrap_or(true)
}

/// Run the declared gate `gate_id` once on `dir`'s committed tree, through the gate run and the
/// input resolution the driver uses ([`run_gate_with_taxonomy`] over [`GateInputs::resolve`]),
/// with `run_base` as the run's `$RIGGER_RUN_BASE` and `run_branch` as its `$RIGGER_RUN_BRANCH`.
/// Records nothing. The tree
/// must be clean and committed, since only a commit addresses what ran. A gate that changed the
/// tree while it ran (left changes, or committed them) is a non-pass whatever it reported, with
/// no digest: its evidence starts with [`WORKTREE_CHANGED`], names the changed paths
/// ([`named_paths`]), and tells the caller to commit the changes it made and ignore the files the
/// gate writes before it runs the gate again.
///
/// Refuses, running nothing, an undeclared gate (naming the declared ones), a dirty tree and a tree
/// with no commit; a failed guard probe is returned as its error.
fn gate_once(
    trees: &dyn Trees,
    cfg: &Config,
    runner: &dyn gate::Runner,
    taxonomy: &failure::Taxonomy,
    repo: &str,
    dir: &str,
    gate_id: &str,
    run_base: &str,
    run_branch: &str,
    log: &dyn Fn(&str),
) -> Result<GateVerbRun, Error> {
    let Some(gc) = cfg.workflow.gates.get(gate_id) else {
        let declared: Vec<&str> = cfg.workflow.gates.keys().map(String::as_str).collect();
        return Err(Error(format!(
            "gate: no gate {gate_id:?} is declared in the workflow; the declared gates are: {}",
            declared.join(", ")
        )));
    };
    if tree_is_dirty(trees, dir) {
        return Err(Error(format!(
            "gate: {dir} has uncommitted changes; commit them, then run `rigger gate {gate_id}`, \
             so the verdict addresses the commit the driver gates"
        )));
    }
    let commit = trees.head(dir);
    if commit.is_empty() {
        return Err(Error(format!("gate: {dir} has no commit to gate")));
    }
    let inputs = GateInputs::resolve(trees, cfg, repo, dir, None, run_base, run_branch, log)?;
    let g = Gate {
        id: gate_id.to_string(),
        run: gc.run.clone(),
        kind: gate::parse::<gate::Kind>(&gc.kind),
        autonomy: gate::Autonomy::Manual,
    };
    let (pass, flaky, evidence, note) = run_gate_with_taxonomy(runner, taxonomy, &g, dir, &inputs)
        .map_err(|fault| without_halt_markers(probe_fault_halt(fault)))?;
    // A result addresses the commit only if the gate left it as it found it: otherwise no one can
    // say which tree it describes, so it fails closed.
    if let Some(refusal) = worktree_changed(trees, dir, &commit, gate_id) {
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
/// committed tree ([`gate_once`]) under the current run's base on `store` and no run branch (the
/// gate carries `$RIGGER_RUN_BRANCH` only from its caller's environment), for information only.
/// Nothing is recorded: a verdict counts only when the driver ran the gate and signed it.
pub fn run_gate_for_information(
    trees: &dyn Trees,
    cfg: &Config,
    store: &dyn EventStore,
    runner: &dyn gate::Runner,
    repo: &str,
    dir: &str,
    gate_id: &str,
    log: &dyn Fn(&str),
) -> Result<GateVerbRun, Error> {
    let (events, _) = crate::run::read::read_current_run(store, STREAM)?;
    let taxonomy = cfg
        .workflow
        .failure_taxonomy()
        .map_err(|e| Error(e.to_string()))?;
    gate_once(
        trees,
        cfg,
        runner,
        &taxonomy,
        repo,
        dir,
        gate_id,
        &run_base_of(&events),
        "",
        log,
    )
}

/// `unit`'s gate verdicts of one kind in log order, each as its event, its replay key and its
/// decoded payload: every [`GateVerdict`](contextgraph::TYPE_GATE_VERDICT) whose replay key
/// `unit_of` resolves to `unit`. The one selection behind [`recorded_gate_outcome`] and
/// [`gate_evidence_block`], which read the unit's own gate RUNS ([`unit_of_gate_key`]; a skip, a
/// post-merge re-gate, a check-in's first gates and a deferred phase gate key under other infixes,
/// so none of them is mistaken for one), and [`red_gates_block`], which reads a check-in's first
/// gates ([`unit_of_first_gate_key`]).
fn unit_gate_runs<'a>(
    events: &'a [Event],
    unit: &'a str,
    unit_of: fn(&str) -> Option<&str>,
) -> impl Iterator<Item = (&'a Event, &'a str, GateVerdictData)> + 'a {
    events.iter().filter_map(move |e| {
        if e.type_ != contextgraph::TYPE_GATE_VERDICT {
            return None;
        }
        let key = e.meta.get(META_REPLAY_KEY)?;
        if unit_of(key) != Some(unit) {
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
    for (e, _, v) in unit_gate_runs(events, unit, unit_of_gate_key) {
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
/// Within one gate run each gate's latest verdict by log position wins, whether under its own key (the
/// same last-write-wins the replay cache reads) or a re-verify of it, as a commit made in the unit's
/// meeting is checked under (spec 234).
pub fn recorded_gate_outcome(events: &[Event], unit: &str) -> Option<bool> {
    // Fold this unit's gate-run verdicts into a per-(attempt, rerun ordinal), per-gate map in
    // ONE pass over events. Keying the inner map by the gate keeps distinct gates
    // distinct while letting a later verdict of the SAME gate overwrite (last-write-wins by log
    // position); the outer `BTreeMap` keeps the gate runs ordered so the latest is `next_back`.
    let mut by_attempt: BTreeMap<(u32, u32), BTreeMap<String, bool>> = BTreeMap::new();
    for (_, key, v) in unit_gate_runs(events, unit, unit_of_gate_key) {
        let Some(attempt) = gate_key_attempt(key) else {
            continue;
        };
        by_attempt
            .entry((attempt, spawn::retry_of(key)))
            .or_default()
            .insert(v.gate, v.pass);
    }
    // The latest gate run's outcome is the AND across its gates: any failing gate => `Some(false)`.
    let (_, latest) = by_attempt.iter().next_back()?;
    Some(latest.values().all(|&pass| pass))
}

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
    /// At least one failing gate's persistent class is `infra`, a product or flaky red beside it or
    /// not: what a check-in's first gates rerun on ([`RunCtx::run_first_gates`]).
    outage: bool,
}

impl GateOutcome {
    /// The outcome of a pass that has not yet run a gate: green until a gate fails.
    fn green() -> Self {
        GateOutcome {
            pass: true,
            evidence: Vec::new(),
            infra: false,
            outage: false,
        }
    }

    /// Fold one failing gate in: the outcome is red, its `"{gate}: {evidence}"` line joins the
    /// evidence, and it stays infra only while every red so far is of the `infra` class.
    fn fail(&mut self, gid: &str, evidence: &str, class: failure::FailureClass) {
        let outage = class == failure::FailureClass::Infra;
        self.infra = (self.pass || self.infra) && outage;
        self.outage |= outage;
        self.pass = false;
        self.evidence.push(gate_line(gid, evidence));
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

/// The evidence line of a failing gate `gate` that found `found`; with nothing found, what every
/// line of that gate starts with.
fn gate_line(gate: &str, found: &str) -> String {
    format!("{gate}: {found}")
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
///   so only the gates it SKIPPED actually run here. It is each change the builder makes in the
///   unit's meeting too (spec 234), which the radius it was built on does not bound.
/// - [`GateSelection::PostMerge`] is the POST-MERGE re-gate (spec 12, unit 5): the FULL
///   library runs against the MERGED run-branch tree, keyed apart (`{unit}/postmerge-gate:`)
///   from the pre-merge `{unit}/gate:` verdict so it never REPLAYS the isolation green but
///   still consults unit-1's CONTENT cache - a merge that changed nothing a gate reads is a
///   near-free cache-hit, while an unpredicted merge break misses and RUNS on the merged
///   tree. Skips only a gate the project declares `post_merge: false` (a gate judging the
///   unit's own diff, which the landed tree no longer differs from) and logs that skip; every
///   other gate runs, as in `Exhaustive`.
/// - [`GateSelection::Tip`] is [`GateSelection::PostMerge`] on the run branch's tip it names, where a
///   check-in lands nothing on it (spec 310): the key names that commit too, so a verdict on an
///   earlier tip never answers for a later one.
/// - [`GateSelection::First`] is the pass a check-in starts with, before its writer (spec 310): the
///   FULL library runs on the merged tree, keyed apart (`{unit}/first-gate:`) with each run of a gate
///   under a key of its own, so a pass never replays an earlier one's verdict and still consults
///   unit-1's content cache. Nothing is skipped.
enum GateSelection<'a> {
    Narrowed(&'a [String]),
    Exhaustive,
    PostMerge,
    Tip(&'a str),
    First,
}

/// The result of integrating a unit ([`RunCtx::integrate_and_emit`]): the merge commit
/// that landed (empty for a read-only / no-change unit).
#[derive(Default)]
struct Integration {
    commit: String,
    /// The post-merge re-gate went RED on the merged tree (spec 12, unit 5): the merge was ROLLED
    /// BACK (nothing landed, no `UnitIntegrated`) and this carries the merge-break gate evidence,
    /// so the caller falls to remediation exactly like a pre-merge gate failure. A check-in with
    /// nothing to land, red on the run branch's tip, sets it too ([`RunCtx::end_on_the_tip`]). An
    /// all-infra red never sets it ([`RunCtx::gates_rerun`]). `None` on a clean integration (or a
    /// read-only / no-change unit).
    blocked: Option<Vec<String>>,
    /// The landing stopped for a claim on the unit (spec 202, [`RunCtx::land`]): nothing more of
    /// it lands, and the caller hands the unit back.
    stopped: bool,
}

impl Integration {
    /// A landing that stopped for a claim on its unit.
    fn stopped() -> Self {
        Integration {
            stopped: true,
            ..Default::default()
        }
    }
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

/// The outcome of a unit's review: whether the adjudicator approved, or the unit's meeting settled with
/// none called (spec 234), and the verdict reasoning (the adjudicator's raw output, empty with none), or what
/// its meeting ended on with nobody ruling ([`Self::red`], [`Self::unanswered`]). On approval the reason is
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
    /// emits no `reviewed`, exactly like the single-lane path; a meeting that settled is
    /// [`Self::settled`]).
    adj_resolved: String,
    /// THE sha `review_unit`'s own round judged (spec 103, criterion 6) - captured ONLY
    /// when the `reviewed` status emit is DEFERRED (speculation, `defer_reviewed`), same
    /// scope as `adj_resolved` above. The winning candidate's deferred `reviewed#{lane}`
    /// stamp (`emit_speculation_winner_status`) reads this instead of a live
    /// `self.deps.trees.head(dir)` taken after the exhaustive gate run (and, on the merge
    /// path, after `integrate_and_emit`'s own `catch_up_owed_regeneration`) - either of
    /// which can have moved `dir`'s tip past the sha the round actually reviewed, the same
    /// live-re-read bug class criterion 6 already closed for the single-lane stamp. Empty
    /// when the emit was not deferred, or no adjudicator rendered the verdict and no meeting
    /// settled it.
    round_start_sha: String,
    /// A reject's REQUIRED list: the items the next attempt must fix and the next review
    /// round holds it to. Empty on an approve.
    required: Vec<RequiredItem>,
    /// What a reject chooses the unit's agents to run at from the next attempt on. Empty on an
    /// approve, a converged reject's included.
    run_at: RunAtMap,
    /// Who settled the unit's meeting where it called no adjudicator (spec 234), as its `reviewed`
    /// evidence names them ([`unit_review_evidence`]). Empty for every other review.
    settled: String,
    /// The gates that were red on the builder's last change in the unit's meeting, which it had no ask
    /// left to mend (spec 234): the attempt fails on them, with no verdict rendered. `None` for every
    /// other review.
    red: Option<GateOutcome>,
    /// The files the builder changed in the unit's meeting and had no ask left to answer for (spec 221):
    /// the attempt fails on them, with no verdict rendered. Empty for every other review.
    unanswered: Vec<String>,
}

impl ReviewOutcome {
    /// The one constructor: a bare `approved` verdict carrying `reason`, with no rollback, no
    /// adjudicator resolution, no round-start sha, no REQUIRED list, no choice, nobody who settled it,
    /// no red gate and no unanswered file.
    fn verdict(approved: bool, reason: String) -> Self {
        ReviewOutcome {
            approved,
            reason,
            compensate: None,
            adj_resolved: String::new(),
            round_start_sha: String::new(),
            required: Vec::new(),
            run_at: RunAtMap::default(),
            settled: String::new(),
            red: None,
            unanswered: Vec::new(),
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
/// evaluation: its `lane`, which its worktree and branch are keyed by, its `attempt` (the group's
/// [`speculation_lane_base`] plus its lane, which its spawns, gates, statuses and review key
/// under), the isolated `wt` it committed into, that worktree's `dir`, and the
/// `resolved_model` the worker reported (empty on a live driver that does not learn it). Held
/// only inside [`RunCtx::run_speculation`] between the parallel-spawn phase and the
/// winner-selection phase.
struct SpecCandidate {
    lane: u32,
    attempt: u32,
    wt: Box<dyn UnitTree>,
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
/// leaves them for the re-entry, which meets the same refusal in the same tree. So does a lane that
/// crashed on a unit a question holds, whose work the group waits with (spec 202): its hand-back
/// removes the trees and keeps the branches. `keep_fault` is
/// the first keep of a refused lane git could not make ([`RunCtx::lane_refused`]): the group
/// races on, and holds the run on it only when no lane wins.
///
/// What the record a group ends by says of its lanes that the log does not is gathered here too
/// ([`LostLanes::still_running`], [`LostLanes::handed_back`]): `unjudged`, the lanes still in the running that built nothing
/// to judge, not started or their work refused by git, and `refusals`, git's words for each lane
/// lost on such a refusal, by the lane's branch. `unanswered` holds, for each lane that handed back with
/// no answer for files it changed, or never gave one in its meeting (spec 221), those files: no failure of
/// its work, and no outage.
#[derive(Default)]
struct LostLanes {
    cause: Option<String>,
    failure: PriorFailure,
    breaks: Vec<LaneBreak>,
    left: Vec<Box<dyn UnitTree>>,
    keep_fault: Option<Error>,
    unjudged: Vec<u32>,
    refusals: BTreeMap<String, String>,
    unanswered: Vec<Vec<String>>,
}

/// The field naming a group's lanes still in the running ([`LostLanes::still_running`]) on the
/// record that says how the group stood as it ended ([`last_stood`]).
const GROUP_RUNNING: &str = "running";

/// The field of a group's hand-back giving git's words for each lane lost on its refusal, by the
/// lane's branch.
const GROUP_REFUSED: &str = "refused";

/// A speculation lane whose merge broke post-merge: its attempt, the re-gate's evidence and the
/// lane worktree's sha, read after that worktree was re-asserted.
struct LaneBreak {
    attempt: u32,
    evidence: Vec<String>,
    sha: String,
}

/// Every lane of a group that still has a tree: its `candidates` and those Phase A lost whose trees
/// it keeps until its outcome (`left`, [`LostLanes::left`]).
fn lane_trees<'a>(
    candidates: &'a [SpecCandidate],
    left: &'a [Box<dyn UnitTree>],
) -> impl Iterator<Item = &'a dyn UnitTree> {
    candidates
        .iter()
        .map(|c| &*c.wt)
        .chain(left.iter().map(|wt| &**wt))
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

    /// The lane on `branch` lost on git refusing a content step on its own work (`e`, a
    /// [`refused_unit_work`] error), cause [`CAUSE_GIT_REFUSED`], its tree kept as `kept`: git's
    /// refusal joins the failure's refusal, so a re-entered lane's prompt carries it on its own
    /// line, and is held as the lane's own, and the keep joins the failure's keeps.
    fn refused(&mut self, branch: &str, e: &Error, kept: Vec<ledger::Kept>) {
        self.cause
            .get_or_insert_with(|| CAUSE_GIT_REFUSED.to_string());
        push_paragraph(&mut self.failure.refusal, &refusal_text(e));
        self.refusals.insert(branch.to_string(), refusal_text(e));
        self.failure.kept.extend(kept);
    }

    /// Where the trees of the lanes git refused are kept, in lane order.
    fn kept(&self) -> &[ledger::Kept] {
        &self.failure.kept
    }

    /// The record that hands `unit` back, its lanes lost or stopped for a question, naming where the
    /// work git refused is `kept` ([`handed_back`](wait::handed_back)) and what the log does not say
    /// of its lanes: which are still in the running, `from` the one it stops at on
    /// ([`GROUP_RUNNING`]), and what git said to each one lost on its refusal ([`GROUP_REFUSED`], by
    /// the lane's branch). An answer brings the unit back by them (spec 202), one to a question asked
    /// only once the unit was handed back included.
    fn handed_back(&self, unit: &str, kept: &[ledger::Kept], from: &[SpecCandidate]) -> Value {
        let mut body = wait::handed_back(unit, kept);
        body[GROUP_RUNNING] = json!(self.still_running(from));
        body[GROUP_REFUSED] = json!(self.refusals);
        body
    }

    /// The lanes still in the running as the group ends, in order: `from` the candidate it ends at
    /// on, and those that built nothing to judge (`unjudged`).
    fn still_running(&self, from: &[SpecCandidate]) -> Vec<u32> {
        let from = from.iter().map(|candidate| candidate.lane);
        let mut running: Vec<u32> = from.chain(self.unjudged.iter().copied()).collect();
        running.sort_unstable();
        running
    }

    /// Why a group of `width` lanes with no winner escalated, one line: the gathered failure's
    /// [`PriorFailure::escalation_reason`] when a lane lost on its work, and the files each lane that lost
    /// for a missing answer left unanswered; and, when none lost on its work, that every other lane crashed
    /// or lost to infrastructure, which judged no lane's work.
    fn escalation_reason(&self, width: usize) -> String {
        let failed = (self.cause.is_some()).then(|| self.failure.escalation_reason());
        let unanswered = (self.unanswered.iter()).map(|files| {
            let lacked = no_answer(files);
            format!("a speculation candidate gave {lacked}")
        });
        let others = width - self.unanswered.len();
        let crashed = (failed.is_none() && others > 0).then(|| {
            let lanes = match self.unanswered.is_empty() {
                true => format!("all {width}"),
                false => format!("{others} of {width}"),
            };
            format!(
                "{lanes} speculation candidates crashed or lost to infrastructure, which says \
                 nothing of their work"
            )
        });
        let reasons: Vec<String> = failed
            .into_iter()
            .chain(unanswered)
            .chain(crashed)
            .collect();
        reasons.join("; ")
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

/// The index in the run slice `events` of `unit`'s RE-ENTRY BOUNDARY, the latest event in log
/// order it re-enters its lifecycle by ([`re_enters`]), or `None` when the slice holds none.
/// These are the only re-entries of a speculation group, and each adds one,
/// so the boundary tells one group of the unit from the next: [`speculation_lane_base`] numbers
/// a re-entered group's lanes past it, and [`speculation_key`] keys the group's records by it.
fn re_entry_boundary(events: &[Event], unit: &str) -> Option<usize> {
    events.iter().rposition(|e| re_enters(e, unit))
}

/// Whether `unit` re-enters its lifecycle by the event `e`: its `UnitResumed` (an operator's grant
/// after its escalation), its compensating `UnitFailed` ([`META_COMPENSATED`]) or the mark it goes
/// on by once the questions that held it are answered ([`answer_gave`]).
fn re_enters(e: &Event, unit: &str) -> bool {
    let names = |field: &str| {
        serde_json::from_slice::<Value>(&e.data)
            .is_ok_and(|v| v.get(field).and_then(Value::as_str) == Some(unit))
    };
    (e.type_ == ledger::TYPE_UNIT_RESUMED && names("unit"))
        || (e.type_ == ledger::TYPE_UNIT_FAILED
            && e.meta.contains_key(META_COMPENSATED)
            && names("id"))
        || answer_gave(e, unit).is_some()
}

/// The attempt an answer gave `unit`, when `e` is the mark it goes on by at it
/// ([`ledger::STATUS_ANSWERED`]).
fn answer_gave(e: &Event, unit: &str) -> Option<u32> {
    let (_, attempt, _) =
        unit_status_marks(std::slice::from_ref(e), unit, &[ledger::STATUS_ANSWERED]).next()?;
    u32::try_from(attempt).ok()
}

/// The index in the run slice `events` of the mark `unit` last went on by with an answer, and the
/// attempt that gave it ([`answer_gave`]).
fn last_answered(events: &[Event], unit: &str) -> Option<(usize, u32)> {
    let gave = |(at, e): (usize, &Event)| Some((at, answer_gave(e, unit)?));
    events.iter().enumerate().rev().find_map(gave)
}

/// One past the highest attempt over the spawn ids of `unit` that `events` requested; 0 when they
/// requested none.
fn past_requested(events: &[Event], unit: &str) -> u32 {
    spawn::recorded_lenient(events)
        .keys()
        .filter(|id| spawn::unit_of(id) == Some(unit))
        .map(|id| spawn::attempt_of(id) + 1)
        .max()
        .unwrap_or(0)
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
/// `events` at the group's start. With no [`re_entry_boundary`] the base is 0; past an answer it is
/// the attempt the answer gave ([`answer_gave`]), which is past every one the unit used; past
/// another it is one past the highest the run requested before it ([`past_requested`]). So a
/// re-entered lane never asks for an id a host would answer from the log, and a crash-resume of a
/// parked group, which adds no boundary, keeps its ids. A crashed lane's request counts.
fn speculation_lane_base(events: &[Event], unit: &str) -> u32 {
    let Some(boundary) = re_entry_boundary(events, unit) else {
        return 0;
    };
    answer_gave(&events[boundary], unit)
        .unwrap_or_else(|| past_requested(&events[..boundary], unit))
}

/// The attempts of `unit` in the run slice `events` that are lanes its latest answer set going,
/// together the one attempt that answer gave, which costs nothing (spec 202): each from the number
/// the answer gave on, up to where the group that anything else set going next starts.
fn free_lanes(events: &[Event], unit: &str) -> std::ops::Range<u32> {
    let Some((mark, given)) = last_answered(events, unit) else {
        return 0..0;
    };
    let next = (mark + 1..events.len()).find(|at| re_enters(&events[*at], unit));
    given..next.map_or(u32::MAX, |next| past_requested(&events[..next], unit))
}

/// The lanes a speculation group of `unit`, `width` wide, drives, in order, read from the run slice
/// `events` at the group's start. One an answer set going drives those still in the running as the
/// group before it ended ([`GROUP_RUNNING`], [`last_stood`]), the lane that won and was never merged
/// among them, the whole group when none was (spec 202); every other drives them all.
fn speculation_lanes(events: &[Event], unit: &str, width: u32) -> Vec<u32> {
    let answered = re_entry_boundary(events, unit)
        .filter(|boundary| answer_gave(&events[*boundary], unit).is_some());
    let running: Vec<u32> = answered
        .and_then(|boundary| last_stood(&events[..boundary], unit)?.decode::<Value>())
        .and_then(|body| serde_json::from_value(body[GROUP_RUNNING].clone()).ok())
        .unwrap_or_default();
    match running.is_empty() {
        true => (0..width).collect(),
        false => running,
    }
}

/// The record in the run slice `events` that says how the speculation group of `unit` stood as it
/// last ended (spec 202), its lanes still in the running named ([`GROUP_RUNNING`]): the later of the
/// `UnitEscalated` that hands a group back or gives it up and the one by which a group settles on a
/// winner ([`settles_group`]), which a stage that does not merge ends by. `None` when no group built
/// it. A record of the unit's that no group wrote is no word on one: a run stopped once its group
/// had settled goes on with the winner alone, and ends or hands back the unit as any single lane.
fn last_stood<'a>(events: &'a [Event], unit: &str) -> Option<&'a Event> {
    events.iter().rev().find(|e| {
        let handed_back = e.type_ == ledger::TYPE_UNIT_ESCALATED
            && e.meta.contains_key(META_SPEC_GROUP)
            && e.decode::<Value>().is_some_and(|said| said["id"] == unit);
        handed_back || settles_group(e, unit)
    })
}

/// Whether the event `e` is the first a speculation group of `unit` records of the lane that won
/// it: that lane's deferred `green` ([`RunCtx::emit_speculation_winner_status`]), keyed at its
/// attempt. Every other lane's tree and branch go once it is recorded.
fn settles_group(e: &Event, unit: &str) -> bool {
    e.type_ == ledger::TYPE_UNIT_STATUS
        && e.meta.contains_key(META_SPEC_GROUP)
        && (e.decode::<Value>()).is_some_and(|said| {
            said["id"] == unit && said["status"] == ledger::Status::Green.as_str()
        })
}

/// `unit`'s latest `UnitEscalated` in the run slice `events`.
fn latest_escalation<'a>(events: &'a [Event], unit: &str) -> Option<&'a Event> {
    events.iter().rev().find(|e| {
        e.type_ == ledger::TYPE_UNIT_ESCALATED
            && serde_json::from_slice::<Value>(&e.data)
                .is_ok_and(|v| v.get("id").and_then(Value::as_str) == Some(unit))
    })
}

/// Whether `unit`'s latest `UnitEscalated` in the run slice `events` escalated a speculation
/// group ([`META_SPEC_GROUP`]): a group with no winner deletes every lane branch, the canonical
/// unit branch among them, and re-enters on fresh lane worktrees, so a resume of it needs no
/// branch to re-park on. A group handed back for a question that holds its unit keeps its lanes'
/// branches (spec 202): its answers set it going from them, and no operator's grant resumes it. How
/// a group last stood, one that ended with a winner included, is [`last_stood`]'s.
pub fn escalated_as_speculation_group(events: &[Event], unit: &str) -> bool {
    latest_escalation(events, unit).is_some_and(|e| e.meta.contains_key(META_SPEC_GROUP))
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
    /// The recorded pass proves nothing to this driver, or the verdict, a red one too, is of a commit
    /// the unit's builder has changed since in its meeting (spec 234): run the gate again under `key`,
    /// the next re-verify key, with evidence opening with `why`, which is empty for the second.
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
/// landed anything at all. Never removed once inserted (unlike the pending map): there is no
/// "un-landing" event. A landing a rollback took off the run branch keeps its row; the next
/// attempt keys its own landing under a different `attempt`, and a landing made again at the same
/// one after a hold takes a later pass, so the latest row is the one that counts. Whether that one
/// still stands is the run branch's to say ([`RunCtx::was_taken_back`]).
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
            if let Some(merge) = landing::merged(e) {
                landed.insert(key, (pass, merge.sha, merge.before));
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
/// `run_stage` charges a content step's refusal to it ([`RunCtx::charge_refused_work`]): its
/// number, and the REQUIRED list it owes, which stays open until a review round rules on it, as a
/// red gate carries it.
#[derive(Default)]
struct OpenAttempt {
    attempt: u32,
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
    /// The files the last attempt's builder changed in the unit's meeting and never answered for (spec 221).
    unanswered: Vec<String>,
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
    /// Where the tree of the attempt that escalates the unit, its retry bound spent or a question
    /// holding it, with work outside a commit is kept ([`RunCtx::kept_at_the_bound`]): work git
    /// refused a step on ([`RunCtx::charge_refused_work`]) or a plan its planner left uncommitted.
    /// The escalation lesson, where one is recorded, names each, and the attempt's `UnitFailed`
    /// records each ([`ledger::Unit::keeps`]), so the unit's integration removes it by its commit;
    /// no prompt carries it.
    kept: Vec<ledger::Kept>,
}

impl PriorFailure {
    /// The failure `u`'s latest `UnitFailed` recorded (gap 61): its gate evidence, refusal, unanswered
    /// files, review reason and REQUIRED list, exactly as [`Self::failed_body`] wrote them. A unit re-entering the implementer
    /// stage in a LATER process than the one that saw the failure - an operator's `rigger
    /// resume-unit` grant, or any step that picks up a mid-remediation unit - is prompted from
    /// these, so its block is the one the in-process retry built from the same facts.
    fn logged(u: &ledger::Unit) -> PriorFailure {
        PriorFailure {
            gate_evidence: u.gate_evidence.clone(),
            refusal: u.refusal.clone(),
            unanswered: u.unanswered.clone(),
            review_reason: u.review_reason.clone(),
            required: u.required.clone(),
            contradiction: String::new(),
            halted_commit: String::new(),
            kept: Vec::new(),
        }
    }

    /// The `UnitFailed` body recording that `unit`'s attempt numbered `attempt` failed with
    /// `cause`, leaving `attempts` counted against it of the `max_retries` it escalates at
    /// ([`RunCtx::max_retries_for`] on its own stage): this failure's gate evidence, refusal, unanswered
    /// files and review reason ride on it, so the next attempt's prompt is rebuilt from the log ([`Self::logged`]) by whichever process
    /// re-enters the unit, and the bound rides on it so an operator surface holding only the
    /// log and the run's defaults shows the bound the unit escalates at, and the trees kept for
    /// it ride on it so its integration removes them ([`ledger::Unit::keeps`]). The one body
    /// every `UnitFailed` writes, whichever path failed; [`RunCtx::charge_failed_attempt`] adds
    /// the choice its reject stated.
    fn failed_body(
        &self,
        unit: &str,
        attempt: u32,
        attempts: u32,
        max_retries: u32,
        cause: &str,
    ) -> Value {
        json!({
            "id": unit,
            "attempt": attempt,
            "attempts": attempts,
            "max_retries": max_retries,
            "cause": cause,
            "gate_evidence": self.gate_evidence,
            "refusal": self.refusal,
            "unanswered": self.unanswered,
            "review_reason": self.review_reason,
            "required": self.required,
            "kept": self.kept,
        })
    }

    fn is_empty(&self) -> bool {
        self.gate_evidence.is_empty()
            && self.refusal.trim().is_empty()
            && self.unanswered.is_empty()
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
        if !self.unanswered.is_empty() {
            parts.push(no_answer(&self.unanswered));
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
            || !self.unanswered.is_empty()
            || !self.review_reason.trim().is_empty()
            || !self.required.is_empty()
            || !self.contradiction.trim().is_empty()
        {
            b.push_str(PRIOR_RETRY_HEADER);
        }
        for ev in &self.gate_evidence {
            b.push_str(&fill(PRIOR_GATE, &[("evidence", ev)]));
        }
        if !self.unanswered.is_empty() {
            let files = escaped_list(&self.unanswered);
            b.push_str(&fill(PRIOR_UNANSWERED, &[("files", &files)]));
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

/// Commit unit `unit`'s worktree `wt` as the checkpoint of its attempt numbered `attempt`, which
/// the message counts from 1: the commit an
/// attempt's edits land in whether it reached its gates (§3.2: they measure exactly the
/// committed artifact), left them in a turn of the unit's meeting (spec 234, [`RunCtx::review_unit`]),
/// whose gates run on it too, or the emit guard refused a record it printed, so a failed attempt's
/// `UnitFailed` carries that sha either way and an escalation's teardown keeps the edits on the
/// unit's branch. A no-op on the worktree-less path (`None`). Never called for a producer, whose
/// tree lands only the commits its agent makes.
fn checkpoint_attempt(wt: Option<&dyn UnitTree>, unit: &str, attempt: u32) -> Result<(), Error> {
    if let Some(w) = wt {
        git_step(w.commit_checkpoint(&format!("rigger: {unit} attempt {}", attempt + 1)))?;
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
    /// status `reviewed`), or, its last status `green`/`verified` since a review that
    /// renders no verdict records no `reviewed`, its log records at its current attempt the
    /// start of the checks its approve leads to ([`STATUS_DOOR_CHECKS_START`]) or, on a stage
    /// carrying no review, an integrate attempt. SKIP both implement and review and go
    /// straight to integrate - the work was approved, only the merge did not land.
    Reviewed,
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

/// The id of each turn `run` requested in the meeting on `unit` at `attempt` (spec 234), with where its
/// request stands, in log order.
fn turns_of_the_meeting<'a>(
    run: &'a [Event],
    unit: &'a str,
    attempt: u32,
) -> impl Iterator<Item = (String, Position)> + 'a {
    let requested = run
        .iter()
        .filter(|e| e.type_ == spawn::TYPE_SPAWN_REQUESTED);
    let requested =
        requested.filter_map(|e| Some((e.decode::<spawn::SpawnRequest>()?.id, e.position)));
    requested.filter(move |(id, _)| {
        spawn::turn_of(id).is_some()
            && spawn::unit_of(id) == Some(unit)
            && spawn::attempt_of(id) == attempt
    })
}

/// The seats asked for a turn in the meeting on `unit` at `attempt` (spec 234), by role token: a
/// reviewer there says what it found in the meeting, which its adjudicator is given whole, and records no
/// finding, so [`round_findings_block`] never calls it silent.
fn seats_of_the_meeting(run: &[Event], unit: &str, attempt: u32) -> BTreeSet<String> {
    let turns = turns_of_the_meeting(run, unit, attempt);
    turns
        .map(|(id, _)| spawn::spawn_role(&id).to_string())
        .collect()
}

/// The block a review spawn's task closes on over its round's `findings`: for a unit's
/// adjudicator (`all`) every one under [`ROUND_FINDINGS_ALL`], whatever file it names, which
/// the graph slice of its prompt may leave out, then a [`ROUND_NO_FINDING`] row for each role
/// of its `roster` that recorded none, so a silent reviewer reads as one - never for a role
/// `not_silent` names: an [`unstamped_round_authors`], whose finding may be the round's, or one of
/// the [`seats_of_the_meeting`]; for any
/// other step's `role` the ones it recorded itself under [`ROUND_FINDINGS_YOURS`], so a
/// reviewer re-driven within its round knows what it already recorded. Empty when there is
/// none to list.
fn round_findings_block(
    findings: &[RoundFinding],
    role: &str,
    all: bool,
    roster: &[String],
    not_silent: &BTreeSet<String>,
) -> String {
    let mut lines: String = findings
        .iter()
        .filter(|f| all || f.role == role)
        .map(|f| f.line.as_str())
        .collect();
    if all {
        for silent in roster.iter().filter(|member| {
            !findings.iter().any(|f| &f.role == *member) && !not_silent.contains(*member)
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

/// The conductor's injected interfaces.
pub struct Deps<'a> {
    pub store: &'a dyn EventStore,
    pub driver: &'a dyn AgentDriver,
    pub gates: &'a dyn gate::Runner,
    /// The run's checkout: the git checkout the run lands its merges in and cuts each agent's
    /// throwaway worktree from, which `rigger run` hands as its item's tree, never the desk;
    /// empty disables isolation (the agent runs in the current directory).
    pub repo: String,
    /// The branch the run integrates onto, named by the command that anchored the run and
    /// checked it out at [`Deps::repo`]; None for a run with no repo (a test may pair an empty
    /// repo with a branch, which no command builds). Every move of the run branch first checks
    /// the checkout still holds it ([`RunCtx::moving_the_run_branch`]), so a run over a repo that
    /// names none moves nothing. Every gate and spawn carries it as `$RIGGER_RUN_BRANCH`
    /// ([`RunCtx::run_branch_env`]).
    pub run_branch: Option<String>,
    /// Grounds each agent before it runs; None grounds nothing.
    pub grounder: Option<&'a dyn Grounder>,
    /// The record graph the run folds its events into; None folds nothing.
    pub graph: Option<&'a dyn RecordFold>,
    /// Opens the context graph each grounding read reads, once per read. The code store follows
    /// the desk's `HEAD`, which a landing on the item does not move, so a read sees what the run
    /// landed through the overlay of the tree it compares with; a read that also grounds reads
    /// the one head it opens in both. None reads nothing.
    pub context: Option<&'a dyn OpenGraph>,
    /// The spec's acceptance criteria; when non-empty the coverage gate refuses a
    /// run unless every criterion is covered by a stage.
    pub criteria: Vec<String>,
    /// Where the run says what the operator must hear that is not an event: a fold into the
    /// wired graph it could not make. The composition root wires it to stderr.
    pub log: &'a (dyn Fn(&str) + Sync),
    /// THE ONE EMIT GUARD every emit surface runs: judges an event an agent's spawn emits, built
    /// with its stamps, against the store BEFORE it is appended, answering why it refuses one, and
    /// records what an answer about a file and an account of a part do not say of themselves; its home's
    /// doc is the one list of what it refuses and records. Injected because its home, the graph adapter's
    /// `contextgraph::check_emit`, is a crate the conductor may not name (the dependency direction the
    /// boundary audit enforces): the composition root binds it.
    pub check_emit: &'a EmitGuard,
    /// The host values every spawn of the run carries, filled by the command that built these
    /// deps as [`SpawnHost`]'s doc states, and only read here.
    pub spawn_host: SpawnHost,
    /// What the files of the run's spawns say: whether one is halted, and how one is named.
    pub spawn_markers: &'a dyn SpawnMarkers,
    /// The definition the run's checkout holds, read before and after each move of its branch.
    pub definition: &'a dyn RunDefinition,
    /// Whether the clone another run was started from is known to be gone.
    pub clone_is_gone: CloneIsGone,
    /// The repository the run works in, and the trees and branches its units work on.
    pub trees: &'a dyn Trees,
    /// The project's code store, asked to advance right after every landed merge; None advances
    /// nothing. The store follows the desk's `HEAD`, which a landing on the item does not move:
    /// the advance takes up a desk `HEAD` that moved meanwhile, and the landing itself reaches
    /// readers through the overlay of the tree they compare with ([`Deps::context`]). Injected
    /// because the store is an adapter the conductor may not name: the composition root binds it
    /// to the desk.
    pub code_store: Option<&'a dyn AdvanceCodeStore>,
}

/// The emit guard's shape ([`Deps::check_emit`]): the store an event would land in, the stream, the
/// event as built with its stamps, which the guard completes where it answers about files or tells of
/// parts of the project, what of every run's work is on the main line, and the code view of the emitter's
/// tree, opened only where it is called, answering why it is refused.
pub type EmitGuard = dyn Fn(
        &dyn EventStore,
        &str,
        &mut Event,
        &dyn MainLine,
        &dyn Fn() -> Result<Head, String>,
    ) -> Result<(), String>
    + Sync;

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
    /// ([`served_criterion`]) before matching - a compliant echo resolves whether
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
/// The verdicts of the gates a check-in started with, before its writer, stay out: no pass replays
/// an earlier one's ([`GateSelection::First`]), so the re-drive records that pass again as its own.
/// An outage those gates met is not kept: the check-in's writer then ran under a retry id the
/// re-drive, which meets no outage, never asks for, so such a run replays only up to its check-in.
/// The verdicts of the gates at the run's end are kept, and answer for a re-drive that lands nothing:
/// once it lands a piece they are from before its last landing, and it asks its runner again.
///
/// Each event is cloned with the stamps of whose it was, its run's, its clone's and its
/// orchestrator's, stripped ([`crate::run::stamp::unmarked`]): the caller seeds these AFTER a
/// fresh `RunStarted` for the candidate criteria, so run scoping is by that boundary's POSITION
/// ([`crate::run::current_run`]) and a stale foreign run id on a seeded input would only mislead a
/// reader, as would a clone or an orchestrator on a store that is no clone's. Every other stamp is
/// preserved - crucially the gate-verdict replay key ([`META_REPLAY_KEY`]) so the re-drive
/// REPLAYS the recorded verdict rather than re-running the gate command. Order is
/// preserved (the stream is already in append order).
pub fn replay_trajectory(baseline: &[Event]) -> Vec<Event> {
    baseline
        .iter()
        .filter(|e| {
            e.type_ == spawn::TYPE_SPAWN_RESULT
                || e.type_ == contextgraph::TYPE_GATE_VERDICT && !is_of_a_first_gate(e)
        })
        .map(|e| crate::run::stamp::unmarked(e.clone()))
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
    rigger_domain::run_store::ensure_started(
        &deps.folding(),
        &deps.criteria,
        Starting {
            run: uuid::Uuid::new_v4().to_string(),
            at: std::time::SystemTime::now(),
            clone_is_gone: deps.clone_is_gone,
        },
    )
    .map_err(Error::from)
    .and_then(|run_id| drive(cfg, deps, verdict_key, channel, run_id))
    .map_err(|e| held_on_a_fault(deps, e))
}

/// THE CONDUCTOR'S FAULT HOLD: hold the run on `e`, a fault of the conductor's own that ended the
/// run's start or its drive, before the run returns it ([`rigger_domain::run_store::hold_on_a_fault`], the fault's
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
        rigger_domain::run_store::hold_on_refused_unit_work(&deps.folding(), &fault)
    } else {
        rigger_domain::run_store::hold_on_a_fault(&deps.folding(), &fault)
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
    // re-spawning every agent from scratch. Only the CURRENT run's records are folded
    // (`crate::run::read::read_current_run`): a prior run's non-terminal residue, and the work of
    // a run live beside this one, can never seed ready work (the Gap 11 zombie fix), while
    // their decisions/findings stay visible as memory through the whole-stream graph.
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
    // returning a bare error with no audit trail. It carries each unit as the prior log
    // folds it (resume-continuity): a non-integrated unit that ran in a prior window
    // CONTINUES from its recorded phase (skip re-implement when its code already
    // exists on its branch, skip re-review when already approved) rather than
    // restarting from implement.
    // Everything a unit re-enters its lifecycle by comes from this one fold: a unit that failed in
    // a prior window and did not escalate goes on with its bounded remediation from the count it
    // had, so its attempts accumulate across windows and it escalates at the configured
    // `max_retries` bound TOTAL, not per window.
    let units = prior.units.clone();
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
        integrate_mu: Mutex::new(()),
        parked: std::sync::atomic::AtomicBool::new(false),
        manual_review: std::sync::atomic::AtomicBool::new(false),
        owes_a_look: std::sync::atomic::AtomicBool::new(true),
        units: Mutex::new(units),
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
        compensated_commits: Mutex::new(compensated_commits),
        conflict_regenerate_pending: Mutex::new(conflict_regenerate_pending),
        integrate_attempted,
        pending_landing: Mutex::new(pending_landing),
        landed: Mutex::new(landed),
        // The failure taxonomy is built ONCE here from the same validated config the run
        // loads (its regexes were compiled and classes checked at `Config::check`), so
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
        // On a RESUME run whose `plan` stage already integrated (seeded into `integrated`
        // above), its baselines are immediately ready - and `run_wave` would otherwise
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
        // workflow with no gate leaves it released: each baseline and each proposed unit then
        // needs the planner's stage, so none starts before the planner integrates.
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

        // The run goes round again when a piece was set going by an answer that came while it made
        // the checks at its end (spec 202): it was still going then. With nothing left but waiting
        // it holds itself, and ends. One that starts under that hold with every question answered
        // ends it first, so that what a person resumed may start.
        if ctx.left_to_answer()?.is_none() {
            ctx.end_answers_hold()?;
        }
        let left_waiting = loop {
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
                    ctx.set_going(&stages, &integrated, &mut terminal)?;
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
                    ctx.harvest_proposed(
                        &mut stages,
                        &mut proposed,
                        &mut integrated,
                        &mut terminal,
                    )?;
                    // Post-integration compensation (spec 12, unit 4): a review this wave may have
                    // proven a PRIOR integrated unit wrong. Drain the queued rollbacks now, between
                    // waves (single-threaded), reverting the condemned unit's integrating commit(s)
                    // on the run branch and re-entering it into remediation - so the next
                    // `wave_ready` re-schedules it. The forward door stays untouched; this is its
                    // evented reverse gear.
                    ctx.drain_compensations(&stages, &mut integrated, &mut terminal)?;
                }
            }

            // Phase boundary (§4.3): the wave loop has nothing left to start. The workflow's
            // deferred gates run here, at the run's end, rather than per unit inline, and
            // only over the tree every piece has settled on (spec 312): the log says each has
            // ([`accounts::is_settled`]), and this drive left none parked or paused for manual
            // review. A verdict recorded over any other tree would answer for one it never saw (findings adv-deferred-replay-locks-partial-tree,
            // adv-confirm-converged-nonpark-partial-tree), so until then the gates wait for the
            // drive that settles the last piece. A run with a piece escalated for good runs none:
            // it is never done and releases nothing.
            let settled = !ctx.parked.load(Ordering::SeqCst)
                && !ctx.manual_review.load(Ordering::SeqCst)
                && accounts::is_settled(&ctx.read_current_run()?);
            ctx.run_deferred_gates(&stages, settled)?;
            if !(ctx.set_going(&stages, &integrated, &mut terminal)?).is_empty() {
                continue;
            }
            // A parked spawn goes on yet. A piece paused for manual review does not: it is paused
            // again at every drive, so beside it the run is left waiting all the same.
            let left_waiting = !ctx.parked.load(Ordering::SeqCst) && ctx.hold_for_answers()?;
            // Once more: an answer recorded before the hold landed is seen here and ends it, and one
            // recorded after finds the run held on the log.
            if (ctx.set_going(&stages, &integrated, &mut terminal)?).is_empty() {
                break left_waiting;
            }
        };

        let mut rs = settle_run_state(&ctx)?;
        rs.left_waiting = left_waiting;
        Ok(rs)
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
        seat_requested(run, plan, ROLE_REPLAN, attempt)
            || review_retry_window(0).any(|retry| {
                let id = spawn_retry_id(plan, ROLE_REPLAN, attempt, retry);
                matches!(spawn::result_of(run, &id), Ok(Some(_)))
                    || run.iter().any(|e| e.meta.get(META_SPAWN) == Some(&id))
            })
    };
    spec_ambiguity(earlier)?;
    let adjudication = spec_ambiguity(stopping)?;
    let completed = spec_defect_stop_completed(run, gate, stopping);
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
/// commit it onto the run's branch `run_branch`, when it has one, since a start refuses while that
/// branch and the main checkout hold two texts of it, then start the run again, which begins a new
/// run since a stopped run is never adopted by spec). The one home of the text: the stop's records,
/// the step's halt and every needs-you surface read it from the stop's escalation.
pub fn spec_defect_halt(spec: &str, run_branch: Option<&str>, upheld: &[String]) -> String {
    let spec = if spec.is_empty() { "the spec" } else { spec };
    let upheld = if upheld.is_empty() {
        "none upheld".to_string()
    } else {
        upheld.join(", ")
    };
    let commit = run_branch.map_or_else(String::new, |branch| {
        format!("commit it onto {branch} as it is in the main checkout, ")
    });
    format!(
        "amend the spec and relaunch: plan-critique found a spec defect in {spec} ({upheld}); \
         critique the amended spec, {commit}then start the run again"
    )
}

struct RunCtx<'a> {
    cfg: &'a Config,
    deps: &'a Deps<'a>,
    /// The id of the current run (spec 06, unit 1): the fresh id minted by
    /// [`rigger_domain::run_store::ensure_started`] when this run began, or the adopted id of the run
    /// in flight. Every event this process appends through [`append_and_fold`](RunCtx::append_and_fold)
    /// carries it in [`crate::run::META_RUN_ID`] metadata, and it is threaded onto each
    /// spawn (via [`SpawnOpts::run_id`]) so a parked request is attributable to its run.
    /// Empty only in the pure-helper test context, where nothing is appended.
    run_id: String,
    integrate_mu: Mutex<()>,
    /// Set the moment any in-flight spawn PARKS (its driver hit an unrecorded frontier,
    /// [`is_parked`]). A parked wave loop empties with units still un-integrated, so not every
    /// piece is settled: a later step over the same log will drain the park and
    /// integrate more units. The phase boundary consults this so the DEFERRED gate is held until
    /// the step that fully assembles the tree - never recording a verdict against the
    /// partial/base tree a parked frontier leaves behind (adv-deferred-replay-locks-partial-tree).
    parked: std::sync::atomic::AtomicBool,
    /// Set the moment a stage PAUSES for human review (§4.3, its effective autonomy is
    /// Manual): the unit emitted ManualReview and returned pending WITHOUT parking, so
    /// it is terminal-inserted but not integrated - and its autonomy does not change
    /// across steps, so not every piece is settled while it waits. The
    /// tree is therefore NOT final: a human has yet to approve, and the unit's work is
    /// missing from the assembled tree. The phase boundary consults this so a DEFERRED
    /// gate is HELD rather than recorded against the partial/base tree the paused unit
    /// leaves behind - a run-scoped verdict recorded now would lock that partial-tree
    /// result in forever (findings rf-converged-ignores-budget-refusal /
    /// adv-confirm-converged-nonpark-partial-tree).
    manual_review: std::sync::atomic::AtomicBool,
    /// Whether a look for the other live runs a piece of this one meets in a file is owed
    /// ([`tell_of_meetings`](RunCtx::tell_of_meetings)): from the start, since an earlier process may have
    /// ended between a record and its look, after each start or radius of a piece this one appends
    /// ([`append_and_fold_batch`](RunCtx::append_and_fold_batch)), and after a look that failed. A
    /// replay appends neither, so however many pieces a process re-enters, it looks once for them all.
    owes_a_look: std::sync::atomic::AtomicBool,
    /// Each unit as the run's log folds it when it enters its lifecycle here: seeded at run start,
    /// and folded again ([`refold`](RunCtx::refold)) for a unit this process makes enter it again,
    /// once a compensation reverted it or a question it waited for is answered.
    /// [`logged_unit`](RunCtx::logged_unit) is its one reader. An attempt this process then runs
    /// does not change an entry, so what a unit is told and counted from is where it entered.
    units: Mutex<BTreeMap<String, ledger::Unit>>,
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
    /// updated log, or, once the question it waited for is answered, at an attempt numbered past
    /// every one these keys name.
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
    /// `UnitIntegrated` ungated. A landing a hold took off the run branch keeps its entry, so that
    /// reader and [`RunCtx::lane_error`] ask [`RunCtx::was_taken_back`] of it first. Also the
    /// fallback [`RunCtx::landed_at`] reads when the merge loop's last pass landed nothing new, and
    /// where the loop's own pass count goes on from.
    landed: Mutex<HashMap<String, (u32, String, String)>>,
    /// The declarative failure taxonomy (spec 10, unit 2): the SINGLE authority the
    /// conductor folds its gate-failure classification from, built once from
    /// `defaults.failure_rules` (or the shipped spec-07-preserving default when none are
    /// authored). `run_gates` classifies a gate failure through it to decide the
    /// three-way outcome (rerun a flaky/infra failure, annotate a mixed rerun flaky, fail a
    /// product failure at once).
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
            integrate_mu: Mutex::new(()),
            parked: std::sync::atomic::AtomicBool::new(false),
            manual_review: std::sync::atomic::AtomicBool::new(false),
            owes_a_look: std::sync::atomic::AtomicBool::new(true),
            units: Mutex::new(BTreeMap::new()),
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

    /// The options every spawn of this run starts from: its [`Self::spawn_host`] and the run's
    /// checkout ([`Deps::repo`]), so a spawn with no tree of its own works in the checkout. The
    /// conductor module builds a spawn's options here alone, which
    /// `tests/working_directory_audit.rs` holds.
    fn spawn_opts(&self) -> SpawnOpts {
        SpawnOpts {
            checkout: self.deps.repo.clone(),
            ..SpawnOpts::new(self.spawn_host())
        }
    }

    /// The definition the run holds now, hashed exactly as a launch of this run hashes it
    /// ([`RunDefinition::hash`] over the directory the config was loaded from, which
    /// for a run `rigger run` drives in a repository is its checkout, the item's tree, folding
    /// the helpers the run's host reads in that checkout), or None where there is no checkout or no on-disk
    /// project to hash, or a file of it cannot be read: a move then re-pins nothing and the next
    /// launch decides on what it reads.
    fn checkout_definition(&self) -> Option<String> {
        if self.deps.repo.is_empty() || self.cfg.dir.is_empty() || self.run_id.is_empty() {
            return None;
        }
        let helpers = (self.deps.spawn_host.read_helpers)(Path::new(&self.deps.repo))?;
        self.deps.definition.hash(&self.cfg.dir, &helpers)
    }

    /// The workflow of the definition [`Self::checkout_definition`] hashes, as a re-pin records it
    /// (spec 220): read afresh, since the config the run was loaded with is from before the move, and
    /// empty where the checkout holds none that parses, which its re-pin then leaves unrecorded.
    fn checkout_workflow(&self) -> String {
        (self.deps.definition.workflow(&self.cfg.dir))
            .map(|workflow| recorded_workflow(&workflow))
            .unwrap_or_default()
    }

    /// Run `move_branch`, a move of the run branch the checkout holds, and re-pin the run to the
    /// definition the move left there, its workflow with it, when the move changed a definition that
    /// matched the pin ([`rigger_domain::run_store::record_definition_move`]): a run's own landing is never definition
    /// drift to a relaunch, while an edit from outside the run still is. The checkout is the
    /// item's tree, which holds the configuration the run was loaded from and its helper copies,
    /// so a move that changes either changes the definition. Called with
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
        let on = checkout_branch(self.deps.trees, repo)?;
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
            if rigger_domain::run_store::record_definition_move(
                &self.deps.folding(),
                &self.run_id,
                &before,
                Definition {
                    hash: &after,
                    workflow: &self.checkout_workflow(),
                },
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
                        self.deps.trees.revert_on_base(
                            &self.deps.repo,
                            commit,
                            &format!(
                                "rigger: compensate {} {}",
                                comp.target,
                                worktree::takes_back(commit)
                            ),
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
            // The attempt condemned is the unit's HIGH-WATER one (`effective_attempts`: the attempt
            // it entered at or, past it, the highest at which it recorded a live gate verdict -
            // the attempts its OWN prior in-run remediation already consumed). It is recorded as
            // failed, so the re-entered unit re-implements and re-gates under a FRESH attempt key
            // rather than replaying the CONDEMNED pass's verdict, and repeated compensation
            // accumulates toward escalation.
            let attempt = self.effective_attempts(&comp.target);
            let group = escalated_as_speculation_group(&self.read_current_run()?, &comp.target);
            let attempts = match group {
                true => self.count_lanes(&comp.target, attempt)?,
                false => self.logged_unit(&comp.target).counted_before(attempt + 1),
            };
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
                    attempt,
                    attempts,
                    max_retries,
                    CAUSE_REJECT,
                ),
                &[
                    (META_COMPENSATED, &compensated),
                    (META_CONTRADICTION, contradiction),
                ],
            )?;
            self.refold(std::slice::from_ref(&comp.target))?;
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

    /// The account the implementer of `st`, on its one lane or on each it is raced in, owes with its
    /// work (spec 218): of its piece, or, for the check-in, of the whole run; `None` for a producer,
    /// which writes neither.
    fn owes_account(&self, st: &Stage) -> Option<AccountOf> {
        if is_producer(st) {
            None
        } else if accounts::closes_its_run(st, &self.cfg.workflow.stages) {
            Some(AccountOf::Run)
        } else {
            Some(AccountOf::Piece)
        }
    }

    /// Whether the account `st` owes is the run's ([`Self::owes_account`]): it is the check-in that
    /// closes its run.
    fn owes_the_runs_account(&self, st: &Stage) -> bool {
        self.owes_account(st) == Some(AccountOf::Run)
    }

    /// What the prompt of the writer of `st` closes with ahead of its hand-over contract, for the
    /// account it `owes` (spec 218): the ask for it, after what this run planned and what each of its
    /// pieces says of itself ([`run_plan_block`]), which `run` holds, where it is the run's. A writer with
    /// a tree of its own, `wt`, is asked with it for an answer about each file it changes and what the parts
    /// of the project it changes the purpose of are for, and given what is on record of those it is
    /// grounded on ([`Self::files_ask`], spec 221). The first is what its
    /// prompt alone opens on, the second what its resumed task repeats.
    fn account_ask(
        &self,
        st: &Stage,
        owes: Option<AccountOf>,
        run: &[Event],
        wt: Option<&dyn UnitTree>,
    ) -> Result<(String, String), Error> {
        let (plan, ask) = match owes {
            None => return Ok((String::new(), String::new())),
            Some(AccountOf::Piece) => (String::new(), author_account(&st.name, wt.is_some())),
            Some(AccountOf::Run) => (
                self.run_plan(st, run),
                closing_account(&self.run_id, wt.is_some()),
            ),
        };
        let files = wt.map(|wt| self.files_ask(st, run, wt.dir())).transpose()?;
        Ok((plan, ask + &files.unwrap_or_default()))
    }

    /// What this run set out to do and its pieces, for the check-in `st` and its reviewers
    /// ([`run_plan_block`]).
    fn run_plan(&self, st: &Stage, run: &[Event]) -> String {
        let mut pieces = accounts::plan(run);
        // A run whose workflow is not on record cannot tell its check-in from a piece.
        pieces.retain(|piece| piece.unit != st.name);
        run_plan_block(&self.deps.criteria, &pieces)
    }

    /// Whether the hand-back of `st`'s writer that ran as `id` at `attempt` was taken before, by another
    /// process of the run: its `green` is on the log, and the log does not say that `id` was asked for only
    /// since, as a rerun after an outage that followed it was.
    fn was_taken(&self, st: &Stage, attempt: u32, id: &str) -> Result<bool, Error> {
        let key = green_key(&st.name, attempt);
        if !self.replayed_keys.contains(&key) {
            return Ok(false);
        }
        let run = self.read_current_run()?;
        let Some(green) = logged_under(&run, &key) else {
            return Ok(false);
        };
        let before = &run[..run.partition_point(|event| event.position < green.position)];
        let asked = |events| spawn::recorded_request_lenient(events, id).is_some();
        Ok(asked(before) || !asked(&run))
    }

    /// What an author's hand-back, `of`, lacks, when its work is not to be taken: it did not hand its work
    /// over ([`author_handed_over`]), or it owes an account, of its piece or of the run (spec 218), and it
    /// is missing ([`AccountOf::is_missing`]) or leaves a file it changed in its tree with no answer that
    /// fits ([`Self::silent_files`], spec 221), each read against the request the current run recorded for
    /// it, if any: the ONE handover check the implementer, the test author and each speculation lane take.
    /// A driver that runs no session has no hand-over line to miss and an account to record as any other.
    /// The miss says what is missing, and carries the result's last line and the permission denials the
    /// run's recorded result for the spawn counts, when one was recorded. A result that owes no account and
    /// has no session, or ends on the hand-over line, reads no log; any other reads only the run's starts,
    /// landings, spawn requests and results and its decisions, and, of a file it changed, what every run
    /// says of it.
    fn handover_miss(&self, of: HandBack) -> Result<Option<HandoverMiss>, Error> {
        let HandBack {
            who,
            id,
            result,
            owes,
            died,
        } = of;
        if owes.is_none() && author_handed_over(result, None) {
            return Ok(None);
        }
        let mut events = crate::run::read::read_current_run_typed(
            self.deps.store,
            STREAM,
            &[
                crate::run::TYPE_RUN_STARTED,
                spawn::TYPE_SPAWN_REQUESTED,
                spawn::TYPE_SPAWN_RESULT,
                contextgraph::TYPE_DECISION_MADE,
                ledger::TYPE_UNIT_INTEGRATED,
            ],
        )
        .map_err(infra_fault)?;
        // What the session that died under this id said is not what the one that hands back says.
        let said_by_the_dead = |event: &Event| {
            event.type_ == contextgraph::TYPE_DECISION_MADE
                && died.is_some_and(|died| event.position <= died)
                && event.meta.get(META_SPAWN).is_some_and(|by| by == id)
        };
        events.retain(|event| !said_by_the_dead(event));
        let request = spawn::recorded_request_lenient(&events, id);
        let told = request.as_ref().map(|req| req.prompt.as_str());
        // A result body that cannot be read leaves the count unknown: the miss is the finding,
        // the count only its context.
        let answered = spawn::result_of(&events, id).ok().flatten();
        let missing = Missing {
            line: !author_handed_over(result, told),
            account: (owes.as_ref().map(|owed| owed.account))
                .filter(|of| of.is_missing(&events, id)),
            files: match owes {
                Some(Owed {
                    account,
                    tree: Some(wt),
                }) => self.silent_files(&events, id, account, wt)?,
                _ => Vec::new(),
            },
        };
        if missing == Missing::default() {
            return Ok(None);
        }
        let denials = answered.and_then(|res| {
            res.meta
                .get(spawn::META_PERMISSION_DENIALS)
                .and_then(Value::as_u64)
        });
        Ok(Some(HandoverMiss {
            who: who.to_string(),
            id: id.to_string(),
            missing,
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

    /// The coverage gate, routed through flagSpecDefect (§3.2, §4.4, §8): a remaining
    /// gap is a spec defect, so emit a SpecDefect event with the reason, then halt by
    /// returning the error (the conductor never silently deviates around a gap). The error
    /// adds what a person does about it, since it is the run's fault hold's text
    /// ([`held_on_a_fault`]). The way on is a new `rigger run`, never `rigger release` alone: an
    /// amended spec's criteria begin a new run and an amended workflow drifts the pinned
    /// definition, and the release's relaunch adopts the held run as pinned, refusing both. In a
    /// repository either reaches a run once committed onto its item in the item's tree, and a
    /// start refuses while the item's text of the spec is not the main checkout's.
    fn check_coverage_or_flag(
        &self,
        stages: &BTreeMap<String, Stage>,
        criteria: &[String],
    ) -> Result<(), Error> {
        if let Some(reason) = coverage_gap(stages, criteria) {
            self.emit(TYPE_SPEC_DEFECT, json!({"reason": reason}))?;
            return Err(Error(format!(
                "{reason}; to continue, amend the spec or the workflow until a stage with an \
                 LLM verifier covers every criterion, the change in a git repository committed \
                 onto the run's item in its tree and a spec's made in the main checkout alike, \
                 then start `rigger run` again, with `--rebase-definition` after a workflow change"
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
    /// ([`Self::newly_ready`]), so a unit whose need just landed takes a free slot at once
    /// instead of waiting for the slowest stage of the wave. So does a unit that waited for the
    /// answer to a question once it has it (spec 202, [`Self::set_going`]), which is looked for
    /// each time a stage resolves and, while a unit that may be waiting has stopped, as long as
    /// the others run. The run loop passes its own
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
        let mut answers = rigger_domain::eventstore::Watch::default();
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
            let looks = frontier.is_some()
                && first_err.is_none()
                && stopped_short(stages, integrated, terminal);
            let settled = match looks {
                true => done_rx.recv_timeout(ANSWER_LOOK),
                false => done_rx.recv().map_err(Into::into),
            };
            let landed = match settled {
                Ok((name, r)) => {
                    running.remove(&name);
                    let r = r.unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                    let landed = matches!(r, Ok(true));
                    self.settle_stage(name, r, integrated, terminal, in_flight, &mut first_err);
                    landed
                }
                Err(RecvTimeoutError::Timeout) => match answer_moved(&mut answers, self.deps.store)
                {
                    Ok(true) => false,
                    Ok(false) => continue,
                    Err(e) => {
                        first_err = Some(e);
                        continue;
                    }
                },
                Err(RecvTimeoutError::Disconnected) => {
                    unreachable!("a running stage always reports before the wave ends")
                }
            };
            let (Some(frontier), None) = (frontier, &first_err) else {
                continue;
            };
            let going = match self.set_going(stages, integrated, terminal) {
                Ok(going) => going,
                Err(e) => {
                    first_err = Some(e);
                    continue;
                }
            };
            if !landed && going.is_empty() {
                continue;
            }
            offered.retain(|name| !going.contains(name));
            match self.newly_ready(frontier, stages, &offered, integrated, terminal, in_flight) {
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

    /// The stages a landing in a running wave made ready, or an answer set going, to join that wave
    /// at once: those `frontier` now finds ready that the wave has not `offered`, checked against the fan-out
    /// gate invariant, with the co-scheduling radii recomputed over every ready stage the way
    /// [`Self::wave_radii`] computes them at a wave's start. `None` when nothing joins: no new
    /// stage is ready, or a review queued a compensation (the run loop drains it once the wave ends, and
    /// a stage that needs the condemned unit must not start before that).
    fn newly_ready(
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
        let partition = self.cfg.workflow.effective_partition(st);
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
        self.tell_of_meetings();
        self.run_stage(st)
    }

    /// TELL OF EACH MEETING OF THIS RUN WITH ANOTHER LIVE ONE (spec 222), where a look for one is owed
    /// ([`RunCtx::owes_a_look`]): asked once a unit has started and each time its files are recorded after
    /// that, so of two pieces that name one file the later record is looked at with both on the log. The
    /// look is for every piece of this run ([`message_store::tell_of_meetings`]), by the `list_files` of its
    /// workflow. It decides nothing here:
    /// one that fails is said through [`Deps::log`] and stays owed to the next of those times, or to the
    /// next process, and the unit goes on.
    fn tell_of_meetings(&self) {
        if !self.owes_a_look.swap(false, Ordering::SeqCst) {
            return;
        }
        let list_files = &self.cfg.workflow.list_files;
        if let Err(e) = message_store::tell_of_meetings(
            &self.deps.folding(),
            list_files,
            self.deps.clone_is_gone,
        ) {
            self.owes_a_look.store(true, Ordering::SeqCst);
            (self.deps.log)(&format!(
                "rigger: could not look for the live runs whose pieces name a file a piece of this one \
                 names, will look again as a piece or an attempt next starts: {e}"
            ));
        }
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
        let dir = wt.as_ref().map(|w| w.dir().to_string()).unwrap_or_default();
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
        let result = self.run_single_stage(st, wt.as_deref(), &dir, phase, &any_parked, &mut open);
        drop(live);
        // Git refusing a step on the unit's own work ended the attempt `open` holds: it is
        // charged like a failed gate, the REQUIRED list it owed still owed, and the tree is kept
        // for the next attempt, which a release of the run's hold launches with the refusal in
        // its prompt. The attempt that spends the bound escalates with its work kept on the
        // unit's kept ref, off its branch, and its tree goes as any escalated unit's does.
        let refused = matches!(&result, Err(e) if refused_unit_work(e));
        let result = match result {
            Err(e) if refused => self.charge_refused_work(st, wt.as_deref(), &open, &e),
            other => other,
        };
        let kept_for_retry = refused && result.is_err();
        // Any other drive that ends on an error leaves the run held, and its release re-enters
        // the unit in this same tree: a tree holding work no commit records (a halted spawn's
        // tree git could not capture, an attempt whose checkpoint git did not answer) is kept
        // for it, one whose status cannot be read counted as holding work. A HALT NEVER
        // DISCARDS A TREE (spec 89, criterion 1).
        let holds_work = result.is_err()
            && wt
                .as_ref()
                .is_some_and(|w| tree_is_dirty(self.deps.trees, w.dir()));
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
        if let Some(w) = wt.as_deref() {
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
                let _ = self.deps.trees.delete_branch(&self.deps.repo, w.branch());
                let keeps = self.recorded_keeps(&st.name);
                let _ = self
                    .deps
                    .trees
                    .reap_keeps(&self.deps.repo, Some(w.branch()), &keeps);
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
        let raw = self.cfg.workflow.effective_autonomy(st);
        let probe = Gate {
            id: String::new(),
            run: String::new(),
            kind: gate::Kind::Core,
            autonomy: gate::parse::<gate::Autonomy>(raw),
        };
        gate::decide(&probe) == gate::Action::Pause
    }

    /// The cwd-isolation invariant for EVERY spawned agent (the worktree-isolation
    /// fix): an agent NEVER runs in the live main-repo checkout. A spawn's `dir`
    /// becomes the agent's working directory (a process host's `current_dir`, the
    /// Agent SDK's `cwd`); an EMPTY `dir` makes the agent work in the run's checkout
    /// ([`SpawnOpts::working_dir`]), which IS the main checkout. With
    /// `bypassPermissions` on, the agent can then edit the live repo, so the
    /// implementer's edits (and any reviewer that writes via Bash/Edit) land in the
    /// checkout the gates and review never look at, and the unit can never converge.
    /// This guard makes that impossible BY CONSTRUCTION: whenever a repo is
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
                "{role} {agent_id:?} would run in the main repo checkout (empty dir: a \
                 spawn with no unit tree works in the run's checkout); a worktree dir is required"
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

    /// Point `opts` at the session `role`'s latest spawn on the same unit at an earlier attempt
    /// ran as ([`recorded_session`], read from the log), so the spawn continues it with
    /// `resume_task` - what changed since that session's last turn - instead of starting cold.
    /// `opts` is returned unchanged (a fresh spawn on its full prompt) when there is nothing to
    /// send (`resume_task` empty: no failure block, no round delta) or no earlier spawn of the
    /// role recorded a session (a first attempt, or a driver that runs none). A log that cannot
    /// be read is a fault the caller propagates, never a reason to start cold.
    fn continue_prior_session(
        &self,
        opts: SpawnOpts,
        role: &str,
        resume_task: Option<String>,
    ) -> Result<SpawnOpts, Error> {
        let before = opts.attempt;
        self.continue_session(opts, role, before, resume_task)
    }

    /// [`Self::continue_prior_session`] of the session `role`'s latest spawn at an attempt before
    /// `before` ran as.
    fn continue_session(
        &self,
        mut opts: SpawnOpts,
        role: &str,
        before: u32,
        resume_task: Option<String>,
    ) -> Result<SpawnOpts, Error> {
        let Some(task) = resume_task.filter(|t| !t.trim().is_empty()) else {
            return Ok(opts);
        };
        let events = self.read_current_run()?;
        if let Some(prior) = recorded_session(&events, &opts.unit, role, before, &opts.dir) {
            opts.resumed_from = prior;
            opts.resume_task = task;
        }
        Ok(opts)
    }

    /// Record the session spawn `opts` ran as on a [`STATUS_SPAWN_SESSION`] mark keyed by its
    /// spawn id, with the session it was asked to continue and the one it did continue, so a
    /// later attempt, and the builder's seat in its attempt's meeting (spec 234), read it back from
    /// the log and the log tells a fallback (asked, but none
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
        wt: Option<&dyn UnitTree>,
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
        // A load refuses a declared id no agent defines (`Config::check`); a config that never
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
            dir,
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
        // periphery tests in line with (and the doc-only fact when it holds). The attempt that
        // follows an answer starts it fresh, on the prompt that opens with what its unit waited
        // for ([`Self::waited`]).
        let mut resume_task = String::new();
        if self.waited(&st.name, attempt, false)?.is_empty() {
            resume_task = later_attempt_block(delta.as_ref(), &prior.gate_evidence, &prior.refusal);
            resume_task.push_str(doc_only);
        }
        // The handover contract ends the prompt and the resumed task alike, so the session hands
        // over whichever it read. An empty resume task stays empty: there is nothing to send, so
        // the spawn starts fresh on its full prompt.
        let handover = author_handover();
        // A rerun after this attempt's sdet-author missed its handover continues the session
        // that missed; its fresh prompt, read when that session cannot be continued, says the
        // tree holds that session's partial work. A speculation candidate (ordinal 0) never
        // reruns.
        let missed_before = if ordinal > 0 {
            missed_handover(
                &self.read_current_run()?,
                &st.name,
                ROLE_SDET_AUTHOR,
                attempt,
            )
        } else {
            None
        };
        sdet_prompt.push_str(missed_handover_note(missed_before.as_ref()));
        sdet_prompt.push_str(&handover);
        if !resume_task.is_empty() {
            resume_task.push_str(&handover);
        }
        let resume_task = Some(resume_task);
        let window = review_retry_window(ordinal);
        let first_retry = *window.start();
        // A crash names the stage and the seam, its failure class stripped, as a review tier's
        // crash does.
        let crashed = |e: &Error| spawn_crash_of(&st.name, "sdet author", e);
        rerun_once_on_refusal(window, |retry, refused| {
            let sdet_id = spawn_retry_id(&st.name, ROLE_SDET_AUTHOR, attempt, retry);
            let sdet_emit =
                |t: &str, v: Value| self.emit_agent(t, v, ROLE_SDET_AUTHOR, &sdet_id, dir);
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
                // It builds the unit's own tree, so it keeps the unit's cache, warm for the
                // gates that run right after it.
                crate::spawn::unit_cache_sibling(dir),
            ) {
                // A log that cannot be read is a fault, propagated - never a cold start. A
                // re-run after a refusal starts fresh rather than continuing the session that
                // printed the refused record.
                Ok(opts) if retry == first_retry => {
                    match missed_before.as_ref().filter(|m| !m.session.is_empty()) {
                        Some(missed) => resume_missed(opts, missed, "", &handover),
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
                        branch: w.branch().to_string(),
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
                    self.handover_miss(HandBack {
                        who: &format!("stage {:?} sdet author: the sdet author", st.name),
                        id: &opts.id,
                        result: &result,
                        // The test author writes no piece, so it owes no account of one.
                        owes: None,
                        died: None,
                    })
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
    /// genuinely halted right now, per [`SpawnMarkers::is_halted`] - requested, carrying
    /// no real result, and no spawn of `unit` still touching a marker inside its own
    /// wall-clock bound. `events` is the log the caller read fresh at stage entry, scoped to
    /// THIS run alone (mirrors `run()`'s own `prior_events` fold and every
    /// `liveness::hung_spawns` call site): an unscoped whole-stream read would let a
    /// PRIOR run's leftover `SpawnRequested` for a same-named unit (a re-run that reuses a
    /// slug) satisfy this guard for a unit this run has never touched - the same Gap 11
    /// zombie class `crate::run::current_run`'s own doc comment names. Each marker is read
    /// under the root its request recorded (spec 101), and the
    /// scratch root every other `Worktree::create`/reclaim call site in this file computes is
    /// only the fallback for a request that recorded none.
    fn halted_spawn_checkpoint_permitted(
        &self,
        events: &[Event],
        unit: &str,
        named_spawn_id: &str,
    ) -> Result<bool, Error> {
        let scratch = self.scratch_root();
        Ok(self.deps.spawn_markers.is_halted(
            events,
            &scratch,
            &self.run_id,
            unit,
            named_spawn_id,
            std::time::SystemTime::now(),
        )?)
    }

    /// `any_parked` (spec 64 c1 round 4) is threaded straight through, unread, to the
    /// [`Self::review_unit`] call below - it is `run_stage`'s out-of-band any-parked
    /// signal, read there AFTER this function returns, independently of whatever `Result`
    /// this function itself propagates (see `run_stage`'s doc comment at its call site).
    /// `open` is kept on the attempt the unit is on - its number and the REQUIRED list it owes -
    /// so `run_stage` charges a content step's refusal to the attempt it ended
    /// ([`Self::charge_refused_work`]).
    fn run_single_stage(
        &self,
        st: &Stage,
        wt: Option<&dyn UnitTree>,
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
        // The NUMBER of the attempt under way, which every spawn id and replay key below is made
        // from; how many attempts are counted against the unit is told apart from it, by
        // `remediation`. Resume of a mid-remediation unit: it goes on at the number the prior
        // window left it at instead of restarting at 0. A unit that failed twice across a
        // prior window resumes at 2, makes its 3rd (final) attempt this window (under the
        // default bound), and ESCALATES at the configured `max_retries` bound TOTAL - not
        // a fresh `max_retries` every window forever.
        // A unit with no prior failure (fresh, or never failed) starts at 0, unchanged.
        //
        // Compensation re-entry (spec 12, unit 4): a unit a later unit's review proved wrong
        // was reverted and re-entered here at ONE PAST its HIGH-WATER attempt (via
        // `effective_attempts`, which reconciles the attempt the log leaves the unit at AND the
        // highest attempt it already recorded a gate verdict at - so the value clears every
        // attempt key its OWN prior in-run remediation consumed). Starting at the advanced
        // attempt is what makes its
        // re-implemented tree gate under a FRESH `(unit, attempt, gate)` key instead of
        // REPLAYING the condemned pass's stale verdict - the reverse gear genuinely re-verifies
        // the fix, never a content-blind false green.
        let mut attempts = self.effective_attempts(&st.name);
        // Whether an attempt of the unit has failed, which its number alone does not tell: an
        // attempt that ended for a question failed nothing.
        let mut failed_before = self.logged_unit(&st.name).has_failed();
        open.attempt = attempts;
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
        // implementer that could have halted. Before the first request of the implementer of an
        // attempt that follows an answer, it is git's refusal of the tree the unit waited with.
        let mut capture_refused = self.bring_back_kept(st, wt, attempts)?;
        let halted_commit = match wt {
            // THE HALTED-SPAWN CHECKPOINT (spec 103), decided: capturing a dirty tree as
            // this recovery commit is reserved for a GENUINE halt - the named spawn was
            // requested, carries no real result, and no spawn of this unit is still live
            // (`halted_spawn_checkpoint_permitted`, backed by [`SpawnMarkers::is_halted`]).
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
        // adjudicator's `reviewed`, or, of a review that renders no verdict, the recorded start of
        // what its approve leads to) and its branch carries the committed, approved
        // code - only the merge was interrupted. Skip BOTH implement and review and integrate
        // the existing work directly. No implementer, no lenses/adversary/adjudicator spawn:
        // the approval is settled, re-reviewing would re-litigate it and re-spend its spawns.
        // A `none`-on_pass unit (verified-but-never-merged by design) still does not merge.
        if phase == ResumePhase::Reviewed {
            let attempts = self.logged_unit(&st.name).at_attempt;
            open.attempt = attempts;
            // An approved piece a question holds starts nothing more (spec 202), whatever its
            // `on_pass`: only the checks its approve led to finish, when the log records them as
            // started. A landing the log records as started is the landing's own to stop.
            let landing =
                (self.integrate_attempted).contains(&conflict_regenerate_key(&st.name, attempts));
            if !landing && self.go(&st.name, attempts, Step::Door)? == Go::Back {
                return self.hand_back(st, wt, attempts);
            }
            if !integrates(st) {
                return self.end_unmerged(&st.name, attempts);
            }
            // The exhaustive integrate door still gates a RESUMED merge (spec 12, unit 3): a
            // prior window approved the unit after its blast-radius-narrowed inner loop, but
            // may have crashed BEFORE the integrate-time exhaustive suite ran.
            // So re-assert the FULL library here before merging - "done" is measured against the
            // exhaustive suite, never the narrowed subset (R6).
            let mut infra = InfraRetries::recorded(&events, &st.name, attempts);
            let full = self.run_door_checks(st, dir, attempts, &mut infra)?;
            if !full.pass {
                // The exhaustive suite is red on a resumed approve (a skipped gate fails):
                // do NOT integrate a failing tree. spec 69, criterion 3: the failure is a plain
                // gate failure - name the gate.
                let cause = full.cause();
                return self.charge_resumed_approve(st, wt, attempts, full.evidence, &cause);
            }
            // The prior window approved the unit: a `reviewed` is emitted ONLY on an explicit
            // adjudicator approve (`review_unit` / the fan-out review stage), and a review that
            // renders no verdict records the start of its door's checks, or an integrate attempt,
            // only past its passed gates and its approve - so this resumed merge carries a real
            // approval.
            let integration = self.integrate_under_infra_retry(
                wt,
                st,
                attempts,
                IntegrationApproval::approved(),
                &mut infra,
            )?;
            if integration.stopped {
                return self.hand_back(st, wt, attempts);
            }
            if let Some(evidence) = integration.blocked {
                // spec 12, unit 5: the MERGED tree failed the post-merge re-gate on a RESUMED
                // merge (a batch-mate integrated onto the run branch since this unit was
                // approved, and the two auto-merged into a broken tree). The merge was rolled
                // back, and the unit's next attempt re-implements against the changed world.
                // spec 69, criterion 3: a resumed merge whose post-merge re-gate went red is a
                // merge conflict, not a plain gate failure.
                let cause = CAUSE_INTEGRATE_CONFLICT;
                return self.charge_resumed_approve(st, wt, attempts, evidence, cause);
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
        let mut prior = self.re_entry_failure(&st.name, attempts)?;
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
        let check_in = is_check_in(st, &self.cfg.workflow.stages);
        // A check-in proves the merged tree before its writer (spec 310): its gates run once, until
        // the first writer of the run is asked for. An attempt after a failure, or one that goes on
        // with an answer once a writer worked, starts with its writer.
        let mut owes_first_gates = accounts::closes_its_run(st, &self.cfg.workflow.stages)
            && !failed_before
            && !spawn::recorded_lenient(&events)
                .keys()
                .any(|id| accounts::is_writer(id) && spawn::unit_of(id) == Some(&*st.name));
        loop {
            // The implementer's requested model ALIAS for THIS attempt (spec 05 line 52),
            // stamped on every unit event this stage records for the implementer spawn.
            // Recomputed each iteration from the live number, so it names the model the
            // driver spawns on for that attempt: a chosen model, or the rung a persona's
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
            // fail-safe). With `grep` or `nop`, `.safe` is the seed and the files the planner
            // named for the unit, and no audit is emitted.
            let stamped =
                self.grounded_blast_radius_stamped(st, (!dir.is_empty()).then(|| Path::new(dir)));
            self.record_blast_radius(st, attempts, &stamped)?;
            self.tell_of_meetings();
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
            let mut missed: Option<HandoverMiss> = None;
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
            // The next builder of a piece a question holds is not started (spec 202), and one whose
            // turn the log records as over is not started again.
            if !skip_implement && !st.agent.is_empty() {
                match self.go(&st.name, attempts, Step::Builder)? {
                    Go::On => {}
                    Go::Past => skip_implement = true,
                    Go::Back => return self.hand_back(st, wt, attempts),
                }
            }
            if std::mem::take(&mut owes_first_gates) && !skip_implement {
                self.run_first_gates(st, wt, dir, attempts, &mut infra)?;
                // A question raised while they ran holds the writer all the same.
                if self.go(&st.name, attempts, Step::Builder)? == Go::Back {
                    return self.hand_back(st, wt, attempts);
                }
            }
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
                    &green_key(&st.name, attempts),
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
                    self.build_prompt_with_failure(st, &prior, attempts, implement_slice(st), dir)?;
                // Until an attempt of the check-in fails, its writer settles the run's notes and
                // what the gates it started with found: such a prompt ends with the notes the run's
                // review upheld, read from the log at stage entry, and each gate that was red, read
                // from the log now. An attempt after a failure answers its gates, as every stage's
                // does.
                if !failed_before && check_in {
                    let notes = run_notes(&events).map_err(infra_fault)?;
                    prompt.push_str(&notes_block(&notes));
                    prompt.push_str(&red_gates_block(&self.read_current_run()?, st));
                }
                // An implementer is an author: its prompt and its resumed task end with the
                // handover contract, which its result is checked against below, after the ask for
                // its account where it owes one ([`Self::owes_account`]). A producer writes no
                // attempt to check, so it carries neither.
                // The check-in's prompt gives it the run its account is of on every attempt.
                let owes = self.owes_account(st);
                let (plan, mut handover) = self.account_ask(st, owes, &events, wt)?;
                prompt.push_str(&plan);
                if !is_producer(st) {
                    handover.push_str(&author_handover());
                }
                // A rerun after this attempt's implementer missed its handover continues the
                // session that missed; its fresh prompt, read when that session cannot be
                // continued, says the tree holds that session's partial work. Either names the
                // files it left with no answer, as its hand-back was judged, with what is on
                // record of each now.
                let run = self.read_current_run()?;
                let missed_before = match infra.ordinal {
                    0 => None,
                    _ => missed_handover(&run, &st.name, ROLE_IMPLEMENTER, attempts),
                };
                let silent = match &missed_before {
                    Some(missed) => {
                        self.silent_block(&run, &implementer_id, dir, &missed.missing.files)?
                    }
                    None => String::new(),
                };
                let died = unanswered_at(&run, &implementer_id);
                prompt.push_str(missed_handover_note(missed_before.as_ref()));
                prompt.push_str(&silent);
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
                let emit =
                    |t: &str, v: Value| self.emit_agent(t, v, &st.agent, &implementer_id, dir);
                let build_env = self.build_env()?;
                // cwd-isolation invariant (the worktree-isolation fix): an implementer
                // that is SUPPOSED to be isolated must never run in the live main
                // checkout. When the agent declared isolation (the default) and a repo is
                // configured, it must have a worktree dir (distinct from the repo root);
                // an empty/repo-root dir there would let its edits and remediation fixes
                // land in the checkout the gates and review never inspect, so the unit
                // could never converge - the exact bug this guard closes. An agent that
                // DELIBERATELY opted out (`isolation: none`) runs in the run's checkout by
                // design (§3.1, §6), so it is exempt. A guard failure is a spawn error
                // (never the unit's code, so never charged) - the discipline a mid-spawn
                // crash gets.
                let isolation_check = if self.agent_isolated(&st.agent) {
                    self.assert_isolated_cwd("implementer", &st.agent, dir)
                } else {
                    Ok(())
                };
                // A RE-ATTEMPT CONTINUES THE IMPLEMENTER'S SESSION: a later attempt resumes the
                // session its earlier attempt ran as, its resume task what the unit waited for,
                // if it did, and the prior-failure block - the session already holds the criterion
                // and the slice. A rerun after a missed
                // handover resumes the session that missed instead.
                // The ONE build-environment authority resolved at this spawn's own per-unit
                // cache: the implementer's own `cargo build`/`cargo test` invocations see
                // what a gate build for this `dir` sees, over the same per-unit cache,
                // instead of embedding a `target/` dir inside the worktree itself.
                let site = self.spawn_env(&build_env, crate::spawn::unit_cache_sibling(dir));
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
                    // unit 4) - the same number the alias stamp above uses.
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
                            branch: w.branch().to_string(),
                        },
                        None => TreeDuty::None,
                    },
                    ..self.spawn_opts()
                };
                let opts = match missed_before.filter(|missed| !missed.session.is_empty()) {
                    Some(missed) => resume_missed(fresh, &missed, &silent, &handover),
                    None => self.continue_prior_session(
                        fresh,
                        ROLE_IMPLEMENTER,
                        Some(
                            self.waited(&st.name, attempts, !prior.is_empty())?
                                + &prior.block(&st.name, attempts),
                        )
                        .filter(|block| !block.trim().is_empty())
                        .map(|block| block + &handover),
                    )?,
                };
                let spawned = isolation_check
                    .and_then(|()| self.deps.driver.spawn(&agent_def, &prompt, &opts, &emit));
                let miss = match &spawned {
                    // One taken before, by the green its attempt records, is not judged again:
                    // what its tree holds by now is no longer only what it handed back.
                    Ok(result)
                        if !is_producer(st) && !self.was_taken(st, attempts, &opts.id)? =>
                    {
                        self.handover_miss(HandBack {
                            who: &format!("agent {:?}: the implementer", st.agent),
                            id: &opts.id,
                            result,
                            owes: owes.map(|account| Owed { account, tree: wt }),
                            died,
                        })?
                    }
                    _ => None,
                };
                match spawned {
                    // An implementer session that ended without handing over (a denied
                    // command, a turn that ended mid-work) stopped before its work was done, and
                    // one that told no account it owes, or left a file it changed with no answer,
                    // is not taken: it
                    // takes the crash arm's disposition below, before any `green` stamp or
                    // checkpoint, and reruns uncharged over the tree it left, continuing the
                    // session that missed.
                    Ok(result) if miss.is_some() => {
                        self.record_session(&opts, &result)?;
                        spawn_err = miss.as_ref().map(HandoverMiss::evidence);
                        missed = miss;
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
                            &green_key(&st.name, attempts),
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
            // the pre-gate commit below - so on each unit it runs for the SDET authors its tests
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
            // Nor does it run where the check-in's writer hands back the tree its gates last judged:
            // it changed nothing to write a test for (spec 310).
            let nothing_to_test =
                check_in && cause.is_empty() && self.is_as_last_judged(&st.name, wt)?;
            if cause.is_empty()
                && !is_producer(st)
                && !nothing_to_test
                && !self.attempt_gates_started(&st.name, attempts)
            {
                // Nor is the agent that would next write a held piece's tests started (spec 202).
                if self.go(&st.name, attempts, Step::Author)? == Go::Back {
                    return self.hand_back(st, wt, attempts);
                }
                let seam = self.spawn_sdet_author(st, wt, dir, attempts, infra.ordinal, &prior);
                match infra_crash(seam)? {
                    Err(crash) => {
                        tier_crash = Some(crash);
                        cause = CAUSE_INFRA_SPAWN.to_string();
                    }
                    Ok(Some(miss)) => {
                        tier_crash = Some(miss.evidence());
                        missed = Some(miss);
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
                                wt.map(|w| w.dir()).unwrap_or_default()
                            );
                            next.kept = self.kept_at_the_bound(
                                st,
                                wt,
                                attempts,
                                false,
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
                    //
                    // Blast-radius gate selection (spec 12, unit 3): the implement/remediate
                    // INNER LOOP runs only the gates whose `inputs:` intersect the unit's grounded
                    // blast radius (its `grounded_seed`, the SAME radius the spawn uses),
                    // skipping and logging the rest. A remediation iteration
                    // then re-verifies only what its change could have touched; the exhaustive suite
                    // is asserted once at the integrate door below. A check-in's radius says nothing of
                    // what its gates found on the merged tree, so it skips none: one still red fails
                    // the attempt before its review starts (spec 310).
                    //
                    // The checks of a piece a question holds are not started (spec 202), a run of
                    // them under way finishes whole, and one that passed is not made again for the
                    // rerun of a review an outage cut short. Nor are those of a piece whose meeting
                    // is under way (spec 234): they passed before it, and what its builder leaves in
                    // the tree there is the meeting's to commit and check.
                    let gate_outcome = match self.go(&st.name, attempts, Step::Checks)? {
                        Go::Back => return self.hand_back(st, wt, attempts),
                        Go::Past => GateOutcome::green(),
                        Go::On if self.has_met(st, attempts)? => GateOutcome::green(),
                        Go::On => {
                            checkpoint_attempt(wt, &st.name, attempts)?;
                            self.mark(&st.name, STATUS_CHECKS_START, attempts, json!({}))?;
                            let selection = match check_in {
                                true => GateSelection::Exhaustive,
                                false => GateSelection::Narrowed(&blast_radius),
                            };
                            self.run_gates_at(st, dir, attempts, infra.ordinal, selection)?
                        }
                    };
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
                        let reviewed_sha = self.deps.trees.head(dir);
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
                        // wide structural change earns the full panel by size. It holds each file
                        // the planner named for the unit too, under any grounder.
                        //
                        // Nor is the review of a piece a question holds started (spec 202): one
                        // under way finishes to its final verdict, an outage's rerun included, and
                        // one whose verdict is in, which only an approve leaves at this attempt, is
                        // not made again.
                        let review = match self.go(&st.name, attempts, Step::Review)? {
                            Go::Back => return self.hand_back(st, wt, attempts),
                            Go::Past => Ok(ReviewOutcome::approved(String::new())),
                            Go::On => self.review_unit(
                                st,
                                dir,
                                attempts,
                                &mut infra,
                                failed_before,
                                false,
                                &radius.safe,
                                any_parked,
                                wt,
                                &prior.required,
                            ),
                        };
                        match infra_crash(review)? {
                            // A review tier's spawn crashed: an outage of the round, never a
                            // verdict (op-105-sdet-seam-joins-the-infra-retry). The stage reruns
                            // uncharged under the F3 retry below while the committed
                            // implementation stands, the rerun's reviewers fresh spawns under the
                            // next infra ordinal's [`review_retry_window`]; a review that is a
                            // meeting goes on from its record (spec 234).
                            Err(crash) => {
                                tier_crash = Some(crash);
                                cause = CAUSE_INFRA_SPAWN.to_string();
                            }
                            // The builder's last change in the unit's meeting left gates red with no
                            // ask left to mend it (spec 234): a gate failure, on which nobody ruled, so
                            // the REQUIRED list stays open.
                            Ok(ReviewOutcome { red: Some(red), .. }) => {
                                cause = red.cause();
                                next.gate_evidence = red.evidence;
                            }
                            // Nor did anybody rule where that change left a file the builder had no ask left
                            // to answer for (spec 221).
                            Ok(ReviewOutcome { unanswered, .. }) if !unanswered.is_empty() => {
                                cause = CAUSE_UNANSWERED.to_string();
                                next.unanswered = unanswered;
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
                                    // An approve of a held piece, one upholding its claim
                                    // included, starts nothing more and counts nothing (spec 202):
                                    // only the checks it already led to finish.
                                    if self.go(&st.name, attempts, Step::Door)? == Go::Back {
                                        return self.hand_back(st, wt, attempts);
                                    }
                                    // on_pass governs integration (§3.2): empty or `merge` lands
                                    // the work; any other value (e.g. `none`) runs the gates but
                                    // never integrates - the verified, reviewed work stays
                                    // un-merged.
                                    if !integrates(st) {
                                        return self.end_unmerged(&st.name, attempts);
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
                                    let full =
                                        self.run_door_checks(st, dir, attempts, &mut infra)?;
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
                                        // A question that came to hold the piece before its
                                        // landing, or during it, stopped it (spec 202).
                                        if integration.stopped {
                                            return self.hand_back(st, wt, attempts);
                                        }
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
            // tree - until the taxonomy's infra limit halts the step. An outage past the approve
            // never reaches here: the door's checks rerun alone ([`Self::run_door_checks`]), and so
            // do the landed merge's ([`Self::integrate_and_emit`]). `prior` is left as it was: an
            // outage is no feedback for the author.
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
                    missed.as_ref(),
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
            let decision = self.charge_failed_attempt(st, wt, attempts, &next, &cause, run_at)?;
            if decision == safety::Decision::Escalate {
                return Ok(false);
            }
            attempts += 1;
            failed_before = true;
            open.attempt = attempts;
            // The new attempt's infra reruns, from the log read at entry (none, unless an
            // earlier process already ran it).
            infra = InfraRetries::recorded(&events, &st.name, attempts);
            // Carry this attempt's failure into the next iteration's prompt.
            prior = next;
            // otherwise loop and retry the stage (re-grounding + the prior-failure
            // block via build_prompt_with_failure)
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
    fn remove_or_say(&self, w: &dyn UnitTree) {
        if let Err(e) = w.remove() {
            if std::path::Path::new(w.dir()).exists() {
                (self.deps.log)(&format!(
                    "rigger: kept the worktree at {} (branch {}): {}",
                    w.dir(),
                    w.branch(),
                    e.0
                ));
            }
        }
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
    /// [`Self::land`] - and adds only the K-lane fan-out and winner selection;
    /// the default-off (`run_single_stage`) path is untouched.
    ///
    /// PHASE A parks/spawns all K candidates, COLLECTING parks rather than propagating the
    /// first, so under a parking driver all K park in ONE step and a later step answers them
    /// together. PHASE B evaluates the candidates in
    /// deterministic lane order and integrates the first gate-green adjudicator-approved one;
    /// if none wins, the unit escalates (its K candidates were its attempts) rather than
    /// re-fanning-out forever.
    ///
    /// A question that holds the unit stops the group (spec 202) as it stops a single lane, each
    /// lane asking [`Self::go`] at its own attempt before each step: every step under way
    /// finishes, and the first that would start hands the whole group back
    /// ([`Self::hand_back_group`]), or, when no lane is left in the running, the loss is recorded
    /// and the group waits with every lane's work. The answer brings it back as it stood: the lanes
    /// still in the running ([`speculation_lanes`]), each from its own work, or on a fresh tree where
    /// that went as another lane won and never merged, and told how its work stood
    /// ([`Self::stood`]), all of them together the one attempt the answer gave, which costs
    /// nothing ([`Self::count_lanes`]). When each of those loses, the unit is handed back as any
    /// group that lost is.
    fn run_speculation(&self, st: &Stage) -> Result<bool, Error> {
        let width = self.cfg.workflow.effective_speculation_width(st);
        let group = speculation_group_id(&st.name);
        // The PRECISE seed seeds every lane's spawn + the blast-radius-narrowed gate loop. The
        // unit's two-view radius (spec 16 unit 3) supplies the UNCAPPED `.safe` view that routes
        // each lane's review tier. A speculation group is ONE unit reviewed per lane, so the audit
        // event is recorded once for the unit (keyed at attempt 0); with `grep` or `nop`
        // `.safe` is the seed and the files the planner named for the unit, and no audit is emitted.
        let stamped = self.grounded_blast_radius_stamped(st, None);
        self.record_blast_radius(st, 0, &stamped)?;
        self.tell_of_meetings();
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
        // attempt the log leaves the group at, never at a gate's: each lane keys its gates by its
        // own attempt, so those tell sibling candidates apart and count no remediation. A group an
        // answer set going reads it lane by lane instead, each lane told its own (spec 202).
        let logged = self.logged_unit(&st.name);
        // A re-entered group numbers its lanes past every attempt its
        // run recorded before the re-entry, so a grant or a compensation re-drives the lanes
        // instead of answering the first entry's ids from the log. Lane `n` runs at attempt
        // `base + n`; its worktree and branch stay keyed by `n`. The group's records are keyed
        // by its entry, the position of the boundary it re-entered past ([`speculation_key`]).
        let run = self.read_current_run()?;
        let base = speculation_lane_base(&run, &st.name);
        let entry = re_entry_boundary(&run, &st.name).map(|at| run[at].position);
        let lanes = speculation_lanes(&run, &st.name, width);

        // PHASE A: park/spawn every candidate. Lane worktree dirs are kept ALIVE across a
        // park (removed only at a terminal outcome below), so the out-of-process worker
        // always finds the pre-created candidate worktree the conductor owns - a lane's
        // branch is not re-derivable from its SpawnRequest, so the conductor never lets the
        // dir be reclaimed mid-flight.
        let mut candidates: Vec<SpecCandidate> = Vec::with_capacity(lanes.len());
        let mut any_parked = false;
        // Every lane's loss is gathered here, from Phase A's refusals on, so a group with no
        // winner records why it lost for its re-entry.
        let mut lost = LostLanes::default();
        // Whether a lane was not started, since a question held the unit before its turn: it is
        // still in the running (spec 202).
        let mut unstarted = false;
        for &lane in &lanes {
            let attempt = base + lane;
            if self.go(&st.name, attempt, Step::Builder)? == Go::Back {
                unstarted = true;
                lost.unjudged.push(lane);
                continue;
            }
            let agent_def = self.stage_agent(st, "agent", &st.agent, attempt)?;
            let impl_id = spawn_id(&st.name, ROLE_IMPLEMENTER, attempt);
            let wt = self.speculation_lane_worktree(st, lane)?;
            let dir = wt.dir().to_string();
            // While the candidate drives its lane's worktree, a `rigger gate <id>` request from
            // it may be answered (signed verdicts).
            let _live = self.live_unit(&dir, &st.name);
            let refused_still = self.bring_back_kept(st, Some(&*wt), attempt)?;
            let entered = match logged.free_attempt == Some(base) {
                true => attempt,
                false => logged.at_attempt,
            };
            let mut prior = self.re_entry_failure(&st.name, entered)?;
            if !refused_still.is_empty() {
                prior.refusal = refused_still;
            }
            // Speculation lanes are implementer candidates by construction (`speculates` excludes
            // producers), so each candidate gets the trimmed implement slice - byte-identical to the
            // single-lane implementer's, since the lanes differ only in SCHEDULING, not assembly.
            let mut prompt = self.build_prompt_with_failure(
                st,
                &prior,
                attempt,
                GroundingSlice::Implement,
                &dir,
            )?;
            // A lane's implementer is an author: its prompt ends with the ask for its account, where
            // it owes one ([`Self::owes_account`]), and the handover contract, and a session that
            // ended without either, or left a file it changed with no answer, loses the lane.
            let owes = self.owes_account(st);
            let (plan, ask) = self.account_ask(st, owes, &run, Some(&*wt))?;
            prompt.push_str(&plan);
            prompt.push_str(&ask);
            prompt.push_str(&author_handover());
            let emit = |t: &str, v: Value| self.emit_agent(t, v, &st.agent, &impl_id, &dir);
            let isolation_check = self.assert_isolated_cwd("implementer", &st.agent, &dir);
            // The ONE build-environment authority resolved at this lane's own per-unit cache:
            // every speculation candidate's own `cargo` invocations land in its own lane's
            // per-unit cache, never a `target/` dir embedded in its own lane worktree.
            let site = self.spawn_env(&build_env, crate::spawn::unit_cache_sibling(&dir));
            let opts = SpawnOpts {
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
                    branch: wt.branch().to_string(),
                },
                ..self.spawn_opts()
            };
            let mut missing = Missing::default();
            let spawned = isolation_check
                .and_then(|()| self.deps.driver.spawn(&agent_def, &prompt, &opts, &emit))
                // The lane's meeting seats its builder on the session that built it (spec 234).
                .and_then(|result| {
                    self.record_session(&opts, &result)?;
                    Ok(result)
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
                    missing = self.lane_hand_back(&run, &st.name, attempt, || {
                        self.handover_miss(HandBack {
                            who: "the speculation lane's implementer",
                            id: &impl_id,
                            result: &result,
                            owes: owes.map(|account| Owed {
                                account,
                                tree: Some(&*wt),
                            }),
                            died: unanswered_at(&run, &impl_id),
                        })
                    })?;
                    match missing == Missing::default() {
                        true => Ok(result),
                        false => Err(Error(missing.named())),
                    }
                })
                //
                // It is not started on a unit a question holds (spec 202).
                .and_then(|result| {
                    if self.go(&st.name, attempt, Step::Author)? == Go::Back {
                        return Ok(result);
                    }
                    match self.spawn_sdet_author(
                        st,
                        Some(&*wt),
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
                // git does not answer ends the drive ([`LaneError`]). A lane re-entered past its
                // approve committed long ago, and its tree is its landing's, which an agent
                // resolving a conflict may be working in; and what is in the tree of one whose meeting
                // is under way is the meeting's to commit or put back (spec 234).
                .and_then(|result| {
                    if self.door_checks_started(&st.name, attempt) || self.has_met(st, attempt)? {
                        return Ok(result);
                    }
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
                        lane,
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
                    if !tree_is_dirty(self.deps.trees, &dir) {
                        self.remove_or_say(&*wt);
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
                // log on any re-entry. One that crashes on a unit a question holds stays with the
                // group's losses instead, since the group waits with its work (spec 202). A
                // lane that handed back with files left unanswered loses so too, by what was
                // recorded of it then, and the group's losses name them (spec 221). A
                // refused lane's work is kept, and its tree and branch
                // stay with the group's losses ([`LostLanes::left`]) until the group's outcome
                // removes them: a re-entry before it (another lane's park, a hold's release)
                // answers this lane's implementer from the log, so only the same tree meets the
                // same refusal again; a fresh one would commit nothing and race empty. Unlike a
                // crash, a refusal does not put its lane out of the running (spec 202).
                Err((class, e)) => {
                    if !missing.files.is_empty() {
                        lost.unanswered.push(missing.files);
                    }
                    if class == LaneError::Refused {
                        self.lane_refused(st, lane, &*wt, &e, &mut lost);
                        lost.unjudged.push(lane);
                        lost.left.push(wt);
                    } else if self.held(&st.name)? {
                        lost.left.push(wt);
                    } else {
                        self.remove_lane(&*wt);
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
        //
        // A unit a question holds finishes the lane's checks or review under way and starts none
        // (spec 202): the whole group is handed back at the first step that would start, this
        // lane and every later one still in the running. A step the log records as over is run
        // again here, answered from the log.
        for i in 0..candidates.len() {
            let attempt = candidates[i].attempt;
            let dir = candidates[i].dir.clone();
            // One whose builder never answered for a file in its meeting lost by it, as the record says, also
            // where its tree is gone by now.
            let unjudged = mark_key(&st.name, ledger::STATUS_SPECULATION_UNJUDGED, attempt);
            let marks = self.recorded(&[ledger::TYPE_UNIT_STATUS])?;
            let lacked = logged_under(&marks, &unjudged).map(|mark| Missing::on(mark).files);
            if let Some(files) = lacked.filter(|files| !files.is_empty()) {
                lost.unanswered.push(files);
                continue;
            }
            if self.go(&st.name, attempt, Step::Checks)? == Go::Back {
                return self.hand_back_group(st, &group, &candidates, i, lost);
            }
            self.mark(&st.name, STATUS_CHECKS_START, attempt, json!({}))?;
            // A lane whose meeting is under way passed them before it, and what its builder changed
            // there is checked there (spec 234).
            let gate_outcome = match self.has_met(st, attempt)? {
                true => GateOutcome::green(),
                false => {
                    self.run_gates(st, &dir, attempt, GateSelection::Narrowed(&blast_radius))?
                }
            };
            if !gate_outcome.pass {
                lost.gates(gate_outcome.cause(), gate_outcome.evidence);
                continue; // gate-red candidate loses; a later candidate may still win.
            }
            if self.go(&st.name, attempt, Step::Review)? == Go::Back {
                return self.hand_back_group(st, &group, &candidates, i, lost);
            }
            // This candidate's gates are green: review it. Its `green`/`verified`/`reviewed`
            // statuses are ALL DEFERRED to the winner path below (`defer_reviewed: true`) so a
            // candidate that is approved but does NOT win never folds the shared unit out of
            // `Fresh`, and the review tiers park across steps while the unit stays `Fresh`.
            // `flapped: false` - a candidate `lane` is a parallel FIRST attempt, NOT a
            // remediation, so the review tier routes by RISK per lane rather than force-routing
            // every lane>0 to the FULL panel (sdet-u13rt-flapped-conflates-lane-in-speculation).
            // Route the tier over the UNCAPPED safe-superset view (spec 16 unit 3), as the
            // single-lane path does.
            //
            // A throwaway `AtomicBool` for the any-parked out-param (spec 64 c1 round 4,
            // see `review_unit`'s doc comment): this phase-B loop already never tears a
            // candidate's worktree down on an `Err` from `review_unit` - the `?` below
            // propagates straight out of `run_speculation` on ANY error (park or genuine
            // crash) without reaching the per-candidate/final cleanup
            // loops, so every candidate's worktree already survives regardless. The signal
            // has no consumer to correct here.
            let lane_any_parked = std::sync::atomic::AtomicBool::new(false);
            let mut infra = InfraRetries::default();
            let review = {
                // While its builder may change it, a `rigger gate <id>` request from the lane's tree may
                // be answered (spec 234).
                let _live = self.live_unit(&dir, &st.name);
                self.review_unit(
                    st,
                    &dir,
                    attempt,
                    &mut infra,
                    false,
                    true,
                    &radius.safe,
                    &lane_any_parked,
                    Some(&*candidates[i].wt),
                    // A candidate is a parallel first attempt: no REQUIRED list is open on it.
                    &[],
                )
            };
            // A lane whose meeting ended with nobody ruling on it loses, and the next is tried (spec
            // 234): its builder's last change left gates red with no ask left to mend it, or a file with
            // none left to answer for it (spec 221), or git refused to commit it, and then its work is kept.
            let mut lacked = Missing::default();
            let review = match review {
                Ok(ReviewOutcome { red: Some(red), .. }) => {
                    lost.gates(red.cause(), red.evidence);
                    None
                }
                Ok(ReviewOutcome { unanswered, .. }) if !unanswered.is_empty() => {
                    lost.unanswered.push(unanswered.clone());
                    lacked.files = unanswered;
                    None
                }
                Ok(review) => Some(review),
                Err(e) if self.lane_error(&st.name, attempt, &e) == LaneError::Refused => {
                    let wt = &candidates[i].wt;
                    self.lane_refused(st, candidates[i].lane, &**wt, &e, &mut lost);
                    None
                }
                Err(e) => return Err(e),
            };
            let Some(review) = review else {
                // Its review is over for the claims made in it, as a rejected lane's is.
                let of_it = json!({"attempt": attempt, MISSING: lacked});
                self.mark(
                    &st.name,
                    ledger::STATUS_SPECULATION_UNJUDGED,
                    attempt,
                    of_it,
                )?;
                continue;
            };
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
                self.record_speculation_reject(st, attempt, &dir, &group, &*candidates[i].wt)?;
                lost.review(review_failure_cause(&review.reason), &review.reason);
                continue; // rejected candidate loses; try the next candidate.
            }
            // A candidate that passed its narrowed gates AND the adjudicator. Assert the
            // exhaustive suite (the integrate door, spec 12 unit 3) before merging.
            if self.go(&st.name, attempt, Step::Door)? == Go::Back {
                return self.hand_back_group(st, &group, &candidates, i, lost);
            }
            self.mark(&st.name, STATUS_DOOR_CHECKS_START, attempt, json!({}))?;
            let full =
                self.run_gates_at(st, &dir, attempt, infra.ordinal, GateSelection::Exhaustive)?;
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
                if self.held(&st.name)? {
                    return self.hand_back_group(st, &group, &candidates, i, lost);
                }
                // Verified + approved but never merges (`on_pass: none`): the group settled on a
                // winner, but no code lands. Record the lanes still in the running, for an answer to
                // bring back (spec 202), with the winner's deferred green/verified/reviewed
                // (the verified-but-unmerged checkpoint - the group is terminal here, so no later
                // lane is in flight), cancel the other candidates, and stop.
                self.record_lane_breaks(st, entry, &lost)?;
                self.emit_speculation_winner_status(st, &group, &candidates[i..], &lost, &review)?;
                self.cancel_speculation_candidates(st, &group, attempt, &candidates, &lost)?;
                self.drop_lanes_left_out(st, &lanes);
                // The refused lanes' keeps go with the group; the unit's own recorded keeps wait
                // for its landing.
                let _ = self
                    .deps
                    .trees
                    .reap_keeps(&self.deps.repo, None, lost.kept());
                return self.end_unmerged(&st.name, attempt);
            }
            let mut infra = InfraRetries::recorded(&self.read_current_run()?, &st.name, attempt);
            let integration = match self.land(
                Some(&*candidates[i].wt),
                st,
                attempt,
                IntegrationApproval::approved(),
                &mut infra,
            ) {
                Ok(integration) => integration,
                // Git refused the merge on the candidate's own work before any of it landed:
                // the run branch is as it was, so the candidate loses, its work kept, and the
                // next is tried.
                Err(e) if self.lane_error(&st.name, attempt, &e) == LaneError::Refused => {
                    let wt = &candidates[i].wt;
                    self.lane_refused(st, candidates[i].lane, &**wt, &e, &mut lost);
                    continue;
                }
                Err(e) => return Err(e),
            };
            if integration.stopped {
                return self.hand_back_group(st, &group, &candidates, i, lost);
            }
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
                lost.post_merge(attempt, evidence, self.deps.trees.head(&dir));
                continue;
            }
            // The winner integrated (integration.blocked is None): NOW record its DEFERRED
            // green/verified/reviewed lifecycle, then the group / winner / losers on the existing
            // UnitIntegrated (no new event type), then cancel every displaced candidate. An
            // earlier lane whose merge broke post-merge records its failure first.
            self.record_lane_breaks(st, entry, &lost)?;
            self.emit_speculation_winner_status(st, &group, &candidates[i..], &lost, &review)?;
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
            self.drop_lanes_left_out(st, &lanes);
            // The winner's work merged into the base: tear down its worktree and branch too,
            // exactly as the single-lane path deletes an integrated unit's branch, and the
            // unit's recorded keeps with them, the keeps of this group's refused lanes included.
            self.remove_lane(&*candidates[i].wt);
            let keeps: Vec<ledger::Kept> = self
                .recorded_keeps(&st.name)
                .iter()
                .chain(lost.kept())
                .cloned()
                .collect();
            let _ =
                self.deps
                    .trees
                    .reap_keeps(&self.deps.repo, Some(&unit_branch(&st.name)), &keeps);
            return Ok(true);
        }

        // A lane a question kept from starting is still in the running (spec 202).
        if unstarted {
            return self.hand_back_group(st, &group, &candidates, candidates.len(), lost);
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
        // Read once: a claim made between two reads would let a lane's work go that nothing kept. A
        // group of a unit a question holds waits for it with each lane's work kept, and never
        // reads as out of attempts (spec 202).
        let held = self.held(&st.name)?;
        if held {
            self.keep_lanes(st, &candidates, &mut lost)?;
        }
        // Clean up the losing lanes' worktrees, the candidates' and those Phase A lost: each lane
        // git refused was kept when it was refused, and its record below names where.
        let left = std::mem::take(&mut lost.left);
        let trees = || lane_trees(&candidates, &left);
        if !held {
            trees().for_each(|wt| self.remove_lane(wt));
            self.drop_lanes_left_out(st, &lanes);
        }
        // Record why the group lost as the unit's failure, one past its
        // last lane, so an operator's grant re-drives every lane told it, as a single lane
        // re-entering after its own failure is told, and teach it as the escalation's lesson. Keyed
        // by the group's entry and lane base ([`speculation_key`]), so a relaunch replaying this
        // entry records it once and a later group past a boundary records its own. A group
        // whose every lane crashed, lost to infrastructure or left files it changed unanswered
        // records and teaches neither: none of it is feedback on the work, and the escalation
        // below says it.
        // A lane whose merge broke post-merge is part of this one record, which names that
        // lane's worktree sha.
        let break_sha = lost.break_sha();
        let reason = match held {
            true => String::new(),
            false => lost.escalation_reason(lanes.len()),
        };
        let left = match lost.unanswered.is_empty() {
            true => "",
            false => ", or they left files they changed unanswered",
        };
        // The failure names what is kept when one is recorded, else the escalation does.
        let kept = match &lost.cause {
            Some(_) => &[],
            None => lost.kept(),
        };
        let escalated = lost.handed_back(&st.name, kept, &[]);
        if let Some((cause, failure)) = lost.failure() {
            let last = lanes.last().map_or(base, |lane| base + lane);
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
                    last,
                    self.count_lanes(&st.name, last)?,
                    self.max_retries_for(&st.name, st),
                    &cause,
                ),
                &meta,
            )?;
            if !held {
                let _ = self.emit_lesson(
                    None,
                    &st.name,
                    &format!(
                        "unit {:?} escalated: all {width} speculation candidates failed their gates, review, or post-merge integration, or git refused their work{left}; {reason}",
                        st.name,
                        width = lanes.len(),
                    ),
                    None,
                    None,
                );
            }
        }
        self.emit_meta(
            ledger::TYPE_UNIT_ESCALATED,
            escalated,
            &[(META_SPEC_GROUP, &group), (META_ESCALATION_REASON, &reason)],
        )?;
        if held {
            trees().for_each(|wt| self.remove_or_say(wt));
        }
        Ok(false)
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
        // seed the attempt from the number the prior log leaves the stage at exactly as
        // `run_fan_out_review_loop` does below, so both agree and a resumed step
        // recomputes the same deterministic worktree path.
        let attempt = self.logged_unit(&st.name).at_attempt;
        let review_wt = self.review_only_worktree(st, attempt)?;
        let dir = review_wt
            .as_ref()
            .map(|w| w.dir().to_string())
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
                self.remove_or_say(&**w);
                let _ = self.deps.trees.delete_branch(&self.deps.repo, w.branch());
            }
        }
        result
    }

    /// The path `unit`'s OWN worktree occupies (the SAME `unit_worktree_dir` derivation
    /// `stage_worktree` creates it at) - the one coordinate the post-merge re-gate's throwaway
    /// worktree borrows its unit's cache and gate scratch root from (spec 113). Both the
    /// re-gate's handing ([`Self::run_gates_at`]) and the landing's reclaim of that root
    /// ([`Self::integrate_and_emit`]) read it here, so the root reclaimed is always the root
    /// handed.
    fn postmerge_unit_dir(&self, unit: &str) -> String {
        let scratch = self.scratch_root();
        unit_worktree_dir(&scratch, unit)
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
        let log = self.deps.log;
        if self.deps.repo.is_empty() {
            // No repo => no branch or worktree to collect, and no scratch root to resolve.
            return;
        }
        // The SAME caller-resolved scratch root every other `Worktree::create`/`discard`
        // call site in this file already computes (spec 79 round-2 fix): threaded through
        // to `reclaim_worktree_on_branch` so its reap-before-removal is authorized against
        // the real root, never a re-derivation from the lingering worktree's own dir.
        let scratch = self.scratch_root();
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
                    match self.deps.trees.reclaim(&self.deps.repo, &branch, &scratch) {
                        Ok(reclaimed) => {
                            if reclaimed.is_some()
                                && !matches!(fence, worktree::SpawnFence::NoSpawn)
                            {
                                log(&format!(
                                    "rigger: branch-gc: removing branch {branch:?} - {}",
                                    fence.evidence(&u.id)
                                ));
                            }
                            let _ = self.deps.trees.delete_branch(&self.deps.repo, &branch);
                            let _ = self.deps.trees.reap_keeps(
                                &self.deps.repo,
                                Some(&branch),
                                &u.keeps,
                            );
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
        match self.deps.trees.reap_held(&self.deps.repo) {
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
    ///
    /// Its one caller is [`Self::land`], which decides whether it starts. Under way, it goes on for
    /// a claimed unit (spec 202) until it needs an agent: a conflict in need of one ends it with
    /// none started ([`Self::starts_no_resolver`]), and the turn of an agent resolving one, once a
    /// question holds the unit, is its last ([`Self::stop_landing`]).
    fn integrate_and_emit(
        &self,
        wt: Option<&dyn UnitTree>,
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
        // The unit's infra reruns at this attempt, which the post-merge re-gate's outages count on
        // and whose ordinal picks the conflict-resolution rounds of a landing made again.
        infra: &mut InfraRetries,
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
                        // the true no-op short circuit, a check-in once its gates are green on
                        // the run branch's tip ([`Self::end_on_the_tip`]). A landing a hold took back
                        // ([`Self::take_back`]) left the run branch, so its merge lands again
                        // through the loop below, however little it changes there.
                        match cached(&self.landed, &conflict_regenerate_key(&st.name, attempt)) {
                            Some((_, sha, _)) if self.was_taken_back(&sha) => {}
                            Some((landed_pass, sha, pre_merge)) => {
                                already_landed = Some((landed_pass, sha, pre_merge));
                            }
                            None if is_check_in(st, &self.cfg.workflow.stages) => {
                                return self.end_on_the_tip(wt, st, attempt, infra);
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
        // whatever the repo held (a batch-mate's already-integrated work included). A merge an
        // outage left ungated is not abandoned: it comes off the repo alone ([`Self::take_back`]).
        let unit_head_before_merge = self.deps.trees.head(wt.dir());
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
            // never alias a stale earlier one. They go on past the attempt's latest recorded
            // landing: a hold can have taken that one back ([`Self::take_back`]), and the row of
            // the landing that replaces it needs a key of its own.
            let landed_pass = cached(&self.landed, &conflict_regenerate_key(&st.name, attempt))
                .map_or(0, |(pass, ..)| pass);
            // The conflict-resolution rounds this landing may take. A conflict met once the
            // attempt has landed is a new one, and a hold that took that landing back advanced the
            // infra ordinal, so its rounds go on past the ids the landing before it spent.
            let no_round = match landed_pass {
                0 => 0,
                _ => implementer_retry(infra.ordinal),
            };
            let last_round = no_round + CONFLICT_RESOLVE_BOUND;
            let mut retry = no_round;
            let mut pass = landed_pass;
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
                let pre_merge = self.deps.trees.head(&self.deps.repo);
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
                                let passes = pass - landed_pass;
                                if passes >= TIP_MOVED_PASS_BOUND {
                                    return Err(infra_fault(format!(
                                        "integrate {}: the run branch moved under every one of \
                                         {passes} landing passes",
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
                        // paths. `retry` counts, from `no_round`, the implementer ROUNDS this
                        // ONE conflict episode has cost, at most `CONFLICT_RESOLVE_BOUND`,
                        // regardless of how many merge attempts it took to get here.
                        retry += 1;
                        if retry > last_round {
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
                        // The landing of a claimed piece starts no agent (spec 202): it ends
                        // here, on the approved tip when no agent worked on this conflict, and
                        // on what the last one left when one did.
                        if self.starts_no_resolver(&st.name, attempt, retry)? {
                            drop(lock);
                            if retry > no_round + 1 {
                                return self.stop_landing(wt, &st.name, attempt);
                            }
                            git_step(wt.reset_branch_to(&unit_head_before_merge))?;
                            return Ok(Integration::stopped());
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
                        // The resolver's turn ends the landing of a piece a question holds, a
                        // turn whose record was refused included, and no re-run of it is started
                        // on a claimed piece (spec 202).
                        drop(lock);
                        let mut no_rerun = false;
                        let turn = rerun_once_on_refusal(retry..=last_round, |round, refused| {
                            no_rerun = round > retry
                                && self.starts_no_resolver(&st.name, attempt, round)?;
                            if no_rerun {
                                return Ok(());
                            }
                            retry = round;
                            self.spawn_conflict_resolution_implementer(
                                st, wt, attempt, round, &source, refused,
                            )
                        });
                        let refused = turn_over(turn)?;
                        if no_rerun || self.held(&st.name)? {
                            return self.stop_landing(wt, &st.name, attempt);
                        }
                        if let Some(refused) = refused {
                            return Err(refused);
                        }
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
        // tree. A RED of that tree BLOCKS integration: the merge is rolled back - on the repo AND
        // (spec 88 criterion 1: `wt.integrate` may have advanced it) on the unit's own branch - so
        // NOTHING lands (no UnitIntegrated over a broken tree) and the caller re-enters
        // remediation fed the merge-break evidence, exactly like a pre-merge gate failure.
        if !commit.is_empty() {
            // An all-infra red is an outage and no verdict on the merge (F3): the gates run again
            // on it, and one that outlasts the infra limit ends the drive, the merge taken back
            // first. A wave goes on landing siblings after one unit's drive ended, and none may
            // land over that merge ungated. The resolution a mixed conflict landed in an earlier
            // pass stays, as it does when the merge is red: a sibling may have landed over it.
            let merged = loop {
                let merged = self.gate_the_merge(
                    st,
                    attempt,
                    infra.ordinal,
                    &commit,
                    GateSelection::PostMerge,
                )?;
                match self.gates_rerun(&st.name, attempt, infra, merged.infra, &merged) {
                    Ok(true) => {}
                    Ok(false) => break merged,
                    Err(ended) => {
                        self.take_back(&st.name, &commit, &pre_merge);
                        return Err(ended);
                    }
                }
            };
            if !merged.pass {
                self.moving_the_run_branch(|| {
                    self.deps
                        .trees
                        .roll_back(&self.deps.repo, &commit, &pre_merge)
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
            postmerge_reclaim = Some((self.postmerge_unit_dir(&st.name), self.scratch_root()));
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
        let landed = git_step(self.deps.trees.diff_names(
            wt.dir(),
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
            self.deps.trees.reclaim_gate_scratch(&unit_dir, &scratch);
        }
        Ok(Integration {
            commit,
            ..Default::default()
        })
    }

    /// END THE CHECK-IN `st`, WHICH HAS NOTHING TO LAND, ON GATES GREEN ON THE RUN BRANCH'S TIP (spec
    /// 310). Where that tip is the commit the check-in's own gates last judged, they are. Where it is
    /// not, they run on it as on a landed merge ([`Self::gate_the_merge`]), an outage rerunning them
    /// under `infra`. A red there blocks the check-in as a red merge does, its tree `wt` set to that
    /// tip, never merged with it, for the attempt that answers the red to work from.
    fn end_on_the_tip(
        &self,
        wt: &dyn UnitTree,
        st: &Stage,
        attempt: u32,
        infra: &mut InfraRetries,
    ) -> Result<Integration, Error> {
        // Held as a landing holds it, so no sibling lands over the tip while its gates run.
        let _landing = self.integrate_mu.lock().unwrap();
        let tip = self.deps.trees.head(&self.deps.repo);
        // Its own gates alone: those of a run on the tip that a stopped driver cut off, or that
        // were red, name the tip too.
        if self.last_judged(|key| unit_of_gate_key(key) == Some(&*st.name)) == tip {
            return Ok(Integration::default());
        }
        let on_the_tip = self.gates_past_outages(&st.name, attempt, infra, |ordinal| {
            self.gate_the_merge(st, attempt, ordinal, &tip, GateSelection::Tip(&tip))
        })?;
        if on_the_tip.pass {
            return Ok(Integration::default());
        }
        git_step(wt.ensure_present())?;
        git_step(wt.reset_branch_to(&tip))?;
        Ok(Integration {
            blocked: Some(on_the_tip.evidence),
            ..Default::default()
        })
    }

    /// Run `st`'s gates as `selection` says, at `attempt` under infra retry `ordinal`, on `commit`, the
    /// merge that just landed or the run branch's tip, in a throwaway worktree reaped before this
    /// returns, whatever the gates came to.
    fn gate_the_merge(
        &self,
        st: &Stage,
        attempt: u32,
        ordinal: u32,
        commit: &str,
        selection: GateSelection,
    ) -> Result<GateOutcome, Error> {
        // Spec 103, criterion 7 (POST-MERGE GATES RUN ON THE LANDED TREE): the re-gate
        // NEVER runs in `self.deps.repo` - an untracked or locally-modified file sitting
        // in the operator's own checkout must never be able to change this verdict (it
        // used to run there, and it did - 2026-09, an untracked operator file failed a
        // whole-tree test and an approved unit escalated). It runs instead in its own
        // throwaway, scratch-rooted worktree checked out AT `commit` (the exact tree that
        // is about to land) via a deterministic throwaway branch, sharing the unit's own
        // warm build cache (`run_gates_at`'s PostMerge fallback derives it the same way it
        // derives the unit's gate scratch root), and that worktree - dir and branch both - is
        // reaped the moment the gate suite ends, pass or fail, never left for a later step
        // to find.
        let scratch = self.scratch_root();
        let (pm_dir, pm_branch) = Throwaway::POSTMERGE.dir_and_branch(&scratch, &st.name, attempt);
        // This dir/branch carry no durable checkpoint (unlike the unit's own `rigger/u/*`
        // branch): a prior process may have crashed between creating them and reaping
        // them, leaving a leftover pinned at a now-stale sha. The safe resume is always
        // discard-then-recreate, exactly like a standalone review's
        // `review_only_worktree` - never adopt a leftover post-merge checkout.
        git_step(
            self.deps
                .trees
                .discard(&self.deps.repo, &pm_dir, &pm_branch, &scratch),
        )?;
        git_step(
            self.deps
                .trees
                .create_branch(&self.deps.repo, &pm_branch, commit),
        )?;
        // Captured into a local instead of `?`-ed directly (round 3 fix for
        // adv-u103c7-r3-createbranch-then-create-leaks-branch), mirroring the
        // capture-then-cleanup shape `run_gates_at`'s own call seven lines below already
        // uses: a `?` here would propagate immediately on any Err from `Worktree::
        // create` (a real git operation - a transient worktree-metadata race or disk
        // pressure can fail it) and skip the `pm_branch` this function just minted one
        // line above via `create_branch_at`, permanently leaking that throwaway
        // `rigger/postmerge/<unit>-<attempt>` ref. `pm_dir` is never created on this
        // path (`Worktree::create` erred before returning a live worktree), so only
        // the branch needs reaping here - the dir-and-branch pair `run_gates_at`'s own
        // cleanup reaps below is for the LATER window, once a real `pm_wt` exists.
        let create_result = git_step(self.deps.trees.create(
            &self.deps.repo,
            &pm_dir,
            &pm_branch,
            &scratch,
        ));
        if create_result.is_err() {
            let _ = self.deps.trees.delete_branch(&self.deps.repo, &pm_branch);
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
        let gate_result = self.run_gates_at(st, pm_wt.dir(), attempt, ordinal, selection);
        self.remove_or_say(&*pm_wt);
        let _ = self.deps.trees.delete_branch(&self.deps.repo, &pm_branch);
        gate_result
    }

    /// Take `unit`'s merge `commit` back off the run branch, to the tip `pre_merge` it landed on:
    /// an outage ended the drive before its gates judged it. The unit's own branch keeps the merge,
    /// and with it what resolved its conflicts, for the next drive to land. Git refuses over an
    /// operator's edit to a file the merge changed: the merge then stays, the run says so, and the
    /// next drive gates it where it is.
    fn take_back(&self, unit: &str, commit: &str, pre_merge: &str) {
        let taken = self.moving_the_run_branch(|| {
            self.deps
                .trees
                .roll_back(&self.deps.repo, commit, pre_merge)
        });
        if let Err(refused) = taken {
            (self.deps.log)(&format!(
                "rigger: the run branch keeps {commit}, unit {unit:?}'s merge, which an outage \
                 left ungated; the next drive gates it: {}",
                without_halt_markers(refused)
            ));
        }
    }

    /// Whether the run branch no longer holds the landing `sha` the log records: a hold took it back
    /// ([`Self::take_back`]), and its row stays. A read git cannot answer proves nothing, so that
    /// landing counts as standing.
    fn was_taken_back(&self, sha: &str) -> bool {
        matches!(
            self.deps.trees.in_history(&self.deps.repo, sha, "HEAD"),
            Ok(false)
        )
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
        wt: Option<&dyn UnitTree>,
    ) -> Result<PlanCommitOutcome, Error> {
        self.integrate_plan_commits_inner(unit, wt)
            .map_err(|e| plan_landing_failed(unit, e))
    }

    fn integrate_plan_commits_inner(
        &self,
        unit: &str,
        wt: Option<&dyn UnitTree>,
    ) -> Result<PlanCommitOutcome, Error> {
        let Some(w) = wt else {
            return Ok(PlanCommitOutcome::None);
        };
        // Work of the stage's output the session left outside a commit fails the stage before
        // anything lands, so the retry commits it beside whatever it already committed and all
        // of it lands once. Work outside the output never lands, so it fails nothing alone.
        let output = self.deps.spawn_host.producer_output.as_str();
        let refusals = git_step(self.deps.trees.own_commits_refusals(w.dir(), output))?;
        if !refusals.is_empty() {
            return Ok(PlanCommitOutcome::Uncommitted {
                refusals,
                status: self.deps.trees.status(w.dir()),
            });
        }
        let made = git_step(w.commits_since_base())?;
        if made.is_empty() {
            return Ok(PlanCommitOutcome::None);
        }
        // Validate scope BEFORE landing anything, at TWO granularities: the aggregate
        // three-dot diff (`committed_since_base`) catches the common case, but nets a
        // path to NOTHING when a LATER commit in this SAME sequence reverts an EARLIER
        // commit's own touch outside the output to it - so also walk every commit in `made`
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
        let (shas, touched): (Vec<String>, Vec<Vec<String>>) = made.into_iter().unzip();
        offending.extend(
            touched
                .into_iter()
                .flatten()
                .filter(|p| !in_producer_output(p, output)),
        );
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
            match git_step(w.landed_as(s, self.run_base_env()))? {
                Some(l) => {
                    landed_map.insert(s.clone(), l);
                }
                None => still_pending.push(s.clone()),
            }
        }

        if !still_pending.is_empty() {
            match self.moving_the_run_branch(|| w.pick_onto_run_branch(&still_pending))? {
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
                            if let Some(sha) = git_step(w.landed_as(orig, self.run_base_env()))? {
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
            .find(|r| any_glob_matches(&r.paths, path))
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
        let target = crate::spawn::unit_cache_sibling(dir).unwrap_or_default();
        let gate_scratch = crate::spawn::unit_sibling(dir, crate::spawn::UNIT_GATE_SCRATCH_PREFIX)
            .unwrap_or_default();
        let (build_cache_dir, build_cache_guard) = if target.is_empty() {
            self.shared_build_cache_paths()
        } else {
            (String::new(), String::new())
        };
        let store_fence = worktree::review_fence_sibling(dir).unwrap_or_default();
        let build_env = self.build_env()?;
        let budget = self.build_budget();
        let g = Gate {
            id: "regenerate".to_string(),
            run: run.to_string(),
            kind: gate::Kind::Core,
            autonomy: gate::Autonomy::Manual,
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
        wt: &dyn UnitTree,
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
            notes.push_str(&self.run_regenerate_command(wt.dir(), cmd)?);
        }
        let committed = on_regenerable_paths(git_step(wt.commit_checkpoint(&format!(
            "rigger: regenerate conflicting artifacts for {unit}"
        ))))?;
        if committed.is_empty() {
            Ok((self.deps.trees.head(wt.dir()), notes))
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
        wt: &dyn UnitTree,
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
        wt: &dyn UnitTree,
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
        wt: &dyn UnitTree,
        attempt: u32,
        retry: u32,
        source: &[String],
        refused: &RefusedRecord,
    ) -> Result<(), Error> {
        let id = spawn_retry_id(&st.name, ROLE_IMPLEMENTER, attempt, retry);
        let agent_def = self.stage_agent(st, "agent", &st.agent, attempt)?;
        if self.agent_isolated(&st.agent) {
            self.assert_isolated_cwd("implementer", &st.agent, wt.dir())
                .map_err(|refused| infra_fault(refused.0))?;
        }
        let site = self.spawn_env(
            &self.build_env()?,
            crate::spawn::unit_cache_sibling(wt.dir()),
        );
        let waited = self.waited(&st.name, attempt, false)?;
        let spec = self.spec_line(wt.dir());
        let prompt = format!(
            "{waited}{spec}{}{}",
            conflict_resolution_prompt(&st.name, source),
            self.question_ask()
        );
        let prompt = refused.task(&prompt);
        let emit = |t: &str, v: Value| self.emit_agent(t, v, &st.agent, &id, wt.dir());
        let spawned = self.deps.driver.spawn(
            &agent_def,
            &prompt,
            &SpawnOpts {
                system_prompt: self.build_system_prompt(&agent_def),
                dir: wt.dir().to_string(),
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
                    branch: wt.branch().to_string(),
                },
                ..self.spawn_opts()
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

    /// Ask the code store to advance once this integration has landed (addendum 5.3). The store
    /// follows the desk's `HEAD` ([`Deps::code_store`]), which the landing on the item did not
    /// move, so this takes up only a desk `HEAD` that moved meanwhile; every later spawn, and
    /// each lookup it makes, describes the landing through the overlay of the tree it runs in,
    /// which lists that tree itself, so a file the unit touched but did not name is read too. A
    /// failed advance is said through [`Deps::log`] and fails nothing: the merge has landed, and
    /// the next reader to open the store finds it behind the head and advances it.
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
    fn land_refused(&self, unit: &str, wt: &dyn UnitTree, paths: &[String]) -> Error {
        let repo = &self.deps.repo;
        let branches = self.deps.trees.unit_branches(repo).unwrap_or_default();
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
                        .find(|b| self.deps.trees.file_at(repo, b, p).as_ref() == Some(local))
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

    fn stage_worktree(&self, st: &Stage) -> Result<Option<Box<dyn UnitTree>>, Error> {
        if self.deps.repo.is_empty() || st.agent.is_empty() {
            return Ok(None);
        }
        // An agent declaring `isolation: none` runs in the run's checkout, no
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
        let scratch = self.scratch_root();
        let dir = unit_worktree_dir(&scratch, &st.name);
        let wt = git_step(self.deps.trees.create(
            &self.deps.repo,
            &dir,
            &unit_branch(&st.name),
            &scratch,
        ))?;
        Ok(Some(wt))
    }

    /// A throwaway worktree of the base HEAD for a STANDALONE review stage (one that
    /// integrates no code and so has no unit worktree) and for the plan-critique gate. A
    /// standalone stage's reviewers, and the gate's reviewers and isolated re-planner, run IN
    /// it - reading the code or DAG under review - so they never run in the live
    /// main checkout (where a stray Bash/Edit would corrupt the repo). Unlike the unit
    /// worktree, this carries NO durable checkpoint: it is created off a throwaway branch
    /// and removed (dir + branch) when the stage or gate ends. A repo-less run has no checkout to
    /// protect, so it returns None (reviewers run in the project cwd, which is the
    /// workspace; `assert_isolated_cwd` is a no-op there).
    ///
    /// Both the dir and the throwaway branch derive DETERMINISTICALLY from the stage id
    /// AND `attempt` (Gap 12, spec 06): the attempt the caller's step or call opened at,
    /// seeded from the prior log, so its later rounds review in the same tree. No
    /// per-process UUID: a resumed review step recomputes the same path and reclaims it
    /// instead of leaking a fresh worktree each process.
    fn review_only_worktree(
        &self,
        st: &Stage,
        attempt: u32,
    ) -> Result<Option<Box<dyn UnitTree>>, Error> {
        if self.deps.repo.is_empty() {
            return Ok(None);
        }
        let scratch = self.scratch_root();
        // A throwaway branch (NOT the deterministic unit branch): this worktree carries no
        // durable checkpoint and may be written by an isolated re-planner, so its branch must
        // not collide with - or survive as - a unit's durable branch.
        let (dir, branch) = Throwaway::REVIEW.dir_and_branch(&scratch, &st.name, attempt);
        // A review worktree must reflect the CURRENT base HEAD. Since it carries no durable
        // work, DISCARD any deterministic leftover (a crashed prior review step left the
        // branch+dir pinned at a now-STALE HEAD) before creating, so we recreate off the
        // current HEAD rather than ADOPT the stale checkout and review stale code
        // (adv-u4det-review-adopt-staleness). This is the opposite of the unit worktree,
        // whose durable branch is exactly what `create` reuses.
        git_step(
            self.deps
                .trees
                .discard(&self.deps.repo, &dir, &branch, &scratch),
        )?;
        let wt = git_step(
            self.deps
                .trees
                .create(&self.deps.repo, &dir, &branch, &scratch),
        )?;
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
}

/// Hold a proposed unit behind `hold`, the stage that lets the fan-out start: the plan-critique
/// gate (spec 10 done-when 1), or the planner's stage where the workflow wires no gate (spec
/// 318). A PLANNER-proposed unit's `needs` name only sibling unit ids, never that stage, so
/// without this hold it would be scheduled the moment `plan` integrates - fanning out a
/// decomposition three reviews may reject - or, with no gate, beside a planner still at work.
/// Append `hold` (idempotently - never twice, and never to that stage itself) so
/// `ready_stages` holds the unit until it INTEGRATES. The ONE hold authority shared by
/// `harvest_proposed`'s add path and its same-id fold path (spec 31), so a refined re-emit
/// stays held exactly as its first proposal was.
fn with_gate_hold(mut needs: Vec<String>, id: &str, hold: Option<&String>) -> Vec<String> {
    if let Some(stage) = hold {
        if id != stage && !needs.contains(stage) {
            needs.push(stage.clone());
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

/// [`review_evidence`] of a unit's own review, with `settled`, the reviewers whose meeting settled the
/// unit with no adjudicator called (spec 234), under [`accounts::EVIDENCE_SETTLED`] where there are any.
fn unit_review_evidence(reason: &str, settled: &str) -> BTreeMap<String, String> {
    let mut m = review_evidence(reason);
    if !settled.is_empty() {
        m.insert(accounts::EVIDENCE_SETTLED.to_string(), settled.to_string());
    }
    m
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
/// attempt). Where an isolated re-planner worked before the round, `leavings` is what it is told of
/// the file changes made there: each lesson on them, or, with none, that they do not land
/// ([`REPLAN_FILES_DO_NOT_LAND`]). The same prompt feeds the adversary (which appends the
/// review_protocol and emits findings) and the adjudicator (whose stdout verdict gates the
/// fan-out).
fn build_dag_critique_prompt(
    stages: &BTreeMap<String, Stage>,
    radii: &[(String, Vec<String>)],
    overlap: &DagOverlap,
    serialized: bool,
    prior_reason: &str,
    revised: bool,
    leavings: Option<&[String]>,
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
    if let Some(lessons) = leavings {
        let told = if lessons.is_empty() {
            REPLAN_FILES_DO_NOT_LAND.to_string()
        } else {
            lessons.join("\n\n")
        };
        b.push_str(&format!("{told}\n\n"));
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

/// How many characters of one lesson on a re-planner's file changes the plan critique is handed.
const DAG_LEAVINGS_CHARS: usize = 16 * 1024;

/// Rule 6's overlap over the critiqued units' blast radii, as the plan critique shows it: how many
/// units hold each file, the files so many units hold that they stand once in one common row, the
/// pairs that share a file and run side by side, and the proposed units with no file, whose
/// overlap is unknown.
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
    /// The proposed units with no file grounded, in the radii's order; a check-in is not one.
    ungrounded: Vec<String>,
    /// The pairs `(a, other, shared)` that share a file and that no `needs` orders, directly or
    /// through other units, each `shared` holding the files it shares outside `common`; the pairs
    /// sharing the most such files come first, so a budget elides those sharing the fewest.
    pairs: Vec<(String, String, Vec<String>)>,
}

impl DagOverlap {
    /// The overlap of the units of `stages` whose blast radii are `radii`. `authored`, the
    /// workflow as authored, says which of them is a check-in ([`is_check_in`]): no planner
    /// proposes one, so it is never named as a unit with no file.
    fn new(
        stages: &BTreeMap<String, Stage>,
        authored: &BTreeMap<String, Stage>,
        radii: &[(String, Vec<String>)],
    ) -> Self {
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
        let ungrounded = radii
            .iter()
            .filter(|(name, files)| files.is_empty() && !is_check_in(&stages[name], authored))
            .map(|(name, _)| format!("`{name}`"))
            .collect();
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
            ungrounded,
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

    /// The overlap block. When no two units share a file it is [`DAG_OVERLAP_DISJOINT`], or
    /// [`DAG_OVERLAP_UNKNOWN`] alone when any proposed unit has no file. Otherwise it is
    /// [`DAG_OVERLAP_ORDERED`] when `needs` orders every pair that does, else its header, which
    /// says the listed pairs are serialized only when `serialized`, the common row when any file
    /// is common, and one row per side-by-side pair, the pairs that do not fit `budget_bytes`
    /// counted in one row; either of these is followed by [`DAG_OVERLAP_UNKNOWN`] when any
    /// proposed unit has no file. Also whether it left any file or pair out.
    fn block(&self, serialized: bool, budget_bytes: usize) -> (String, bool) {
        let unknown = if self.ungrounded.is_empty() {
            String::new()
        } else {
            fill(
                DAG_OVERLAP_UNKNOWN,
                &[("units", &self.ungrounded.join(", "))],
            )
        };
        if !self.shares {
            let block = if unknown.is_empty() {
                DAG_OVERLAP_DISJOINT.to_string()
            } else {
                unknown
            };
            return (block, false);
        }
        if self.pairs.is_empty() {
            return (format!("{DAG_OVERLAP_ORDERED}{unknown}"), false);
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
        let room = budget_bytes
            .saturating_sub(b.len() + elided_row(self.pairs.len()).len() + unknown.len());
        let kept = within_budget(rows, usize::MAX, room, |(row, _)| row.len());
        let elided = self.pairs.len() - kept.len();
        for (row, capped) in &kept {
            left_out |= capped;
            b.push_str(row);
        }
        if elided > 0 {
            b.push_str(&elided_row(elided));
        }
        b.push_str(&unknown);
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

/// The lead of a re-plan's prompt, ahead of the planner's own prompt: the plan
/// critique's rejection `feedback` ([`REPLAN_LEAD`]), then, for a re-planner working
/// `in_review_tree`, that its file changes do not land ([`REPLAN_FILES_DO_NOT_LAND`]), then how the
/// re-plan's ids refine or replace the units an earlier pass proposed ([`REPLAN_ID_CONTRACT`]).
fn re_plan_lead(feedback: &str, in_review_tree: bool) -> String {
    let mut lead = fill(REPLAN_LEAD, &[("feedback", feedback.trim())]);
    if in_review_tree {
        lead.push_str(&format!("{REPLAN_FILES_DO_NOT_LAND} "));
    }
    lead + REPLAN_ID_CONTRACT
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
/// `carries_cache` is whether the reviewer's spawn environment carries a build cache
/// ([`reviewer_carries_build_cache`]); the protocol ends with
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
/// [`REVIEWER_BUILD_CACHE`] when `carries_cache` - the spawn's environment carries a build cache
/// ([`reviewer_carries_build_cache`]).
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

/// What a check-in's adjudicator is told after its [`adjudicator_contract`]: that a wrong closing
/// account blocks and, where it is `alone`, no other reviewer having gone before it in its round,
/// what it checks by itself.
fn check_in_contract(alone: bool) -> String {
    let lone = if alone { CHECK_IN_ALONE } else { "" };
    format!("{CHECK_IN_ACCOUNT}{lone}")
}

/// The block the check-in stage's first prompt carries when the run's review upheld any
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

/// The block a check-in's writer reads when a gate it started with was red (spec 310): each such gate
/// of `st`, in the order the stage names them, with what its latest run before the writer found, as
/// `events` record it. Empty when none was red, so the writer's prompt is then unchanged.
fn red_gates_block(events: &[Event], st: &Stage) -> String {
    let latest: BTreeMap<String, GateVerdictData> =
        unit_gate_runs(events, &st.name, unit_of_first_gate_key)
            .map(|(_, _, verdict)| (verdict.gate.clone(), verdict))
            .collect();
    let red = st.gates.iter().filter_map(|gate| latest.get(gate));
    let rows: String = red
        .filter(|verdict| !verdict.pass)
        .map(|verdict| format!("- {}\n", gate_line(&verdict.gate, &verdict.evidence)))
        .collect();
    if rows.is_empty() {
        return rows;
    }
    format!("{RED_GATES_HEADER}{rows}{RED_GATES_CLOSING}")
}

/// A LATER REVIEW ROUND: an earlier round's reviewers last judged the unit at `base` and it was sent
/// back ([`round_delta_base`]), its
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
    /// Whether the unit is the run's check-in, which every item of a reject holds back, so a
    /// refusal of the closing account holds in every round.
    check_in: bool,
}

impl ReviewRound {
    /// Whether `item` holds the unit back on this round: any item of the run's check-in, else a
    /// correctness defect anywhere, or any finding whose path names a file of the delta this round
    /// reviewed ([`required_names`]). Every other item is the operator's.
    fn blocks(&self, item: &RequiredItem) -> bool {
        self.check_in
            || item.correctness
            || self
                .delta
                .iter()
                .any(|path| required_names(&item.path, path))
    }

    /// The block every review tier's prompt ends with on this round: what it reviews
    /// ([`Self::reviews`]) and the rule for what it finds outside the delta, which the check-in's
    /// holds back too.
    fn block(&self) -> String {
        let outside = if self.check_in {
            ROUND_CHECK_IN
        } else {
            ROUND_OUTSIDE_DELTA
        };
        self.reviews() + outside
    }

    /// What this round reviews: the delta, each path escaped ([`debug_escaped`]), and the REQUIRED
    /// list. All a meeting's seats and its decider are told of it (spec 234), since the rule on what
    /// lies outside the delta binds no meeting.
    fn reviews(&self) -> String {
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
        fill(ROUND_LEAD_IN, &[("base", &self.base), ("delta", &delta)]) + &required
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
/// `base` to `head`, the round-start sha the round judges, read from git when the round starts
/// ([`RunCtx::review_packet`]), and in a meeting as each seat is given it and again once the builder
/// changed the unit (spec 234), so no reviewer spends a read fetching it.
struct ReviewPacket {
    /// Where the commits and the hunks start: on a first round the unit's fork point, on a later one the
    /// commit that the reviewers of the round that sent the unit back were last asked on.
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
/// its whole assignment, so the criterion it owns - what the unit must deliver - is stated in the
/// prompt itself rather than left for the worker to infer from the grounding context. Empty for
/// the producer/planner (its refine protocol already lists every criterion) and for a stage that
/// owns no criterion (a plan-critique gate or conflict-resolution spawn), whose prompts are
/// unchanged.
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
    // An entry too long for the whole section leaves out itself alone, not what ranks behind it.
    let entries = candidates.iter().map(|&n| (n, line(n)));
    let slice = within_budget(
        entries.filter(|(_, entry)| entry.len() <= budget_bytes),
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

/// The branch of lane `lane` of the group that builds `unit`.
fn lane_branch(unit: &str, lane: u32) -> String {
    worktree::lane_name(&unit_branch(unit), lane)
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
        crate::spawn::UNIT_WORKTREE_PREFIX,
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
/// ones that could drift apart): the LAST `RunStarted` in `events`, stemmed
/// through [`ledger::spec_stem`] (the same authority [`pr_head_branch`] uses). The conductor's
/// callers hand it the records of the run they drive alone ([`crate::run::live::records_of`]), since
/// the last start on the record may be another clone's. [`current_run_item`] maps it to that
/// run's item, for the run-start orphan sweep and `rigger reset --runs`' close of that run's
/// hand-landed units, each over the clone's own run's records, and for a reporting
/// surface, which reads it whether or not that run is done, to name the run's branch and to judge
/// whether its work is merged (spec 206). Empty (never
/// `None`) on a store with no `RunStarted` at all (a legacy pre-spec-82 log, or a bare
/// unit test), so every comparison against it degrades to "always equal" there rather
/// than refusing every match.
pub fn current_run_spec(events: &[Event]) -> String {
    ledger::spec_stem(&crate::run::current_run_spec_path(events))
}

/// The current run's item branch: [`ledger::item_branch`] of its [`current_run_spec`].
pub fn current_run_item(events: &[Event]) -> String {
    ledger::item_branch(&current_run_spec(events))
}

/// The MOST RECENT prior unit, OF THE SAME SPEC, that served `criterion_id` and either
/// never reached [`ledger::TYPE_UNIT_INTEGRATED`] or had that integration later REVERTED
/// by a compensation (spec 88, ADOPTION KEYS ON THE CRITERION - decided; round 3 fix for
/// `adv-u88c2-r2-criterion-id-unscoped-crosses-specs` and
/// `adv-u88c2-r2-exclusion-set-permanent-blocks-a-genuine-redo-after-integration`; its
/// tie-break: two prior units sharing a criterion, a replanned run, resolve to the most
/// recent tip).
///
/// `events` are every run's and `own` those of the run driven ([`crate::run::live::records_of`]),
/// borrowed or owned as [`crate::run::current_run`] hands them back.
///
/// SPEC-SCOPED (round 3, criterion-id-unscoped-crosses-specs): a candidate counts only when
/// its own run's spec is `this_unit`'s, the one `own` started on, for the reason
/// [`criterion_history`] gives.
///
/// OF THIS CLONE (spec 215): a unit's branch stands in the clone that started it, so this clone's
/// attempts alone are looked at ([`is_of_this_clone`]). Another clone's landing of the criterion on
/// this run's branch settles it too, which the caller asks first
/// ([`RunCtx::landing_on_run_branch`]).
///
/// The candidate is the most recent of those starts [`criterion_history`] walks for this criterion under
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
fn prior_criterion_unit(
    events: &[Event],
    own: impl AsRef<[Event]>,
    criterion_id: &str,
    this_unit: &str,
) -> Option<String> {
    let own = own.as_ref();
    if criterion_id.is_empty() {
        return None;
    }
    let history = criterion_history(
        with_their_runs(events),
        criterion_id,
        &current_run_spec(own),
    );
    let candidate = history
        .starts
        .iter()
        .rfind(|start| start.unit != this_unit && is_of_this_clone(start.event, own))?;
    history
        .landed(candidate)
        .is_none()
        .then(|| candidate.unit.clone())
}

/// Whether `record` may be of the clone the run whose records are `own` was started from
/// ([`crate::run::stamp::is_from`]): every record is where that run's start names no clone, as one
/// from before the stamps does not.
fn is_of_this_clone(record: &Event, own: &[Event]) -> bool {
    this_clone(own).is_none_or(|clone| crate::run::stamp::is_from(record, clone))
}

/// The clone the run whose records are `own` was started from, `None` where its start names none.
fn this_clone(own: &[Event]) -> Option<(&str, &str)> {
    crate::run::current_run_start(own).and_then(crate::run::stamp::clone_of)
}

/// Each of `events` with the id of the run it belongs to ([`crate::run::live::run_of_each`]) and the
/// stemmed spec ([`ledger::spec_stem`]) that run's start recorded, wherever the records of other
/// runs stand between them: both empty for a record of no run.
fn with_their_runs(events: &[Event]) -> impl Iterator<Item = (&Event, String, String)> {
    let mut specs: HashMap<String, String> = HashMap::new();
    let of_each = events.iter().zip(crate::run::live::run_of_each(events));
    of_each.map(move |(e, run)| {
        if e.type_ == crate::run::TYPE_RUN_STARTED {
            if let Some(start) = e.decode::<crate::run::RunStarted>() {
                specs.insert(start.run, ledger::spec_stem(&start.spec));
            }
        }
        let run = run.unwrap_or_default();
        let spec = specs.get(&run).cloned().unwrap_or_default();
        (e, run, spec)
    })
}

/// One criterion's lifecycle under one spec, across every run [`criterion_history`] folds: the
/// ONE fold both [`prior_criterion_unit`] (which abandoned attempt a fresh unit adopts) and
/// [`criterion_landings`] (which earlier runs already landed the criterion) read, so the
/// two can never disagree on which attempts integrated.
struct CriterionHistory<'e> {
    /// Every `UnitStarted` that served the criterion under the target spec, in log order.
    starts: Vec<CriterionStart<'e>>,
    /// The units, each as `(run id, unit id)`, whose integration of the criterion under the target
    /// spec stands - integrated, and not reverted by a compensation since - each with the commit it
    /// put on its run branch ([`landing::integrated`]).
    standing: HashMap<(String, String), String>,
}

/// One start of a [`CriterionHistory`]: the unit, the run it belongs to and the record itself.
struct CriterionStart<'e> {
    unit: String,
    run: String,
    event: &'e Event,
}

impl CriterionHistory<'_> {
    /// The commit `start`'s unit put on its run branch in that run, `None` where its integration
    /// does not stand.
    fn landed(&self, start: &CriterionStart) -> Option<&String> {
        self.standing.get(&(start.run.clone(), start.unit.clone()))
    }
}

/// The unit `e` names, or `None` where it names none.
fn named_unit(e: &Event) -> Option<StartedCriterionProbe> {
    e.decode::<StartedCriterionProbe>()
        .filter(|unit| !unit.id.is_empty())
}

/// The [`CriterionHistory`] of `criterion_id` under `target_spec` (a spec stem,
/// [`current_run_spec`]'s shape): a single forward fold over `events` in LOG order, each with the
/// run it belongs to and that run's spec ([`with_their_runs`]).
///
/// A start counts only when its OWN `criterion_id` matches AND its run's spec is the target spec
/// (SPEC-SCOPED, round 3,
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
/// recently walked `UnitStarted` in their own run - a unit cannot integrate before it starts, so its
/// start always
/// precedes its integrate in the log, however many resumed processes wrote the two. An integrate
/// makes the id standing when that start served this criterion under the target spec, and a
/// compensation clears it again; a planner id carries no cross-run uniqueness guarantee, so an
/// integrate of the SAME id for a DIFFERENT criterion or spec never masks this criterion's
/// attempt. An ORDINARY remediation `UnitFailed` touches nothing.
fn criterion_history<'e>(
    events: impl Iterator<Item = (&'e Event, String, String)>,
    criterion_id: &str,
    target_spec: &str,
) -> CriterionHistory<'e> {
    let mut history = CriterionHistory {
        starts: Vec::new(),
        standing: HashMap::new(),
    };
    // Whether the most recently walked start of each run's unit served this criterion under the
    // target spec.
    let mut serves: HashMap<(String, String), bool> = HashMap::new();
    for (e, run, spec) in events {
        match e.type_.as_str() {
            ledger::TYPE_UNIT_STARTED => {
                if let Some(u) = named_unit(e) {
                    let served = u.criterion_id == criterion_id && spec == target_spec;
                    if served {
                        history.starts.push(CriterionStart {
                            unit: u.id.clone(),
                            run: run.clone(),
                            event: e,
                        });
                    }
                    serves.insert((run, u.id), served);
                }
            }
            ledger::TYPE_UNIT_INTEGRATED => {
                if let Some((unit, commit)) = landing::integrated(e) {
                    let of = (run, unit);
                    if serves.get(&of) == Some(&true) {
                        history.standing.insert(of, commit);
                    }
                }
            }
            _ => {
                let of = landing::taken_back(e).map(|id| (run, id));
                if let Some(of) = of.filter(|of| serves.get(of) == Some(&true)) {
                    history.standing.remove(&of);
                }
            }
        }
    }
    history
}

/// An earlier run's landing of a criterion ([`criterion_landings`]).
struct LandedCriterion {
    /// The attempt's most recent unit, the one a new unit's `landed_from` names.
    unit: String,
    /// The run that attempt ran in.
    run: String,
    /// The commit each unit of the attempt put on its run branch, in start order, so the last
    /// is `unit`'s.
    commits: Vec<String>,
}

/// The landings of `criterion_id` by EARLIER runs of this run's spec that `this_unit` may rest on,
/// newest first: it reaches Integrated with no spawn ([`RunCtx::land_if_landed`]) on the first whose
/// commits are on this run's branch ([`on_run_branch`]), and with none it takes the full lifecycle.
///
/// `events` are every run's lifecycle events ([`crate::run::read::ADOPTION_TYPES`]) and `own` those of
/// the run driven ([`crate::run::live::records_of`]); only the records of the OTHER runs are folded
/// ([`criterion_history`]) - never the whole
/// stream minus `this_unit` by id: a planner mints the same slug for the same criterion text in
/// every run, so excluding by id would hide the very integrate this looks for.
///
/// EACH CLONE'S LATEST ATTEMPT DECIDES FOR IT (spec 215), as this clone's does for
/// [`prior_criterion_unit`]: a clone's latest attempt is the run of its most recent start that served
/// the criterion under this spec, and no attempt of another clone's decides over it, since each lands
/// on its own run branch. An attempt that names no clone, as one from before the stamps, counts as
/// this clone's, and one that starts after another clone's attempt decides over that too. An attempt is
/// a landing only when every unit of it (each part of a split) stands integrated - one a
/// compensation reverted, or one that never integrated, leaves it open. The unit named is that
/// attempt's most recent start, beside the commit of every unit of the attempt.
///
/// Never landed: an empty `criterion_id` (the plan, plan-critique and check-in stages), an empty
/// spec identity (a run that recorded no spec cannot be shown to be the same spec), and a unit
/// that already started in the current run (it is on its own path).
fn criterion_landings(
    events: &[Event],
    own: &[Event],
    criterion_id: &str,
    this_unit: &str,
) -> Vec<LandedCriterion> {
    let spec = current_run_spec(own);
    if criterion_id.is_empty() || spec.is_empty() {
        return Vec::new();
    }
    let started_here = own.iter().any(|e| {
        e.type_ == ledger::TYPE_UNIT_STARTED
            && serde_json::from_slice::<StartedCriterionProbe>(&e.data)
                .is_ok_and(|u| u.id == this_unit)
    });
    if started_here {
        return Vec::new();
    }
    let this_run = crate::run::current_run_id(own).unwrap_or_default();
    let others = with_their_runs(events).filter(|(_, run, _)| *run != this_run);
    let history = criterion_history(others, criterion_id, &spec);
    // Whether a later start is of the clone `start` is of, whose latest attempt is then not `start`'s.
    let superseded = |start: &CriterionStart, later: &[CriterionStart]| {
        let clone = crate::run::stamp::clone_of(start.event).or(this_clone(own));
        let of_it = |e: &Event| clone.is_none_or(|clone| crate::run::stamp::is_from(e, clone));
        later.iter().any(|later| of_it(later.event))
    };
    let starts = history.starts.iter().enumerate().rev();
    starts
        .filter(|(at, start)| !superseded(start, &history.starts[at + 1..]))
        .filter_map(|(_, latest)| {
            let attempt = history.starts.iter().filter(|s| s.run == latest.run);
            let commits = attempt
                .map(|start| history.landed(start).cloned())
                .collect::<Option<Vec<String>>>()?;
            Some(LandedCriterion {
                unit: latest.unit.clone(),
                run: latest.run.clone(),
                commits,
            })
        })
        .collect()
}

/// Whether every one of `commits` is in the history of the branch checked out in `repo`: the run
/// branch every integrate lands on ([`Worktree::land`]) and every compensation reverts on. The
/// log alone never lands a criterion, since a run branch deleted, recreated or reset after the
/// earlier run no longer holds its work. `false` with no repository, with no commit, and for an
/// empty commit or one git cannot place in that history ([`worktree::is_ancestor`]), so a unit
/// with nothing to check is built again: the guard only ever errs toward a rebuild.
fn on_run_branch(trees: &dyn History, repo: &str, commits: &[String]) -> bool {
    !repo.is_empty()
        && !commits.is_empty()
        && commits.iter().all(|commit| {
            !commit.is_empty() && trees.in_history(repo, commit, "HEAD").unwrap_or(false)
        })
}

/// The `(criterion_id, spec)` THIS BARE unit id's branch was most recently started under,
/// anywhere in `events`, those of the clone whose branch it is (spec 88 round 6, closing the
/// PRIMARY BLOCKER round 5 left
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
/// `None` when this bare id has never started before anywhere in them - nothing to
/// compare against, so the caller preserves the historical behavior (every call site
/// already checks `branch_exists` first, so a `None` here only ever arises for a branch
/// with no recorded provenance at all, e.g. a pre-spec-88 legacy branch - never touched,
/// exactly as before this feature existed).
fn branch_owner(events: &[Event], unit_id: &str) -> Option<(String, String)> {
    last_start(events, |u| u.id == unit_id).map(|start| (start.criterion_id, start.spec))
}

/// The run id and stemmed spec ([`ledger::spec_stem`]) of the last unit start in `events` that
/// recorded `branch` (a start that recorded none counts as recording its id's [`unit_branch`]),
/// or `None` when no start did. The run id is empty for a start of no run. A branch stands in one
/// clone, so a caller hands it that clone's records ([`crate::run::stamp::is_from`]).
pub fn branch_start(events: &[Event], branch: &str) -> Option<(String, String)> {
    last_start(events, |u| match u.branch.as_str() {
        "" => unit_branch(&u.id) == branch,
        recorded => recorded == branch,
    })
    .map(|start| (start.run, start.spec))
}

/// A unit start as [`last_start`] reads it: the criterion it served, and the id and stemmed spec of
/// the run it belongs to ([`with_their_runs`]).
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
    with_their_runs(events)
        .filter(|(e, ..)| e.type_ == ledger::TYPE_UNIT_STARTED)
        .filter_map(|(e, run, spec)| {
            let started = serde_json::from_slice::<StartedCriterionProbe>(&e.data).ok()?;
            matches(&started).then_some(RecordedStart {
                criterion_id: started.criterion_id,
                run,
                spec,
            })
        })
        .last()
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

/// The sha the review round of this EXACT `(unit, attempt)` judges, if its mark is on record: the one
/// its LAST [`STATUS_REVIEW_ROUND_START`] mark carries, which [`RunCtx::review_round_start_sha`]
/// stamped the FIRST time `review_unit` was entered there (spec 103, criterion 6, round 3), or the
/// unit's builder's last change in its meeting that every gate is green on (spec 234). `None` when
/// this exact `(unit, attempt)` was never stamped.
fn recorded_review_round_start_sha(events: &[Event], unit: &str, attempt: u32) -> Option<String> {
    let (_, mark) = last_mark(events, unit, attempt, &[STATUS_REVIEW_ROUND_START])?;
    mark.meta.get(META_WORKTREE_SHA).cloned()
}

/// The mark in force of those `unit` recorded at `attempt` with one of `statuses`, beside its status: the
/// last of them.
fn last_mark<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
    statuses: &'a [&'a str],
) -> Option<(&'a str, &'a Event)> {
    let marks = unit_status_marks(events, unit, statuses);
    let of_it = marks.filter(|(_, at, _)| *at == u64::from(attempt));
    of_it.last().map(|(status, _, mark)| (status, mark))
}

/// The session `role`'s latest spawn on `unit` at an attempt before `attempt` ran as, read
/// from its [`STATUS_SPAWN_SESSION`] mark, or of a turn of a meeting (spec 234) from the turn's result,
/// since the mark of a session kept open is recorded only once it ends, which one its driver died with
/// never does; `None` when no such spawn recorded one. Only a
/// spawn recorded at `dir`, its unit tree or empty for none, counts: a session is the persona's
/// memory of one tree, so one
/// that ran elsewhere (a speculation lane's worktree, a worktree since reclaimed) is never
/// continued here - Claude Code would resume it from any cwd, so the check is this one.
fn recorded_session(
    events: &[Event],
    unit: &str,
    role: &str,
    attempt: u32,
    dir: &str,
) -> Option<String> {
    let marks = unit_status_marks(events, unit, &[STATUS_SPAWN_SESSION]).filter(|(_, _, e)| {
        serde_json::from_slice::<Value>(&e.data)
            .is_ok_and(|v| v.get("dir").and_then(Value::as_str) == Some(dir))
            && (e.meta.get(META_SPAWN)).is_some_and(|id| spawn::spawn_role(id) == role)
    });
    let marks =
        marks.map(|(_, stamped, e)| (stamped, e.position, e.meta.get(META_SESSION_ID).cloned()));
    let of_a_turn = |e: &Event| {
        let result =
            (e.type_ == spawn::TYPE_SPAWN_RESULT).then(|| e.decode::<spawn::SpawnResult>())??;
        let id = &*result.id;
        let is_its = spawn::turn_of(id).is_some()
            && spawn::unit_of(id) == Some(unit)
            && spawn::spawn_role(id) == role
            && spawn::recorded_request_lenient(events, id).is_some_and(|asked| asked.dir == dir);
        let session = Some(result.meta_str(spawn::META_SESSION_ID)).filter(|id| !id.is_empty())?;
        is_its.then(|| (u64::from(spawn::attempt_of(id)), e.position, Some(session)))
    };
    // The latest attempt wins, and within it the LAST record in log order: a `~retry{n}` respawn's mark
    // follows the round's first spawn's, and the respawn - not the degenerate or verdict-less spawn
    // before it - produced the output the round was judged on, so its session is the one to continue.
    let ran_as = marks.chain(events.iter().filter_map(of_a_turn));
    let earlier = ran_as.filter(|(stamped, ..)| *stamped < u64::from(attempt));
    earlier.max_by_key(|(stamped, at, _)| (*stamped, *at))?.2
}

/// The base of `unit`'s ROUND DELTA at `attempt` (see [`RunCtx::round_delta`]): the commit the
/// reviewers of its latest review round at an EARLIER attempt were last asked on
/// ([`prior_review_round`]) - the round whose
/// verdict sent the unit back to build again. `None` when no review round judged the unit
/// before `attempt`, or the latest one recorded no sha (a repo-less unit).
fn round_delta_base(events: &[Event], unit: &str, attempt: u32) -> Option<String> {
    prior_review_round(events, unit, attempt)
        .map(|(_, sha, _)| sha)
        .filter(|sha| !sha.is_empty())
}

/// The latest review round that judged `unit` at an attempt before `attempt` - the round whose
/// verdict sent the unit back to build again - as the [`review_round_starts`] entry its reviewers were last
/// asked on: the round's one mark, or in a meeting (spec 234) the last before the last turn a reviewer was
/// asked for. What the builder changed there once they had no ask left is then in the next round's delta,
/// though the meeting's decider ruled on it ([`recorded_review_round_start_sha`]). A round from
/// before the unit's latest attempt that followed an answer ([`ledger::STATUS_ANSWERED`]) sent it
/// back to none: an answer may make right work wrong, so the review after it is a first one.
fn prior_review_round<'a>(
    events: &'a [Event],
    unit: &'a str,
    attempt: u32,
) -> Option<(u64, String, &'a Event)> {
    let answered = unit_status_marks(events, unit, &[ledger::STATUS_ANSWERED])
        .map(|(_, given, _)| given)
        .max()
        .unwrap_or(0);
    let rounds = review_round_starts(events, unit).map(|(stamped, _, _)| stamped);
    let earlier = rounds.filter(|stamped| (answered..u64::from(attempt)).contains(stamped));
    let at = earlier.max()?;
    let round = u32::try_from(at).ok()?;
    let turns = turns_of_the_meeting(events, unit, round);
    let of_a_reviewer = turns.filter(|(id, _)| spawn::spawn_role(id) != ROLE_IMPLEMENTER);
    let asked = of_a_reviewer.map(|(_, asked)| asked).last();
    let until = asked.map_or(events.len(), |asked| {
        events.partition_point(|e| e.position < asked)
    });
    let (_, mark) = last_mark(&events[..until], unit, round, &[STATUS_REVIEW_ROUND_START])?;
    Some((at, mark.meta.get(META_WORKTREE_SHA).cloned()?, mark))
}

/// The earlier review round a later `round` of `unit` at `attempt` reviews from, as its attempt
/// and the mark its reviewers were last asked on: the [`prior_review_round`], when that mark's sha is
/// `round`'s base.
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
        .and_then(|v| {
            v["evidence"][STATUS_REVIEW_TIER]
                .as_str()
                .map(str::to_string)
        })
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
/// the review round's `delta` (the `base` its reviewers last judged it at and the paths changed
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

/// The ask for the account the writer of the piece `unit` owes with its work (spec 218), ahead of
/// [`author_handover`] in the prompt and the resumed task of its single-lane implementer and of each
/// speculation lane's. One with a tree of its own (`has_tree`) is shown the answers it owes with it
/// ([`account_files`](answers::account_files)). [`RunCtx::handover_miss`] reads the account it asks for off
/// the run's log.
fn author_account(unit: &str, has_tree: bool) -> String {
    let slots = [
        ("shape", ACCOUNT_SHAPE),
        ("unit", &*debug_escaped(unit)),
        ("files", &answers::account_files(has_tree)),
    ];
    fill(AUTHOR_ACCOUNT, &slots)
}

/// The ask for the closing account the check-in of the run `run` owes with its work (spec 218), which
/// stands where [`author_account`] does for a piece's writer.
fn closing_account(run: &str, has_tree: bool) -> String {
    let slots = [
        ("shape", CLOSING_SHAPE),
        ("run", &*debug_escaped(run)),
        ("files", &answers::account_files(has_tree)),
    ];
    fill(CLOSING_ACCOUNT, &slots)
}

/// What the check-in and its reviewers are given of the run its closing account is of (spec 218): the
/// `criteria` it set out to meet and each of the `pieces` of its plan, with what it serves, whether it
/// landed and its writer's account of it.
fn run_plan_block(criteria: &[String], pieces: &[accounts::Planned]) -> String {
    let asked: String = match criteria {
        [] => format!("{PLAN_NO_CRITERIA}\n"),
        _ => (criteria.iter())
            .map(|criterion| format!("- {}\n", normalize_ws(criterion)))
            .collect(),
    };
    let piece = |piece: &accounts::Planned| {
        let account = match &piece.account {
            None => RUN_PLAN_NO_ACCOUNT.to_string(),
            Some(account) => fill(
                RUN_PLAN_ACCOUNT,
                &[
                    ("summary", &normalize_ws(&account.summary)),
                    ("not_done", &review::not_done(account)),
                ],
            ),
        };
        let slots = [
            ("unit", &*piece.unit),
            ("serves", &normalize_ws(&piece.serves)),
            ("stands", if piece.landed { "landed" } else { "not landed" }),
            ("account", &account),
        ];
        fill(RUN_PLAN_PIECE, &slots)
    };
    let pieces: String = pieces.iter().map(piece).collect();
    fill(RUN_PLAN, &[("criteria", &asked), ("pieces", &pieces)])
}

/// The handover contract that closes the prompt and the resumed task the conductor writes every
/// author spawn: the single-lane implementer that is not a producer, each speculation lane's
/// implementer and the test author. At the launch the operator's decisions on the run's spec, in the
/// prompt alone, and the questions already asked about it follow it
/// ([`AskedDriver`](crate::asked::AskedDriver)).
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

/// The account a writer owes with its work (spec 218), by what it is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AccountOf {
    /// Its own piece.
    Piece,
    /// The whole run, which the check-in closes.
    Run,
}

impl AccountOf {
    /// How the ask for one shows it, by which a prompt that asked is told from one that did not.
    fn shape(self) -> &'static str {
        match self {
            AccountOf::Piece => ACCOUNT_SHAPE,
            AccountOf::Run => CLOSING_SHAPE,
        }
    }

    /// Whether the session `spawn` was asked for one ([`was_asked`]) and recorded none, by the `events` of
    /// its run.
    fn is_missing(self, events: &[Event], spawn: &str) -> bool {
        let told = match self {
            AccountOf::Piece => accounts::account_of(events, spawn).is_some(),
            AccountOf::Run => accounts::closing_of(events, spawn).is_some(),
        };
        was_asked(events, spawn, self.shape()) && !told
    }

    /// What the newest one the session `spawn` recorded answers about files (spec 221), by the `events` of
    /// its run; nothing where it recorded none.
    fn answers(self, events: &[Event], spawn: &str) -> Vec<accounts::Answer> {
        let files = match self {
            AccountOf::Piece => accounts::account_of(events, spawn).map(|told| told.files),
            AccountOf::Run => accounts::closing_of(events, spawn).map(|told| told.files),
        };
        files.unwrap_or_default()
    }

    /// What a hand-back without one lacks, as [`HandoverMiss::evidence`] names it.
    fn lacking(self) -> &'static str {
        match self {
            AccountOf::Piece => "no account of its piece",
            AccountOf::Run => "no closing account of the run",
        }
    }

    /// What the session that handed back without one is told first.
    fn missed(self) -> &'static str {
        match self {
            AccountOf::Piece => MISSED_ACCOUNT,
            AccountOf::Run => MISSED_CLOSING_ACCOUNT,
        }
    }
}

/// Whether the prompt of the session `spawn` asked for what `shape` opens in the data it shows, by the
/// `events` of its run. One is asked for nothing whose recorded prompt does not show it, launched before
/// any did, or whose result the log holds without its request.
fn was_asked(events: &[Event], spawn: &str, shape: &str) -> bool {
    match spawn::recorded_request_lenient(events, spawn) {
        Some(request) => request.prompt.contains(shape),
        None => !matches!(spawn::result_of(events, spawn), Ok(Some(_))),
    }
}

/// The last record of `events` where the spawn `id` is asked for and has no result: a session that runs
/// under that id from now on follows one that died before it handed anything back, and what that one said
/// up to here is not its own.
fn unanswered_at(events: &[Event], id: &str) -> Option<Position> {
    let asked = spawn::recorded_request_lenient(events, id).is_some();
    let died = asked && matches!(spawn::result_of(events, id), Ok(None));
    events.last().filter(|_| died).map(|last| last.position)
}

/// What a writer owes with its work: its account, and, where it has a `tree` of its own, an answer about
/// each file it leaves changed there (spec 221).
struct Owed<'w> {
    account: AccountOf,
    tree: Option<&'w dyn UnitTree>,
}

/// An author's hand-back, as [`RunCtx::handover_miss`] judges it.
struct HandBack<'h> {
    /// The author, as its arm names it.
    who: &'h str,
    /// The spawn it ran as.
    id: &'h str,
    result: &'h AgentResult,
    /// What it owes with its work, if anything.
    owes: Option<Owed<'h>>,
    /// The last record before it ran, where a session that died ran under `id` before it
    /// ([`unanswered_at`]).
    died: Option<Position>,
}

/// What a hand-back lacks: its [`AUTHOR_HANDOVER_LINE`], the account it owes, an answer that fits for each
/// of `files`, by path, or several of them. A record of one says what its writer is told, whatever its tree
/// holds by then ([`Missing::on`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Missing {
    line: bool,
    account: Option<AccountOf>,
    files: Vec<String>,
}

impl Missing {
    /// What is missing, as [`HandoverMiss::evidence`] names it.
    fn named(&self) -> String {
        let line = (self.line).then(|| format!("no {AUTHOR_HANDOVER_LINE} line"));
        let account = self.account.map(|of| of.lacking().to_string());
        let files = (!self.files.is_empty()).then(|| no_answer(&self.files));
        let missing: Vec<String> = [line, account, files].into_iter().flatten().collect();
        missing.join(" and ")
    }

    /// What the mark `event` says a hand-back lacked ([`MISSING`]), nothing where it says nothing of it, as
    /// an older rigger's does not.
    fn on(event: &Event) -> Missing {
        let mark = event.decode::<Value>().unwrap_or_default();
        serde_json::from_value(mark[MISSING].clone()).unwrap_or_default()
    }
}

/// The field of a mark that says what a hand-back lacked ([`Missing`]).
const MISSING: &str = "missing";

/// That a writer changed `files` and its account has no answer that fits for them, each named.
fn no_answer(files: &[String]) -> String {
    format!("no answer about what it changed in {}", escaped_list(files))
}

/// An author session whose work is not taken: it ended without handing it over, with no account it owes, or
/// with a file it changed left unanswered ([`RunCtx::handover_miss`]).
#[derive(Debug, Clone, PartialEq, Eq)]
struct HandoverMiss {
    /// The author, as its arm names it.
    who: String,
    /// The spawn that missed: the id its infra-retry mark names ([`META_SPAWN`]).
    id: String,
    /// What its hand-back lacked.
    missing: Missing,
    /// The result's last non-blank line, bounded ([`bounded_last_line`]).
    last_line: String,
    /// The tool calls the session was denied, from the run's recorded result for the spawn
    /// ([`spawn::META_PERMISSION_DENIALS`]); `None` when none was recorded.
    denials: Option<u64>,
}

impl HandoverMiss {
    /// What the miss failed with: the author, what is missing, the session's last line and its
    /// denial count, so an operator tells a refused tool call from a forgotten line, account or answer.
    fn evidence(&self) -> String {
        let denials = self
            .denials
            .map_or_else(|| "unknown".to_string(), |n| n.to_string());
        format!(
            "{}: the session ended without handing over ({}); its last line {:?}; permission \
             denials: {denials}",
            self.who,
            self.missing.named(),
            self.last_line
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

/// A missed handover a rerun follows ([`missed_handover`]).
struct Missed {
    /// The session that missed, empty when it recorded none: a rerun that cannot be continued,
    /// whose fresh prompt then says the tree holds that session's partial work.
    session: String,
    /// What its hand-back lacked, as the mark of the miss says.
    missing: Missing,
}

/// The missed handover `role`'s rerun at `attempt` of `unit` follows: `Some` when `unit`'s latest
/// infra-retry mark at `attempt` records a miss of a `role` spawn ([`META_SPAWN`]), with what it lacked;
/// `None` when the latest rerun at `attempt` was no miss of `role`'s.
fn missed_handover(events: &[Event], unit: &str, role: &str, attempt: u32) -> Option<Missed> {
    let (_, _, mark) = unit_status_marks(events, unit, &[STATUS_INFRA_RETRY])
        .filter(|(_, at, _)| *at == u64::from(attempt))
        .last()?;
    let missed = (mark.meta.get(META_SPAWN))
        .filter(|id| crate::spawn::spawn_role(id) == role)?
        .clone();
    Some(Missed {
        session: unit_status_marks(events, unit, &[STATUS_SPAWN_SESSION])
            .filter(|(_, _, e)| e.meta.get(META_SPAWN) == Some(&missed))
            .last()
            .and_then(|(_, _, e)| e.meta.get(META_SESSION_ID).cloned())
            .unwrap_or_default(),
        missing: Missing::on(mark),
    })
}

/// What an author rerun's fresh prompt says after a `missed` handover ([`missed_handover`]):
/// [`PRIOR_PARTIAL_WORK`], read when the session that missed cannot be continued, else nothing.
fn missed_handover_note(missed: Option<&Missed>) -> &'static str {
    if missed.is_some() {
        PRIOR_PARTIAL_WORK
    } else {
        ""
    }
}

/// `opts` continuing the author session that `missed` its handover, sent what it missed
/// ([`AccountOf::missed`], [`MISSED_ANSWERS`] or [`MISSED_HANDOVER`]), what it is told of each file it left
/// `silent` ([`RunCtx::silent_block`]) and the `handover` contract, the ask for its account included where
/// it owes one: the rerun finishes that session's work.
fn resume_missed(opts: SpawnOpts, missed: &Missed, silent: &str, handover: &str) -> SpawnOpts {
    let lacked = match missed.missing.account {
        Some(of) => of.missed(),
        None if !missed.missing.files.is_empty() => MISSED_ANSWERS,
        None => MISSED_HANDOVER,
    };
    SpawnOpts {
        resumed_from: missed.session.clone(),
        resume_task: format!("{lacked}{silent}{handover}"),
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

/// A THROWAWAY scratch worktree kind: it carries no durable checkpoint, may be written by an
/// isolated re-planner, and never survives its own stage, so its dir and branch derive
/// DETERMINISTICALLY from the owning id and attempt (no per-process uuid) - a resumed step
/// recomputes the same pair and reclaims it instead of leaking a fresh worktree each process.
/// The kind's two prefixes open their names.
#[derive(Clone, Copy)]
struct Throwaway {
    /// What its directory's name starts with.
    tree: &'static str,
    /// What its branch's name starts with.
    branches: &'static str,
}

impl Throwaway {
    /// The worktree a STANDALONE review stage's reviewers (spec 06), or the plan-critique gate's
    /// reviewers and isolated re-planner, run in, keyed by the stage id and the attempt the
    /// stage's step or the gate's call opened at, so its later rounds run in the same tree.
    /// [`RunCtx::review_only_worktree`] discards any leftover and recreates it off the current
    /// HEAD (never adopting a stale checkout); [`RunCtx::run_fan_out_stage`] and
    /// [`RunCtx::run_plan_critique_gate`] remove both the dir and its branch when the stage or
    /// gate ends; what a stopped or parked one leaves, [`worktree::remove_review_trees`] removes.
    /// Its branch is NOT a unit's durable `rigger/u/*` checkpoint, so it must never collide with,
    /// or survive as, a unit branch.
    const REVIEW: Throwaway = Throwaway {
        tree: spawn::REVIEW_TREE_PREFIX,
        branches: ledger::REVIEW_BRANCHES,
    };

    /// A unit's post-merge re-gate worktree (spec 12, unit 5 / spec 103, criterion 7), keyed by
    /// the unit id and the integrate attempt. The post-merge re-gate certifies the MERGED
    /// run-branch tree right before `UnitIntegrated` - running it in the operator's own checkout
    /// let a stray untracked file there change the verdict, and running it in the unit's own
    /// (already-landed-out-of) `rigger-wt-<slug>` dir would race whatever that worktree does
    /// next - so it gets its own scratch-rooted, throwaway location instead.
    /// [`RunCtx::gate_the_merge`] discards any leftover, points the branch at the exact
    /// landed sha via [`Worktree::create_branch_at`] (so the worktree checks out precisely the
    /// tree `UnitIntegrated` is about to certify) and removes both the instant its gate suite
    /// ends, pass or fail.
    const POSTMERGE: Throwaway = Throwaway {
        tree: "rigger-postmerge-",
        branches: "rigger/postmerge/",
    };

    /// The worktree dir `<scratch-root>/rigger-<kind>-<id-slug>-<attempt>` and its branch
    /// `rigger/<kind>/<id-slug>-<attempt>`.
    fn dir_and_branch(self, scratch_root: &str, id: &str, attempt: u32) -> (String, String) {
        let slug = format!("{}-{attempt}", sanitize_for_path(id));
        (
            format!("{scratch_root}/{}{slug}", self.tree),
            format!("{}{slug}", self.branches),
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

mod adoption;
mod answers;
mod attempts;
mod build_env;
pub(crate) use build_env::*;
mod events;
mod faults;
pub(crate) use faults::*;
mod gates;
use gates::{is_of_a_first_gate, unit_of_first_gate_key};
mod infra_retry;
mod lessons;
mod planning;
mod prompt_context;
mod review;
mod speculation;
mod wait;
use wait::{answer_moved, stopped_short, turn_over, Go, Step, ANSWER_LOOK};

#[cfg(test)]
mod tests;
