//! The current-blocker classifier (spec 19a, unit 1): a pure read-model over the
//! run's projected state that answers, for each unfinished unit, ONE line saying why
//! it is where it is - so an operator sees a run's decisive state without grepping
//! `ps` and journals.
//!
//! This is the SINGLE authority both operator surfaces render: `rigger status`
//! (`cmd_status` in the binary) and the dashboard (`rigger_servers::dash`) each call
//! [`from_state`] and print the SAME [`Blocker::full_line`], so the two surfaces
//! cannot drift. It reads only existing run state (the [`ledger`] projection) - no new event
//! type, no control flow.
//!
//! The kinds are a fixed, closed set (spec 19a): `building`, `checking` (a check-in whose checks
//! run on the merged tree before its writer starts, spec 310), `reviewing`,
//! `reject-recurrence`, `approved-not-integrated`, `escalated`, `waiting` (a unit handed back
//! for the questions a claim holds it for, spec 202), `answered` (a unit at the attempt an answer
//! to them gave it) and `resumed`. Determinism is by construction: units are folded from a [`BTreeMap`](std::collections::BTreeMap)
//! (lexical).
//!
//! ## On `approved-not-integrated`
//!
//! [`Kind::ApprovedNotIntegrated`] is detected as [`ledger::Status::Reviewed`] and
//! worded as "approved, not yet integrated" - approve landed ON the result channel,
//! integration is pending. It is NOT "verdict not on result channel": the conductor
//! emits `reviewed` ONLY after reading an approve from the result channel, and the
//! genuine verdict-not-on-channel stall hard-errors at review (the fail-fast backstop)
//! so it never reaches `Reviewed`. A persistent `Reviewed`-without-`Integrated` unit
//! therefore means the approve WAS on the channel and integration has not completed -
//! the opposite of a channel stall - so the line names that state truthfully.

use std::collections::BTreeMap;

use crate::config::{Defaults, Stage};
use crate::ledger::{self, RunState, Status};
use crate::questions::Waiting;
use crate::safety;

/// The reject-recurrence diagnose threshold (spec 69 Design: "reject-recurrence at the diagnose
/// threshold (>= 3 ...")): the count at which a failing unit stops reading as remediating on its
/// own and needs an operator's look. Fixed by the spec text, independent of the bound the
/// conductor escalates a unit at (its stage's or fan-out template's own `max_retries`, else
/// `defaults.max_retries`: a different bound, for a different purpose - when the conductor
/// escalates, not when an operator should look). It lives here, beside the `reject-recurrence`
/// kind, rather than in the store-gated `watch` module whose reject-recurrence-trend signal
/// alerts on it, so the console's always-compiled needs-you dock reads the same constant.
pub const REJECT_RECURRENCE_DIAGNOSE_THRESHOLD: u32 = 3;

/// Whether `unit` awaits an operator's finding audit: it is [`Status::Failed`] (so the loop is
/// still remediating it on its own, not escalated and not yet green), its recorded attempts are
/// at or past [`REJECT_RECURRENCE_DIAGNOSE_THRESHOLD`], and no resume grant is in effect
/// ([`ledger::Unit::resumed`] is `None`; a grant is the operator's look already taken). The one
/// test the console's needs-you dock lists a unit on and the conductor's reject-recurrence
/// attention stamp crosses into, so both surfaces tap the operator on the same failed attempt.
pub fn awaits_finding_audit(unit: &ledger::Unit) -> bool {
    unit.status == Status::Failed
        && unit.attempts >= REJECT_RECURRENCE_DIAGNOSE_THRESHOLD
        && unit.resumed.is_none()
}

