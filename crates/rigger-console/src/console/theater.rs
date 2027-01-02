//! The Theater's reading of a run (spec 302): its pieces, each with its state and its attempt, in
//! the stages of a workflow; and in which workflow every view reads a run (spec 326). It reads the run as
//! [`super::fold`] does, so a piece stands here as `rigger status` says it does. `core`, like the module
//! above it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::RunRead;
use crate::cycle::in_order_of_needs;
use crate::eventstore::Event;
use crate::ledger::{Status, Unit};
use crate::run::TYPE_RUN_STARTED;

/// A stage of a workflow, as much of it as the page is sent: in the server's answer of the one the
/// project declares, which the page hands [`theater`], and in the mark of a record that pins a run's
/// definition ([`META_STAGES`]).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeclaredStage {
    pub name: String,
    pub needs: Vec<String>,
    /// Whether it is the one that fans out into the pieces of the work.
    pub fans_out: bool,
    /// The gates it declares, in declared order.
    #[serde(default)]
    pub gates: Vec<String>,
}

/// The metadata key under which a record of the page's feed that pins its run's definition carries
/// the stages it put in force (spec 326), as the JSON of an `Option<Vec<DeclaredStage>>`: `null`
/// where none is on record. No other record has it. The dash writes it and the core restores it.
pub const META_STAGES: &str = "stages";

/// Which workflow a run is read in ([`in_force`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Workflow {
    /// The one in force, whose stages are those the run's start recorded.
    Recorded,
    /// The one in force, a later pin's, whose stages are not those the start recorded, if it did.
    Changed,
    /// The one passed, since none is on record.
    NotRecorded,
}

/// What a view answers of a run, beside which workflow it reads the run in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct InWorkflow<T> {
    pub workflow: Workflow,
    #[serde(flatten)]
    pub answer: T,
}

/// The stages the run `read` is read in, by which every view of the page reads it, and which workflow's
/// they are: those the latest record that pins its definition put in force ([`META_STAGES`]), or `passed`
/// where that one holds none, or cannot be read, or there is none.
pub(super) fn in_force(
    read: &RunRead,
    passed: Vec<DeclaredStage>,
) -> (Vec<DeclaredStage>, Workflow) {
    let mark_of = |event: &Event| {
        let mark = event.meta.get(META_STAGES)?;
        Some(serde_json::from_str::<Option<Vec<DeclaredStage>>>(mark).unwrap_or_default())
    };
    let Some(stages) = read.events.iter().rev().find_map(mark_of).flatten() else {
        return (passed, Workflow::NotRecorded);
    };
    let start = read.events.iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    let workflow = match start.and_then(mark_of).flatten() {
        Some(started_with) if started_with == stages => Workflow::Recorded,
        _ => Workflow::Changed,
    };
    (stages, workflow)
}

/// A run drawn in the workflow it is handed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Theater {
    /// Every stage of the workflow, in the order their needs give.
    pub stages: Vec<StageDrawn>,
    /// The pieces that workflow gives no stage.
    pub unplaced: Vec<Piece>,
}

/// A stage with the pieces of the run in it, by id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StageDrawn {
    #[serde(flatten)]
    pub stage: DeclaredStage,
    pub pieces: Vec<Piece>,
}

/// A piece of the run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Piece {
    pub id: String,
    /// Where it stands, in the words `rigger status` uses.
    pub state: String,
    /// Which attempt it is at, from 1, or was at when it ended; none before it starts.
    pub attempt: Option<u32>,
}

/// The current run of `read`, a run-stream read as [`super::fold`] takes it, in the stages in force, or
/// in `declared` where none is on record ([`in_force`]): a piece named for a stage in that stage, and every
/// other in the one that fans out.
pub fn theater(
    read: &[Event],
    configured_max_retries: u32,
    declared: Vec<DeclaredStage>,
) -> Result<InWorkflow<Theater>, serde_json::Error> {
    let read = RunRead::current(read, configured_max_retries)?;
    let (stages, workflow) = in_force(&read, declared);
    Ok(InWorkflow {
        workflow,
        answer: placed(&read, stages),
    })
}

