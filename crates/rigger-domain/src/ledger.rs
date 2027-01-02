//! The conductor's durable run state, projected from the event log: rebuildable
//! by replay, so a crashed or resumed run continues from the truth rather than
//! from conversation. Unknown event types are ignored, so the same log feeds both
//! this projection and the context graph.

use std::collections::{BTreeMap, BTreeSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::eventstore::{Event, Revision};
use crate::questions;
use crate::run::{
    RunHeld, RunReleased, HOLD_BY_CONDUCTOR, HOLD_BY_OPERATOR, TYPE_RUN_HELD, TYPE_RUN_RELEASED,
    TYPE_RUN_STARTED,
};
use crate::run_at::RunAtMap;
use crate::spawn::attempt_of;

/// Status of a unit of work, over its lifecycle
/// pending -> grounding -> red -> green -> verified -> reviewed -> integrated.
/// `failed` is TRANSIENT (the unit is mid-remediation and retries / resumes); the
/// terminal states are `integrated` (it landed) and `escalated` (it gave up at the
/// remediation bound).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Pending,
    Grounding,
    Red,
    Green,
    Verified,
    Reviewed,
    Integrated,
    Failed,
    Escalated,
}

impl Status {
    pub fn parse(s: &str) -> Option<Status> {
        Some(match s {
            "pending" => Status::Pending,
            "grounding" => Status::Grounding,
            "red" => Status::Red,
            "green" => Status::Green,
            "verified" => Status::Verified,
            "reviewed" => Status::Reviewed,
            "integrated" => Status::Integrated,
            "failed" => Status::Failed,
            "escalated" => Status::Escalated,
            _ => return None,
        })
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Grounding => "grounding",
            Status::Red => "red",
            Status::Green => "green",
            Status::Verified => "verified",
            Status::Reviewed => "reviewed",
            Status::Integrated => "integrated",
            Status::Failed => "failed",
            Status::Escalated => "escalated",
        }
    }
}

/// Unit is one unit of work in the run.
#[derive(Clone, Debug, Default)]
pub struct Unit {
    pub id: String,
    pub spec_criterion: String,
    pub depends_on: Vec<String>,
    pub status: Status,
    pub worktree: String,
    pub branch: String,
    /// red / green / verify / review summaries.
    pub evidence: BTreeMap<String, String>,
    /// How many attempts are counted against this unit, as its most recent `UnitFailed` recorded
    /// it: what every bound is held to, and what the words of a piece's state number it by. Not which
    /// attempt it is at ([`Self::at_attempt`]), which the console's Theater shows beside those words.
    pub attempts: u32,
    /// The number of the attempt this unit is at, which every record of that attempt is keyed by:
    /// one past the attempt its most recent `UnitFailed` ended, or the one its most recent answer
    /// gave it ([`STATUS_ANSWERED`]). Ahead of [`Self::attempts`] once an attempt was not counted.
    pub at_attempt: u32,
    /// The number of the attempt this unit's most recent answer gave it ([`STATUS_ANSWERED`]),
    /// which is never counted against it. `None` for a unit no answer set going.
    pub free_attempt: Option<u32>,
    /// Whether a drive was done with this unit, its work unmerged ([`STATUS_ENDED_UNMERGED`]), and no
    /// answer set it going since. A later start may have.
    pub ended_unmerged: bool,
    /// Whether this unit, a check-in, is in the checks it starts with, before its writer
    /// ([`STATUS_FIRST_CHECKS_START`]). A [`Status`] recorded since ends them as their own end does,
    /// and so does its failure, its hand-back or the answer it goes on with.
    pub first_checks: bool,
    pub commit: String,
    /// The most recent `UnitFailed`'s `cause` (spec 69, criterion 3: the cause wire) -
    /// the conductor's own closed-vocabulary tag (`reject`, `gate:<name>`,
    /// `integrate-conflict`, `git-refused`, `unanswered`, `infra:<kind>`) for WHY this attempt
    /// failed, stamped at the branch that failed it, never inferred downstream. Raw passthrough (mirrors
    /// `attempts`: each `UnitFailed` unconditionally overwrites it), so it always
    /// reflects the LATEST failure. Empty on a unit that has never failed, or on a
    /// cause-less prior event (additive, serde-defaulted) - readers default an empty
    /// cause to `"unknown"`, never this projection.
    pub cause: String,
    /// The most recent `UnitFailed`'s `max_retries`: the attempt bound the conductor escalates
    /// this unit at, as it resolved it for the unit's own stage when the attempt failed (the
    /// stage's own key, else `defaults.max_retries`, widened by a resume grant), stamped at the
    /// branch that failed it so a reader holding only the log and the run's defaults shows the
    /// same bound. Raw passthrough like `cause`; `0` on a unit that has never failed, or on a
    /// prior event that predates the field (additive, serde-defaulted), which a reader takes
    /// as unstamped and resolves from the run's defaults as before.
    pub max_retries: u32,
    /// The most recent `UnitFailed`'s gate evidence: the compact PASS/FAIL evidence of each
    /// gate that failed that attempt, as `<gate>: <evidence>`. With [`Unit::review_reason`]
    /// it is what the next attempt's prior-failure block is built from, carried in the log so
    /// a unit re-entering in a later process (an operator's `rigger resume-unit`, or any
    /// step that picks up a mid-remediation unit) is prompted with the failure it must fix.
    /// Raw passthrough like `cause`; empty when that failure was no gate's.
    pub gate_evidence: Vec<String>,
    /// The most recent `UnitFailed`'s refusal: git's message when git refused a step on the
    /// unit's own work, which no gate or review judged. Raw passthrough like `cause`; empty when
    /// that failure was no refusal.
    pub refusal: String,
    /// The files the most recent `UnitFailed` says the builder changed in the unit's meeting and never
    /// answered for (spec 221), by path. Raw passthrough like `cause`; empty when that failure was none
    /// of that.
    pub unanswered: Vec<String>,
    /// The most recent `UnitFailed`'s review reason: the adjudicator's rejection reasoning
    /// (its raw output) when review rejected that attempt, or the conductor's own refusal of
    /// a plan-stage commit. Raw passthrough like `cause`; empty when that failure was no
    /// rejection.
    pub review_reason: String,
    /// The most recent `UnitFailed`'s REQUIRED list: the review items the next attempt must
    /// fix, open until a review round rules on them. Raw passthrough like `cause`; empty
    /// when no review item is open.
    pub required: Vec<RequiredItem>,
    /// Spec 88, criterion 3 (ESCALATION RESUMES): the per-unit remediation ceiling an
    /// operator's `rigger resume-unit` grant raised past a prior escalation - the
    /// folded attempt count AT the moment of the LATEST `UnitResumed` fold, plus its
    /// `attempts_granted`. `0` for a unit that has never been resumed. The conductor's
    /// `max_retries_for` reads it to widen `safety::remediate`'s bound for exactly
    /// this unit; every other unit's remediation is unaffected. Left as-is (never
    /// cleared) once the unit re-escalates - the ceiling is already spent by then, so
    /// a stale value is harmless; only [`Unit::resumed`] (the display fact) clears.
    pub resume_bound: u32,
    /// Spec 88, criterion 3: the operator identity and grant size of the LATEST
    /// `UnitResumed`, for `rigger status` to name the grant ("resumed by operator (N
    /// attempt(s) granted)"). `None` for a unit that has never been resumed, and
    /// cleared back to `None` the moment the unit escalates again - "a second
    /// escalation after the grant is final again until the next resume" - so a stale
    /// banner never survives past the grant it described.
    pub resumed: Option<ResumeGrant>,
    /// The most recent `UnitEscalated`'s `reason` (spec 112, criterion 5): the halt text a
    /// plan-critique spec-defect stop records on the gate's escalation; empty on every other
    /// escalation, and on a record that predates the field (serde-defaulted), which reads as
    /// before. Raw passthrough like `cause` - each `UnitEscalated` overwrites it and a resume
    /// leaves it - so it is read through [`Unit::spec_defect_reason`], which holds it only while
    /// the unit stays escalated.
    pub escalation_reason: String,
    /// Every tree kept aside for this unit ([`Kept`]), as each `UnitFailed` recorded it, or the
    /// `UnitEscalated` of a unit handed back with a tree git refused that no attempt was charged
    /// for, accumulated in the order recorded, a repeat recorded once: unlike the
    /// failure's other specifics, a later failure never overwrites it, so the unit's integration
    /// removes every keep the unit made, one since set aside included, by its commit. Empty on a
    /// unit that kept nothing, and on a record that predates the field (serde-defaulted).
    pub keeps: Vec<Kept>,
    /// What this unit's rejects chose its agents to run at: each `UnitFailed`'s `run_at` laid
    /// over the ones before it ([`RunAtMap::lay_over`]). Like `keeps` it outlives the failure
    /// that recorded it: a later failure that states none leaves it, and so does every other
    /// event. Empty while no reject stated a choice, and on a record that predates the field
    /// (serde-defaulted).
    pub run_at: RunAtMap,
}

impl Unit {
    /// Fold the trees one record kept aside onto [`Self::keeps`], a repeat once.
    fn keep(&mut self, kept: Vec<Kept>) {
        for kept in kept {
            if !self.keeps.contains(&kept) {
                self.keeps.push(kept);
            }
        }
    }

    /// Whether an attempt of this unit has failed, one that is not counted included.
    pub fn has_failed(&self) -> bool {
        self.attempts > 0 || !self.cause.is_empty()
    }

    /// Whether the attempts counted against this unit are all it may have: its latest failure is
    /// stamped with the bound it escalates at, and they reach it and any an operator's grant raised
    /// since ([`Self::resume_bound`]).
    pub fn out_of_attempts(&self) -> bool {
        self.max_retries > 0 && self.attempts >= self.max_retries.max(self.resume_bound)
    }

    /// How many attempts are counted against this unit before the attempt numbered `number`, one it
    /// is at or comes to: those counted so far, and each from [`Self::at_attempt`] on but the one
    /// its answer gave it ([`Self::free_attempt`]).
    pub fn counted_before(&self, number: u32) -> u32 {
        let since = self.at_attempt..number;
        let free = self.free_attempt.is_some_and(|free| since.contains(&free));
        self.attempts + since.len() as u32 - u32::from(free)
    }

    /// The number a person reads the attempt this unit is at by: one more than those counted against it
    /// before that attempt ([`Self::counted_before`]), 1 for the first.
    pub fn reads_as(&self) -> u32 {
        self.counted_before(self.at_attempt) + 1
    }

    /// The spec-defect stop this unit carries (spec 112, criterion 5): its escalation's reason
    /// while the unit stays escalated and the reason is non-empty, else `None` - the one fact
    /// the step's halt and every needs-you surface derive a stop from.
    pub fn spec_defect_reason(&self) -> Option<&str> {
        (self.status == Status::Escalated && !self.escalation_reason.is_empty())
            .then_some(self.escalation_reason.as_str())
    }
}

/// One item a review's reject requires fixed - an entry of its verdict line's `required` list,
/// carried on `UnitFailed` as the unit's REQUIRED list ([`Unit::required`]): what must change,
/// the repo-relative file it is in, whether it is a correctness defect - the adjudicator's
/// judgment, which keeps an item outside a later review round's delta blocking - and, for a
/// defect that recurs across sites, its shape (empty for a single site).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequiredItem {
    pub finding: String,
    pub path: String,
    pub correctness: bool,
    pub pattern: String,
}

/// A tree rigger kept aside for a unit, off its branch: the ref that held it when it was kept,
/// short form (`rigger/kept/<unit>`, or `rigger/orphaned/<unit>-<12-char sha>` when a worktree had
/// the kept ref checked out), and the commit. Carried on `UnitFailed` and `UnitEscalated`
/// ([`Unit::keeps`]), so the unit's integration removes exactly the keeps it made, identified by
/// their commits.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub reference: String,
    pub commit: String,
}

/// The operator identity and grant size of a unit's latest `UnitResumed` (spec 88,
/// criterion 3), so [`Unit::resumed`] carries both facts together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeGrant {
    /// Who granted it - always `"operator"` from the shipped `rigger resume-unit`
    /// command, carried through rather than hardcoded here so a legitimate future
    /// actor needs no fold change.
    pub by: String,
    /// How many extra attempts this grant gave, exactly as `rigger resume-unit
    /// --attempts N` (default 1) recorded it.
    pub attempts_granted: u32,
}

/// RunState is the projected run state.
#[derive(Default)]
pub struct RunState {
    pub units: BTreeMap<String, Unit>,
    /// Whether the run flagged a spec defect (an uncovered criterion, §4.4, or a plan-critique
    /// stop on a spec defect, spec 112 criterion 5). Folded from the conductor's SpecDefect
    /// event; gates [`RunState::release_ready`].
    pub spec_defect: bool,
    /// Whether THIS run process's conductor pass PARKED a spawn - stopped at a request with
    /// no result - so it reached no fixpoint. It is a fact of the live pass, never folded by
    /// [`project`]: a result recorded after the
    /// pass parked its spawn is in the log read back afterwards, yet the pass never folded it,
    /// so only this says the run still owes the work that result unlocks.
    pub parked: bool,
    /// Whether THIS run process's conductor pass ended with nothing left that the run can do while
    /// an open question held a piece (spec 202), so under the hold it took for its questions or one
    /// that stood already. A fact of the live pass too, never folded by [`project`]: an answer or a
    /// release recorded since is in the log read back, and changes nothing of how the pass ended.
    pub left_waiting: bool,
    /// Unit ids currently awaiting a human: a `ManualReview` was emitted for the unit and
    /// the run does not (yet) class it terminal - the manual-review half of the
    /// action-needed inbox. Deduped and lexically ordered for a stable render. Folded by
    /// [`project`] in a second pass (see [`RunState::fold_manual_review_inbox`]) because the
    /// terminal exclusion needs the FINAL folded state: a unit that is manual-reviewed and
    /// then integrated must leave the inbox.
    pub manual_review: Vec<String>,
    /// This run's id (spec 82, criterion 1), folded from its `RunStarted` body - the same
    /// `run` field `runscope::current_run_id` reads via a separate whole-stream scan.
    /// [`RunState::release_ready`] reads it internally to derive this run's per-run-unique PR
    /// head name, so no caller threads it. Empty until a `RunStarted` is folded (a legacy events
    /// slice with no boundary).
    pub run_id: String,
    /// The spec file path this run was launched with (spec 82, criterion 1), folded from the
    /// same `RunStarted` body. Empty on a legacy run (predates this field) or a no-spec
    /// workflow run; the head-name derivation then degrades to the run-short-id alone.
    pub spec_path: String,
    /// The run's open hold: `Some` while a [`TYPE_RUN_HELD`] has no later
    /// [`TYPE_RUN_RELEASED`] in the slice [`project`] was handed.
    pub hold: Option<Hold>,
    /// The units the run owes: the `units` of the latest [`TYPE_DAG_RECORDED`] folded, the
    /// conductor's DAG as it last changed. Empty on a slice with no record (a run recorded by an
    /// older binary, or a hand-built slice), which then reads exactly as [`RunState::units`]
    /// alone does. [`RunState::unit_tally`] counts over it and `units` together.
    pub owed: BTreeSet<String>,
    /// The units the run plans in, the `planning` of the same record: each is started and landed
    /// as any unit is, and is no piece of the work an agent can hold (spec 202).
    pub planning: BTreeSet<String>,
    /// The units each unit needs landed before it starts, for each that needs any: the `needs` of
    /// the same record.
    pub needs: BTreeMap<String, Vec<String>>,
    /// The gates that run at the run's end, each until it passes after the last landing: the `deferred` of the same record.
    deferred: BTreeSet<String>,
    /// How each gate last ended at the run's end, by its verdict ([`deferred_gate_of`])
    /// or the record of its failure, but for the outcomes a landing since left answering for nothing.
    at_the_end: BTreeMap<String, AtTheEnd>,
}

/// How a gate last ended at the run's end, and when the store recorded that.
#[derive(Clone, Copy)]
enum AtTheEnd {
    /// It passed: when it last did.
    Passed(SystemTime),
    /// It failed: when it first did since its last pass and since the last landing that left no
    /// outcome of it.
    Failed(SystemTime),
}

impl AtTheEnd {
    fn passed(&self) -> bool {
        matches!(self, AtTheEnd::Passed(_))
    }
}

/// A run's open hold, folded from the `RunHeld` events since its last `RunReleased`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    /// When the hold started: the valid time of its first `RunHeld` in log order.
    pub since: SystemTime,
    /// Whether only `rigger release` ends this hold: any of its `RunHeld` events is by the
    /// operator, or by the conductor, on a fault of its own that ended the run's drive or once
    /// nothing was left of the run but waiting, a hold an answer that leaves a piece no open question
    /// ends too, and the run itself once it is going and goes on with an answer or has none left to
    /// wait for. No probe releases it, no sighting moves
    /// it and no checking verb relaunches its run.
    pub manual: bool,
    /// Its latest `RunHeld`, whose cause is the hold's cause.
    pub latest: RunHeld,
    /// The run-stream revision of [`Hold::latest`]: a probe of the hold releases it only while
    /// its latest `RunHeld` is still the one at this revision.
    pub revision: Revision,
}

impl Hold {
    /// The hold `open` (`None` when the run is unheld) becomes on the [`TYPE_RUN_HELD`] `e`: the
    /// one fold of a `RunHeld` onto a hold, which [`project`] and [`holds`] both read a hold by.
    pub fn on_held(open: Option<Hold>, e: &Event) -> Result<Hold, serde_json::Error> {
        let latest: RunHeld = serde_json::from_slice(&e.data)?;
        Ok(Hold {
            since: open.as_ref().map_or(e.valid_from, |hold| hold.since),
            manual: open.is_some_and(|hold| hold.manual)
                || latest.by == HOLD_BY_OPERATOR
                || latest.by == HOLD_BY_CONDUCTOR,
            latest,
            revision: e.revision,
        })
    }

