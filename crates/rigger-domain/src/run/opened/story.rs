//! THE STORY OF AN OPEN RUN (spec 301): what happened in it, in log order, one [`Line`] for each
//! record that tells a step of it, with the time it happened. What a run records besides, its
//! routine progress, its decisions and each finding, is no line of it.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::contextgraph::TYPE_GATE_VERDICT;
use crate::eventstore::{Event, META_REPLAY_KEY};
use crate::ledger::{
    is_verdict_at_the_end, scope_of_gate_record, RunState, Status, STATUS_ANSWERED,
    STATUS_DOOR_CHECKS_START, TYPE_DAG_RECORDED, TYPE_DEFERRED_GATE_FAILED, TYPE_MANUAL_REVIEW,
    TYPE_UNIT_ESCALATED, TYPE_UNIT_FAILED, TYPE_UNIT_INTEGRATED, TYPE_UNIT_RESUMED,
    TYPE_UNIT_STARTED, TYPE_UNIT_STATUS,
};
use crate::metrics::GateRow;
use crate::questions::{asked_before, waiting};
use crate::run::{HOLD_BY_OPERATOR, TYPE_RUN_HELD, TYPE_RUN_RELEASED, TYPE_RUN_STARTED};
use crate::spawn::{
    attempt_of, rejects_for_infra, respawns, unit_of, unit_role_of, verdict_approves, SpawnEvent,
    SpawnResult, TYPE_SPAWN_REQUESTED, TYPE_SPAWN_RESULT,
};

/// The run-stream types the story is told from, and so the only ones a new event of can change it:
/// of a start it takes only which run is the latest, and of a spawn's request only that a review
/// asked its judge again.
pub const STORY_TYPES: [&str; 15] = [
    TYPE_RUN_STARTED,
    TYPE_DAG_RECORDED,
    TYPE_UNIT_STARTED,
    TYPE_UNIT_INTEGRATED,
    TYPE_UNIT_FAILED,
    TYPE_UNIT_ESCALATED,
    TYPE_UNIT_RESUMED,
    TYPE_UNIT_STATUS,
    TYPE_MANUAL_REVIEW,
    TYPE_GATE_VERDICT,
    TYPE_DEFERRED_GATE_FAILED,
    TYPE_SPAWN_REQUESTED,
    TYPE_SPAWN_RESULT,
    TYPE_RUN_HELD,
    TYPE_RUN_RELEASED,
];

/// What a run's records tell of what happened in it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Story {
    /// In log order.
    pub lines: Vec<Line>,
    /// Whether the run has a record of its plan, one that does not decode included.
    pub plan_recorded: bool,
    /// How many of its records of [`STORY_TYPES`] do not decode, which no line tells.
    pub unread: usize,
}

/// One step of a [`Story`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub at: SystemTime,
    pub told: Told,
}

/// What one line tells.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Told {
    /// The run's first plan, by its pieces, the steps the run plans in left out.
    Planned {
        pieces: Vec<String>,
    },
    /// A later plan of other pieces, by those it added and those it dropped.
    Replanned {
        added: Vec<String>,
        dropped: Vec<String>,
    },
    Started {
        piece: String,
    },
    Landed {
        piece: String,
    },
    /// An attempt failed: the `attempt`th counted against the piece, `None` for one not counted, of
    /// the most it has, `None` where that is not recorded; whether it was the `last`; and whether it
    /// was the one an answer gave it, which is never counted.
    Failed {
        piece: String,
        attempt: Option<u32>,
        of: Option<u32>,
        last: bool,
        answered: bool,
    },
    /// Rigger is done with the piece until a person acts, for the reason it recorded, if any.
    HandedOver {
        piece: String,
        reason: Option<String>,
    },
    /// The piece stopped for its questions, `left` those no answer stood for yet.
    Waits {
        piece: String,
        left: Vec<String>,
    },
    /// The piece is paused until a person reviews it, as its workflow asks.
    AwaitsReview {
        piece: String,
    },
    /// `by` gave the piece `attempts` more.
    Resumed {
        piece: String,
        by: String,
        attempts: u32,
    },
    /// The piece went on once its questions were answered.
    WentOn {
        piece: String,
    },
    /// A check failed: on a piece, `None` where its record names none, or at the run's end.
    CheckFailed {
        check: String,
        piece: Option<String>,
        at_end: bool,
    },
    /// A piece's review ended in rejecting it, blaming a fault outside its work or not.
    Rejected {
        piece: String,
        fault: bool,
    },
    /// The run was held, `reason` `None` where none was given.
    Held {
        by: String,
        reason: Option<String>,
    },
    Released {
        by: String,
    },
}