/// The run `read` in the stages `declared`, whichever are in force.
pub(super) fn placed(read: &RunRead, declared: Vec<DeclaredStage>) -> Theater {
    let declared: BTreeMap<String, DeclaredStage> = (declared.into_iter())
        .map(|stage| (stage.name.clone(), stage))
        .collect();
    let mut stages: Vec<StageDrawn> = in_order_of_needs(&declared, |stage| &stage.needs)
        .into_iter()
        .map(|(_, stage)| StageDrawn {
            stage: stage.clone(),
            pieces: Vec::new(),
        })
        .collect();
    let mut unplaced = Vec::new();
    for id in read.run.unit_ids() {
        let own = stages.iter().position(|drawn| drawn.stage.name == id);
        let place = own.or_else(|| stages.iter().position(|drawn| drawn.stage.fans_out));
        let pieces = place.map_or(&mut unplaced, |at| &mut stages[at].pieces);
        pieces.push(piece(read, id));
    }
    Theater { stages, unplaced }
}

/// The piece `id` of the run `read`.
fn piece(read: &RunRead, id: &str) -> Piece {
    Piece {
        id: id.to_string(),
        state: state_and_tag(read, id).0,
        attempt: read.run.units.get(id).map(attempt_of),
    }
}

/// Where the piece `id` of the run `read` stands, as [`Piece::state`] says it and by its short tag, by which
/// the Plan shows and colours it: its blocker's line and tag, else its status, or that it has not started,
/// which are their own tags.
pub(super) fn state_and_tag(read: &RunRead, id: &str) -> (String, &'static str) {
    if let Some(blocker) = read.blockers.iter().find(|blocker| blocker.subject == id) {
        return (blocker.line(), blocker.kind_tag());
    }
    let unit = read.run.units.get(id);
    let word = unit.map_or("not started", |unit| unit.status.as_str());
    (word.to_string(), word)
}

/// The number, from 1, of the attempt `unit` is at. A failure moves it to the next attempt, which
/// one out of attempts was never given ([`has_none_to_come`]).
fn attempt_of(unit: &Unit) -> u32 {
    unit.at_attempt + u32::from(!has_none_to_come(unit))
}