    /// Whether the host or probe `RunHeld` `body` says anything to the hold `open` (`None` when
    /// the run is unheld), `asks` saying whether its cause asks someone to act (its row's `asks`:
    /// it needs a person, or it is for the orchestrator): the one transition rule a sighting and a
    /// failed probe append by. On an unheld run it holds the run, whatever its cause; on a manual
    /// hold, on a hold of its own cause and as a cause asking no one it says nothing; otherwise it
    /// moves the hold's cause.
    pub fn moved_by(open: Option<&Hold>, body: &RunHeld, asks: bool) -> bool {
        open.is_none_or(|hold| !hold.manual && asks && hold.latest.cause != body.cause)
    }

    /// What the hold reads as to a person, `<cause> - <action>` of its latest `RunHeld`, or its
    /// cause alone when that action is empty, as an operator hold held with an empty reason has:
    /// the one text the HELD line of `rigger status`, the [`ATTENTION_HELD`] entry and the note a relaunched session reads name a hold by.
    pub fn reason(&self) -> String {
        self.with_action(self.latest.cause.clone())
    }

    /// The hold as the lines that tell whoever resolves it name it: its cause, then the first line
    /// of its latest detail ([`RunHeld::first_line`]) after a colon when it has one, then its
    /// action as [`Hold::reason`] adds it. The driver's line as it ends on a hold and the line of
    /// a check that leaves a held run's driver stopped name the hold by it.
    pub fn told(&self) -> String {
        let latest = &self.latest;
        self.with_action(match latest.first_line() {
            "" => latest.cause.clone(),
            first => format!("{}: {first}", latest.cause),
        })
    }

    /// Who resolves the hold first, as the lines that tell of it name them (spec 105): `a person`
    /// when its latest `RunHeld` needs one, else `the orchestrator`, the session that launched the
    /// run and watches it.
    pub fn held_for(&self) -> &'static str {
        if self.latest.needs_person {
            "a person"
        } else {
            "the orchestrator"
        }
    }

    /// `named`, then ` - ` and the latest `RunHeld`'s action when that is not empty.
    fn with_action(&self, named: String) -> String {
        match self.latest.action.as_str() {
            "" => named,
            action => format!("{named} - {action}"),
        }
    }
}

/// One hold of a run as [`holds`] walks it, from the `RunHeld` that opened it to the
/// `RunReleased` that ended it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldSpan {
    /// The hold as [`Hold::on_held`] folds its `RunHeld` events, `None` when one of them does not
    /// decode: each reader of the walk decides what a hold it cannot read means to it.
    pub hold: Option<Hold>,
    /// When the hold started: the valid time of its first `RunHeld`, whether or not it decodes.
    pub since: SystemTime,
    /// The run-stream revision of its first `RunHeld`.
    pub first: Revision,
    /// The valid time of its latest `RunHeld`.
    pub latest_at: SystemTime,
    /// The `RunReleased` that ended it, `None` while the hold is open.
    pub release: Option<HoldRelease>,
}

/// The `RunReleased` that ended a [`HoldSpan`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HoldRelease {
    /// Its valid time.
    pub at: SystemTime,
    /// Its run-stream revision.
    pub revision: Revision,
    /// The `held_for_s` it carries, `None` when its body does not decode.
    pub held_for_s: Option<u64>,
}

/// A run's holds in log order, from one run's slice of the run stream (spec 105 THE EVENTS): a
/// hold opens at a `RunHeld` while none is open, takes each later `RunHeld` through
/// [`Hold::on_held`] and ends at the next `RunReleased`; a `RunReleased` with no hold open ends
/// nothing and is never read. The one walk of when a hold starts and ends, which the probe's delay
/// ([`crate::hold_probe::owed_probe`]), the hold intervals liveness leaves out of a spawn's
/// silence, [`hold_attention`] and the console's dock read; [`RunState::apply`] steps the open
/// hold through the same two arms one event at a time.
pub fn holds(run_events: &[Event]) -> Vec<HoldSpan> {
    let mut spans: Vec<HoldSpan> = Vec::new();
    for e in run_events {
        let open = spans.last_mut().filter(|span| span.release.is_none());
        match (e.type_.as_str(), open) {
            (TYPE_RUN_HELD, Some(open)) => {
                open.hold = open
                    .hold
                    .take()
                    .and_then(|hold| Hold::on_held(Some(hold), e).ok());
                open.latest_at = e.valid_from;
            }
            (TYPE_RUN_HELD, None) => spans.push(HoldSpan {
                hold: Hold::on_held(None, e).ok(),
                since: e.valid_from,
                first: e.revision,
                latest_at: e.valid_from,
                release: None,
            }),
            (TYPE_RUN_RELEASED, Some(open)) => {
                open.release = Some(HoldRelease {
                    at: e.valid_from,
                    revision: e.revision,
                    held_for_s: e
                        .decode::<RunReleased>()
                        .map(|released| released.held_for_s),
                });
            }
            _ => {}
        }
    }
    spans
}

/// One of the signals `AttentionEntry::kind` carries: an escalation, a spec-defect stop
/// ([`ATTENTION_SPEC_DEFECT`], spec 112), a reject recurrence, an open question
/// ([`ATTENTION_QUESTION`], spec 231), and a hold and its release ([`ATTENTION_HELD`],
/// [`ATTENTION_RELEASED`], spec 105). Closed vocabulary (never
/// inferred downstream) - kept as `&str` constants rather than an enum so the wire value and the
/// Rust match arm are the same literal, with no separate `as_str`/`parse` translation to drift out
/// of sync.
pub const ATTENTION_ESCALATED: &str = "escalated";
/// The run is held (spec 105): run-scoped, its detail the hold's [`Hold::reason`], one per hold
/// ([`hold_attention`]); the console's dock lists it for a hold whose latest `RunHeld` needs a
/// person.
pub const ATTENTION_HELD: &str = "held";
/// A hold ended (spec 105): run-scoped, its detail how long the hold stood, one per released hold
/// ([`hold_attention`]).
pub const ATTENTION_RELEASED: &str = "released";
/// A plan-critique gate stopped the run on a spec defect (spec 112, criterion 5): listed for
/// the stopped unit in place of its [`ATTENTION_ESCALATED`] entry, its detail the stop's reason
/// ([`AttentionEntry::escalation`]).
pub const ATTENTION_SPEC_DEFECT: &str = "spec-defect";
pub const ATTENTION_REJECT_RECURRENCE: &str = "reject-recurrence";
/// A question a person is to be shown is open: run-scoped, its detail the question on one line
/// ([`questions::one_line`]), one per question about the run's spec that no piece listed as handed back
/// waits on (spec 231), and one per question that is the owner's, whatever it is about and whoever waits on
/// it, its line then saying who does ([`questions::owners_entry`], spec 241).
pub const ATTENTION_QUESTION: &str = "question";

/// The canonical kind order: held, escalated, spec-defect, reject-recurrence, question,
/// released. The console's dock sorts its entries by it (a STABLE sort, so entries of the SAME kind
/// keep their lexical unit order, and questions the order they were asked in). An unknown kind sorts
/// last rather than panicking.
pub fn attention_kind_rank(kind: &str) -> usize {
    const ORDER: [&str; 6] = [
        ATTENTION_HELD,
        ATTENTION_ESCALATED,
        ATTENTION_SPEC_DEFECT,
        ATTENTION_REJECT_RECURRENCE,
        ATTENTION_QUESTION,
        ATTENTION_RELEASED,
    ];
    ORDER.iter().position(|k| *k == kind).unwrap_or(usize::MAX)
}

/// The attention a run's holds yield (spec 105, WHAT A PERSON SEES), in log order, from the holds
/// [`holds`] walks in one run's slice of the run stream: one [`ATTENTION_HELD`] entry per hold,
/// keyed by its first `RunHeld` and naming the [`Hold::reason`] of its latest, so a repeated or
/// upgraded `RunHeld` adds none; and one [`ATTENTION_RELEASED`] entry per release of an open
/// hold, reading the `held_for_s` its `RunReleased` carries. A `RunReleased` with no open hold
/// ends nothing and adds nothing. Each hold is one span, so an open hold's entry is the last.
/// `None` when a `RunHeld`, or the `RunReleased` of an open hold, does not decode. The console's
/// dock reads it from the same walk it reads the open hold from.
pub fn hold_attention(spans: &[HoldSpan]) -> Option<Vec<AttentionEntry>> {
    let mut entries = Vec::new();
    for span in spans {
        let detail = format!("held - {}", span.hold.as_ref()?.reason());
        entries.push(AttentionEntry::run_scoped(ATTENTION_HELD, detail));
        if let Some(release) = &span.release {
            let detail = format!("released after {}s", release.held_for_s?);
            entries.push(AttentionEntry::run_scoped(ATTENTION_RELEASED, detail));
        }
    }
    Some(entries)
}

/// One anomaly a person needs to read (the console's needs-you dock). `kind` is one of the
/// `ATTENTION_*` constants above; `unit` names the subject for a unit-scoped kind and is empty
/// (omitted from the wire) for a run-scoped one (`held`, `question`, `released`); `detail` is the
/// human-readable why, so one line names the event and unit with no further log lookup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AttentionEntry {
    pub kind: &'static str,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    pub detail: String,
}

impl AttentionEntry {
    /// A unit-scoped entry (escalated / spec-defect / reject-recurrence).
    pub fn unit_scoped(
        kind: &'static str,
        unit: impl Into<String>,
        detail: impl Into<String>,
    ) -> Self {
        AttentionEntry {
            kind,
            unit: unit.into(),
            detail: detail.into(),
        }
    }

    /// A run-scoped entry (held / question / released) - no single unit is the
    /// subject.
    pub fn run_scoped(kind: &'static str, detail: impl Into<String>) -> Self {
        Self::unit_scoped(kind, String::new(), detail)
    }

    /// The entry for an escalated `unit`: a spec-defect stop's own kind carrying its reason
    /// ([`Unit::spec_defect_reason`], spec 112 criterion 5) in place of the exhausted-remediation
    /// escalation every other escalated unit gets.
    pub fn escalation(unit: &Unit) -> Self {
        match unit.spec_defect_reason() {
            Some(reason) => Self::unit_scoped(ATTENTION_SPEC_DEFECT, &unit.id, reason),
            None => Self::unit_scoped(
                ATTENTION_ESCALATED,
                &unit.id,
                "escalated after exhausting remediation",
            ),
        }
    }

    /// The entry for `unit` at `attempts` failed attempts that awaits a finding audit
    /// ([`crate::blocker::awaits_finding_audit`]): the one text the console's needs-you dock and
    /// the conductor's attention stamp both print, saying the loop is still remediating the unit
    /// on its own and naming the operator's action, the `rigger-diagnose-churn` finding audit.
    pub fn reject_recurrence(unit: impl Into<String>, attempts: u32) -> Self {
        Self::unit_scoped(
            ATTENTION_REJECT_RECURRENCE,
            unit,
            format!(
                "{attempts} failed attempts, the loop is still remediating - audit the findings \
                 (rigger-diagnose-churn)"
            ),
        )
    }

    /// The one-line render (spec 93, criterion 4): `"<subject>: <detail>"`, where a
    /// run-scoped entry's subject is the literal `"run"` ([`Self::subject`]) - the same
    /// "subject: prose" shape [`crate::blocker::Blocker::full_line`] already uses, so the dock's
    /// needs-you lines and the current-blocker lines read as one family.
    pub fn line(&self) -> String {
        format!("{}: {}", self.subject(), self.detail)
    }

    /// What the entry is about: its unit, or `"run"` for a run-scoped one.
    pub fn subject(&self) -> &str {
        if self.unit.is_empty() {
            "run"
        } else {
            self.unit.as_str()
        }
    }
}

/// How a person lands a finished run's work, which the caller of [`RunState::release_ready`] reads
/// off the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandOver {
    /// The repository has a remote: the run branch is pushed and a pull request opened.
    PullRequest,
    /// It has none, and the run's base is a local branch: the run branch is merged into it.
    Merge,
    /// It has none, and the run's base is no local branch: the run branch is merged into the
    /// branch the person is on.
    MergeAlone,
}

/// The ready-to-release handoff (spec 38, criterion 3): the human-facing summary the loop
/// surfaces on a DONE run so the operator can land it: open the release PR, or merge the run branch
/// where the repository has no remote ([`HandOver`]). It is a pure projection
/// over the run state, the run's branch/base config, how the caller says it is landed and the open
/// questions about its spec - NO new
/// event and no auto-merge, so a resume-by-replay of the same log re-reaches the identical summary
/// and the loop stops at "ready" (the human owns release). Built only by
/// [`RunState::release_ready`], which returns `None` for any run that is not [`RunState::done`] or
/// has a deferred gate still to pass, so an unfinished run surfaces nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReleaseReady {
    /// The run branch the approved units were integrated onto: what is pushed or merged.
    pub run_branch: String,
    /// The release-target branch the run integrates toward. For a pull request this is the
    /// resolved base ref with a leading `origin/` remote prefix stripped (`origin/main` ->
    /// `main`), so the surfaced PR command targets the branch and not the tracking ref; for a
    /// merge it is that ref as it was recorded.
    pub base: String,
    /// How many units landed on the run branch (every unit, since the run is done).
    pub integrated_units: usize,
    /// How the run is landed, which [`Self::lines`] says; the wire carries its commands alone.
    #[serde(skip)]
    pub hand_over: HandOver,
    /// The commands a human runs to land the run. With no remote they are a `git switch` to the base
    /// and a `git merge` of the run branch, or that merge alone ([`HandOver`]). With one they are the
    /// two that open the release PR (spec 82, criterion 1,
    /// operator decision 2026-09-03): a `git push` minting a per-run-UNIQUE remote branch
    /// (`pr/<spec-stem>-<run-short-id>`), then `gh pr create --head` that same branch - NEVER
    /// the live run branch itself, so a merged PR's deleted head is never the loop's anchor.
    /// Two commands are joined by a single `\n`; every render authority (this struct's
    /// own [`Self::lines`], and the dash's `/api/state` DTO, which carries this field
    /// verbatim) is responsible for its own newline handling.
    pub pr_command: String,
    /// Each question open about the run's spec, whichever run asked it, on one line
    /// ([`questions::one_line`]): empty when none is open, and absent, on the wire too, for a run
    /// started with no spec, of which nothing is said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open_questions: Option<Vec<String>>,
}

impl ReleaseReady {
    /// The status-surface render: the human-readable lines `rigger status` and the run's
    /// end-of-run summary print, naming the run branch, the base, the integrated-unit count,
    /// and the commands that land the run - each command its OWN indented line (spec 82,
    /// criterion 1) - then each open question about the run's spec, or that there is none
    /// (spec 201). ONE render authority so every surface reads identically.
    pub fn lines(&self) -> Vec<String> {
        let plural = if self.integrated_units == 1 { "" } else { "s" };
        let base = &self.base;
        let ready_to = match self.hand_over {
            HandOver::PullRequest => format!("open a PR to {base:?}"),
            HandOver::Merge => format!("merge into {base:?}"),
            HandOver::MergeAlone => {
                format!("merge into the branch you are on, its base {base:?} being no local branch")
            }
        };
        let mut lines = vec![format!(
            "release-ready: run branch {:?} is ready to {ready_to} ({} unit{plural} integrated)",
            self.run_branch, self.integrated_units
        )];
        lines.extend(self.pr_command.split('\n').map(|cmd| format!("  {cmd}")));
        match self.open_questions.as_deref() {
            None => {}
            Some([]) => lines.push("  open questions about its spec: none".to_string()),
            Some(open) => {
                lines.push("  open questions about its spec:".to_string());
                lines.extend(open.iter().map(|question| format!("    {question}")));
            }
        }
        lines
    }
}

/// The status-header run-id truncation (spec 82, criterion 1): the first 12 characters of a
/// run id. THE single source both `rigger status`'s own header (`main::cmd_status`, which
/// binds this function to its local `short` name) and [`RunState::release_ready`]'s PR-head
/// derivation below use, so the head name in the printed PR command always matches the run id
/// printed above it - one truncation authority, never two parallel spellings.
pub fn short_run_id(run_id: &str) -> String {
    run_id.chars().take(12).collect()
}

/// The branch-name prefix of an ITEM (`rigger/item/<stem>`). The run-start sweeps of the scratch
/// root read it to leave a tree on an item branch alone: the terminal sweep under any directory
/// name, and the orphan sweep where the directory is a `rigger-wt-` tree's.
pub const ITEM_BRANCHES: &str = "rigger/item/";

/// The branch-name prefix of a review tree's throwaway branch (`rigger/review/<stage>-<attempt>`),
/// checked out in a directory named [`crate::spawn::REVIEW_TREE_PREFIX`] and the same
/// `<stage>-<attempt>`.
pub const REVIEW_BRANCHES: &str = "rigger/review/";

/// A spec file path's stem, sanitized to git-ref-safe characters (spec 82, criterion 1): e.g.
/// `specs/80-criteria-survive-extraction.md` -> `80-criteria-survive-extraction`. Any
/// character outside `[A-Za-z0-9._-]` becomes a single `-` (consecutive replacements
/// collapse to one), and the result is trimmed of leading/trailing `-`/`.` (git refuses a ref
/// component that starts or ends with either). Empty input - a no-spec workflow run, or a
/// legacy `RunStarted` that predates this field - yields an empty stem.
///
/// The conductor's `prior_criterion_unit` (spec 88 round 3) reuses this
/// SAME stemming authority to derive the spec identity it scopes cross-run adoption matching
/// to (`adv-u88c2-r2-criterion-id-unscoped-crosses-specs`) - one canonical spec-path-to-
/// identity derivation, never a second parallel normalization that could drift from
/// [`pr_head_branch`]'s.
pub fn spec_stem(spec_path: &str) -> String {
    let raw = std::path::Path::new(spec_path)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let mut out = String::with_capacity(raw.len());
    let mut last_dash = false;
    for c in raw.chars() {
        if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
            out.push(c);
            last_dash = false;
        } else if !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    out.trim_matches(|c: char| c == '-' || c == '.').to_string()
}