/// The story `events` tell, one run's in log order from its start.
pub fn story_of(events: &[Event]) -> Story {
    let mut story = Story {
        plan_recorded: events.iter().any(|e| e.type_ == TYPE_DAG_RECORDED),
        ..Story::default()
    };
    let mut teller = Teller {
        events,
        state: RunState::new(),
        plan: None,
        failed_at_end: BTreeSet::new(),
    };
    for (index, e) in events.iter().enumerate() {
        if !STORY_TYPES.contains(&e.type_.as_str()) {
            continue;
        }
        match teller.tell(index) {
            Ok(Some(told)) => story.lines.push(Line {
                at: e.valid_from,
                told,
            }),
            Ok(None) => {}
            Err(_) => story.unread += 1,
        }
    }
    story
}

/// The failure of `check` at the run's end.
fn failed_at_end(check: String) -> Told {
    Told::CheckFailed {
        check,
        piece: None,
        at_end: true,
    }
}

/// What telling a run's records in order keeps of those already told.
struct Teller<'a> {
    events: &'a [Event],
    state: RunState,
    /// The pieces of the last plan told, `None` before the first.
    plan: Option<BTreeSet<String>>,
    /// The checks whose verdict told a failure at the run's end that no other record has told since.
    failed_at_end: BTreeSet<String>,
}