/// The closed set of current-blocker kinds (spec 19a, unit 1). Each unfinished unit
/// maps to exactly one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The implementer is building this unit (grounding/red/green), on attempt `n`.
    Building { attempt: u32 },
    /// Spec 310: this unit is a check-in and its gates run on the merged tree, before its writer
    /// starts ([`ledger::Unit::first_checks`]).
    Checking,
    /// Gates are green and the unit is under review (adjudication pending).
    Reviewing,
    /// The unit failed and is remediating: this is failure `n` of the `max` bound it
    /// escalates at ([`ledger::Unit::max_retries`], stamped on its failure). `cause` is the
    /// conductor's own closed-vocabulary tag for WHY (spec 69, criterion 3: the cause wire) -
    /// `reject`, `gate:<name>`, `integrate-conflict`, `git-refused`, `unanswered` or `infra:<kind>` -
    /// defaulted to `"unknown"` when the folded [`ledger::Unit::cause`] is empty (a cause-less prior event).
    RejectRecurrence { n: u32, max: u32, cause: String },
    /// The review approved (on the result channel) but the unit is not yet integrated.
    ApprovedNotIntegrated,
    /// The unit gave up at the remediation bound and is awaiting a human.
    Escalated,
    /// Spec 202: the unit is over, handed back or not, while a claim holds it, and waits on the questions
    /// the claims name, some of them perhaps answered, or it went on with their answers
    /// ([`Waiting::going`]) and is at the attempt they gave it ([`crate::questions::waiting`]).
    Waiting(Waiting),
    /// Spec 88, criterion 3 (ESCALATION RESUMES): an operator ran `rigger resume-unit`
    /// on this unit and its grant is still in effect (no fresh escalation has retired
    /// it yet) - [`ledger::Unit::resumed`] is `Some`. Overrides whatever building/
    /// reject-recurrence kind the unit's raw status would otherwise map to, so the
    /// operator sees confirmation of their own grant rather than losing it in the
    /// ordinary remediation noise.
    Resumed { by: String, attempts_granted: u32 },
}

/// One current-blocker line: the unit `subject` it is about and its [`Kind`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blocker {
    /// The unit id this blocker describes.
    pub subject: String,
    pub kind: Kind,
}

impl Blocker {
    /// The subject label: the unit id.
    pub fn subject(&self) -> &str {
        &self.subject
    }

    /// The kind's one-line description, without the subject prefix. Hyphens only (a
    /// gate rejects em dashes).
    pub fn line(&self) -> String {
        match &self.kind {
            Kind::Building { attempt } => format!("building (attempt {attempt})"),
            Kind::Checking => {
                "checking the merged tree (its gates run before its writer starts)".to_string()
            }
            Kind::Reviewing => "reviewing (gates green, awaiting adjudication)".to_string(),
            Kind::RejectRecurrence { n, max, cause } => {
                format!("reject-recurrence #{n}/{max} ({cause})")
            }
            Kind::ApprovedNotIntegrated => {
                "approved, not yet integrated (review passed; integration pending)".to_string()
            }
            Kind::Escalated => "escalated (awaiting a human)".to_string(),
            Kind::Waiting(waiting) => waiting.line(),
            Kind::Resumed {
                by,
                attempts_granted,
            } => format!("resumed by {by} ({attempts_granted} attempt(s) granted)"),
        }
    }

    /// The SHARED one-line render both surfaces emit: `<subject>: <line>`.
    pub fn full_line(&self) -> String {
        format!("{}: {}", self.subject(), self.line())
    }

    /// A short, stable kind tag. A person reads it: the console's Plan shows it on a piece's box,
    /// as the short text of the piece's state. The dashboard groups and styles by it too, and uses
    /// it as a CSS class suffix.
    pub fn kind_tag(&self) -> &'static str {
        match &self.kind {
            Kind::Building { .. } => "building",
            Kind::Checking => "checking",
            Kind::Reviewing => "reviewing",
            Kind::RejectRecurrence { .. } => "reject-recurrence",
            Kind::ApprovedNotIntegrated => "approved-not-integrated",
            Kind::Escalated => "escalated",
            Kind::Waiting(waiting) if waiting.going => "answered",
            Kind::Waiting(_) => "waiting",
            Kind::Resumed { .. } => "resumed",
        }
    }
}