/// Whether `unit` failed, or was handed back, with no attempt left to come: it is out of attempts, and
/// no answer gave it one.
pub(super) fn has_none_to_come(unit: &Unit) -> bool {
    let stopped = matches!(unit.status, Status::Failed | Status::Escalated);
    let answered = unit.free_attempt == Some(unit.at_attempt);
    stopped && unit.out_of_attempts() && !answered
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::test_support::{ev, run_started};

    /// The stage `name`, which needs `needs`.
    pub(in crate::console) fn stage(name: &str, needs: &[&str], fans_out: bool) -> DeclaredStage {
        DeclaredStage {
            name: name.to_string(),
            needs: needs.iter().map(|need| need.to_string()).collect(),
            fans_out,
            gates: Vec::new(),
        }
    }

    /// `records` after the start of a run, in the stages `declared`.
    fn drawn(records: &[(&str, &str)], declared: &[DeclaredStage]) -> Theater {
        let mut read = vec![run_started("r1", &[])];
        read.extend(records.iter().map(|(type_, body)| ev(type_, body)));
        let drawn = theater(&read, 0, declared.to_vec());
        drawn.expect("the records fold").answer
    }

    /// THE STAGES A RUN IS READ IN (spec 326): those its latest pin put in force, a workflow of no stage
    /// among them, else those passed, and which of the two they are. Only stages that differ from those
    /// the start recorded are a change since, one that recorded none differing from any, and a pin that
    /// holds none, or whose mark cannot be read, leaves none on record. Nothing of an earlier run counts.
    #[test]
    fn a_run_is_read_in_the_stages_in_force_else_in_those_passed() {
        use Workflow::{Changed, NotRecorded, Recorded};
        type Stages<'a> = Option<&'a [DeclaredStage]>;
        let one = |name: &str| vec![stage(name, &[], true)];
        let gated = vec![DeclaredStage {
            gates: vec!["tests".to_string()],
            ..stage("first", &[], true)
        }];
        let marked = |event: Event, stages: Stages| {
            event.with_meta(META_STAGES, serde_json::to_string(&stages).unwrap())
        };
        let start = || run_started("r1", &[]);
        let other = || ev(TYPE_DECISION_MADE, r#"{"id":"d"}"#);
        let started = |stages: Stages| marked(start(), stages);
        let pinned = |stages: Stages| marked(other(), stages);
        let (first, second) = (one("first"), one("second"));
        let (first, second) = (Some(&first[..]), Some(&second[..]));
        // (the case, the records, the stages the run is read in, which they are)
        let rows = [
            (
                "no mark",
                vec![start(), other()],
                one("passed"),
                NotRecorded,
            ),
            (
                "a start that holds none",
                vec![started(None)],
                one("passed"),
                NotRecorded,
            ),
            (
                "a start with a mark, before the pin",
                vec![started(first), other()],
                one("first"),
                Recorded,
            ),
            (
                "at the pin",
                vec![started(first), other(), pinned(second)],
                one("second"),
                Changed,
            ),
            (
                "after the pin",
                vec![started(first), other(), pinned(second), other()],
                one("second"),
                Changed,
            ),
            (
                "a pin with the start's own stages",
                vec![started(first), pinned(first)],
                one("first"),
                Recorded,
            ),
            (
                "a change taken back",
                vec![started(first), pinned(second), pinned(first)],
                one("first"),
                Recorded,
            ),
            (
                "a pin that changed a stage's gates alone",
                vec![started(first), pinned(Some(&gated))],
                gated.clone(),
                Changed,
            ),
            (
                "a start that holds none, then a pin with stages",
                vec![started(None), pinned(first)],
                one("first"),
                Changed,
            ),
            (
                "a later pin that holds none",
                vec![started(first), pinned(None)],
                one("passed"),
                NotRecorded,
            ),
            (
                "a mark that cannot be read",
                vec![started(first), other().with_meta(META_STAGES, "{")],
                one("passed"),
                NotRecorded,
            ),
            (
                "a workflow of no stage",
                vec![started(Some(&[]))],
                vec![],
                Recorded,
            ),
            (
                "a second run with no mark",
                vec![started(first), pinned(second), run_started("r2", &[])],
                one("passed"),
                NotRecorded,
            ),
        ];
        for (case, records, stages, workflow) in rows {
            let read = RunRead::current(&records, 0).expect("the records fold");
            let read_in = in_force(&read, one("passed"));
            assert_eq!(read_in, (stages, workflow), "{case}");
        }
    }

    /// THE ORDER THEIR NEEDS GIVE: a stage comes after every stage it needs, those of equal place
    /// go by name, a need no stage answers to orders nothing, and stages that need one another come
    /// last, by name, with what waits on them. Every stage is drawn once.
    #[test]
    fn the_stages_come_in_the_order_their_needs_give() {
        type Stages = [(&'static str, &'static [&'static str])];
        // (the case, each stage with its needs, the order drawn)
        let cases: [(&str, &Stages, &[&str]); 7] = [
            ("no stage", &[], &[]),
            (
                "a line against the names' order",
                &[
                    ("checkin", &["implement"]),
                    ("implement", &["plan-critique"]),
                    ("plan", &[]),
                    ("plan-critique", &["plan"]),
                ],
                &["plan", "plan-critique", "implement", "checkin"],
            ),
            (
                "equal places by name, whatever comes after one of them",
                &[("d", &[]), ("b", &["a"]), ("a", &[])],
                &["a", "d", "b"],
            ),
            (
                "a stage that needs two waits for the later",
                &[("a", &["b", "c"]), ("b", &["c"]), ("c", &[])],
                &["c", "b", "a"],
            ),
            (
                "a need that names no stage",
                &[("b", &["gone"]), ("a", &["b", "gone"])],
                &["b", "a"],
            ),
            (
                "a cycle and what waits on it",
                &[("y", &["x"]), ("x", &["y"]), ("after", &["x"]), ("z", &[])],
                &["z", "after", "x", "y"],
            ),
            (
                "a stage that needs itself",
                &[("a", &["a"]), ("b", &[])],
                &["b", "a"],
            ),
        ];
        for (case, stages, order) in cases {
            let declared: Vec<DeclaredStage> = (stages.iter())
                .map(|(name, needs)| stage(name, needs, false))
                .collect();
            let shown = drawn(&[], &declared).stages;
            let names: Vec<&str> = shown.iter().map(|s| s.stage.name.as_str()).collect();
            assert_eq!(names, order, "{case}");
        }
    }

    /// EACH PIECE IN ITS PLACE: one named for a stage stands in that stage, every other in the one
    /// that fans out, by id, planned or started; and with no such stage it is told apart from them,
    /// so no piece goes unsaid.
    #[test]
    fn each_piece_stands_in_the_stage_it_is_named_for_or_the_one_that_fans_out() {
        let plan = (
            "DagRecorded",
            r#"{"units":["checkin","plan","u2","u1"],"planning":["plan"]}"#,
        );
        let started = ("UnitStarted", r#"{"id":"u0"}"#);
        let one = stage("plan", &[], false);
        let fan = stage("implement", &["plan"], true);
        let last = stage("checkin", &["implement"], false);
        // (the case, the records, the stages, the ids of each stage's pieces, those of the rest)
        type Case<'a> = (
            &'a str,
            Vec<(&'a str, &'a str)>,
            Vec<DeclaredStage>,
            Vec<Vec<&'a str>>,
            Vec<&'a str>,
        );
        let cases: Vec<Case> = vec![
            (
                "a planned run, one of its pieces started outside the plan",
                vec![plan, started],
                vec![last.clone(), one.clone(), fan.clone()],
                vec![vec!["plan"], vec!["u0", "u1", "u2"], vec!["checkin"]],
                vec![],
            ),
            (
                "no stage that fans out",
                vec![plan, started],
                vec![last.clone(), one.clone()],
                vec![vec!["checkin"], vec!["plan"]],
                vec!["u0", "u1", "u2"],
            ),
            (
                "no stage",
                vec![plan],
                vec![],
                vec![],
                vec!["checkin", "plan", "u1", "u2"],
            ),
            (
                "a piece named for the stage that fans out",
                vec![("UnitStarted", r#"{"id":"implement"}"#)],
                vec![one.clone(), fan.clone()],
                vec![vec![], vec!["implement"]],
                vec![],
            ),
            (
                "no piece yet",
                vec![],
                vec![one.clone(), fan.clone()],
                vec![vec![], vec![]],
                vec![],
            ),
            (
                "the pieces of the latest plan",
                vec![plan, ("DagRecorded", r#"{"units":["u9"]}"#)],
                vec![fan.clone()],
                vec![vec!["u9"]],
                vec![],
            ),
            (
                "an earlier run's pieces",
                vec![plan, started, ("RunStarted", r#"{"run":"r2"}"#)],
                vec![fan.clone()],
                vec![vec![]],
                vec![],
            ),
        ];
        let ids = |pieces: &[Piece]| -> Vec<String> {
            pieces.iter().map(|piece| piece.id.clone()).collect()
        };
        for (case, records, declared, placed, rest) in cases {
            let shown = drawn(&records, &declared);
            let stages: Vec<Vec<String>> = (shown.stages.iter()).map(|s| ids(&s.pieces)).collect();
            assert_eq!(stages, placed, "{case}");
            assert_eq!(ids(&shown.unplaced), rest, "{case}: the rest");
        }
    }

    /// THE STATE AND THE ATTEMPT of a piece at each step of its life: the words of its current
    /// blocker line, `integrated` once it landed and `not started` before it starts, and the number
    /// of the attempt it is at, an uncounted one among them. One out of attempts stands at the last it
    /// had, from the failure that spent it on, never at one it was not given; a grant or an answer
    /// gives it one more.
    #[test]
    fn a_piece_says_its_state_as_rigger_status_does_and_the_attempt_it_is_at() {
        let started = ("UnitStarted", r#"{"id":"u"}"#);
        let green = ("UnitStatus", r#"{"id":"u","status":"green"}"#);
        let verified = ("UnitStatus", r#"{"id":"u","status":"verified"}"#);
        let reviewed = ("UnitStatus", r#"{"id":"u","status":"reviewed"}"#);
        let failed = (
            "UnitFailed",
            r#"{"id":"u","attempts":1,"attempt":0,"cause":"gate:fmt","max_retries":2}"#,
        );
        let uncounted = (
            "UnitFailed",
            r#"{"id":"u","attempts":0,"attempt":0,"cause":"infra:host","max_retries":2}"#,
        );
        let last_failed = (
            "UnitFailed",
            r#"{"id":"u","attempts":2,"attempt":1,"cause":"reject","max_retries":2}"#,
        );
        let unstamped = ("UnitFailed", r#"{"id":"u","attempts":1}"#);
        let escalated = ("UnitEscalated", r#"{"id":"u"}"#);
        let resumed = (
            "UnitResumed",
            r#"{"unit":"u","attempts_granted":1,"by":"operator"}"#,
        );
        let resumed_failed = (
            "UnitFailed",
            r#"{"id":"u","attempts":3,"attempt":2,"cause":"reject","max_retries":3}"#,
        );
        let answered = (
            "UnitStatus",
            r#"{"id":"u","status":"answered","attempt":2}"#,
        );
        let landed = ("UnitIntegrated", r#"{"id":"u"}"#);
        let person = "escalated (awaiting a human)";
        // (the records after the plan, the state, the attempt)
        type Case<'a> = (Vec<(&'a str, &'a str)>, &'a str, Option<u32>);
        let cases: Vec<Case> = vec![
            (vec![], "not started", None),
            (vec![started], "building (attempt 1)", Some(1)),
            (vec![started, green], "building (attempt 1)", Some(1)),
            (
                vec![started, verified],
                "reviewing (gates green, awaiting adjudication)",
                Some(1),
            ),
            (
                vec![started, reviewed],
                "approved, not yet integrated (review passed; integration pending)",
                Some(1),
            ),
            (vec![started, landed], "integrated", Some(1)),
            (
                vec![started, failed],
                "reject-recurrence #1/2 (gate:fmt)",
                Some(2),
            ),
            (
                vec![started, failed, green],
                "building (attempt 2)",
                Some(2),
            ),
            (vec![started, failed, landed], "integrated", Some(2)),
            (vec![started, uncounted, landed], "integrated", Some(2)),
            (
                vec![started, unstamped],
                "reject-recurrence #1/3 (unknown)",
                Some(2),
            ),
            (
                vec![started, failed, last_failed],
                "reject-recurrence #2/2 (reject)",
                Some(2),
            ),
            (
                vec![started, failed, last_failed, escalated],
                person,
                Some(2),
            ),
            (
                vec![started, failed, last_failed, escalated, answered],
                "building (attempt 3)",
                Some(3),
            ),
            (
                vec![started, failed, last_failed, escalated, answered, escalated],
                person,
                Some(3),
            ),
            (vec![started, escalated], person, Some(1)),
            (vec![started, failed, escalated], person, Some(2)),
            (
                vec![started, failed, last_failed, escalated, resumed],
                "resumed by operator (1 attempt(s) granted)",
                Some(3),
            ),
            (
                vec![
                    started,
                    failed,
                    last_failed,
                    escalated,
                    resumed,
                    resumed_failed,
                ],
                "resumed by operator (1 attempt(s) granted)",
                Some(3),
            ),
        ];
        for (records, state, attempt) in cases {
            let mut read = vec![("DagRecorded", r#"{"units":["u"]}"#)];
            read.extend(&records);
            let shown = drawn(&read, &[stage("implement", &[], true)]);
            let piece = Piece {
                id: "u".to_string(),
                state: state.to_string(),
                attempt,
            };
            assert_eq!(shown.stages[0].pieces, [piece], "{records:?}");
        }
    }

    /// A record of the run that does not decode is the fold's own failure, never a run drawn
    /// without it.
    #[test]
    fn a_record_that_does_not_decode_is_a_failure() {
        let read = [run_started("r1", &[]), ev("DagRecorded", "null")];
        let why = theater(&read, 0, Vec::new()).unwrap_err().to_string();
        let undecoded = "invalid type: null, expected struct DagRecorded at line 1 column 4";
        assert_eq!(why, undecoded);
    }
}