impl Teller<'_> {
    /// What the record at `index` tells, `None` for one that tells nothing.
    fn tell(&mut self, index: usize) -> Result<Option<Told>, serde_json::Error> {
        let e = &self.events[index];
        let body: Value = serde_json::from_slice(&e.data)?;
        let text = |key: &str| body[key].as_str().unwrap_or_default().to_string();
        let piece = text("id");
        let counted = self.state.units.get(&piece).map_or(0, |unit| unit.attempts);
        self.state.apply(e)?;
        Ok(match e.type_.as_str() {
            TYPE_DAG_RECORDED => self.planned(),
            TYPE_UNIT_STARTED => Some(Told::Started { piece }),
            TYPE_UNIT_INTEGRATED => Some(Told::Landed { piece }),
            TYPE_UNIT_FAILED => Some(self.failed(piece, counted)),
            TYPE_UNIT_ESCALATED => Some(self.stopped(piece, index)),
            TYPE_UNIT_RESUMED => {
                let piece = text("unit");
                let grant = self.state.units.get(&piece).and_then(|u| u.resumed.clone());
                grant.map(|grant| Told::Resumed {
                    piece,
                    by: grant.by,
                    attempts: grant.attempts_granted,
                })
            }
            TYPE_UNIT_STATUS => {
                (text("status") == STATUS_ANSWERED).then_some(Told::WentOn { piece })
            }
            TYPE_MANUAL_REVIEW => Some(Told::AwaitsReview { piece }),
            TYPE_GATE_VERDICT => self.check_failed(e, Verdict::deserialize(&body)?),
            // The verdict just before it told the failure, where it is on record.
            TYPE_DEFERRED_GATE_FAILED => {
                let check = text("gate");
                (!self.failed_at_end.remove(&check)).then(|| failed_at_end(check))
            }
            TYPE_SPAWN_RESULT => {
                let result = SpawnResult::from_event(e)?;
                rejected(&result).filter(|_| self.stood(&result.id, index))
            }
            TYPE_RUN_HELD => self.held(),
            TYPE_RUN_RELEASED => Some(Told::Released { by: text("by") }),
            _ => None,
        })
    }

    /// The plan just folded: the first whole, a later one by what it changed of the pieces.
    fn planned(&mut self) -> Option<Told> {
        let state = &self.state;
        let now: BTreeSet<String> = state.owed.difference(&state.planning).cloned().collect();
        let Some(before) = self.plan.replace(now.clone()) else {
            return Some(Told::Planned {
                pieces: now.into_iter().collect(),
            });
        };
        (now != before).then(|| Told::Replanned {
            added: now.difference(&before).cloned().collect(),
            dropped: before.difference(&now).cloned().collect(),
        })
    }

    /// The failure just folded of `piece`, `counted` attempts counted against it before.
    fn failed(&self, piece: String, counted: u32) -> Told {
        let unit = &self.state.units[&piece];
        let is_counted = unit.attempts != counted;
        Told::Failed {
            attempt: is_counted.then_some(unit.attempts),
            of: (unit.max_retries > 0).then_some(unit.max_retries),
            last: unit.out_of_attempts(),
            answered: !is_counted && unit.free_attempt.is_some(),
            piece,
        }
    }

    /// The hand-back at `index` of `piece`: for the questions that held it then, else to a person.
    fn stopped(&self, piece: String, index: usize) -> Told {
        let run = &self.events[..=index];
        let before = asked_before(run);
        let read = match before.is_empty() {
            true => Cow::Borrowed(run),
            false => Cow::Owned([&before, run].concat()),
        };
        match waiting(&read).remove(&piece).filter(|waits| !waits.going) {
            Some(waits) => Told::Waits {
                piece,
                left: waits.left,
            },
            None => Told::HandedOver {
                reason: given(&self.state.units[&piece].escalation_reason),
                piece,
            },
        }
    }

    /// What the check verdict `e` tells: nothing for a pass, nor for a row that records no run of a
    /// check.
    fn check_failed(&mut self, e: &Event, verdict: Verdict) -> Option<Told> {
        if verdict.pass || !verdict.row.records_a_run() {
            return None;
        }
        let key = e.meta.get(META_REPLAY_KEY).map_or("", String::as_str);
        if is_verdict_at_the_end(key, &verdict.gate) {
            self.failed_at_end.insert(verdict.gate.clone());
            return Some(failed_at_end(verdict.gate));
        }
        Some(Told::CheckFailed {
            check: verdict.gate,
            piece: scope_of_gate_record(key).map(str::to_string),
            at_end: false,
        })
    }

    /// Whether the rejection the spawn `judge` ruled at `index` is how its review ended. It is not
    /// where that review asked its judge again, nor where it went on to record the piece reviewed
    /// or to start the checks an approval leads to, which is all that a lane that did not win records:
    /// nothing the rejection required was left to hold the piece back.
    fn stood(&self, judge: &str, index: usize) -> bool {
        let of_attempt = |id: &str| attempt_of(id) == attempt_of(judge);
        let after = &self.events[index + 1..];
        let ended = after.iter().find_map(|e| match e.type_.as_str() {
            TYPE_SPAWN_REQUESTED | TYPE_SPAWN_RESULT => {
                let next = e.decode::<Named>()?.id;
                let again = next != judge && unit_role_of(&next) == unit_role_of(judge);
                (again && of_attempt(&next)).then(|| !respawns(&next, judge))
            }
            TYPE_UNIT_STATUS => {
                let key = e.meta.get(META_REPLAY_KEY).filter(|key| of_attempt(key));
                let next = key.and_then(|_| e.decode::<Named>())?;
                let approved = [Status::Reviewed.as_str(), STATUS_DOOR_CHECKS_START];
                (approved.contains(&&*next.status) && Some(&*next.id) == unit_of(judge))
                    .then_some(false)
            }
            _ => None,
        });
        ended.unwrap_or(true)
    }

    /// The hold just folded, by the reason the operator gave, or the one the run held itself for.
    fn held(&self) -> Option<Told> {
        let hold = self.state.hold.as_ref()?;
        let reason = match hold.latest.by == HOLD_BY_OPERATOR {
            true => given(&hold.latest.action),
            false => given(&hold.told()),
        };
        Some(Told::Held {
            by: hold.latest.by.clone(),
            reason,
        })
    }
}

/// What the story reads of a check's verdict.
#[derive(Deserialize)]
struct Verdict {
    #[serde(default)]
    gate: String,
    pass: bool,
    #[serde(flatten)]
    row: GateRow,
}

/// What [`Teller::stood`] reads of a spawn's request or result, and of a piece's status.
#[derive(Deserialize)]
struct Named {
    id: String,
    #[serde(default)]
    status: String,
}