/// Resolve the effective remediation bound of a configured `defaults.max_retries`: the key, or
/// [`safety::MAX_RETRIES`] when unset (`0`), the one home of that fallback. The
/// `reject-recurrence #n/max` line reads it only for a failure with no stamped bound, one an
/// older binary wrote: the conductor stamps every failure with the bound it escalates that unit
/// at ([`ledger::Unit::max_retries`]), which a stage's own key or a resume grant can set apart
/// from the defaults.
pub fn effective_max_retries(configured: u32) -> u32 {
    set_key(configured).unwrap_or(safety::MAX_RETRIES)
}

/// A `max_retries` key as set: `None` when unset (`0`), which inherits.
fn set_key(max_retries: u32) -> Option<u32> {
    (max_retries != 0).then_some(max_retries)
}

/// The effective remediation bound of `stage` (spec 91's stage override): the stage's own non-zero
/// `max_retries`, else what `defaults.max_retries` gives ([`effective_max_retries`]).
pub fn stage_max_retries(stage: &Stage, defaults: &Defaults) -> u32 {
    set_key(stage.max_retries).unwrap_or_else(|| effective_max_retries(defaults.max_retries))
}

/// Classify the current blocker for each unfinished unit of a run. PURE over the projected
/// [`RunState`] and the already-resolved run-wide `max_retries` bound - no I/O, no clock. A failed unit's
/// line names the bound stamped on its latest failure ([`ledger::Unit::max_retries`], the one
/// the conductor escalates it at), and the run-wide bound only when that failure carries none.
///
/// One [`Blocker`] per unit that has NOT integrated (an integrated unit is done, not a
/// blocker): [`Kind::Waiting`] for one `waiting` names ([`crate::questions::waiting`]),
/// [`Kind::Resumed`] while an operator's grant is in effect, and any other keyed by its [`Status`]:
/// - `Pending`/`Grounding`/`Red`/`Green` -> [`Kind::Building`] on the attempt it reads as
///   ([`ledger::Unit::reads_as`]), or [`Kind::Checking`] while a check-in's first checks run;
/// - `Verified` -> [`Kind::Reviewing`];
/// - `Reviewed` -> [`Kind::ApprovedNotIntegrated`];
/// - `Failed` -> [`Kind::RejectRecurrence`] `#attempts/max` (mid-remediation), `max` the
///   unit's stamped bound;
/// - `Escalated` -> [`Kind::Escalated`].
///
/// The blockers follow the [`RunState::units`] `BTreeMap`'s lexical order, so the whole list
/// is deterministic.
pub fn classify(
    run: &RunState,
    max_retries: u32,
    waiting: &BTreeMap<String, Waiting>,
) -> Vec<Blocker> {
    let mut out = Vec::new();
    for (id, u) in &run.units {
        if u.status == Status::Integrated {
            continue;
        }
        // A piece resumed by hand and then claimed waits all the same, so this comes before the
        // grant (spec 202).
        if let Some(waits) = waiting.get(id) {
            out.push(Blocker {
                subject: id.clone(),
                kind: Kind::Waiting(waits.clone()),
            });
            continue;
        }
        // Spec 88, criterion 3: a still-in-effect resume grant overrides the unit's
        // raw status kind (Failed while re-parked, or Grounding/Red/Green once its
        // implementer has picked the resume back up) - the operator's own action
        // takes precedence over the ordinary remediation noise until either a fresh
        // escalation retires it (`Unit::resumed` folds back to `None`, the ledger's
        // own job) or the unit integrates (excluded just above).
        if let Some(grant) = &u.resumed {
            out.push(Blocker {
                subject: id.clone(),
                kind: Kind::Resumed {
                    by: grant.by.clone(),
                    attempts_granted: grant.attempts_granted,
                },
            });
            continue;
        }
        let kind = match u.status {
            Status::Integrated => continue,
            Status::Escalated => Kind::Escalated,
            Status::Failed => Kind::RejectRecurrence {
                n: u.attempts,
                max: set_key(u.max_retries).unwrap_or(max_retries),
                cause: if u.cause.is_empty() {
                    ledger::CAUSE_UNKNOWN.to_string()
                } else {
                    u.cause.clone()
                },
            },
            Status::Reviewed => Kind::ApprovedNotIntegrated,
            Status::Verified => Kind::Reviewing,
            Status::Pending | Status::Grounding | Status::Red | Status::Green if u.first_checks => {
                Kind::Checking
            }
            Status::Pending | Status::Grounding | Status::Red | Status::Green => Kind::Building {
                attempt: u.reads_as(),
            },
        };
        out.push(Blocker {
            subject: id.clone(),
            kind,
        });
    }
    out
}

