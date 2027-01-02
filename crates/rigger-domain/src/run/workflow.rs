//! The workflows a run was driven by (spec 220), as its record keeps them: the stage as it is
//! recorded, and the one read of them. `wave::recorded_workflow` writes what this reads.

use serde::{Deserialize, Serialize};

use super::{META_DEFINITION, META_WORKFLOW, TYPE_RUN_STARTED};
use crate::config::Stage;
use crate::eventstore::Event;

/// A stage of a recorded workflow as the driver resolved it: `stage` holds each field the workflow
/// file declares under the file's own name, with the workflow's defaults laid in wherever the driver
/// applies them, and `test_author` the agent that writes its units' tests, empty where none does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordedStage {
    pub name: String,
    pub stage: Stage,
    pub test_author: String,
}

/// Whether `e` pins its run's definition: the run's start, or a later pin of it ([`META_DEFINITION`]).
pub fn pins_definition(e: &Event) -> bool {
    e.type_ == TYPE_RUN_STARTED || e.meta.contains_key(META_DEFINITION)
}

/// The workflows the run of `run_events`, one run's own records in order, was driven by: the one it
/// started with, then each a later pin of its definition ([`META_DEFINITION`]) put in force, once per
/// change of its stages. `None` stands for a workflow that was not recorded, or whose text this binary
/// cannot read, and is never the same as a recorded workflow of no stages. The first entry is always
/// the start's.
pub fn workflows_of(run_events: &[Event]) -> Vec<Option<Vec<RecordedStage>>> {
    let start = run_events.iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    let mut in_force = vec![start.and_then(recorded_on)];
    for pin in run_events.iter().filter(|e| pins_definition(e)) {
        let workflow = recorded_on(pin);
        if in_force.last() != Some(&workflow) {
            in_force.push(workflow);
        }
    }
    in_force
}

/// The stages of the workflow `pin` carries, each named as a parse of the workflow file names it.
fn recorded_on(pin: &Event) -> Option<Vec<RecordedStage>> {
    let text = pin.meta.get(META_WORKFLOW)?;
    let mut stages: Vec<RecordedStage> = serde_json::from_str(text).ok()?;
    for recorded in &mut stages {
        recorded.stage.name = recorded.name.clone();
    }
    Some(stages)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::TYPE_DECISION_MADE;
    use crate::run::{effective_definition, Definition, RunStarted};
    use crate::test_support::ev;

    /// A recorded workflow of the one stage `name`, as its text and as it is read.
    fn of(name: &str) -> (String, Option<Vec<RecordedStage>>) {
        let stage = Stage {
            name: name.to_string(),
            agent: "worker".to_string(),
            ..Stage::default()
        };
        let stages = vec![RecordedStage {
            name: name.to_string(),
            stage,
            test_author: "sdet".to_string(),
        }];
        (serde_json::to_string(&stages).unwrap(), Some(stages))
    }

    /// The start of a run on the definition `hash`, recording `workflow`.
    fn started(hash: &str, workflow: &str) -> Event {
        let start = RunStarted {
            run: "r1".to_string(),
            definition: hash.to_string(),
            workflow: workflow.to_string(),
            ..RunStarted::default()
        };
        start.to_event().unwrap()
    }

    /// A re-pin to the definition `hash`, recording `workflow`.
    fn pinned(hash: &str, workflow: Option<&str>) -> Event {
        let pin = ev(TYPE_DECISION_MADE, r#"{"id":"d"}"#).with_meta(META_DEFINITION, hash);
        workflow
            .into_iter()
            .fold(pin, |pin, workflow| pin.with_meta(META_WORKFLOW, workflow))
    }

    /// THE WORKFLOWS OF A RUN: the start's first, or that it recorded none, then each a later pin put
    /// in force, once per change of its stages. A record that carries none, or whose text is no
    /// workflow, reads as none recorded and never as an empty workflow, nor as the one before it.
    #[test]
    fn a_run_reads_the_workflow_of_its_start_then_each_a_pin_changed_it_to() {
        let ((a, was_a), (b, was_b)) = (of("a"), of("b"));
        let decision = || ev(TYPE_DECISION_MADE, r#"{"id":"no-pin"}"#);
        let start_from_before = || ev(TYPE_RUN_STARTED, r#"{"run":"r1","definition":"1"}"#);
        // (the case, the run's records, the workflows read)
        type Row = (&'static str, Vec<Event>, Vec<Option<Vec<RecordedStage>>>);
        let rows: Vec<Row> = vec![
            ("no record", vec![], vec![None]),
            (
                "a start",
                vec![started("1", &a), decision()],
                vec![was_a.clone()],
            ),
            ("a start with no pin", vec![started("", "")], vec![None]),
            (
                "a run from before this work, re-pinned then too",
                vec![start_from_before(), pinned("2", None), pinned("3", None)],
                vec![None],
            ),
            (
                "a run from before this work that went on since",
                vec![start_from_before(), pinned("2", Some(&b))],
                vec![None, was_b.clone()],
            ),
            (
                "a pin that changed no stage",
                vec![
                    started("1", &a),
                    pinned("2", Some(&a)),
                    pinned("3", Some(&b)),
                ],
                vec![was_a.clone(), was_b.clone()],
            ),
            (
                "a change taken back",
                vec![
                    started("1", &a),
                    pinned("2", Some(&b)),
                    pinned("1", Some(&a)),
                ],
                vec![was_a.clone(), was_b.clone(), was_a.clone()],
            ),
            (
                "pins that carry none",
                vec![
                    started("1", &a),
                    pinned("2", None),
                    pinned("3", None),
                    pinned("4", Some(&a)),
                ],
                vec![was_a.clone(), None, was_a.clone()],
            ),
            (
                "a pin with no start",
                vec![pinned("2", Some(&b))],
                vec![None, was_b.clone()],
            ),
            (
                "a text that is no workflow",
                vec![started("1", "{")],
                vec![None],
            ),
            (
                "a list of no stages' form",
                vec![started("1", "[{}]")],
                vec![None],
            ),
            (
                "a workflow of no stage",
                vec![started("1", "[]")],
                vec![Some(vec![])],
            ),
        ];
        for (case, records, read) in rows {
            assert_eq!(workflows_of(&records), read, "{case}");
        }
    }

    /// THE WORKFLOW STAYS OUT OF WHAT A RESUME COMPARES: a start's body is the same bytes whether it
    /// records one or not, and the pin in force is the hash's alone.
    #[test]
    fn a_starts_workflow_is_metadata_alone() {
        let (a, _) = of("a");
        let (with, without) = (started("1", &a), started("1", ""));
        assert_eq!(with.data, without.data);
        assert_eq!(with.meta.get(META_WORKFLOW), Some(&a));
        assert_eq!(without.meta.get(META_WORKFLOW), None);
        assert_eq!(effective_definition(&[with, pinned("2", Some(&a))]), "2");
        let hash_alone = Definition::from("1");
        assert_eq!((hash_alone.hash, hash_alone.workflow), ("1", ""));
    }
}