/// The rejection `result` rules, `None` for any other.
fn rejected(result: &SpawnResult) -> Option<Told> {
    let ruled = !result.is_error() && result.adjudication()?.verdict.is_some();
    (ruled && !verdict_approves(&result.output)).then(|| Told::Rejected {
        piece: unit_of(&result.id).unwrap_or_default().to_string(),
        fault: rejects_for_infra(&result.output),
    })
}

/// `reason` as given, `None` when it holds only blanks.
fn given(reason: &str) -> Option<String> {
    (!reason.trim().is_empty()).then(|| reason.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spawn::META_SPAWN;
    use crate::test_support::{a_question, at, ev, ev_at, raising, run_started};
    use serde_json::json;

    /// A case's name, a run's records, and the lines they tell, each with the second it is dated at.
    type Case = (&'static str, Vec<Event>, Vec<(u64, Told)>);

    /// `events` past a start of the run `r`, all dated at 0, 1, 2, ... seconds.
    fn a_run(events: Vec<Event>) -> Vec<Event> {
        let mut run = vec![run_started("r", &[])];
        run.extend(events);
        for (second, e) in (0..).zip(&mut run) {
            e.valid_from = at(second);
        }
        run
    }

    /// The lines `told` make, each at the second it is dated.
    fn lines(told: Vec<(u64, Told)>) -> Vec<Line> {
        let line = |(second, told)| Line {
            at: at(second),
            told,
        };
        told.into_iter().map(line).collect()
    }

    fn record(type_: &str, body: Value) -> Event {
        ev_at(0, type_, body)
    }

    /// A record of `type_` naming the piece `u`.
    fn of_u(type_: &str) -> Event {
        record(type_, json!({"id": "u"}))
    }

    fn plan(units: &[&str]) -> Event {
        record(TYPE_DAG_RECORDED, json!({ "units": units }))
    }

    /// The attempt numbered `attempt` of `u` failed, `attempts` counted against it, of `max`.
    fn failed(attempt: u32, attempts: u32, max: u32) -> Event {
        let body = json!({"id": "u", "attempt": attempt, "attempts": attempts, "max_retries": max});
        record(TYPE_UNIT_FAILED, body)
    }

    /// The verdict of `check` recorded under `key`.
    fn verdict(key: &str, check: &str, pass: bool) -> Event {
        let body = json!({"gate": check, "pass": pass});
        record(TYPE_GATE_VERDICT, body).with_meta(META_REPLAY_KEY, key)
    }

    /// The result `output` of the spawn `id`.
    fn result(id: &str, output: &str) -> Event {
        SpawnResult::ok(id, output).to_event().unwrap()
    }

    /// The request of the spawn `id`.
    fn request(id: &str) -> Event {
        record(TYPE_SPAWN_REQUESTED, json!({ "id": id }))
    }

    /// The status `status` of `u`, recorded under `key`.
    fn status(status: &str, key: &str) -> Event {
        let body = json!({"id": "u", "status": status});
        record(TYPE_UNIT_STATUS, body).with_meta(META_REPLAY_KEY, key)
    }

    fn held(by: &str, cause: &str, detail: &str, action: &str) -> Event {
        let body = json!({"by": by, "cause": cause, "detail": detail, "action": action});
        record(TYPE_RUN_HELD, body)
    }

    fn decision(id: &str, key: &str, value: Value) -> Event {
        record(
            "DecisionMade",
            json!({"id": id, "summary": "s", key: value}),
        )
    }

    /// The claim `id` of the spawn `spawn` that the question `question` holds its piece.
    fn claim(id: &str, question: &str, spawn: &str) -> Event {
        let claim = json!({"question": question, "ground": "harm", "harm": "lost data"});
        decision(id, "claim", claim).with_meta(META_SPAWN, spawn)
    }

    /// The question `id`, asked at the terminal.
    fn question(id: &str) -> Event {
        record("DecisionMade", raising(id, "wait?", &a_question()))
    }

    /// An answer to the question `question`, given at the terminal.
    fn answer(question: &str) -> Event {
        decision(
            "a",
            "answer",
            json!({"question": question, "says": "go on"}),
        )
    }

    fn names(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    fn u() -> String {
        "u".to_string()
    }

    fn u_failed(attempt: Option<u32>, of: Option<u32>, last: bool, answered: bool) -> Told {
        Told::Failed {
            piece: u(),
            attempt,
            of,
            last,
            answered,
        }
    }

    fn handed_over(reason: Option<&str>) -> Told {
        Told::HandedOver {
            piece: u(),
            reason: reason.map(str::to_string),
        }
    }

    fn check_failed(check: &str, piece: Option<&str>, at_end: bool) -> Told {
        Told::CheckFailed {
            check: check.to_string(),
            piece: piece.map(str::to_string),
            at_end,
        }
    }

    fn was_held(by: &str, reason: Option<&str>) -> Told {
        Told::Held {
            by: by.to_string(),
            reason: reason.map(str::to_string),
        }
    }

    const REJECT: &str = r#"{"verdict":"reject"}"#;
    const INFRA: &str = r#"{"verdict":"reject","cause":"infra-fault"}"#;
    const APPROVE: &str = r#"{"verdict":"approve"}"#;
    const BUILDER: &str = "u/implementer#0";
    const JUDGE: &str = "u/adjudicator#0";

    /// WHAT EACH RECORD TELLS, in the order of the log and at the time of the record that tells it,
    /// and which records tell nothing.
    #[test]
    fn each_step_of_a_run_is_one_line_in_order_with_its_time() {
        let planned = |pieces: &[&str]| Told::Planned {
            pieces: names(pieces),
        };
        let replanned = |added: &[&str], dropped: &[&str]| Told::Replanned {
            added: names(added),
            dropped: names(dropped),
        };
        let rejected = |fault| Told::Rejected { piece: u(), fault };
        // (the case, the records past the run's start, dated 1, 2, ..., the lines they tell)
        let cases: Vec<Case> = vec![
            ("nothing past the start", vec![], vec![]),
            (
                "a piece from its plan to its landing, routine progress left out",
                vec![
                    record("DecisionMade", json!({"id": "d", "summary": "s"})),
                    plan(&["u", "v"]),
                    record("SpawnRequested", json!({ "id": BUILDER })),
                    of_u(TYPE_UNIT_STARTED),
                    record(TYPE_UNIT_STATUS, json!({"id": "u", "status": "green"})),
                    result(BUILDER, REJECT),
                    verdict("u/gate:test#0", "test", true),
                    record("ReviewFinding", json!({"id": "f", "summary": "s"})),
                    result("u/lens:sdet#0", REJECT),
                    result(JUDGE, r#"{"verdict":"Approve"}"#),
                    of_u(TYPE_UNIT_INTEGRATED),
                ],
                vec![
                    (2, planned(&["u", "v"])),
                    (4, Told::Started { piece: u() }),
                    (11, Told::Landed { piece: u() }),
                ],
            ),
            (
                "a later plan tells the pieces it added and dropped, and nothing with none",
                vec![
                    plan(&["a", "b"]),
                    record(
                        TYPE_DAG_RECORDED,
                        json!({"units": ["b", "a"], "needs": {"b": ["a"]}, "deferred": ["scan"]}),
                    ),
                    plan(&["a", "b", "c"]),
                    plan(&["c", "d"]),
                    plan(&["c"]),
                ],
                vec![
                    (1, planned(&["a", "b"])),
                    (3, replanned(&["c"], &[])),
                    (4, replanned(&["d"], &["a", "b"])),
                    (5, replanned(&[], &["d"])),
                ],
            ),
            (
                "a plan of no piece is a plan",
                vec![plan(&[]), plan(&["a"])],
                vec![(1, planned(&[])), (2, replanned(&["a"], &[]))],
            ),
            (
                "the steps a run plans in are no piece of its plan, nor a change of it",
                vec![
                    record(
                        TYPE_DAG_RECORDED,
                        json!({"units": ["plan", "u"], "planning": ["plan"]}),
                    ),
                    record(
                        TYPE_DAG_RECORDED,
                        json!({"units": ["plan", "again", "u"], "planning": ["plan", "again"]}),
                    ),
                    record(
                        TYPE_DAG_RECORDED,
                        json!({"units": ["plan", "again", "v"], "planning": ["plan", "again"]}),
                    ),
                ],
                vec![(1, planned(&["u"])), (3, replanned(&["v"], &["u"]))],
            ),
            (
                "each failed attempt, the last of them, and the person it is handed to",
                vec![failed(0, 1, 2), failed(1, 2, 2), of_u(TYPE_UNIT_ESCALATED)],
                vec![
                    (1, u_failed(Some(1), Some(2), false, false)),
                    (2, u_failed(Some(2), Some(2), true, false)),
                    (3, handed_over(None)),
                ],
            ),
            (
                "a failure that records neither its number nor its bound",
                vec![
                    of_u(TYPE_UNIT_FAILED),
                    record(TYPE_UNIT_FAILED, json!({"id": "u", "attempts": 1})),
                ],
                vec![
                    (1, u_failed(None, None, false, false)),
                    (2, u_failed(Some(1), None, false, false)),
                ],
            ),
            (
                "a piece resumed by a person, and failing the first attempt that gave it",
                vec![
                    failed(0, 1, 1),
                    record(
                        TYPE_UNIT_RESUMED,
                        json!({"unit": "u", "attempts_granted": 2, "by": "operator"}),
                    ),
                    failed(1, 2, 3),
                ],
                vec![
                    (1, u_failed(Some(1), Some(1), true, false)),
                    (
                        2,
                        Told::Resumed {
                            piece: u(),
                            by: "operator".to_string(),
                            attempts: 2,
                        },
                    ),
                    (3, u_failed(Some(2), Some(3), false, false)),
                ],
            ),
            (
                "a piece handed over for a reason its record gives, and one its workflow pauses",
                vec![
                    record(
                        TYPE_UNIT_ESCALATED,
                        json!({"id": "u", "reason": "the spec"}),
                    ),
                    record(TYPE_MANUAL_REVIEW, json!({"id": "u", "unit": "u"})),
                ],
                vec![
                    (1, handed_over(Some("the spec"))),
                    (2, Told::AwaitsReview { piece: u() }),
                ],
            ),
            (
                "each check that failed, by the piece its record names, and no skipped one",
                vec![
                    verdict("u/gate:test#0", "test", false),
                    verdict("u/postmerge-gate:lint#1~retry1", "lint", false),
                    record(TYPE_GATE_VERDICT, json!({"gate": "old", "pass": false})),
                    record(
                        TYPE_GATE_VERDICT,
                        json!({"gate": "skip", "pass": false, "skipped": true}),
                    ),
                    record(
                        TYPE_GATE_VERDICT,
                        json!({"gate": "book", "pass": false, "artifact": "a.rs"}),
                    ),
                ],
                vec![
                    (1, check_failed("test", Some("u"), false)),
                    (2, check_failed("lint", Some("u"), false)),
                    (3, check_failed("old", None, false)),
                ],
            ),
            (
                "a check's piece is named whole, whatever its id and the check's hold",
                vec![
                    verdict("a/b/gate:test#0", "test", false),
                    verdict("a:b/postmerge-gate:x/y:z#0", "x/y:z", false),
                ],
                vec![
                    (1, check_failed("test", Some("a/b"), false)),
                    (2, check_failed("x/y:z", Some("a:b"), false)),
                ],
            ),
            (
                "a check that failed again at the run's end is told again, each failure once",
                vec![
                    verdict("deferred/gate:scan", "scan", false),
                    record(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "scan"})),
                    verdict("deferred/gate:scan~reverify1", "scan", false),
                    record(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "scan"})),
                    verdict("deferred/gate:scan~reverify2", "scan", true),
                ],
                vec![
                    (1, check_failed("scan", None, true)),
                    (3, check_failed("scan", None, true)),
                ],
            ),
            (
                "one whose driver died before its second record is told, and the next beside it",
                vec![
                    verdict("deferred/gate:scan", "scan", false),
                    verdict("deferred/gate:scan~reverify1", "scan", false),
                    record(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "scan"})),
                ],
                vec![
                    (1, check_failed("scan", None, true)),
                    (2, check_failed("scan", None, true)),
                ],
            ),
            (
                "a check that failed at the run's end is told once, from either of its records",
                vec![
                    verdict("deferred/gate:scan", "scan", false),
                    record(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "scan"})),
                    record(TYPE_DEFERRED_GATE_FAILED, json!({"gate": "size"})),
                    verdict("deferred/gate:late#0", "late", false),
                ],
                vec![
                    (1, check_failed("scan", None, true)),
                    (3, check_failed("size", None, true)),
                    (4, check_failed("late", Some("deferred"), false)),
                ],
            ),
            (
                "a review is told by its ruling alone, once it gave one and rejected",
                vec![
                    result(JUDGE, &format!("why\n{REJECT}")),
                    result(JUDGE, INFRA),
                    result(JUDGE, "no verdict"),
                    result(JUDGE, r#"{"upheld":["f"]}"#),
                    SpawnResult {
                        output: REJECT.to_string(),
                        ..SpawnResult::failed(JUDGE, "killed")
                    }
                    .to_event()
                    .unwrap(),
                ],
                vec![(1, rejected(false)), (2, rejected(true))],
            ),
            (
                "a rejection whose review asked its judge again is not its outcome, the last one is",
                vec![
                    request("u/adjudicator#1"),
                    result("u/adjudicator#1", REJECT),
                    request("u/adjudicator#1~retry1"),
                    result("u/adjudicator#1~retry1", REJECT),
                    request("u/adjudicator#1~retry2"),
                    result("u/adjudicator#1~retry2", REJECT),
                    failed(1, 2, 3),
                ],
                vec![
                    (6, rejected(false)),
                    (7, u_failed(Some(2), Some(3), false, false)),
                ],
            ),
            (
                "one asked again is not told before the judge answers, nor with its request lost",
                vec![
                    result("u/adjudicator#1", REJECT),
                    request("u/adjudicator#1~retry1"),
                    result("u/adjudicator#2", REJECT),
                    result("u/adjudicator#2~retry1", APPROVE),
                ],
                vec![],
            ),
            (
                "a rejection its review went on to record as reviewed is not its outcome",
                vec![
                    result("u/adjudicator#1", REJECT),
                    status("reviewed", "u/reviewed#1"),
                    of_u(TYPE_UNIT_INTEGRATED),
                ],
                vec![(3, Told::Landed { piece: u() })],
            ),
            (
                "nor is one whose approval only the start of the checks it leads to records",
                vec![
                    result("u/adjudicator#1", REJECT),
                    status("door-checks-start", "u/door-checks-start#1"),
                    failed(1, 2, 3),
                ],
                vec![(3, u_failed(Some(2), Some(3), false, false))],
            ),
            (
                "a rejection stands whatever else is recorded, a later attempt's approval included",
                vec![
                    result(JUDGE, REJECT),
                    request(JUDGE),
                    request("u/lens:sdet#0~retry1"),
                    request("v/adjudicator#0~retry1"),
                    status("verified", "u/verified#0"),
                    record(TYPE_UNIT_STATUS, json!({"id": "u", "status": "reviewed"})),
                    record(TYPE_UNIT_STATUS, json!({"id": "v", "status": "reviewed"}))
                        .with_meta(META_REPLAY_KEY, "v/reviewed#0"),
                    request("u/adjudicator#1~retry1"),
                    result("u/adjudicator#1~retry1", APPROVE),
                    status("reviewed", "u/reviewed#1"),
                    status("door-checks-start", "u/door-checks-start#1"),
                ],
                vec![(1, rejected(false))],
            ),
            (
                "one that blames a fault stands though the review that ran again approved",
                vec![
                    result("u/adjudicator#1", INFRA),
                    request("u/adjudicator#1~retry3"),
                    result("u/adjudicator#1~retry3", APPROVE),
                    status("reviewed", "u/reviewed#1"),
                ],
                vec![(1, rejected(true))],
            ),
            (
                "each hold with who and why, one recorded again its own line, and the release",
                vec![
                    held("operator", "operator", "", "lunch"),
                    held("operator", "operator", "", " "),
                    held("host", "rate-limit", "429\nmore", "wait"),
                    held("", "", "", ""),
                    record(TYPE_RUN_RELEASED, json!({"by": "probe", "held_for_s": 3})),
                ],
                vec![
                    (1, was_held("operator", Some("lunch"))),
                    (2, was_held("operator", None)),
                    (3, was_held("host", Some("rate-limit: 429 - wait"))),
                    (4, was_held("", None)),
                    (
                        5,
                        Told::Released {
                            by: "probe".to_string(),
                        },
                    ),
                ],
            ),
        ];
        for (case, events, told) in cases {
            let story = story_of(&a_run(events));
            assert_eq!((story.lines, story.unread), (lines(told), 0), "{case}");
        }
    }

    /// A PIECE THAT STOPPED FOR A QUESTION waits for its answer, by the questions no answer stands
    /// for as it stopped, wherever they were asked; one no claim holds as it stopped is handed to a
    /// person. Once answered it goes on, at an attempt that is not counted against it.
    #[test]
    fn a_piece_that_waits_for_an_answer_is_told_from_one_handed_to_a_person() {
        let stopped = || of_u(TYPE_UNIT_ESCALATED);
        let waits = |left: &[&str]| Told::Waits {
            piece: u(),
            left: names(left),
        };
        let went_on = json!({"id": "u", "status": STATUS_ANSWERED, "attempt": 1});
        // (the case, the records past the piece's start, dated 2, 3, ..., the lines they tell)
        let cases: Vec<Case> = vec![
            (
                "a question asked in the run",
                vec![question("q"), claim("c", "q", BUILDER), stopped()],
                vec![(4, waits(&["q"]))],
            ),
            (
                "a question asked before the run",
                vec![claim("c", "q", BUILDER), stopped()],
                vec![(3, waits(&["q"]))],
            ),
            (
                "two questions, one asked before the run and answered in it",
                vec![
                    question("q"),
                    claim("c", "q", BUILDER),
                    claim("d", "p", BUILDER),
                    answer("p"),
                    stopped(),
                ],
                vec![(6, waits(&["q"]))],
            ),
            (
                "its one question answered as it stopped",
                vec![
                    question("q"),
                    claim("c", "q", BUILDER),
                    answer("q"),
                    stopped(),
                ],
                vec![(5, waits(&[]))],
            ),
            (
                "a claim on another piece",
                vec![question("q"), claim("c", "q", "v/implementer#0"), stopped()],
                vec![(4, handed_over(None))],
            ),
            (
                "a claim made only once it had stopped",
                vec![question("q"), stopped(), claim("c", "q", BUILDER)],
                vec![(3, handed_over(None))],
            ),
            (
                "one that went on once answered, failed that attempt, and then its last",
                vec![
                    question("q"),
                    claim("c", "q", BUILDER),
                    stopped(),
                    answer("q"),
                    record(TYPE_UNIT_STATUS, went_on),
                    failed(1, 0, 1),
                    failed(2, 1, 1),
                    stopped(),
                ],
                vec![
                    (4, waits(&["q"])),
                    (6, Told::WentOn { piece: u() }),
                    (7, u_failed(None, Some(1), false, true)),
                    (8, u_failed(Some(1), Some(1), true, false)),
                    (9, handed_over(None)),
                ],
            ),
        ];
        for (case, events, told) in cases {
            let story = story_of(&a_run([vec![of_u(TYPE_UNIT_STARTED)], events].concat()));
            let told = [vec![(1, Told::Started { piece: u() })], told].concat();
            assert_eq!((story.lines, story.unread), (lines(told), 0), "{case}");
        }
    }

    /// A RECORD THAT DOES NOT DECODE costs its own line alone and is counted, when it is of a type
    /// the story is told from; and a plan is on record though its record does not decode.
    #[test]
    fn a_record_that_does_not_decode_is_counted_and_the_rest_is_told() {
        for type_ in STORY_TYPES {
            let story = story_of(&a_run(vec![
                of_u(TYPE_UNIT_STARTED),
                ev(type_, "{"),
                ev("DecisionMade", "{"),
                of_u(TYPE_UNIT_INTEGRATED),
            ]));
            let told = vec![
                (1, Told::Started { piece: u() }),
                (4, Told::Landed { piece: u() }),
            ];
            let told = Story {
                lines: lines(told),
                plan_recorded: type_ == TYPE_DAG_RECORDED,
                unread: 1,
            };
            assert_eq!(story, told, "{type_}");
        }
        assert!(story_of(&a_run(vec![plan(&["a"])])).plan_recorded);
    }
}