/// [`classify`] the projected `run`, with the units `waiting` on questions as the whole log tells them
/// ([`crate::questions::waiting`]), a question asked before the run started included: the one entry of the
/// console's fold and the dashboard. `configured_max_retries` is `defaults.max_retries`
/// (unresolved); [`effective_max_retries`] applies the `0 -> MAX_RETRIES` fallback, and a failed
/// unit's stamped bound takes precedence over it.
pub fn from_state(
    run: &RunState,
    configured_max_retries: u32,
    waiting: &BTreeMap<String, Waiting>,
) -> Vec<Blocker> {
    classify(run, effective_max_retries(configured_max_retries), waiting)
}

/// Render a classified list to its shared one-line strings (what each surface prints).
pub fn lines(blockers: &[Blocker]) -> Vec<String> {
    blockers.iter().map(Blocker::full_line).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eventstore::Event;
    use crate::questions;

    use crate::test_support::ev;
    use crate::test_support::ev_value;
    use crate::test_support::positioned;

    /// [`from_state`] over what the read `events` projects and says waits.
    fn from_events(events: &[Event], max: u32) -> Result<Vec<Blocker>, serde_json::Error> {
        let run = ledger::project(&crate::run::current_run(events))?;
        Ok(from_state(&run, max, &questions::waiting(events)))
    }

    #[test]
    fn effective_max_retries_falls_back_when_unset() {
        assert_eq!(effective_max_retries(0), safety::MAX_RETRIES);
        assert_eq!(effective_max_retries(6), 6);
    }

    /// A stage's effective `max_retries` is its own non-zero key, else `defaults.max_retries` when
    /// non-zero, else the built-in bound.
    #[test]
    fn a_stages_max_retries_is_its_own_else_the_defaults_else_the_built_in_bound() {
        // (the case, the stage's key, the defaults' key, the bound)
        let cases = [
            ("a stage's own key over a larger default", 5, 4, 5),
            ("a stage's own key under a larger default", 1, 4, 1),
            ("a stage's own key under unset defaults", 5, 0, 5),
            ("an unset stage inherits the defaults' key", 0, 4, 4),
            ("the built-in bound under neither key", 0, 0, 3),
        ];
        for (why, own, default, want) in cases {
            let stage = Stage {
                max_retries: own,
                ..Stage::default()
            };
            let defaults = Defaults {
                max_retries: default,
                ..Defaults::default()
            };
            assert_eq!(stage_max_retries(&stage, &defaults), want, "{why}");
        }
    }

    #[test]
    fn each_status_maps_to_its_kind_and_integrated_is_not_a_blocker() {
        // One run holding a unit in every non-terminal-plus-escalated state, so the
        // classifier's whole status arm is exercised in one projection. Integrated units
        // must NOT appear (they landed - they are not a blocker).
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-build"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-review"}"#),
            ev(
                ledger::TYPE_UNIT_STATUS,
                r#"{"id":"u-review","status":"verified"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-appr"}"#),
            ev(
                ledger::TYPE_UNIT_STATUS,
                r#"{"id":"u-appr","status":"reviewed"}"#,
            ),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-fail"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u-fail","attempts":2}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u-esc"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u-done"}"#),
            ev(
                ledger::TYPE_UNIT_INTEGRATED,
                r#"{"id":"u-done","commit":"c"}"#,
            ),
        ]);
        let blockers = from_events(&events, 5).unwrap();
        // Lexical unit order; no integrated unit.
        let got: Vec<(String, Kind)> = blockers
            .iter()
            .map(|b| (b.subject().to_string(), b.kind.clone()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("u-appr".to_string(), Kind::ApprovedNotIntegrated),
                ("u-build".to_string(), Kind::Building { attempt: 1 }),
                ("u-esc".to_string(), Kind::Escalated),
                (
                    "u-fail".to_string(),
                    Kind::RejectRecurrence {
                        n: 2,
                        max: 5,
                        cause: "unknown".to_string()
                    }
                ),
                ("u-review".to_string(), Kind::Reviewing),
            ]
        );
        // The integrated unit produced no blocker.
        assert!(!blockers.iter().any(|b| b.subject == "u-done"));
    }

    #[test]
    fn building_attempt_counts_from_the_prior_failure() {
        // A unit that failed twice and resumed (UnitStarted after the failures) is
        // grounding again on attempt 3 - attempt = attempts + 1.
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":2}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
        ]);
        let blockers = from_events(&events, 3).unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, Kind::Building { attempt: 3 });
    }

    /// Spec 310: a check-in reads as in its checks from the start of its gates' run before its writer
    /// until that run is over, an outage's rerun of them included and a run of them made again too,
    /// and at any status it records it reads by that status.
    #[test]
    fn a_checkin_whose_gates_run_before_its_writer_reads_as_in_its_checks() {
        let status = |status: &str| {
            let mark = serde_json::json!({"id": "checkin", "status": status});
            ev_value(ledger::TYPE_UNIT_STATUS, mark)
        };
        let (starts, over) = (
            || status("first-checks-start"),
            || status("first-checks-over"),
        );
        let checking = (
            "checking",
            "checkin: checking the merged tree (its gates run before its writer starts)",
        );
        let building = ("building", "checkin: building (attempt 1)");
        let reviewing = (
            "reviewing",
            "checkin: reviewing (gates green, awaiting adjudication)",
        );
        // (the next record, the unit's tag and line then)
        let rows = [
            (
                ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"checkin"}"#),
                building,
            ),
            (starts(), checking),
            (status("infra-retry"), checking),
            (over(), building),
            (starts(), checking),
            (over(), building),
            (status("green"), building),
            (status("verified"), reviewing),
            (starts(), reviewing),
            (status("green"), building),
            (starts(), checking),
            (
                ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"checkin"}"#),
                ("escalated", "checkin: escalated (awaiting a human)"),
            ),
        ];
        let mut log = Vec::new();
        for (next, reads) in rows {
            log.push(next);
            let blockers = from_events(&positioned(log.clone()), 3).unwrap();
            let [blocker] = &blockers[..] else {
                panic!("one unit");
            };
            assert_eq!((blocker.kind_tag(), &*blocker.full_line()), reads);
        }
    }

    /// A unit that started and failed once per `failures` payload (in order), under a
    /// configured bound of `max_retries`, renders exactly `line`.
    fn assert_reject_recurrence_line(failures: &[&str], max_retries: u32, line: &str) {
        let events = positioned(
            failures
                .iter()
                .flat_map(|failure| {
                    [
                        ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
                        ev(ledger::TYPE_UNIT_FAILED, failure),
                    ]
                })
                .collect(),
        );
        let blockers = from_events(&events, max_retries).unwrap();
        assert_eq!(blockers[0].full_line(), line);
    }

    crate::test_cases! {
        // configured 0 -> resolves to MAX_RETRIES (3). No cause on the event (a
        // cause-less prior event, spec 69 criterion 3) reads as "unknown", never the
        // old generic "remediating" wording.
        reject_recurrence_line_shows_n_over_max: assert_reject_recurrence_line(
            &[r#"{"id":"u","attempts":1}"#],
            0,
            "u: reject-recurrence #1/3 (unknown)",
        );
        // spec 69, criterion 3 (the cause wire): "status blocker lines carry it" - the
        // line names the conductor's own recorded cause instead of the generic
        // "remediating" wording.
        reject_recurrence_line_carries_the_recorded_cause: assert_reject_recurrence_line(
            &[r#"{"id":"u","attempts":4,"cause":"integrate-conflict"}"#],
            6,
            "u: reject-recurrence #4/6 (integrate-conflict)",
        );
        // A changed cause is progress (spec 69 Design): the line names the MOST
        // RECENT failure's cause, not the first.
        reject_recurrence_line_carries_the_latest_of_several_causes: assert_reject_recurrence_line(
            &[
                r#"{"id":"u","attempts":1,"cause":"gate:fmt"}"#,
                r#"{"id":"u","attempts":2,"cause":"reject"}"#,
            ],
            6,
            "u: reject-recurrence #2/6 (reject)",
        );
        // The bound stamped on the failure (its stage's own 2) is the unit's, over the
        // run-wide 6 a surface passes; the rows above, whose failures carry none (an older
        // binary's), read the run-wide bound.
        reject_recurrence_line_names_the_units_stamped_bound: assert_reject_recurrence_line(
            &[r#"{"id":"u","attempts":1,"cause":"gate:fmt","max_retries":2}"#],
            6,
            "u: reject-recurrence #1/2 (gate:fmt)",
        );
    }

    #[test]
    fn approved_not_integrated_reads_as_integration_pending_not_channel_stall() {
        // Reviewed-but-not-Integrated: approve WAS on the result channel (reviewed is
        // emitted only then), so the line names integration-pending, never a
        // verdict-not-on-channel stall (prior finding sdet-u1-approved-not-integrated).
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(
                ledger::TYPE_UNIT_STATUS,
                r#"{"id":"u","status":"reviewed"}"#,
            ),
        ]);
        let blockers = from_events(&events, 3).unwrap();
        assert_eq!(blockers[0].kind, Kind::ApprovedNotIntegrated);
        let line = blockers[0].line();
        assert!(
            line.contains("approved, not yet integrated"),
            "line: {line}"
        );
        assert!(
            !line.contains("not on result channel") && !line.contains("verdict"),
            "must not name a verdict-channel stall: {line}"
        );
    }

    #[test]
    fn a_resumed_units_grant_is_named_and_overrides_the_raw_status_kind() {
        // Spec 88, criterion 3: `rigger status` names the grant, even while the
        // resumed unit's raw status (Failed, re-parked-not-yet-picked-up) would
        // otherwise read as reject-recurrence.
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":3}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            ev(
                ledger::TYPE_UNIT_RESUMED,
                r#"{"unit":"u","attempts_granted":2,"by":"operator"}"#,
            ),
        ]);
        let blockers = from_events(&events, 3).unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(
            blockers[0].kind,
            Kind::Resumed {
                by: "operator".to_string(),
                attempts_granted: 2,
            }
        );
        assert_eq!(
            blockers[0].full_line(),
            "u: resumed by operator (2 attempt(s) granted)"
        );
    }

    #[test]
    fn a_re_escalation_after_a_resume_reads_as_plain_escalated_again() {
        // "a second escalation after the grant is final again until the next
        // resume": once the widened bound is spent and the unit escalates a second
        // time, the line must NOT still say "resumed" - it reads exactly like a
        // never-resumed escalation.
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":3}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            ev(
                ledger::TYPE_UNIT_RESUMED,
                r#"{"unit":"u","attempts_granted":1,"by":"operator"}"#,
            ),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":4}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
        ]);
        let blockers = from_events(&events, 4).unwrap();
        assert_eq!(blockers.len(), 1);
        assert_eq!(blockers[0].kind, Kind::Escalated);
        assert_eq!(blockers[0].full_line(), "u: escalated (awaiting a human)");
    }

    /// A log written while the spawn budget existed still carries its `BudgetExhausted` and
    /// `TaskAborted` records: they fold to no blocker, and the unit reads as it stands.
    #[test]
    fn a_retired_budget_halt_in_an_old_log_folds_to_no_blocker() {
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(
                ledger::TYPE_BUDGET_EXHAUSTED,
                r#"{"budget":200,"spawns":200}"#,
            ),
            ev(
                ledger::TYPE_TASK_ABORTED,
                r#"{"reason":"spawn budget exhausted"}"#,
            ),
        ]);
        assert_eq!(
            lines(&from_events(&events, 3).unwrap()),
            ["u: building (attempt 1)"]
        );
    }

    #[test]
    fn an_empty_run_has_no_blockers() {
        assert!(from_events(&[], 3).unwrap().is_empty());
    }

    #[test]
    fn from_state_matches_from_events() {
        // The two entry points must agree, so a caller that already holds a RunState
        // renders identically to one that folds from events.
        let events = positioned(vec![
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_FAILED, r#"{"id":"u","attempts":1}"#),
        ]);
        let run = ledger::project(&events).unwrap();
        let waiting = questions::waiting(&events);
        assert_eq!(
            from_state(&run, 3, &waiting),
            from_events(&events, 3).unwrap()
        );
    }

    /// Spec 202: a unit handed back while a claim holds it reads as handed back for its questions,
    /// with those left, never as escalated or out of attempts, one resumed by hand before the claim
    /// included, never as resumed; one handed back with no claim reads as escalated.
    #[test]
    fn a_unit_handed_back_while_a_claim_holds_it_reads_as_waiting_on_its_questions() {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::spawn::META_SPAWN;
        use crate::test_support::{a_harm, a_question, claiming, on_piece, raising, waiting_on};
        let decided = |data| ev_value(TYPE_DECISION_MADE, data);
        let events = positioned(vec![
            decided(raising("q-1", "wait?", &a_question())),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            decided(claiming("c-1", "q-1", a_harm())).with_meta(META_SPAWN, "u/implementer#0"),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"v"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"v"}"#),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"w"}"#),
            ev(ledger::TYPE_UNIT_RESUMED, r#"{"unit":"w","by":"operator"}"#),
            decided(claiming("c-2", "q-1", on_piece(a_harm(), "w"))),
        ]);
        let blockers = from_events(&events, 3).unwrap();
        assert_eq!(
            lines(&blockers),
            [
                &*format!("u: {}", waiting_on("q-1")),
                "v: escalated (awaiting a human)",
                &*format!("w: {}", waiting_on("q-1")),
            ]
        );
        let tags: Vec<&str> = blockers.iter().map(Blocker::kind_tag).collect();
        assert_eq!(tags, ["waiting", "escalated", "waiting"]);
    }

    /// Spec 202: a unit at the attempt an answer gave it reads as answered and by whom, through
    /// every step of that attempt, never as granted attempts; once that attempt fails it reads as
    /// any unit whose attempt failed.
    #[test]
    fn a_unit_at_the_attempt_an_answer_gave_it_reads_as_answered_and_by_whom() {
        use crate::contextgraph::TYPE_DECISION_MADE;
        use crate::test_support::{
            a_harm, a_question, answering, claiming, named, on_piece, raising,
        };
        let decided = |data| ev_value(TYPE_DECISION_MADE, data);
        let status = |status: &str| {
            let mark = serde_json::json!({"id": "u", "status": status, "attempt": 1});
            ev_value(ledger::TYPE_UNIT_STATUS, mark)
        };
        let mut log = vec![
            decided(raising("q-1", "wait?", &a_question())),
            ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#),
            decided(claiming("c-1", "q-1", on_piece(a_harm(), "u"))),
            ev(ledger::TYPE_UNIT_ESCALATED, r#"{"id":"u"}"#),
            decided(named(answering("a-1", "q-1", "go on"), "sam")),
        ];
        let answered = ("answered", "u: answered by sam (q-1)");
        // (the next record, the unit's tag and line then)
        let rows = [
            (status("answered"), answered),
            (ev(ledger::TYPE_UNIT_STARTED, r#"{"id":"u"}"#), answered),
            (status("green"), answered),
            (status("verified"), answered),
            (status("reviewed"), answered),
            (
                ev(
                    ledger::TYPE_UNIT_FAILED,
                    r#"{"id":"u","attempts":1,"attempt":1,"cause":"reject"}"#,
                ),
                ("reject-recurrence", "u: reject-recurrence #1/3 (reject)"),
            ),
        ];
        for (next, reads) in rows {
            log.push(next);
            let blockers = from_events(&positioned(log.clone()), 3).unwrap();
            let [blocker] = &blockers[..] else {
                panic!("one unit");
            };
            assert_eq!((blocker.kind_tag(), &*blocker.full_line()), reads);
        }
    }
}