/// The number of the spec at `spec_path`: the digits its stem ([`spec_stem`]) begins with, where a `-`
/// follows them or they are all of it.
pub fn spec_number(spec_path: &str) -> Option<String> {
    let stem = spec_stem(spec_path);
    let first = stem.split('-').next()?;
    let is_number = !first.is_empty() && first.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| first.to_string())
}

/// The item branch of the spec whose stem ([`spec_stem`]) is `stem`: `rigger/item/<stem>`
/// ([`ITEM_BRANCHES`]), and `rigger/item/-no-spec` for an empty stem (a run with no spec), a name
/// no spec's stem gives, since a stem never starts with `-`.
pub fn item_branch(stem: &str) -> String {
    let stem = if stem.is_empty() { "-no-spec" } else { stem };
    format!("{ITEM_BRANCHES}{stem}")
}

/// The item branch of the spec at `spec_path`: [`item_branch`] of its [`spec_stem`].
pub fn item_of(spec_path: &str) -> String {
    item_branch(&spec_stem(spec_path))
}

/// Whether the ref name `base` names an item, by name alone, whether or not it resolves: it
/// starts with [`ITEM_BRANCHES`] or holds `/` followed by it, so `refs/heads/`, `heads/`,
/// `origin/` and `refs/remotes/origin/` before an item's name all count. A run whose recorded
/// base names an item landed nothing `rigger reset --runs` may delete its item for.
pub fn names_an_item(base: &str) -> bool {
    base.starts_with(ITEM_BRANCHES) || base.contains(&format!("/{ITEM_BRANCHES}"))
}

/// The per-run-UNIQUE PR head branch name (spec 82, criterion 1, operator decision
/// 2026-09-03): `pr/<spec-stem>-<run-short-id>`. Two runs of one spec always differ in run
/// id, so this is unique by construction - never the live run branch itself, so a merged
/// PR's deleted remote head is never the loop's anchor. Degrades gracefully rather than
/// producing a malformed name: falls back to the run-short-id alone when the spec stem is
/// empty (a no-spec workflow run, or a legacy `RunStarted`), and to the stem alone when the
/// run id is empty (should not arise on a real run - every run mints a `RunStarted` before
/// any unit starts - but this is a pure string function, not a panic site).
fn pr_head_branch(spec_path: &str, run_id: &str) -> String {
    let stem = spec_stem(spec_path);
    let short = short_run_id(run_id);
    let slug = match (stem.is_empty(), short.is_empty()) {
        (false, false) => format!("{stem}-{short}"),
        (false, true) => stem,
        (true, false) => short,
        (true, true) => String::new(),
    };
    format!("pr/{slug}")
}

/// The `UnitStatus.status` token a review-tier ROUTING marker carries, and the key of its evidence
/// that names the tier (spec 03 "adaptive review depth", spec 13 unit 4 "risk-tiered review depth").
/// It is deliberately NOT a [`Status`] variant, so the ledger fold leaves the unit's status
/// untouched (`Status::parse` returns `None`) and the metrics fold ignores it - the marker exists
/// ONLY to LOG which tier a unit's review was routed to, with the inputs that decided it, riding the
/// existing `UnitStatus` vocabulary so no new event type is added (spec 13 global constraint).
pub const STATUS_REVIEW_TIER: &str = "review-tier";

/// The `cause` of a `UnitFailed` whose attempt a review rejected, or the emit guard refused a record
/// of ([`Unit::cause`]).
pub const CAUSE_REJECT: &str = "reject";
/// The `cause` of a `UnitFailed` whose attempt's builder changed files in the unit's meeting and had no ask
/// left to answer for them in (spec 221), so no gate and no reviewer judged them. A lane lost so ends on it
/// too, as its mark says ([`MISSING`]).
pub const CAUSE_UNANSWERED: &str = "unanswered";
/// The field of a mark that says what a hand-back, or a lane nobody ruled on
/// ([`STATUS_SPECULATION_UNJUDGED`]), lacked: its `files` are those left with no answer that fits, and its
/// `refused`, where it has one, why the emit guard refused the account of a session that had not been told enough.
pub const MISSING: &str = "missing";
/// The `cause` of a `UnitFailed` whose attempt git refused a step of ([`Unit::refusal`]).
pub const CAUSE_GIT_REFUSED: &str = "git-refused";
/// What the `cause` of a `UnitFailed` whose attempt failed a gate puts before that gate's id.
pub const CAUSE_GATE_PREFIX: &str = "gate:";

/// The metadata key carrying the CONTRADICTION a compensation fed back (spec 12, unit 4):
/// the reason a later unit's review proved the integrated unit wrong (the adjudicator's
/// verdict output), stamped on the same `UnitFailed` event so the re-entered unit's next
/// attempt is prompted with the specific contradiction rather than blindly restarting, and
/// so a resumed run recovers the feedback from the log. Rides existing vocabulary as
/// metadata - no new event type.
pub const META_CONTRADICTION: &str = "contradiction";

// Run-event types the conductor emits (folded here into run state).
/// The event a planning stage's agent emits to add a unit to the run DAG at
/// runtime (the living-DAG / spawnUnit mechanic).
pub const TYPE_UNIT_PROPOSED: &str = "UnitProposed";
pub const TYPE_UNIT_STARTED: &str = "UnitStarted";
pub const TYPE_UNIT_STATUS: &str = "UnitStatus";
pub const TYPE_UNIT_FAILED: &str = "UnitFailed";
pub const TYPE_UNIT_ESCALATED: &str = "UnitEscalated";
/// The `UnitStatus.status` token of the mark a piece waiting for its questions goes on by once
/// each has an answer (spec 202), `attempt` the number of the attempt it is given for it. Not a
/// [`Status`]: it leaves the unit under way again at that attempt, whatever it had reached.
pub const STATUS_ANSWERED: &str = "answered";
/// The `UnitStatus.status` token of the mark a drive leaves on a piece it is done with though the
/// piece neither landed nor was handed back (spec 202): approved on a stage that does not merge, or
/// approved in a drive before and failed since, its next attempt left to the next start. Nothing more
/// is done on it by itself until then, whatever [`Status`] it last recorded. Not a [`Status`]: it
/// leaves the unit's as it was.
pub const STATUS_ENDED_UNMERGED: &str = "ended-unmerged";
/// The `UnitStatus.status` token of the mark that a unit's work was merged into its run's branch, whose
/// evidence names the commit it landed as, `sha`, and where that branch stood before, `pre_merge`
/// ([`crate::run::landing::merged`]). Not a [`Status`]: it leaves the unit's as it was.
pub const STATUS_INTEGRATE_LANDED: &str = "integrate-landed";
/// The `UnitStatus.status` token of the mark recorded before the first gate of an attempt's checks,
/// those its review waits for, so a run that stopped before any of them gave a verdict tells they were
/// under way. Not a [`Status`]: it leaves the unit's as it was.
///
/// Each change the builder makes in the unit's meeting (spec 234) records one more before the gates
/// run on it, with its attempt and its commit, which the lane's own carries neither of: no verdict from
/// before it answers for a commit after it, and the metrics fold counts the change by its attempt.
pub const STATUS_CHECKS_START: &str = "checks-start";
/// The `UnitStatus.status` token a durable REVIEW-ROUND-START mark carries (spec 103, criterion 6): the
/// conductor stamps it the FIRST time it enters the review of a unit at an attempt, which of a speculation
/// group is a lane's, with the commit the unit's tree holds THEN, before any tier has run. A LATER entry of the
/// same review - a resumed step after a tier parked, or a sibling park in a concurrent chunk that leaves the
/// whole round unresolved - reads the commit back from it and never derives it anew from the tree, which may
/// by then carry an EARLIER tier's own committed residue: nothing restores that while ANY tier is still
/// parked, so a live read would silently adopt the residue as the round's own baseline. Not a [`Status`]: it
/// leaves the unit's as it was, and the metrics fold ignores it.
///
/// In a unit's meeting (spec 234) each turn of its builder's records one more, once every gate is green on
/// what the turn left: from then on that commit is the one the round judges, so the attempt's LAST mark is
/// the round's baseline, and the gates of a change are done ([`STATUS_CHECKS_START`]).
pub const STATUS_REVIEW_ROUND_START: &str = "review-round-start";
/// The `UnitStatus.status` token of the mark that starts the checks an attempt's approve leads to,
/// before its landing. It is also the log's record that the attempt's review is over, approved,
/// where the review renders no verdict, and for a group's lane, which records its statuses once it
/// wins. Not a [`Status`]: it leaves the unit's as it was.
pub const STATUS_DOOR_CHECKS_START: &str = "door-checks-start";
/// The `UnitStatus.status` token of the mark that a group counts the lane at its `attempt` lost with
/// its meeting ended and nobody having ruled on it (spec 234): on a gate its builder had no ask left to
/// mend, on files it had none left to answer for, which the mark names ([`MISSING`]), or on a change of
/// its builder's that git refused. Its review is over for the claims made in it
/// ([`crate::questions::asked`]), and it is no reject, so no fold counts one. Not a [`Status`]: it leaves
/// the unit's as it was.
pub const STATUS_SPECULATION_UNJUDGED: &str = "speculation-unjudged";
/// The `UnitStatus.status` tokens of the marks around the checks a check-in starts with, on the
/// merged tree, before its writer (spec 310): the one that starts them and the one that ends them
/// ([`Unit::first_checks`]). Neither is a [`Status`]: each leaves the unit's as it was.
pub const STATUS_FIRST_CHECKS_START: &str = "first-checks-start";
pub const STATUS_FIRST_CHECKS_OVER: &str = "first-checks-over";
/// Spec 88, criterion 3 (ESCALATION RESUMES): `rigger resume-unit <unit> [--attempts
/// N]` (default 1) appends this - the one new event type the criterion introduces -
/// so an operator can grant an escalated unit more remediation depth without
/// replanning the whole spec. Body: `{unit, attempts_granted, by: "operator"}`.
pub const TYPE_UNIT_RESUMED: &str = "UnitResumed";
pub const TYPE_UNIT_INTEGRATED: &str = "UnitIntegrated";
/// The `commit` value a standalone review-only stage records when it reaches its
/// DAG-terminal state (item 7). A review stage integrates NO code artifact, so
/// rather than fabricating an integration with an empty commit hash - which reads
/// as a dropped/missing value - it records this EXPLICIT marker, truthfully saying
/// "this stage reviewed; it produced no artifact to commit".
pub const REVIEW_ONLY_NO_ARTIFACT: &str = "(review-only: no integrated artifact)";
/// The metadata key naming the integrating commit(s) a COMPENSATION reverted (spec 12,
/// unit 4): a comma-separated list of the reverted commit shas, stamped on the `UnitFailed`
/// event that re-enters a compensated unit into remediation. This is the `UnitCompensated`
/// record - it rides the EXISTING `UnitFailed` vocabulary as metadata (no new event type,
/// spec 12's Global constraints), naming exactly which integrating commits were rolled back
/// so the rollback is self-provenanced and a resumed run re-reads them (and so never
/// re-reverts a commit already compensated - the replay-idempotency guard). Present ONLY on
/// a compensation's `UnitFailed`; an ordinary remediation `UnitFailed` omits it.
pub const META_COMPENSATED: &str = "compensated_commits";
/// A gate's trust moving up or down, as older records hold it (the conductor re-exports these as
/// `conductor::TYPE_GATE_PROMOTED` and `conductor::TYPE_GATE_DEMOTED`, the single source of each
/// string). Both are read and neither is emitted.
pub const TYPE_GATE_PROMOTED: &str = "GatePromoted";
pub const TYPE_GATE_DEMOTED: &str = "GateDemoted";
/// The conductor's ScopeCreep event (the conductor re-exports this as
/// `conductor::TYPE_SCOPE_CREEP`, the single source of the string): a refused proposal
/// (anti-fragmentation, section 8) - a proposed unit with no spec criterion, or a same-id
/// refine whose text resolves to a criterion its unit does not serve.
pub const TYPE_SCOPE_CREEP: &str = "ScopeCreep";
/// The conductor's SpecDefect event (the conductor re-exports this as
/// `conductor::TYPE_SPEC_DEFECT`, the single source of the string): an uncovered criterion the
/// run flagged rather than deviating around (§4.4).
pub const TYPE_SPEC_DEFECT: &str = "SpecDefect";
/// The TaskAborted event of the retired spawn budget: nothing emits it, and a log written while
/// the budget existed still carries it, as an episode no fold reads.
pub const TYPE_TASK_ABORTED: &str = "TaskAborted";
/// The BudgetExhausted event of the retired spawn budget: nothing emits it, and a log written
/// while the budget existed still carries it, as an episode no fold reads.
pub const TYPE_BUDGET_EXHAUSTED: &str = "BudgetExhausted";
/// The conductor's DeferredGateFailed event (kept in sync with
/// `conductor::TYPE_DEFERRED_GATE_FAILED`): a deferred gate that failed when it ran
/// at the run's phase boundary. A deferred failure is surfaced truthfully - it gates
/// `done` until the gate passes, so the run never reports finished with a red phase-boundary gate.
pub const TYPE_DEFERRED_GATE_FAILED: &str = "DeferredGateFailed";
/// The conductor's DagRecorded event: the units the conductor's DAG
/// holds, recorded before the run's first unit starts and again whenever that set, what a unit of
/// it needs landed first, or the gates it defers to the run's end change (a plan, a re-plan, a
/// split, a unit added mid-run, an edited workflow). Body: [`DagRecorded`]. Folded into
/// [`RunState::planning`], [`RunState::needs`] and [`RunState::owed`], so a run is done only when
/// every unit it owes has landed, never merely every unit it started, and into the gates it needs a
/// pass of ([`RunState::gates_to_pass`]).
pub const TYPE_DAG_RECORDED: &str = "DagRecorded";
/// The conductor's ManualReview event (the conductor re-exports this as
/// `conductor::TYPE_MANUAL_REVIEW`, the single source of the string): a Manual-autonomy
/// gate paused its unit awaiting human review (§4.3). Folded here into
/// [`RunState::manual_review`] so the action-needed inbox is owned by the projection, not
/// re-derived by any adapter that only reads it.
pub const TYPE_MANUAL_REVIEW: &str = "ManualReview";

/// The cause wire's (spec 69, criterion 3) shared default: how every reader of
/// [`Unit::cause`] renders an empty (cause-less) value - a prior event that predates
/// this criterion, or a unit that has never failed. THE single spelling both
/// [`crate::blocker`] (`rigger status` / the dashboard) and [`crate::watch`] (`rigger
/// watch`'s reject-recurrence streak) default to, so the two surfaces can never spell
/// "unknown" two different ways.
pub const CAUSE_UNKNOWN: &str = "unknown";

/// The two [`crate::run::RunStarted`] body fields this projection needs (spec 82, criterion
/// 1): a local, minimal decode shape - mirroring every other event struct in this module -
/// rather than depending on `run::RunStarted`'s own (wider, and partly `#[serde(skip)]`)
/// shape. `#[serde(default)]` on both so a legacy RunStarted (predating `spec`) or a
/// malformed-but-typed body still folds, degrading rather than erroring.
#[derive(Deserialize)]
struct RunStartedFold {
    #[serde(default)]
    run: String,
    #[serde(default)]
    spec: String,
}
#[derive(Deserialize)]
struct UnitStarted {
    id: String,
    #[serde(default)]
    spec_criterion: String,
    #[serde(default)]
    needs: Vec<String>,
    #[serde(default)]
    worktree: String,
    #[serde(default)]
    branch: String,
}
#[derive(Deserialize)]
struct UnitStatus {
    id: String,
    status: String,
    #[serde(default)]
    evidence: BTreeMap<String, String>,
    /// The number of the attempt a [`STATUS_ANSWERED`] mark gives.
    #[serde(default)]
    attempt: u32,
}
#[derive(Deserialize)]
pub(crate) struct UnitFailed {
    pub(crate) id: String,
    #[serde(default)]
    attempts: u32,
    /// The number of the attempt that failed, absent on a record that predates it, whose count was
    /// its number too.
    #[serde(default)]
    attempt: Option<u32>,
    /// spec 69, criterion 3 (the cause wire): additive and serde-defaulted, so a prior
    /// event that predates this criterion decodes with an empty cause rather than
    /// erroring.
    #[serde(default)]
    cause: String,
    /// The bound the unit escalates at ([`Unit::max_retries`]), additive and serde-defaulted
    /// like `cause`, so an event that predates it decodes as `0`, unstamped.
    #[serde(default)]
    max_retries: u32,
    /// The failure's specifics (gap 61), additive and serde-defaulted like `cause`, so an
    /// event that predates them decodes with neither.
    #[serde(default)]
    gate_evidence: Vec<String>,
    #[serde(default)]
    refusal: String,
    #[serde(default)]
    unanswered: Vec<String>,
    #[serde(default)]
    review_reason: String,
    #[serde(default)]
    required: Vec<RequiredItem>,
    /// The trees kept aside for the unit on this failure ([`Unit::keeps`]), additive and
    /// serde-defaulted like `cause`.
    #[serde(default)]
    kept: Vec<Kept>,
    /// The choice the failure's reject stated ([`Unit::run_at`]), additive and serde-defaulted
    /// like `cause`.
    #[serde(default)]
    run_at: RunAtMap,
}

impl UnitFailed {
    /// The number of the attempt the unit comes to once this one failed.
    pub(crate) fn next_attempt(&self) -> u32 {
        self.attempt.map_or(self.attempts, |ended| ended + 1)
    }
}

#[derive(Deserialize)]
struct UnitEscalated {
    id: String,
    /// A plan-critique spec-defect stop's halt text (spec 112, criterion 5); absent on every
    /// other escalation, and on a record that predates it.
    #[serde(default)]
    reason: String,
    /// The trees kept aside for the unit on this escalation ([`Unit::keeps`]), absent on an
    /// escalation that kept none, and on a record that predates it.
    #[serde(default)]
    kept: Vec<Kept>,
}
#[derive(Deserialize)]
struct UnitResumed {
    unit: String,
    #[serde(default)]
    attempts_granted: u32,
    #[serde(default)]
    by: String,
}
/// The body of a [`TYPE_UNIT_INTEGRATED`] event.
#[derive(Deserialize)]
pub struct UnitIntegrated {
    pub id: String,
    #[serde(default)]
    commit: String,
    /// What a unit that landed with no spawn rests on, the earlier landing's `commit` among it; of any
    /// shape, so that none fails the fold.
    #[serde(default)]
    landed_from: serde_json::Value,
}

impl UnitIntegrated {
    /// The commit this integrate put on its run branch: its own, or, behind the no-artifact
    /// marker, the earlier commit its `landed_from` carries - empty when it carries none, so a
    /// unit with no real commit is never on any branch.
    pub fn branch_commit(&self) -> &str {
        match self.commit == REVIEW_ONLY_NO_ARTIFACT {
            true => self.landed_from["commit"].as_str().unwrap_or_default(),
            false => &self.commit,
        }
    }
}

/// The body of a [`TYPE_DAG_RECORDED`] event: every unit id the conductor's DAG holds, sorted
/// ascending, those of them that plan ([`crate::wave::planning_stages`]), absent when none
/// does, what each needs landed first ([`crate::wave::units_needed`]), absent when none needs
/// any, and the gates that wait for the run's end, absent when none does, as in a record that
/// predates them. The one shape the conductor writes and every fold reads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DagRecorded {
    pub units: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub planning: Vec<String>,
    /// The units each unit needs landed before it starts, for each that needs any.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub needs: BTreeMap<String, Vec<String>>,
    /// The ids of the gates of a deferred kind the DAG's stages name, each once.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred: Vec<String>,
}

impl DagRecorded {
    /// The record naming `units`, in ascending order, `planning` those of them that plan, none
    /// that needs another, and no deferred gate.
    pub fn of<'a>(units: impl IntoIterator<Item = &'a String>, planning: Vec<String>) -> Self {
        let set: BTreeSet<&String> = units.into_iter().collect();
        DagRecorded {
            units: set.into_iter().cloned().collect(),
            planning,
            ..Default::default()
        }
    }
}

/// The latest [`TYPE_DAG_RECORDED`] in `events`, or one naming no unit when `events` holds none:
/// what [`RunState::owed`] and [`RunState::planning`] fold to over the same slice.
pub fn recorded_dag(events: &[Event]) -> Result<DagRecorded, serde_json::Error> {
    match events.iter().rfind(|e| e.type_ == TYPE_DAG_RECORDED) {
        Some(e) => serde_json::from_slice(&e.data),
        None => Ok(DagRecorded::default()),
    }
}

/// Whether `events` hold a plan, one that does not decode included.
pub fn is_plan_recorded<'a>(events: impl IntoIterator<Item = &'a Event>) -> bool {
    (events.into_iter()).any(|e| e.type_ == TYPE_DAG_RECORDED)
}

/// What [`deferred_gate_verdict_key`] puts before the gate's id.
pub(crate) const DEFERRED_GATE_PREFIX: &str = "deferred/gate:";

/// What a gate verdict's replay key gains, before its number, when the gate ran again: because the
/// recorded pass could not be vouched for (signed verdicts), or, for a gate at the run's end, because
/// the run still needed a pass of it ([`RunState::gates_to_pass`]).
pub const REVERIFY_INFIX: &str = "~reverify";

/// The replay key of a DEFERRED gate's first phase-boundary verdict. A deferred gate runs for the
/// run, not per unit or attempt, so its key names neither; each verdict after the first gains
/// [`REVERIFY_INFIX`] and its number.
pub fn deferred_gate_verdict_key(gate: &str) -> String {
    format!("{DEFERRED_GATE_PREFIX}{gate}")
}

/// The gate whose verdict at the run's end `key` records: the inverse of
/// [`deferred_gate_verdict_key`], re-verified or not, and `None` for a settle record's key and a
/// unit's. For a unit named `deferred` the answer keeps the key's attempt (`late#0`), which is no
/// gate's id.
pub fn deferred_gate_of(key: &str) -> Option<&str> {
    let gate = key.strip_prefix(DEFERRED_GATE_PREFIX)?;
    match gate.rsplit_once(REVERIFY_INFIX) {
        Some((gate, n)) if n.parse::<u32>().is_ok() => Some(gate),
        _ => Some(gate),
    }
}

/// Whether `key` is that of a verdict of `gate`, the gate the verdict's body names, at the run's end: a
/// verdict of a unit named `deferred` is none ([`deferred_gate_of`]).
pub fn is_verdict_at_the_end(key: &str, gate: &str) -> bool {
    deferred_gate_of(key) == Some(gate)
}

/// The unit, or `deferred` for the run's end, whose gate record `key` is the replay key of, whichever
/// kind of record it is: every one is keyed `{unit}/{infix}:...`, the infix naming the gate or gates
/// it records. `None` for a key of another shape.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn scope_of_gate_record(key: &str) -> Option<&str> {
    key.match_indices(':').find_map(|(at, _)| {
        let (scope, infix) = key[..at].rsplit_once('/')?;
        infix.contains("gate").then_some(scope)
    })
}

/// The unit a gate-run verdict's replay key (`{unit}/gate:{gate}#{attempt}`) is of: the one whose own gates
/// gave it, on its own tree. A deferred key (`deferred/gate:{gate}`) yields `"deferred"`; a key with no
/// `/gate:` marker, any other gate record's (a skip's, a post-merge re-gate's, an agent's own asking), yields
/// `None`. Pure string parse; [`scope_of_gate_record`] reads the unit of every kind of gate record's key.
///
/// Also the one authority `rigger replay` reuses to re-scope the candidate "gate runs"
/// column to the gates the re-drive actually reaches: it recovers the STAGE a seeded
/// gate verdict ran under so the composition root can ask whether the candidate config
/// still declares that gate (a post-merge or skip key carries no `/gate:` infix, so it
/// yields `None` and is left as recorded).
pub fn unit_of_gate_key(key: &str) -> Option<&str> {
    key.split_once("/gate:").map(|(unit, _)| unit)
}

/// The ATTEMPT a gate-run key ran under, read from `{unit}/gate:{gate}#{attempt}~retry{n}`: distinct attempts
/// are distinct gate runs. The run segment AFTER `/gate:` (never the whole key) is read by [`attempt_of`], the
/// one owner of the `#{attempt}~retry{n}` tail, so neither a `#` in the unit portion nor an infra rerun's
/// retry ordinal is mis-read as the attempt. A key with no `/gate:` infix (a skip or post-merge key) or no
/// `#` yields `None`.
pub fn gate_key_attempt(key: &str) -> Option<u32> {
    let (_, run) = key.split_once("/gate:")?;
    attempt_in(run)
}

/// The attempt in the `#{attempt}~retry{n}` tail of a gate-run key's run segment, none where it has no tail.
fn attempt_in(run: &str) -> Option<u32> {
    run.contains('#').then(|| attempt_of(run))
}

/// Whose run of a gate a verdict's replay key names, at which attempt and on which tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateRun<'a> {
    pub unit: &'a str,
    /// The attempt it ran under, from 0. A rerun and a check made again are of the same one.
    pub attempt: u32,
    /// Whether it ran on the tree the unit's work was merged into, and not on the unit's own.
    pub is_on_merged_tree: bool,
}

/// The run whose verdict `key` is the replay key of: of the unit's own gate ([`unit_of_gate_key`],
/// [`gate_key_attempt`]), or of its gate on the merged tree (`{unit}/postmerge-gate:{gate}#{attempt}`).
/// `None` for the key of any other gate record, one at the run's end among them, whose key says no attempt.
/// For a gate whose own name ends as an attempt does, [`is_verdict_at_the_end`] tells that one from a run of a
/// unit named `deferred`.
pub fn run_of_gate_key(key: &str) -> Option<GateRun<'_>> {
    let (unit, attempt, is_on_merged_tree) = match unit_of_gate_key(key) {
        Some(unit) => (unit, gate_key_attempt(key)?, false),
        None => {
            let (unit, run) = key.split_once("/postmerge-gate:")?;
            (unit, attempt_in(run)?, true)
        }
    };
    Some(GateRun {
        unit,
        attempt,
        is_on_merged_tree,
    })
}

/// The cause a failure on the gate `gate` is told by.
#[cfg(any(feature = "store", not(feature = "core")))]
pub fn gate_cause(gate: &str) -> String {
    format!("{CAUSE_GATE_PREFIX}{gate}")
}

/// The outcome a deferred gate's verdict carries, and the gate, by which a verdict of a unit named
/// `deferred` is told from it ([`is_verdict_at_the_end`]).
#[derive(Deserialize)]
struct DeferredVerdict {
    gate: String,
    pass: bool,
}

/// The gate a [`TYPE_DEFERRED_GATE_FAILED`] names, empty where it names none.
#[derive(Default, Deserialize)]
struct DeferredGateFailed {
    #[serde(default)]
    gate: String,
}

#[derive(Deserialize)]
struct ManualReview {
    /// The paused unit's id. The conductor emits `unit` and `id` both equal to the unit
    /// name; `unit` takes precedence and `id` is the fallback for any producer that carries
    /// only the generic id.
    #[serde(default)]
    unit: String,
    #[serde(default)]
    id: String,
}

/// The unit the [`TYPE_MANUAL_REVIEW`] event `e` pauses: `None` of any other event, and of one that
/// cannot be read or names no unit.
pub fn paused_unit(e: &Event) -> Option<String> {
    if e.type_ != TYPE_MANUAL_REVIEW {
        return None;
    }
    let paused: ManualReview = e.decode()?;
    let unit = if paused.unit.is_empty() {
        paused.id
    } else {
        paused.unit
    };
    (!unit.is_empty()).then_some(unit)
}

impl RunState {
    pub fn new() -> Self {
        RunState::default()
    }

    fn unit(&mut self, id: &str) -> &mut Unit {
        self.units.entry(id.to_string()).or_insert_with(|| Unit {
            id: id.to_string(),
            ..Unit::default()
        })
    }

    /// Fold how `gate` ended at the run's end, as the record of `at` says it.
    fn end_gate(&mut self, gate: String, pass: bool, at: SystemTime) {
        let ended = match (pass, self.at_the_end.get(&gate)) {
            (true, _) => AtTheEnd::Passed(at),
            (false, Some(AtTheEnd::Failed(first))) => AtTheEnd::Failed(*first),
            (false, _) => AtTheEnd::Failed(at),
        };
        self.at_the_end.insert(gate, ended);
    }

    /// Fold one run event into the state.
    pub fn apply(&mut self, e: &Event) -> Result<(), serde_json::Error> {
        match e.type_.as_str() {
            TYPE_RUN_STARTED => {
                // Spec 82, criterion 1: fold this run's id and launching spec path from the
                // SAME body every other lifecycle event decodes from - no metadata read, no
                // second traversal. `events` callers already pass here is the run-scoped
                // slice (`runscope::current_run`), so exactly one RunStarted is present; a
                // caller that instead hands the whole unscoped stream still folds the run id
                // and spec correctly (last RunStarted wins, matching
                // `runscope::current_run_id`'s own "latest" rule), but not the hold: a
                // RunStarted leaves `hold` standing, so a hold an earlier run left open
                // carries into the new run.
                let p: RunStartedFold = serde_json::from_slice(&e.data)?;
                self.run_id = p.run;
                self.spec_path = p.spec;
            }
            TYPE_RUN_HELD => self.hold = Some(Hold::on_held(self.hold.take(), e)?),
            TYPE_RUN_RELEASED => self.hold = None,
            TYPE_UNIT_STARTED => {
                let p: UnitStarted = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.id);
                u.spec_criterion = p.spec_criterion;
                u.depends_on = p.needs;
                u.worktree = p.worktree;
                u.branch = p.branch;
                u.status = Status::Grounding;
            }
            TYPE_UNIT_STATUS => {
                let p: UnitStatus = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.id);
                if let Some(s) = Status::parse(&p.status) {
                    u.status = s;
                    u.first_checks = false;
                } else if p.status == STATUS_FIRST_CHECKS_START {
                    u.first_checks = true;
                } else if p.status == STATUS_FIRST_CHECKS_OVER {
                    u.first_checks = false;
                } else if p.status == STATUS_ANSWERED {
                    u.status = Status::Grounding;
                    u.first_checks = false;
                    u.at_attempt = p.attempt;
                    u.free_attempt = Some(p.attempt);
                    u.ended_unmerged = false;
                } else if p.status == STATUS_ENDED_UNMERGED {
                    u.ended_unmerged = true;
                }
                u.evidence.extend(p.evidence);
            }
            TYPE_UNIT_FAILED => {
                let p: UnitFailed = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.id);
                u.status = Status::Failed;
                u.first_checks = false;
                u.attempts = p.attempts;
                u.at_attempt = p.next_attempt();
                u.cause = p.cause;
                u.max_retries = p.max_retries;
                u.gate_evidence = p.gate_evidence;
                u.refusal = p.refusal;
                u.unanswered = p.unanswered;
                u.review_reason = p.review_reason;
                u.required = p.required;
                u.keep(p.kept);
                u.run_at.lay_over(p.run_at);
            }
            TYPE_UNIT_ESCALATED => {
                let p: UnitEscalated = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.id);
                u.status = Status::Escalated;
                u.first_checks = false;
                u.escalation_reason = p.reason;
                u.keep(p.kept);
                // Spec 88, criterion 3: a fresh escalation retires any earlier grant's
                // display banner - "a second escalation after the grant is final
                // again until the next resume". `resume_bound` is left alone: it is
                // already spent (this escalation only fires once attempts reached
                // it), so a stale value is harmless and a later resume overwrites it.
                u.resumed = None;
            }
            TYPE_UNIT_RESUMED => {
                let p: UnitResumed = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.unit);
                // Re-enter remediation exactly as a mid-remediation (non-terminal)
                // `Failed` unit does: `is_terminal` and the conductor's
                // `resume_phase` both already treat `Failed` as "continue from the
                // durable branch, seeded at the recorded attempt count" - the exact
                // "re-parks the implementer on the durable branch" behavior this
                // criterion specifies, with no second resume-continuity path to
                // maintain.
                u.status = Status::Failed;
                u.resume_bound = u.attempts + p.attempts_granted;
                u.resumed = Some(ResumeGrant {
                    by: p.by,
                    attempts_granted: p.attempts_granted,
                });
            }
            TYPE_UNIT_INTEGRATED => {
                let p: UnitIntegrated = serde_json::from_slice(&e.data)?;
                let u = self.unit(&p.id);
                u.status = Status::Integrated;
                u.commit = p.commit;
                // An outcome from before this landing is of another tree. Only the failure of a gate
                // no plan names stands, as it does on a run from before plans named them.
                self.at_the_end
                    .retain(|gate, ended| !ended.passed() && !self.deferred.contains(gate));
            }
            TYPE_SPEC_DEFECT => {
                self.spec_defect = true;
            }
            TYPE_DEFERRED_GATE_FAILED => {
                let failed: DeferredGateFailed = e.decode().unwrap_or_default();
                self.end_gate(failed.gate, false, e.recorded_at);
            }
            TYPE_DAG_RECORDED => {
                let p: DagRecorded = serde_json::from_slice(&e.data)?;
                self.owed = p.units.into_iter().collect();
                self.planning = p.planning.into_iter().collect();
                self.needs = p.needs;
                let deferred: BTreeSet<String> = p.deferred.into_iter().collect();
                // The run needs nothing more of a gate its plan names no longer.
                for dropped in self.deferred.difference(&deferred) {
                    self.at_the_end.remove(dropped);
                }
                self.deferred = deferred;
            }
            crate::contextgraph::TYPE_GATE_VERDICT => {
                let key = e.meta.get(crate::eventstore::META_REPLAY_KEY);
                let key = key.map_or("", String::as_str);
                // A verdict of another shape says no outcome, and never fails the whole read.
                let verdict = e.decode::<DeferredVerdict>();
                if let Some(verdict) = verdict.filter(|v| is_verdict_at_the_end(key, &v.gate)) {
                    self.end_gate(verdict.gate, verdict.pass, e.recorded_at);
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The run's (landed, total) unit counts over every unit it owes ([`RunState::owed`]) and
    /// every unit it started ([`RunState::units`]) together, landed counting the ids whose unit is
    /// `Integrated`. With no DAG recorded the total is the started units alone, as it always was.
    pub fn unit_tally(&self) -> (usize, usize) {
        let ids = self.unit_ids();
        let landed = ids.iter().filter(|id| self.landed(id)).count();
        (landed, ids.len())
    }

    /// The ids of every unit the run has: those it owes ([`RunState::owed`]) and those it started
    /// ([`RunState::units`]).
    pub fn unit_ids(&self) -> BTreeSet<&str> {
        let ids = self.owed.iter().chain(self.units.keys());
        ids.map(String::as_str).collect()
    }

    /// Whether the unit `id` has landed.
    pub fn landed(&self, id: &str) -> bool {
        (self.units.get(id)).is_some_and(|unit| unit.status == Status::Integrated)
    }

    /// Whether the run owes a unit it has not started yet: an id of [`RunState::owed`] with no
    /// entry in [`RunState::units`].
    pub fn owes_an_unstarted_unit(&self) -> bool {
        self.owed.iter().any(|id| !self.units.contains_key(id))
    }

    /// The gates at the run's end the run still needs a pass of, by id (spec 312): each its plan
    /// defers that has none recorded since the run's last landing, and each no plan names whose last
    /// outcome is a failure, as in a run from before plans named them.
    pub fn gates_to_pass(&self) -> BTreeSet<&str> {
        let passed = |gate: &String| self.at_the_end.get(gate).is_some_and(AtTheEnd::passed);
        let gates = self.deferred.iter().chain(self.at_the_end.keys());
        (gates.filter(|gate| !passed(gate)).map(String::as_str)).collect()
    }

    /// Whether a gate at the run's end failed on the tree as it stands: its last outcome is a
    /// failure, and no piece has landed since. The failure of a gate no plan names stands across a
    /// landing, as nothing says it is to run again.
    pub fn deferred_gate_failed(&self) -> bool {
        self.failed_at_the_end().next().is_some()
    }

    /// Each gate whose failure makes [`Self::deferred_gate_failed`] hold, by id, with when the
    /// earliest record of that failure was made.
    pub fn failed_at_the_end(&self) -> impl Iterator<Item = (&str, SystemTime)> {
        (self.at_the_end.iter()).filter_map(|(gate, ended)| match ended {
            AtTheEnd::Failed(since) => Some((gate.as_str(), *since)),
            AtTheEnd::Passed(_) => None,
        })
    }

    /// When a gate at the run's end last passed, of the passes that stand: `None` with none.
    pub fn last_pass_at_the_end(&self) -> Option<SystemTime> {
        let passes = self.at_the_end.values().filter_map(|ended| match ended {
            AtTheEnd::Passed(at) => Some(*at),
            AtTheEnd::Failed(_) => None,
        });
        passes.max()
    }

    /// Whether every unit the run owes or started has landed ([`RunState::unit_tally`]), and there is
    /// at least one.
    fn all_landed(&self) -> bool {
        let (landed, total) = self.unit_tally();
        total > 0 && landed == total
    }

    /// Done reports whether the run is complete: at least one unit, every unit it owes and
    /// every unit it started integrated ([`RunState::unit_tally`]), and no pass of a gate at the
    /// run's end still needed ([`RunState::gates_to_pass`]). (Coverage and inline gate-green are
    /// enforced by the conductor's coverage gate and per-unit gates; a unit reaches Integrated only
    /// after its inline gates pass. A deferred gate judges the tree every unit settled on, so its
    /// pass is asked for here rather than at any single unit.) Between one unit's landing and the
    /// next owed unit's start the run is not done.
    pub fn done(&self) -> bool {
        self.all_landed() && self.gates_to_pass().is_empty()
    }

    /// Why a run whose every unit landed is not done, the gates it still needs a pass of
    /// ([`RunState::gates_to_pass`]) named; `None` for a done run and for one with a unit still to land.
    pub fn waits_for_its_gates(&self) -> Option<String> {
        let gates: Vec<&str> = self.gates_to_pass().into_iter().collect();
        (self.all_landed() && !gates.is_empty()).then(|| {
            format!(
                "no pass of its end-of-run gate(s) {} is recorded since its last landing",
                gates.join(", ")
            )
        })
    }

    /// The ready-to-release handoff for this run (spec 38, criterion 3), or `None` when the
    /// run has not FULLY finished the job - so an unfinished run (a unit still un-integrated, an
    /// owed unit not yet started, an empty run, a deferred phase-boundary gate with no pass since the
    /// last landing, or a run halted on an uncovered criterion) surfaces NO release-ready signal. On a
    /// fully-done run it names `run_branch` and the release-target `base`, and derives the commands
    /// that land it as `to_land` answers. A [`HandOver::Merge`] is `git switch <base>` then `git merge
    /// <run_branch>`, and a [`HandOver::MergeAlone`] that merge, over the resolved base ref as it is
    /// (spec 231). A [`HandOver::PullRequest`] is, over that ref with a leading `origin/` remote prefix
    /// stripped, the two-command unique-head PR handoff (spec 82,
    /// criterion 1, operator decision 2026-09-03): `git push origin <run_branch>:<head>` then
    /// `gh pr create --base <base> --head <head>`, where `<head>` is a per-run-UNIQUE remote
    /// branch (`pr/<spec-stem>-<run-short-id>`, from [`pr_head_branch`]) - NEVER `run_branch`
    /// itself, so a merged PR's deleted head is never the loop's live anchor and successive
    /// PRs from the same spec never conflate. The spec stem and run id are read from `self`
    /// ([`Self::spec_path`], [`Self::run_id`]), folded from this run's own `RunStarted` by
    /// [`Self::apply`]. Purely derived (no new event, no auto-merge, no network action taken
    /// by rigger itself): a resume-by-replay of the same log re-reaches the identical handoff.
    ///
    /// `to_land` answers how a person lands the run, which only its caller can read off the repository,
    /// or `None` once its work has landed, which leaves nothing to hand over (specs 206 and 311). It is
    /// called only once the run is ready, and before `questions`.
    ///
    /// `questions` answers the open questions about the run's spec, `None` for a run with no spec:
    /// every place that says a run is ready to merge names them too (spec 201), so none can take
    /// the handoff without them. It is called only once the run is ready and not landed, since it folds every
    /// run's decisions.
    ///
    /// The gate is [`Self::done`] AND no flagged spec defect -
    /// together the full "done" predicate (§4.1, R6: "every criterion covered + every unit
    /// integrated + every gate green"). An inline gate's green is implied by every unit integrated
    /// (a unit reaches `Integrated` only after its inline gates pass), and [`Self::done`] asks for the
    /// pass of each deferred one. Every criterion covered is enforced by the
    /// coverage gate, whose live witness is the absence of a flagged spec defect. A
    /// `spec_defect` means the run HALTED on a coverage gap (§4.4): even
    /// though every unit it did plan integrated (so `done()` alone may be true), the run has NOT
    /// finished the job, so it must not advertise a release PR. Spec-38-c3 binds release-ready
    /// to the "every criterion covered" sense, not the narrower `done()`.
    pub fn release_ready(
        &self,
        run_branch: &str,
        base: &str,
        to_land: impl FnOnce() -> Option<HandOver>,
        questions: impl FnOnce() -> Option<Vec<questions::Asked>>,
    ) -> Option<ReleaseReady> {
        if !self.done() || self.spec_defect {
            return None;
        }
        let hand_over = to_land()?;
        let integrated_units = self
            .units
            .values()
            .filter(|u| u.status == Status::Integrated)
            .count();
        // The PR base is the release-target BRANCH, not a remote tracking ref: `gh pr create
        // --base` takes a branch name, so strip the default remote's `origin/` prefix
        // (`origin/main` -> `main`). A base that is already a plain branch, or one on another
        // remote, is left intact for the human to adjust.
        // A merge reads the ref itself, so there it stays as recorded.
        let base = match hand_over {
            HandOver::PullRequest => base.strip_prefix("origin/").unwrap_or(base),
            HandOver::Merge | HandOver::MergeAlone => base,
        };
        let pr_command = match hand_over {
            HandOver::PullRequest => {
                let head = pr_head_branch(&self.spec_path, &self.run_id);
                format!(
                    "git push origin {run_branch}:{head}\ngh pr create --base {base} --head {head}"
                )
            }
            HandOver::Merge => format!("git switch {base}\ngit merge {run_branch}"),
            HandOver::MergeAlone => format!("git merge {run_branch}"),
        };
        Some(ReleaseReady {
            run_branch: run_branch.to_string(),
            base: base.to_string(),
            integrated_units,
            hand_over,
            pr_command,
            open_questions: questions().map(|open| open.iter().map(questions::one_line).collect()),
        })
    }

    /// Whether a unit has reached a terminal state (integrated or escalated).
    ///
    /// `Failed` is deliberately NOT terminal. A `Failed` unit has exhausted ONE
    /// remediation attempt but has NOT yet hit `MAX_RETRIES` (which would have folded
    /// to `Escalated`): it is mid-remediation, not done. A window that ends with the
    /// unit `Failed` must let the next window RESUME and continue remediating from the
    /// recorded attempt count - not seed it into `terminal` and skip it forever. Only
    /// `Integrated` (it landed) and `Escalated` (it gave up at the bound, which is
    /// final) are truly terminal; both halt the unit for good.
    pub fn is_terminal(&self, id: &str) -> bool {
        matches!(
            self.units.get(id).map(|u| u.status),
            Some(Status::Integrated) | Some(Status::Escalated)
        )
    }

    /// The halt of the spec-defect stop this run carries (spec 112, criterion 5): the first
    /// unit's, in lexical order, [`Unit::spec_defect_reason`], or `None`.
    pub fn spec_defect_reason(&self) -> Option<&str> {
        self.units.values().find_map(Unit::spec_defect_reason)
    }

    /// Fold the manual-review inbox into [`RunState::manual_review`]: distinct unit ids that
    /// have a [`TYPE_MANUAL_REVIEW`] event and are NOT (yet) terminal.
    ///
    /// This is a SECOND pass over the events, run once by [`project`] after the per-event
    /// fold, because the terminal exclusion needs the FINAL state: a unit that is
    /// manual-reviewed and later integrated (or escalated) must leave the inbox, and event
    /// order does not guarantee the terminal transition follows the pause. Each event's unit is
    /// [`paused_unit`]'s; the result is deduped and lexically ordered (via [`BTreeSet`]) for a
    /// stable render.
    fn fold_manual_review_inbox(&mut self, events: &[Event]) {
        let paused = events.iter().filter_map(paused_unit);
        let inbox: BTreeSet<String> = paused.filter(|unit| !self.is_terminal(unit)).collect();
        self.manual_review = inbox.into_iter().collect();
    }
}

/// Project rebuilds run state from an ordered slice of events.
pub fn project(events: &[Event]) -> Result<RunState, serde_json::Error> {
    let mut r = RunState::new();
    for e in events {
        r.apply(e)?;
    }
    r.fold_manual_review_inbox(events);
    Ok(r)
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use serde_json::json;

    use super::*;
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_GATE_VERDICT};
    use crate::eventstore::META_REPLAY_KEY;
    use crate::run::current_run;
    use crate::test_support::{
        asking_about, at, dated, ev, ev_value, gate_record, run_at, run_at_map,
    };

    #[test]
    fn projects_unit_lifecycle() {
        let events = vec![
            ev(
                TYPE_UNIT_STARTED,
                r#"{"id":"u","needs":["x"],"worktree":"/wt","branch":"b"}"#,
            ),
            ev(
                TYPE_UNIT_STATUS,
                r#"{"id":"u","status":"green","evidence":{"green":"54 passed"}}"#,
            ),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"abc"}"#),
        ];
        let r = project(&events).unwrap();
        assert_eq!(r.units["u"].status, Status::Integrated);
        assert_eq!(r.units["u"].commit, "abc");
        assert_eq!(r.units["u"].depends_on, ["x"]);
        assert_eq!(r.units["u"].branch, "b");
        assert_eq!(
            r.units["u"].evidence.get("green").map(String::as_str),
            Some("54 passed")
        );
        assert!(r.done());
    }

    /// The latest `DagRecorded` says which units plan, as the run's own fold and the read of the
    /// record both answer: one that names none, as an older binary's, says that none does, and a DAG
    /// that plans nothing records only its units. It says what each unit needs landed first and which
    /// gates wait for the run's end too.
    #[test]
    fn the_latest_dag_record_names_the_units_that_plan() {
        let record = |units: &[&str], planning: &[&str]| {
            let owned = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
            DagRecorded::of(&owned(units), owned(planning))
        };
        let both = record(&["u1", "plan"], &["plan"]);
        let wire = r#"{"units":["plan","u1"],"planning":["plan"]}"#;
        assert_eq!(serde_json::to_string(&both).unwrap(), wire);
        let bare = r#"{"units":["u1"]}"#;
        assert_eq!(serde_json::to_string(&record(&["u1"], &[])).unwrap(), bare);
        // (the records in log order, the units that plan)
        let rows: [(&[&str], &[&str]); 4] = [
            (&[], &[]),
            (&[wire], &["plan"]),
            (&[wire, bare], &[]),
            (&[bare, wire], &["plan"]),
        ];
        let needing = r#"{"units":["u1","u2"],"needs":{"u2":["u1"]}}"#;
        let deferring = r#"{"units":["u1"],"deferred":["late"]}"#;
        for body in [needing, deferring] {
            let read = serde_json::from_str::<DagRecorded>(body).unwrap();
            assert_eq!(serde_json::to_string(&read).unwrap(), body);
        }
        let needs = project(&[ev(TYPE_DAG_RECORDED, needing)]).unwrap().needs;
        assert_eq!(
            needs,
            BTreeMap::from([("u2".to_string(), vec!["u1".to_string()])])
        );
        for (records, planning) in rows {
            let log: Vec<Event> = (records.iter())
                .map(|body| ev(TYPE_DAG_RECORDED, body))
                .collect();
            let folded: Vec<String> = project(&log).unwrap().planning.into_iter().collect();
            assert_eq!(folded, planning, "{records:?}");
            assert_eq!(
                recorded_dag(&log).unwrap().planning,
                planning,
                "{records:?}"
            );
        }
    }

    #[test]
    fn folds_intermediate_lifecycle_states() {
        let events = vec![
            ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(TYPE_UNIT_STATUS, r#"{"id":"u","status":"red"}"#),
            ev(TYPE_UNIT_STATUS, r#"{"id":"u","status":"verified"}"#),
        ];
        let r = project(&events).unwrap();
        assert_eq!(r.units["u"].status, Status::Verified);
        assert!(!r.done());
        assert!(!r.is_terminal("u"));
    }

    #[test]
    fn not_done_with_an_escalated_unit() {
        let r = project(&[ev(TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#)]).unwrap();
        assert_eq!(r.units["u"].status, Status::Escalated);
        assert!(!r.done());
        assert!(r.is_terminal("u"));
    }

    #[test]
    fn a_resumed_escalation_reenters_remediation_not_terminal() {
        // Spec 88, criterion 3 (ESCALATION RESUMES): `rigger resume-unit` appends
        // `UnitResumed` on top of an escalated unit. The unit must re-enter
        // remediation exactly as a mid-remediation `Failed` unit does - `is_terminal`
        // false, so a relaunched `rigger run` seeds it into scheduling instead of
        // skipping it forever - and it carries the grant so `rigger status` can name
        // it and the conductor can widen this ONE unit's remediation bound.
        let events = vec![
            ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":3}"#),
            ev(TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            ev(
                TYPE_UNIT_RESUMED,
                r#"{"unit":"u","attempts_granted":2,"by":"operator"}"#,
            ),
        ];
        let r = project(&events).unwrap();
        assert_eq!(r.units["u"].status, Status::Failed);
        assert!(!r.is_terminal("u"), "a resumed unit must not stay terminal");
        // attempts is UNCHANGED by the resume - only the bound widens.
        assert_eq!(r.units["u"].attempts, 3);
        // The new ceiling is attempts-at-resume + attempts_granted.
        assert_eq!(r.units["u"].resume_bound, 5);
        assert_eq!(
            r.units["u"].resumed,
            Some(ResumeGrant {
                by: "operator".to_string(),
                attempts_granted: 2,
            })
        );
    }

    /// THE ATTEMPT THAT FOLLOWS AN ANSWER COSTS NOTHING (spec 202): the mark a waiting piece goes on
    /// by puts it under way again at the attempt the mark numbers, with the attempts counted against
    /// it and the extra ones given to it as they were; that attempt adds nothing to the count
    /// whatever comes of it, and every attempt after it counts one.
    #[test]
    fn a_piece_goes_on_with_an_answer_at_no_cost_to_the_attempts_it_had() {
        let started = || ev_value(TYPE_UNIT_STARTED, json!({"id": "u"}));
        let failed = |count: u32, attempt: u32| {
            let failure = json!({"id": "u", "attempts": count, "attempt": attempt});
            ev_value(TYPE_UNIT_FAILED, failure)
        };
        let failed_before_numbers =
            |count: u32| ev_value(TYPE_UNIT_FAILED, json!({"id": "u", "attempts": count}));
        let handed_back = || ev_value(TYPE_UNIT_ESCALATED, json!({"id": "u"}));
        let given = |attempts: u32| {
            let grant = json!({"unit": "u", "attempts_granted": attempts});
            ev_value(TYPE_UNIT_RESUMED, grant)
        };
        let went_on = |attempt: u32| {
            let mark = json!({"id": "u", "status": "answered", "attempt": attempt});
            ev_value(TYPE_UNIT_STATUS, mark)
        };
        // (the case, the records, where they leave the unit: its status, the count of its
        // attempts, its widened bound, the number of the attempt it is at, that of its latest
        // attempt after an answer, and the count before each of the three attempts from there)
        type Left = (Status, u32, u32, u32, Option<u32>, [u32; 3]);
        let rows: Vec<(&str, Vec<Event>, Left)> = vec![
            (
                "none has failed",
                vec![started()],
                (Status::Grounding, 0, 0, 0, None, [0, 1, 2]),
            ),
            (
                "it went on with none failed",
                vec![started(), handed_back(), went_on(1)],
                (Status::Grounding, 0, 0, 1, Some(1), [0, 0, 1]),
            ),
            (
                "it went on after one failed",
                vec![started(), failed(1, 0), handed_back(), went_on(2)],
                (Status::Grounding, 1, 0, 2, Some(2), [1, 1, 2]),
            ),
            (
                "its attempt after the answer failed",
                vec![
                    started(),
                    failed(1, 0),
                    handed_back(),
                    went_on(2),
                    failed(1, 2),
                ],
                (Status::Failed, 1, 0, 3, Some(2), [1, 2, 3]),
            ),
            (
                "the attempt after that one failed too",
                vec![
                    started(),
                    failed(1, 0),
                    handed_back(),
                    went_on(2),
                    failed(1, 2),
                    failed(2, 3),
                ],
                (Status::Failed, 2, 0, 4, Some(2), [2, 3, 4]),
            ),
            (
                "it waited again and went on with the next answer",
                vec![
                    started(),
                    handed_back(),
                    went_on(1),
                    handed_back(),
                    went_on(2),
                ],
                (Status::Grounding, 0, 0, 2, Some(2), [0, 0, 1]),
            ),
            (
                "it went on with extra attempts given earlier",
                vec![
                    started(),
                    failed(3, 2),
                    handed_back(),
                    given(2),
                    failed(4, 3),
                    handed_back(),
                    went_on(5),
                ],
                (Status::Grounding, 4, 5, 5, Some(5), [4, 4, 5]),
            ),
            (
                "failures recorded before they named their attempt",
                vec![
                    started(),
                    failed_before_numbers(1),
                    failed_before_numbers(2),
                ],
                (Status::Failed, 2, 0, 2, None, [2, 3, 4]),
            ),
        ];
        for (case, records, left) in rows {
            let run = project(&records).unwrap();
            let u = &run.units["u"];
            let at = left.3;
            let before = [at, at + 1, at + 2].map(|number| u.counted_before(number));
            assert_eq!(
                (
                    u.status,
                    u.attempts,
                    u.resume_bound,
                    u.at_attempt,
                    u.free_attempt,
                    before
                ),
                left,
                "{case}"
            );
            assert_eq!(u.reads_as(), left.1 + 1, "{case}: what it reads as");
            assert!(!run.is_terminal("u"), "{case}");
        }
    }

    #[test]
    fn a_second_escalation_retires_the_stale_resume_banner() {
        // "a second escalation after the grant is final again until the next
        // resume": once a resumed unit exhausts its widened bound and escalates
        // again, the OLD grant's banner must clear - `resumed` is `None` again,
        // reading as a plain fresh escalation, not a stale "resumed" fact.
        let events = vec![
            ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":3}"#),
            ev(TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            ev(
                TYPE_UNIT_RESUMED,
                r#"{"unit":"u","attempts_granted":1,"by":"operator"}"#,
            ),
            ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":4}"#),
            ev(TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
        ];
        let r = project(&events).unwrap();
        assert_eq!(r.units["u"].status, Status::Escalated);
        assert!(r.is_terminal("u"));
        assert_eq!(r.units["u"].resumed, None);
    }

    /// Spec 112, criterion 5 (*The stop*): a plan-critique stop's escalation carries its halt
    /// text as `reason`, which the fold carries onto the unit and each `UnitEscalated`
    /// overwrites; a record without the field folds an empty reason and reads as today. The
    /// unit's spec-defect reason, and the run's, is that reason while the unit stays escalated:
    /// a resume retires it, and a reasonless re-escalation clears it.
    #[test]
    fn an_escalation_folds_its_reason_and_a_reasonless_one_reads_as_today() {
        let stop = ev(
            TYPE_UNIT_ESCALATED,
            r#"{"id":"g","reason":"amend the spec"}"#,
        );
        let plain = ev(TYPE_UNIT_ESCALATED, r#"{"id":"g"}"#);
        let resumed = ev(TYPE_UNIT_RESUMED, r#"{"unit":"g","attempts_granted":1}"#);
        let fold = |events: &[Event]| {
            let r = project(events).unwrap();
            let g = &r.units["g"];
            (
                g.status,
                g.escalation_reason.clone(),
                g.spec_defect_reason().map(str::to_string),
                r.spec_defect_reason().map(str::to_string),
            )
        };
        let stopped = Some("amend the spec".to_string());
        assert_eq!(
            [
                fold(std::slice::from_ref(&stop)),
                fold(std::slice::from_ref(&plain)),
                fold(&[stop.clone(), resumed.clone()]),
                fold(&[stop, resumed, plain]),
            ],
            [
                (
                    Status::Escalated,
                    "amend the spec".to_string(),
                    stopped.clone(),
                    stopped
                ),
                (Status::Escalated, String::new(), None, None),
                (Status::Failed, "amend the spec".to_string(), None, None),
                (Status::Escalated, String::new(), None, None),
            ]
        );
    }

    #[test]
    fn a_failed_unit_is_not_terminal() {
        // A unit that FAILED a review/gate but has NOT yet escalated (attempts < the
        // bound) is mid-remediation, not done. It must NOT be treated as terminal -
        // otherwise resume seeds it into `terminal` and skips it forever, and it never
        // finishes its remediation across windows.
        let r = project(&[ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#)]).unwrap();
        assert_eq!(r.units["u"].status, Status::Failed);
        assert_eq!(r.units["u"].attempts, 1);
        assert!(
            !r.is_terminal("u"),
            "a Failed-but-not-escalated unit is transient (mid-remediation), not terminal"
        );
        // The folded attempt count is preserved so resume can continue remediating from
        // it rather than restarting the counter.
        assert!(
            !r.done(),
            "a Failed unit is not Integrated, so the run is not done"
        );
    }

    #[test]
    fn a_unit_failed_cause_is_folded_and_a_causeless_event_reads_as_empty() {
        // spec 69, criterion 3 (the cause wire): `cause` is additive and
        // serde-defaulted, so a `UnitFailed` that carries one folds it onto the unit
        // (raw passthrough, mirroring how `attempts` already folds), and a prior event
        // that carries none decodes as empty rather than erroring - the empty string is
        // the "cause-less" signal a reader (e.g. `blocker`) defaults to "unknown".
        let r = project(&[ev(
            TYPE_UNIT_FAILED,
            r#"{"id":"u","attempts":1,"cause":"gate:fmt"}"#,
        )])
        .unwrap();
        assert_eq!(r.units["u"].cause, "gate:fmt");

        let causeless = project(&[ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#)]).unwrap();
        assert_eq!(causeless.units["u"].cause, "");
    }

    #[test]
    fn a_later_unit_failed_overwrites_the_folded_cause() {
        // The fold reflects the LATEST failure's cause (mirrors `attempts`, which the
        // existing fold already overwrites unconditionally each `UnitFailed`): a unit
        // that failed on a gate and then, on its next attempt, was rejected by review
        // reads the review's cause, not the stale gate one.
        let r = project(&[
            ev(
                TYPE_UNIT_FAILED,
                r#"{"id":"u","attempts":1,"cause":"gate:fmt"}"#,
            ),
            ev(
                TYPE_UNIT_FAILED,
                r#"{"id":"u","attempts":2,"cause":"reject"}"#,
            ),
        ])
        .unwrap();
        assert_eq!(r.units["u"].cause, "reject");
    }

    #[test]
    fn a_unit_failed_bound_is_folded_from_the_latest_failure_and_an_unstamped_one_reads_zero() {
        // The bound rides each `UnitFailed` like `cause`: the fold keeps the LATEST failure's
        // (a resume grant widens it between two failures), and a prior event that predates
        // the field decodes as 0, the unstamped value a reader resolves from the defaults.
        let r = project(&[
            ev(
                TYPE_UNIT_FAILED,
                r#"{"id":"u","attempts":1,"cause":"gate:fmt","max_retries":2}"#,
            ),
            ev(
                TYPE_UNIT_FAILED,
                r#"{"id":"u","attempts":2,"cause":"gate:fmt","max_retries":4}"#,
            ),
        ])
        .unwrap();
        assert_eq!(r.units["u"].max_retries, 4);

        let unstamped = project(&[ev(TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#)]).unwrap();
        assert_eq!(unstamped.units["u"].max_retries, 0);
    }

    /// A UNIT'S KEEPS ACCUMULATE: each `UnitFailed`'s kept trees, then its `UnitEscalated`'s, fold
    /// onto the unit after the ones before, a repeat once, and a later record never clears them; a
    /// record that predates the field folds none.
    #[test]
    fn a_units_kept_trees_accumulate_on_the_unit() {
        const ONE: &str = r#"{"reference":"rigger/kept/u","commit":"aaa"}"#;
        const TWO: &str = r#"{"reference":"rigger/kept/u","commit":"bbb"}"#;
        let kept = |commit: &str| Kept {
            reference: "rigger/kept/u".to_string(),
            commit: commit.to_string(),
        };
        // Each row: the `kept` field of each `UnitFailed` in turn, then of the `UnitEscalated`
        // after them (`None` leaves it out), and the keeps folded.
        type Row = (
            &'static str,
            &'static [Option<&'static str>],
            Option<&'static str>,
            Vec<Kept>,
        );
        let cases: [Row; 8] = [
            ("a keep recorded", &[Some(ONE)], None, vec![kept("aaa")]),
            (
                "a keep the escalation records",
                &[None],
                Some(ONE),
                vec![kept("aaa")],
            ),
            (
                "a keep the escalation records after a failure's",
                &[Some(ONE)],
                Some(TWO),
                vec![kept("aaa"), kept("bbb")],
            ),
            (
                "a keep the escalation repeats",
                &[Some(ONE)],
                Some(ONE),
                vec![kept("aaa")],
            ),
            (
                "a later keep after it",
                &[Some(ONE), Some(TWO)],
                None,
                vec![kept("aaa"), kept("bbb")],
            ),
            (
                "a later failure keeping nothing",
                &[Some(ONE), Some(""), None],
                None,
                vec![kept("aaa")],
            ),
            ("a repeat", &[Some(ONE), Some(ONE)], None, vec![kept("aaa")]),
            ("a record that predates the field", &[None], None, vec![]),
        ];
        for (row, failures, escalated, keeps) in cases {
            let field = |kept: &Option<&str>| {
                kept.map(|k| format!(r#","kept":[{k}]"#))
                    .unwrap_or_default()
            };
            let escalated = ev(
                TYPE_UNIT_ESCALATED,
                &format!(r#"{{"id":"u"{}}}"#, field(&escalated)),
            );
            let events: Vec<_> = failures
                .iter()
                .enumerate()
                .map(|(n, kept)| {
                    ev(
                        TYPE_UNIT_FAILED,
                        &format!(r#"{{"id":"u","attempts":{}{}}}"#, n + 1, field(kept)),
                    )
                })
                .chain([escalated])
                .collect();
            assert_eq!(project(&events).unwrap().units["u"].keeps, keeps, "{row}");
        }
    }

    /// A UNIT'S RE-CHOICES ARE LAID OVER EACH OTHER: each `UnitFailed`'s `run_at` replaces the
    /// entries of the agents it names whole and leaves every other agent's. A failure that
    /// carries none, a resume, a new start and an integration each change nothing.
    #[test]
    fn a_units_failures_lay_their_choices_over_the_ones_before() {
        const FIRST: (&str, &str) = (
            TYPE_UNIT_FAILED,
            r#"{"id":"u","run_at":{"worker":{"models":["model-b"],"effort":"","why":"it is subtle","by":"adjudicator"}}}"#,
        );
        const OF_ANOTHER_AGENT: (&str, &str) = (
            TYPE_UNIT_FAILED,
            r#"{"id":"u","run_at":{"judge":{"models":["model-c"],"effort":"low","why":"it is short","by":"adjudicator"}}}"#,
        );
        const OF_THE_SAME_AGENT: (&str, &str) = (
            TYPE_UNIT_FAILED,
            r#"{"id":"u","run_at":{"worker":{"models":[],"effort":"high","why":"it missed a case","by":"adjudicator"}}}"#,
        );
        const OF_NONE: (&str, &str) = (TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#);
        let first = || run_at(&["model-b"], "", "it is subtle", "adjudicator");
        let judge = run_at(&["model-c"], "low", "it is short", "adjudicator");
        let effort_only = run_at(&[], "high", "it missed a case", "adjudicator");
        type Row<'a> = (&'a str, &'a [(&'a str, &'a str)], RunAtMap);
        let cases: [Row; 5] = [
            ("a failure with none", &[OF_NONE], run_at_map([])),
            ("one choice", &[FIRST], run_at_map([("worker", first())])),
            (
                "a later choice for another agent",
                &[FIRST, OF_ANOTHER_AGENT],
                run_at_map([("worker", first()), ("judge", judge)]),
            ),
            (
                "a later choice for the same agent",
                &[FIRST, OF_THE_SAME_AGENT],
                run_at_map([("worker", effort_only)]),
            ),
            (
                "every later event that states none",
                &[
                    FIRST,
                    OF_NONE,
                    (
                        TYPE_UNIT_RESUMED,
                        r#"{"unit":"u","attempts_granted":1,"by":"operator"}"#,
                    ),
                    (TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
                    (TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"abc"}"#),
                ],
                run_at_map([("worker", first())]),
            ),
        ];
        for (row, events, expected) in cases {
            let events: Vec<_> = events.iter().map(|(type_, body)| ev(type_, body)).collect();
            assert_eq!(
                project(&events).unwrap().units["u"].run_at,
                expected,
                "{row}"
            );
        }
    }

    #[test]
    fn a_failing_deferred_gate_gates_done() {
        // A deferred gate that failed at the phase boundary must gate `done`, even when
        // every unit integrated - a deferred failure is never reported as a finished run.
        let r = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u","spec_criterion":"crit"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"abc"}"#),
            ev(TYPE_DEFERRED_GATE_FAILED, r#"{"gate":"itest"}"#),
        ])
        .unwrap();
        assert!(r.deferred_gate_failed());
        // Every unit integrated, yet the run is not done because a deferred gate failed.
        assert!(r.units.values().all(|u| u.status == Status::Integrated));
        assert!(!r.done(), "a failing deferred gate must gate `done`");
    }

    /// EACH END-OF-RUN GATE KEEPS WHEN IT CAME TO STAND AS IT DOES: a failure since its earliest
    /// record after the gate's last pass and the last landing, a pass since its newest. A landing
    /// answers for a gate the plan names and for a pass, and leaves the failure of a gate no plan
    /// names; a plan that drops a gate leaves nothing of it.
    #[test]
    fn an_end_of_run_gate_keeps_when_its_failure_began_and_when_it_last_passed() {
        let verdict = |gate: &str, pass: bool, secs: u64| {
            let said = ev_value(TYPE_GATE_VERDICT, json!({"gate": gate, "pass": pass}));
            let key = deferred_gate_verdict_key(gate);
            dated(said.with_meta(META_REPLAY_KEY, key), secs)
        };
        let plan = |gates: &[&str], secs: u64| {
            let plan = json!({"units": ["u"], "deferred": gates});
            dated(ev_value(TYPE_DAG_RECORDED, plan), secs)
        };
        let landed = |secs: u64| dated(ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u"}"#), secs);
        let told = |gate: &str, secs: u64| {
            dated(
                ev_value(TYPE_DEFERRED_GATE_FAILED, json!({"gate": gate})),
                secs,
            )
        };
        let both = || plan(&["e2e", "lint"], 1);
        // (the case, the records, each failed gate and since when, when one last passed)
        type Row = (
            &'static str,
            Vec<Event>,
            Vec<(&'static str, u64)>,
            Option<u64>,
        );
        let rows: [Row; 9] = [
            ("none has run", vec![both(), landed(2)], vec![], None),
            (
                "a failure is told twice over, and fails again at the next start",
                vec![
                    both(),
                    landed(2),
                    verdict("e2e", false, 10),
                    told("e2e", 11),
                    verdict("e2e", false, 20),
                ],
                vec![("e2e", 10)],
                None,
            ),
            (
                "a failure told with no verdict",
                vec![both(), landed(2), told("e2e", 11)],
                vec![("e2e", 11)],
                None,
            ),
            (
                "one fails and one passes",
                vec![
                    both(),
                    landed(2),
                    verdict("lint", true, 9),
                    verdict("e2e", false, 10),
                ],
                vec![("e2e", 10)],
                Some(9),
            ),
            (
                "both fail",
                vec![
                    both(),
                    landed(2),
                    verdict("lint", false, 9),
                    verdict("e2e", false, 10),
                ],
                vec![("e2e", 10), ("lint", 9)],
                None,
            ),
            (
                "one that failed passes, passes again, and the other passed between",
                vec![
                    both(),
                    landed(2),
                    verdict("e2e", false, 10),
                    verdict("e2e", true, 20),
                    verdict("lint", true, 30),
                    verdict("e2e", true, 40),
                ],
                vec![],
                Some(40),
            ),
            (
                "one that failed and passed fails again",
                vec![
                    both(),
                    landed(2),
                    verdict("e2e", false, 10),
                    verdict("e2e", true, 20),
                    verdict("e2e", false, 30),
                ],
                vec![("e2e", 30)],
                None,
            ),
            (
                "a landing ends what came before it, but of a gate no plan names",
                vec![
                    both(),
                    verdict("e2e", false, 10),
                    verdict("lint", true, 11),
                    verdict("old", false, 12),
                    landed(20),
                    verdict("e2e", false, 30),
                ],
                vec![("e2e", 30), ("old", 12)],
                None,
            ),
            (
                "the plan drops the one that failed",
                vec![
                    both(),
                    landed(2),
                    verdict("e2e", false, 10),
                    plan(&["lint"], 11),
                ],
                vec![],
                None,
            ),
        ];
        for (case, events, failed, passed) in rows {
            let run = project(&events).unwrap();
            let failed: Vec<(&str, SystemTime)> = failed
                .into_iter()
                .map(|(gate, secs)| (gate, at(secs)))
                .collect();
            assert_eq!(
                (
                    run.failed_at_the_end().collect::<Vec<_>>(),
                    run.last_pass_at_the_end(),
                    run.deferred_gate_failed(),
                ),
                (failed.clone(), passed.map(at), !failed.is_empty()),
                "{case}"
            );
        }
    }

    #[test]
    fn short_run_id_truncates_to_twelve_chars_and_passes_shorter_ids_through() {
        assert_eq!(
            short_run_id("7ad52031-01f1-4d37-aa19-ad48090f84a5"),
            "7ad52031-01f"
        );
        assert_eq!(short_run_id("r1"), "r1");
        assert_eq!(short_run_id(""), "");
    }

    #[test]
    fn names_an_item_reads_the_item_prefix_at_the_start_or_after_a_slash() {
        let rows: [(&str, bool); 8] = [
            ("rigger/item/x", true),
            ("refs/heads/rigger/item/x", true),
            ("heads/rigger/item/x", true),
            ("origin/rigger/item/x", true),
            ("refs/remotes/origin/rigger/item/x", true),
            ("origin/main", false),
            ("myrigger/item/x", false),
            ("rigger/items/x", false),
        ];
        for (base, names) in rows {
            assert_eq!(names_an_item(base), names, "{base}");
        }
    }

    #[test]
    fn spec_stem_extracts_and_sanitizes_the_file_stem() {
        assert_eq!(
            spec_stem("specs/80-criteria-survive-extraction.md"),
            "80-criteria-survive-extraction"
        );
        assert_eq!(spec_stem("spec.md"), "spec");
        assert_eq!(spec_stem(""), "");
        // Any character outside [A-Za-z0-9._-] becomes a single collapsed `-`, and the
        // result is trimmed of leading/trailing `-`/`.` - git refuses a ref component that
        // starts or ends with either.
        assert_eq!(spec_stem("specs/a weird spec!!.md"), "a-weird-spec");
        assert_eq!(
            spec_stem("specs/ leading and trailing .md"),
            "leading-and-trailing"
        );
    }

    #[test]
    fn spec_number_is_the_digits_a_spec_file_name_begins_with() {
        let rows = [
            ("specs/325-x.md", Some("325")),
            ("83-a-b", Some("83")),
            ("specs/83.md", Some("83")),
            ("notes", None),
            ("3d-model", None),
            ("", None),
        ];
        for (path, number) in rows {
            assert_eq!(spec_number(path).as_deref(), number, "{path}");
        }
    }

    #[test]
    fn pr_head_branch_combines_stem_and_short_run_id_and_degrades_gracefully() {
        assert_eq!(
            pr_head_branch(
                "specs/82-unique-pr-heads.md",
                "7ad52031-01f1-4d37-aa19-ad48090f84a5"
            ),
            "pr/82-unique-pr-heads-7ad52031-01f"
        );
        // No spec path (a no-spec workflow run): degrades to the run-short-id alone.
        assert_eq!(pr_head_branch("", "abcdef012345"), "pr/abcdef012345");
        // No run id (should not arise on a real run - every run mints a RunStarted before
        // any unit starts): degrades to the stem alone rather than a malformed name.
        assert_eq!(
            pr_head_branch("specs/82-unique-pr-heads.md", ""),
            "pr/82-unique-pr-heads"
        );
        // Two runs of the SAME spec differ only in run id - the head is unique by
        // construction (the operator decision this criterion implements).
        let a = pr_head_branch("specs/82-unique-pr-heads.md", "run-a");
        let b = pr_head_branch("specs/82-unique-pr-heads.md", "run-b");
        assert_ne!(a, b);
    }

    #[test]
    fn release_ready_surfaces_only_a_done_run() {
        // Spec 38 criterion 3 (the ready-to-release handoff): on a DONE run the projection
        // yields the summary naming the run branch, the release-target base, the
        // integrated-unit count, and the exact PR command; a run that is NOT done yields
        // None so no release-ready signal is ever surfaced for unfinished work.
        //
        // Spec 82, criterion 1 (the status handoff is unique): the PR command is now the
        // two-command unique-head flow, with the head derived from this run's own
        // RunStarted (spec stem + run-short-id) - never the literal run branch as `--head`.

        // A done run (one integrated unit) IS release-ready. Seeded with a RunStarted whose
        // run id is deliberately LONGER than 12 characters, so the assertions below also
        // prove the run-short-id truncation, not just pass a pre-truncated id through.
        let done = project(&[
            ev(
                TYPE_RUN_STARTED,
                r#"{"run":"7ad52031-01f1-4d37-aa19-ad48090f84a5","spec":"specs/82-unique-pr-heads.md"}"#,
            ),
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
        ])
        .unwrap();
        let rr = done
            .release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                || None,
            )
            .expect("a done run is release-ready");
        assert_eq!(rr.run_branch, "rigger-run");
        // The release target is the base ref with the `origin/` remote prefix stripped, so
        // the PR command targets the branch (`main`), not the tracking ref (`origin/main`).
        assert_eq!(rr.base, "main");
        assert_eq!(rr.integrated_units, 1);
        let head = "pr/82-unique-pr-heads-7ad52031-01f";
        assert_eq!(
            rr.pr_command,
            format!("git push origin rigger-run:{head}\ngh pr create --base main --head {head}"),
            "the PR command is the two-command unique-head flow, head = spec-stem-run-short-id"
        );
        assert!(
            !rr.pr_command.contains("--head rigger-run"),
            "the literal `--head <run_branch>` form must never appear: {}",
            rr.pr_command
        );
        // The human render names all facts on the status surface, each command its own
        // indented line.
        let text = rr.lines().join("\n");
        assert!(text.contains("rigger-run"), "{text}");
        assert!(text.contains("main"), "{text}");
        assert!(text.contains("1 unit"), "{text}");
        assert!(
            text.contains(&format!("git push origin rigger-run:{head}")),
            "{text}"
        );
        assert!(
            text.contains(&format!("gh pr create --base main --head {head}")),
            "{text}"
        );
        assert!(!text.contains("--head rigger-run"), "{text}");

        // A base that is already a plain branch name is passed through unchanged; the head
        // (derived from spec/run id, not base) is unaffected.
        let plain = done
            .release_ready(
                "rigger-run",
                "develop",
                || Some(HandOver::PullRequest),
                || None,
            )
            .unwrap();
        assert_eq!(plain.base, "develop");
        assert_eq!(
            plain.pr_command,
            format!("git push origin rigger-run:{head}\ngh pr create --base develop --head {head}")
        );

        // A run with a not-yet-integrated unit surfaces NO release-ready signal.
        let running = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
            ev(TYPE_UNIT_STARTED, r#"{"id":"u2"}"#),
        ])
        .unwrap();
        assert!(running
            .release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                || None
            )
            .is_none());

        // An empty run (nothing landed) is not release-ready.
        assert!(RunState::new()
            .release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                || None
            )
            .is_none());

        // A failing deferred phase-boundary gate is never release-ready, even with every
        // unit integrated - it must not be reported as a finished, releasable run.
        let deferred_failed = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
            ev(TYPE_DEFERRED_GATE_FAILED, r#"{"gate":"itest"}"#),
        ])
        .unwrap();
        assert!(deferred_failed
            .release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                || None
            )
            .is_none());

        // A run that HALTED on a coverage gap (a flagged SpecDefect) is never
        // release-ready, even though the one unit it did plan integrated: a
        // spec-defective run has NOT finished the job (spec-38-c3 binds release-ready to
        // the "every criterion covered" sense, not the narrower `done()`),
        // so it must surface NO release-ready signal. `done()` alone would let this
        // through and advertise a PR for a run that stopped on an uncovered criterion.
        let spec_defective = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
            ev(TYPE_SPEC_DEFECT, r#"{"criterion":"c2"}"#),
        ])
        .unwrap();
        assert!(
            spec_defective.done(),
            "the un-fixed gate: done() is still true"
        );
        assert!(
            spec_defective
                .release_ready(
                    "rigger-run",
                    "origin/main",
                    || Some(HandOver::PullRequest),
                    || None
                )
                .is_none(),
            "a run halted on a coverage gap (SpecDefect) surfaces no release-ready signal"
        );
    }

    /// WHOSE RUN A GATE RECORD'S KEY NAMES (spec 326): the unit, the attempt and the tree, of a run of the
    /// unit's own gate and of one on the merged tree, run again or checked again at the same attempt
    /// included; no other kind of gate record names one, nor does a key that says no attempt.
    #[test]
    fn a_gate_records_key_names_whose_run_it_is_at_which_attempt_and_on_which_tree() {
        let own = |unit, attempt| Some((unit, attempt, false));
        let merged = |unit, attempt| Some((unit, attempt, true));
        // (the key, the unit, the attempt and whether it ran on the merged tree)
        type Row = (&'static str, Option<(&'static str, u32, bool)>);
        let rows: [Row; 19] = [
            ("u/gate:test#0", own("u", 0)),
            ("u/gate:test#2~retry1", own("u", 2)),
            ("u/gate:test~reverify3#1", own("u", 1)),
            ("a/b/gate:x/y:z#4", own("a/b", 4)),
            ("u/gate:a#7#1", own("u", 1)),
            ("deferred/gate:late#0", own("deferred", 0)),
            ("u/postmerge-gate:test#0", merged("u", 0)),
            ("u/postmerge-gate:test#2~retry1", merged("u", 2)),
            ("u/postmerge-gate:test~reverify3#1", merged("u", 1)),
            ("u/gate:test", None),
            ("u/postmerge-gate:test", None),
            ("u/gate-skip:test#0", None),
            ("u/postmerge-gate-skip:test#0", None),
            ("u/gate-verb:test@abc#0", None),
            ("checkin/first-gate:test#0", None),
            ("u/gates-settled:00ff", None),
            ("deferred/gate:late", None),
            ("deferred/gate:late~reverify1", None),
            ("u/implementer#0", None),
        ];
        for (key, want) in rows {
            let run = run_of_gate_key(key);
            let run = run.map(|run| (run.unit, run.attempt, run.is_on_merged_tree));
            assert_eq!(run, want, "{key}");
        }
    }

    /// A RUN IS DONE, AND OFFERED, ONLY WITH A PASS OF EACH GATE IT DEFERS SINCE ITS LAST LANDING
    /// (specs 206 and 312): with every unit landed, both wait for the pass of every gate the latest
    /// `DagRecorded` defers. Only the deferred gate's own verdict is that pass, whether it was run once
    /// or again, a verdict from before the last landing answers for nothing, and a failure is answered
    /// by a later pass. A run whose record names no gate waits for none, and one that failed in it
    /// keeps it from done until it passes.
    #[test]
    fn release_ready_waits_for_the_pass_of_every_deferred_gate() {
        let dag = |deferred: &[&str]| {
            let body = serde_json::json!({"units": ["u1"], "deferred": deferred});
            ev_value(TYPE_DAG_RECORDED, body)
        };
        let verdict = gate_record;
        let ran = |key: &str, gate: &str, pass: bool| {
            verdict(key, serde_json::json!({"gate": gate, "pass": pass}))
        };
        let late = "deferred/gate:late";
        let again = "deferred/gate:late~reverify1";
        let passed = ran(late, "late", true);
        let settled = serde_json::json!({"gate": "", "pass": true, "skipped": true});
        let unkeyed = ev_value(
            crate::contextgraph::TYPE_GATE_VERDICT,
            serde_json::json!({"gate": "late", "pass": true}),
        );
        let red = |key: &str| {
            let failure = ev(TYPE_DEFERRED_GATE_FAILED, r#"{"gate":"late"}"#);
            [ran(key, "late", false), failure]
        };
        let [red_verdict, failure] = red(late);
        let [red_again, failure_again] = red(again);
        let lands = |id: &str| {
            let body = serde_json::json!({"id": id, "commit": "abc"});
            ev_value(TYPE_UNIT_INTEGRATED, body)
        };
        // (the case, the records beside the landed unit, whether the run is done and offered)
        let rows = [
            (
                "a record that names none, an older run's",
                vec![ev(TYPE_DAG_RECORDED, r#"{"units":["u1"]}"#)],
                true,
            ),
            (
                "passed, then a last landing",
                vec![dag(&["late"]), passed.clone(), lands("u2")],
                false,
            ),
            (
                "passed, then a last landing, and passed again",
                vec![
                    dag(&["late"]),
                    passed.clone(),
                    lands("u2"),
                    ran(again, "late", true),
                ],
                true,
            ),
            (
                "failed, then a last landing",
                vec![
                    dag(&["late"]),
                    red_verdict.clone(),
                    failure.clone(),
                    lands("u2"),
                ],
                false,
            ),
            (
                "failed, then a last landing, and passed",
                vec![
                    dag(&["late"]),
                    red_verdict.clone(),
                    failure.clone(),
                    lands("u2"),
                    ran(again, "late", true),
                ],
                true,
            ),
            (
                "failed, and passed when it ran again",
                vec![
                    dag(&["late"]),
                    red_verdict.clone(),
                    failure.clone(),
                    ran(again, "late", true),
                ],
                true,
            ),
            (
                "failed twice",
                vec![
                    dag(&["late"]),
                    red_verdict.clone(),
                    failure.clone(),
                    red_again,
                    failure_again,
                ],
                false,
            ),
            (
                "failed, and a later record drops the gate",
                vec![
                    dag(&["late"]),
                    red_verdict.clone(),
                    failure.clone(),
                    dag(&[]),
                ],
                true,
            ),
            (
                "passed, then a last landing, no record naming the gate",
                vec![passed.clone(), lands("u2")],
                true,
            ),
            (
                "failed, then a last landing, no record naming the gate",
                vec![failure.clone(), lands("u2")],
                false,
            ),
            (
                "a red verdict its driver died after, no record naming the gate",
                vec![red_verdict.clone()],
                false,
            ),
            (
                "passed, then a last landing, then the record that names the gate",
                vec![passed.clone(), lands("u2"), dag(&["late"])],
                false,
            ),
            (
                "failed, then a last landing and the record that names the gate, and passed",
                vec![
                    failure,
                    lands("u2"),
                    dag(&["late"]),
                    ran(again, "late", true),
                ],
                true,
            ),
            ("not run", vec![dag(&["late"])], false),
            ("passed", vec![dag(&["late"]), passed.clone()], true),
            (
                "one of two passed",
                vec![dag(&["late", "scan"]), passed.clone()],
                false,
            ),
            (
                "both passed",
                vec![
                    dag(&["late", "scan"]),
                    passed.clone(),
                    ran("deferred/gate:scan", "scan", true),
                ],
                true,
            ),
            ("red", vec![dag(&["late"]), ran(late, "late", false)], false),
            (
                "passed when it ran again",
                vec![dag(&["late"]), ran(again, "late", true)],
                true,
            ),
            (
                "passed, then red when it ran again",
                vec![dag(&["late"]), passed.clone(), ran(again, "late", false)],
                false,
            ),
            (
                "a pass of that gate for a unit",
                vec![dag(&["late"]), ran("u1/gate:late#0", "late", true)],
                false,
            ),
            (
                "a pass of that gate for a unit named deferred",
                vec![
                    dag(&["late"]),
                    ran("deferred/gate:late#0", "late", true),
                    ran("deferred/gate:late~reverify1#0", "late", true),
                ],
                false,
            ),
            (
                "a failure of that gate for a unit named deferred",
                vec![
                    dag(&["late"]),
                    ran("deferred/gate:late#0", "late", false),
                    passed.clone(),
                ],
                true,
            ),
            (
                "a pass an agent asked for",
                vec![dag(&["late"]), ran("u1/gate-verb:late@abc#0", "late", true)],
                false,
            ),
            (
                "a settle record",
                vec![dag(&["late"]), verdict("deferred/gates-settled:0", settled)],
                false,
            ),
            (
                "a verdict with no key",
                vec![dag(&["late"]), unkeyed],
                false,
            ),
            (
                "a verdict of another shape",
                vec![dag(&["late"]), verdict(late, serde_json::json!("pass"))],
                false,
            ),
            (
                "a later record drops the gate",
                vec![dag(&["late"]), dag(&[])],
                true,
            ),
            (
                "a later record defers one more",
                vec![dag(&["late"]), passed.clone(), dag(&["late", "scan"])],
                false,
            ),
            (
                "a pass recorded before the record that names its gate",
                vec![passed, dag(&["late"])],
                true,
            ),
        ];
        for (case, records, offered) in rows {
            let landed = vec![
                ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
                ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
            ];
            let run = project(&[landed, records].concat()).unwrap();
            let ready = run.release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                || None,
            );
            assert_eq!((run.done(), ready.is_some()), (offered, offered), "{case}");
        }
    }

    /// HOW A DONE RUN IS LANDED IS ITS CALLER'S WORD (spec 231): with a remote, the push and the pull
    /// request against the base's branch; with none, the switch to the base and the merge, or the
    /// merge alone, the base named as the run recorded it; and nothing once it has landed. Every
    /// command is a line of its own under what it does.
    #[test]
    fn a_ready_run_is_handed_over_by_the_commands_that_land_it() {
        let done = project(&[
            ev(TYPE_RUN_STARTED, r#"{"run":"r1","spec":"specs/x.md"}"#),
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
        ])
        .unwrap();
        // (how it is landed, the base named, what is said of it, the commands)
        let rows = [
            (
                HandOver::PullRequest,
                "trunk",
                "open a PR to \"trunk\"",
                &[
                    "git push origin rigger/item/x:pr/x-r1",
                    "gh pr create --base trunk --head pr/x-r1",
                ][..],
            ),
            (
                HandOver::Merge,
                "origin/trunk",
                "merge into \"origin/trunk\"",
                &["git switch origin/trunk", "git merge rigger/item/x"],
            ),
            (
                HandOver::MergeAlone,
                "origin/trunk",
                "merge into the branch you are on, its base \"origin/trunk\" being no local branch",
                &["git merge rigger/item/x"],
            ),
        ];
        for (hand_over, base, said, commands) in rows {
            let ready = done
                .release_ready("rigger/item/x", "origin/trunk", || Some(hand_over), || None)
                .unwrap();
            assert_eq!(ready.base, base, "{hand_over:?}");
            assert_eq!(ready.pr_command, commands.join("\n"), "{hand_over:?}");
            let mut lines = vec![format!(
                "release-ready: run branch \"rigger/item/x\" is ready to {said} (1 unit integrated)"
            )];
            lines.extend(commands.iter().map(|command| format!("  {command}")));
            assert_eq!(ready.lines(), lines, "{hand_over:?}");
        }
        let unasked = || panic!("a landed run folds no questions");
        let landed = done.release_ready("rigger/item/x", "origin/trunk", || None, unasked);
        assert_eq!(landed, None);
    }

    /// THE HAND-OVER SAYS WHAT IS STILL OPEN ABOUT THE SPEC (spec 201): the lines after the PR
    /// commands name each question on a line of its own, or say none, and the wire carries the same
    /// lines; a run with no spec to ask about says nothing in either. A run not ready to merge never
    /// folds the questions.
    #[test]
    fn a_ready_run_names_the_open_questions_or_none_and_an_unready_one_never_folds_them() {
        let ask = |id: &str| ev_value(TYPE_DECISION_MADE, asking_about(id, "specs/x.md"));
        let open = crate::questions::asked(&[ask("q-1"), ask("q-2")]);
        let named: Vec<String> = open.iter().map(crate::questions::one_line).collect();
        let none = "  open questions about its spec: none".to_string();
        let listed = vec![
            "  open questions about its spec:".to_string(),
            format!("    {}", named[0]),
            format!("    {}", named[1]),
        ];
        let done = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u1","commit":"abc"}"#),
        ])
        .unwrap();
        // (the questions, the lines after the commands, what the wire carries)
        let rows = [
            (None, vec![], None),
            (Some(vec![]), vec![none], Some(serde_json::json!([]))),
            (Some(open), listed, Some(serde_json::json!(named))),
        ];
        for (questions, lines, wire) in rows {
            let ready = done
                .release_ready(
                    "rigger-run",
                    "origin/main",
                    || Some(HandOver::PullRequest),
                    || questions,
                )
                .unwrap();
            assert_eq!(ready.lines()[3..], lines);
            let sent = serde_json::to_value(&ready).unwrap();
            assert_eq!(sent.get("open_questions"), wire.as_ref());
        }

        let running = project(&[ev(TYPE_UNIT_STARTED, r#"{"id":"u1"}"#)]).unwrap();
        let unread = || panic!("an unfinished run folds no questions");
        assert_eq!(
            running.release_ready(
                "rigger-run",
                "origin/main",
                || Some(HandOver::PullRequest),
                unread
            ),
            None
        );
    }

    #[test]
    fn manual_review_inbox_folds_fallback_dedup_and_drops_terminal() {
        // The action-needed inbox: distinct, non-terminal units with a ManualReview.
        // Exercises every arm of `fold_manual_review_inbox` in one projection:
        //   a - `unit` field, emitted TWICE  -> deduped to one entry, not terminal
        //   b - only the `id` field present  -> picked up via the id fallback
        //   c - manual-reviewed then INTEGRATED -> dropped (terminal exclusion)
        //   d - manual-reviewed then ESCALATED  -> dropped (terminal exclusion)
        let events = vec![
            ev(TYPE_UNIT_STARTED, r#"{"id":"a"}"#),
            ev(TYPE_MANUAL_REVIEW, r#"{"id":"a","unit":"a"}"#),
            // Duplicate ManualReview for the same unit must not double-list it.
            ev(TYPE_MANUAL_REVIEW, r#"{"id":"a","unit":"a"}"#),
            // Only the generic `id` field, no `unit` - the fallback must still list it.
            ev(TYPE_MANUAL_REVIEW, r#"{"id":"b"}"#),
            // Manual-reviewed then integrated: the terminal transition drops it.
            ev(TYPE_UNIT_STARTED, r#"{"id":"c"}"#),
            ev(TYPE_MANUAL_REVIEW, r#"{"id":"c","unit":"c"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"c","commit":"abc"}"#),
            // Manual-reviewed then escalated: escalation is terminal too, so it drops.
            ev(TYPE_MANUAL_REVIEW, r#"{"id":"d","unit":"d"}"#),
            ev(TYPE_UNIT_ESCALATED, r#"{"id":"d"}"#),
        ];
        let r = project(&events).unwrap();
        // Deduped, lexically ordered, terminal units excluded: only a and b remain.
        assert_eq!(r.manual_review, vec!["a".to_string(), "b".to_string()]);
    }

    #[test]
    fn manual_review_inbox_is_empty_without_manual_review_events() {
        // A run with no ManualReview leaves the inbox empty (no spurious entries).
        let r = project(&[
            ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(TYPE_UNIT_INTEGRATED, r#"{"id":"u","commit":"abc"}"#),
        ])
        .unwrap();
        assert!(r.manual_review.is_empty());
    }

    /// THE EVENTS: a run is held while a `RunHeld` has no later `RunReleased`, over the current
    /// run's slice. The hold starts at its earliest `RunHeld` since the last `RunReleased`, its
    /// cause and its revision are its latest's, and it is a manual hold when any of its
    /// `RunHeld` events is by the operator or the conductor. Each row folds as every production reader does,
    /// `project` over the slice, each event at its index's revision.
    #[test]
    fn the_open_hold_folds_from_the_current_run_by_the_rules_of_the_events() {
        let host = RunHeld {
            cause: "api-unstable".to_string(),
            detail: "overloaded".to_string(),
            action: "wait for the canary".to_string(),
            needs_person: false,
            by: "host".to_string(),
            model: "m1".to_string(),
        };
        let probe = RunHeld {
            detail: "still overloaded".to_string(),
            needs_person: true,
            by: "probe".to_string(),
            model: "m2".to_string(),
            ..host.clone()
        };
        let operator = RunHeld {
            cause: "operator".to_string(),
            detail: "paused by hand".to_string(),
            action: "rigger release".to_string(),
            needs_person: true,
            by: "operator".to_string(),
            model: String::new(),
        };
        let conductor = RunHeld {
            cause: "conductor-fault".to_string(),
            detail: "worktree: the path already exists".to_string(),
            action: "worktree: the path already exists".to_string(),
            needs_person: true,
            by: "conductor".to_string(),
            model: String::new(),
        };
        let held =
            |body: &RunHeld, secs: u64| (TYPE_RUN_HELD, serde_json::to_string(body).unwrap(), secs);
        let released = |secs: u64| {
            let body = r#"{"by":"probe","held_for_s":60}"#.to_string();
            (TYPE_RUN_RELEASED, body, secs)
        };
        let started = |secs: u64| (TYPE_RUN_STARTED, r#"{"run":"r2"}"#.to_string(), secs);
        let open = |secs: u64, manual: bool, latest: &RunHeld, revision: i64| {
            Some(Hold {
                since: UNIX_EPOCH + Duration::from_secs(secs),
                manual,
                latest: latest.clone(),
                revision,
            })
        };

        let cases = vec![
            ("no event leaves the run unheld", vec![], None),
            ("a release alone holds nothing", vec![released(1)], None),
            (
                "the first RunHeld opens the hold at its own time",
                vec![held(&host, 5)],
                open(5, false, &host, 0),
            ),
            (
                "a later RunHeld keeps the start and takes the cause",
                vec![held(&host, 5), held(&probe, 9)],
                open(5, false, &probe, 1),
            ),
            (
                "an unrelated event leaves the hold as it stood",
                vec![
                    held(&host, 5),
                    (TYPE_UNIT_STARTED, r#"{"id":"u"}"#.to_string(), 7),
                ],
                open(5, false, &host, 0),
            ),
            (
                "a sparse body is still a hold",
                vec![(TYPE_RUN_HELD, "{}".to_string(), 5)],
                open(5, false, &RunHeld::default(), 0),
            ),
            (
                "an operator RunHeld alone is an operator hold",
                vec![held(&operator, 5)],
                open(5, true, &operator, 0),
            ),
            (
                "an operator RunHeld upgrades a host hold, keeping its start",
                vec![held(&host, 5), held(&operator, 9)],
                open(5, true, &operator, 1),
            ),
            (
                "a host RunHeld after an operator one stays an operator hold",
                vec![held(&operator, 5), held(&host, 9)],
                open(5, true, &host, 1),
            ),
            (
                "a conductor RunHeld is a manual hold, and a host one after it leaves it so",
                vec![held(&conductor, 5), held(&host, 9)],
                open(5, true, &host, 1),
            ),
            (
                "two operator RunHeld events stay an operator hold",
                vec![held(&operator, 5), held(&operator, 9)],
                open(5, true, &operator, 1),
            ),
            (
                "a release ends the hold",
                vec![held(&host, 5), released(9)],
                None,
            ),
            (
                "a release ends every RunHeld of the hold, an operator's too",
                vec![held(&operator, 5), held(&host, 7), released(9)],
                None,
            ),
            (
                "a RunHeld after a release starts a new hold at its own time",
                vec![held(&host, 5), released(7), held(&probe, 9)],
                open(9, false, &probe, 2),
            ),
            (
                "an operator hold does not outlive its release",
                vec![held(&operator, 5), released(7), held(&host, 9)],
                open(9, false, &host, 2),
            ),
            (
                "the mint's release leaves the new run unheld",
                vec![held(&host, 3), released(5), started(6)],
                None,
            ),
            (
                "a RunHeld ahead of the mint's RunStarted stays in the old slice",
                vec![held(&host, 3), released(5), held(&probe, 6), started(7)],
                None,
            ),
            (
                "the new run's own RunHeld holds it, carrying nothing from the old slice",
                vec![held(&operator, 3), started(5), held(&host, 7)],
                open(7, false, &host, 2),
            ),
        ];
        let log_of = |log: Vec<(&str, String, u64)>| -> Vec<Event> {
            log.into_iter()
                .enumerate()
                .map(|(revision, (type_, body, secs))| {
                    let mut event =
                        ev(type_, &body).with_valid_from(UNIX_EPOCH + Duration::from_secs(secs));
                    event.revision = revision as i64;
                    event
                })
                .collect()
        };
        for (name, log, want) in cases {
            assert_eq!(
                project(&current_run(&log_of(log))).unwrap().hold,
                want,
                "{name}"
            );
        }
        // Unsliced, a RunStarted leaves the hold standing: an earlier run's open hold carries
        // into the new run unless the reader slices with `current_run`, as every production
        // reader does.
        let unsliced = log_of(vec![held(&operator, 3), started(5)]);
        assert_eq!(
            project(&unsliced).unwrap().hold,
            open(3, true, &operator, 0)
        );
    }

    /// A `RunHeld` whose body is the wrong shape fails the fold, as every event whose body the
    /// fold decodes does, never a silently dropped hold (a `RunReleased`'s body is never read).
    #[test]
    fn a_run_held_of_the_wrong_shape_fails_the_fold() {
        let said = project(&[ev(TYPE_RUN_HELD, r#"{"by":1}"#)])
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            said.as_deref(),
            Some("invalid type: integer `1`, expected a string at line 1 column 7")
        );
    }

    /// WHAT A PERSON SEES: the attention a run's holds yield is one `held` entry per hold, keyed
    /// by its first `RunHeld` and naming its latest cause and action, and one `released` entry
    /// reading its release's `held_for_s`, in log order; a repeated or upgraded `RunHeld` adds no
    /// entry, a release with no open hold adds nothing, and a hold event the fold must read and
    /// cannot decode yields no attention at all.
    #[test]
    fn hold_attention_yields_one_held_and_one_released_per_hold() {
        let held = |cause: &str, action: &str| {
            let body = format!(r#"{{"cause":"{cause}","action":"{action}","by":"host"}}"#);
            ev(TYPE_RUN_HELD, &body)
        };
        let released = |held_for_s: u64| {
            let body = format!(r#"{{"by":"probe","held_for_s":{held_for_s}}}"#);
            ev(TYPE_RUN_RELEASED, &body)
        };
        let held_entry =
            |detail: &str| AttentionEntry::run_scoped(ATTENTION_HELD, format!("held - {detail}"));
        let released_entry = |detail: &str| AttentionEntry::run_scoped(ATTENTION_RELEASED, detail);
        let unstable = || held("api-unstable", "wait for the canary");
        let unstable_entry = || held_entry("api-unstable - wait for the canary");
        let auth = || held("auth", "log in again");
        let auth_entry = || held_entry("auth - log in again");

        let cases = vec![
            ("no hold event yields nothing", vec![], Some(vec![])),
            (
                "an open hold yields held alone",
                vec![unstable()],
                Some(vec![unstable_entry()]),
            ),
            (
                "a repeated RunHeld adds no entry",
                vec![unstable(), unstable()],
                Some(vec![unstable_entry()]),
            ),
            (
                "an upgraded RunHeld adds no entry, the hold's one entry naming its latest cause",
                vec![unstable(), auth()],
                Some(vec![auth_entry()]),
            ),
            (
                "a released hold yields held then released",
                vec![unstable(), released(60)],
                Some(vec![unstable_entry(), released_entry("released after 60s")]),
            ),
            (
                "two holds yield two of each, each keyed by its first RunHeld",
                vec![
                    unstable(),
                    auth(),
                    released(60),
                    ev(TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
                    unstable(),
                    released(120),
                ],
                Some(vec![
                    auth_entry(),
                    released_entry("released after 60s"),
                    unstable_entry(),
                    released_entry("released after 120s"),
                ]),
            ),
            (
                "a release with no open hold adds nothing",
                vec![released(5), unstable(), released(60), released(90)],
                Some(vec![unstable_entry(), released_entry("released after 60s")]),
            ),
            (
                "a release with no open hold is never read",
                vec![ev(TYPE_RUN_RELEASED, r#"{"held_for_s":"x"}"#)],
                Some(vec![]),
            ),
            (
                "a RunHeld that does not decode yields no attention",
                vec![unstable(), ev(TYPE_RUN_HELD, r#"{"by":1}"#)],
                None,
            ),
            (
                "an open hold's release that does not decode yields no attention",
                vec![unstable(), ev(TYPE_RUN_RELEASED, r#"{"held_for_s":"x"}"#)],
                None,
            ),
        ];
        for (name, log, want) in cases {
            assert_eq!(hold_attention(&holds(&log)), want, "{name}");
        }
    }

    /// WHAT A PERSON SEES: a hold reads as `<cause> - <action>` of its latest `RunHeld`, and as its
    /// cause alone when that action is empty, as an operator hold held with an empty reason is;
    /// told to whoever resolves it, the first line of its detail follows the cause after a colon.
    /// It is for a person exactly when its latest `RunHeld` says it needs one, else for the
    /// orchestrator: every reader takes the action and the need for a person as the writer
    /// recorded them, so a hold recorded before the conductor's holds went to the orchestrator
    /// (a conductor-fault hold whose action is its fault, needing a person) reads as it did.
    #[test]
    fn a_hold_reads_as_its_cause_and_action_or_its_cause_alone() {
        // (cause, detail, action, needs a person, reason, told, held for)
        let rows = [
            (
                "auth",
                "",
                "log in again",
                true,
                "auth - log in again",
                "auth - log in again",
                "a person",
            ),
            (
                "operator",
                "",
                "moving quota",
                true,
                "operator - moving quota",
                "operator - moving quota",
                "a person",
            ),
            ("operator", "", "", true, "operator", "operator", "a person"),
            (
                "rate_limit",
                "429 too many",
                "none, the run retries by itself",
                false,
                "rate_limit - none, the run retries by itself",
                "rate_limit: 429 too many - none, the run retries by itself",
                "the orchestrator",
            ),
            (
                "conductor-fault",
                "git failed\nfatal: locked",
                "fix it, then run rigger release",
                false,
                "conductor-fault - fix it, then run rigger release",
                "conductor-fault: git failed - fix it, then run rigger release",
                "the orchestrator",
            ),
            (
                "conductor-fault",
                "git failed",
                "git failed",
                true,
                "conductor-fault - git failed",
                "conductor-fault: git failed - git failed",
                "a person",
            ),
        ];
        for (cause, detail, action, needs_person, reason, told, held_for) in rows {
            let hold = Hold {
                since: UNIX_EPOCH,
                manual: cause == "operator",
                latest: RunHeld {
                    cause: cause.to_string(),
                    detail: detail.to_string(),
                    action: action.to_string(),
                    needs_person,
                    ..RunHeld::default()
                },
                revision: 0,
            };
            assert_eq!(
                (hold.reason(), hold.told(), hold.held_for()),
                (reason.to_string(), told.to_string(), held_for),
                "{cause} with detail {detail:?} and action {action:?}"
            );
        }
    }

    /// THE HOLD TRANSITION RULE: a host or probe `RunHeld` holds an unheld run whatever its cause,
    /// says nothing to an operator hold, to a hold of its own cause or as a cause asking no one,
    /// and otherwise moves the hold's cause: to a person's cause, or to the orchestrator's from an
    /// outage hold a probe would never end on it.
    #[test]
    fn a_held_moves_an_open_hold_only_to_another_cause_asking_someone() {
        let open = |cause: &str, manual: bool| Hold {
            since: UNIX_EPOCH,
            manual,
            latest: RunHeld {
                cause: cause.to_string(),
                needs_person: true,
                ..RunHeld::default()
            },
            revision: 0,
        };
        let held = |cause: &str| RunHeld {
            cause: cause.to_string(),
            ..RunHeld::default()
        };
        for (hold, body, asks, moves, case) in [
            (None, held("rate_limit"), false, true, "no hold"),
            (
                Some(open("operator", true)),
                held("auth"),
                true,
                false,
                "an operator hold",
            ),
            (
                Some(open("auth", false)),
                held("auth"),
                true,
                false,
                "the same cause",
            ),
            (
                Some(open("auth", false)),
                held("billing"),
                true,
                true,
                "a differing person-needing cause",
            ),
            (
                Some(open("rate_limit", false)),
                held("model_not_found"),
                true,
                true,
                "a differing cause for the orchestrator",
            ),
            (
                Some(open("auth", false)),
                held("rate_limit"),
                false,
                false,
                "a differing cause asking no one",
            ),
        ] {
            assert_eq!(Hold::moved_by(hold.as_ref(), &body, asks), moves, "{case}");
        }
    }
}
