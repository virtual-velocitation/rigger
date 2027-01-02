//! Which attempts of a run's units a review rejected, told by one walk over its records: the run's brief
//! and its Plan both take it. `core`, like the module above it.

use std::collections::BTreeSet;

use crate::eventstore::Event;
use crate::ledger::{RunState, Unit, CAUSE_REJECT, META_CONTRADICTION, TYPE_UNIT_FAILED};
use crate::run::graph_node_id;
use crate::spawn::{self, has_verdict_line, SpawnEvent, SpawnResult, TYPE_SPAWN_RESULT};

/// The walk over the records of a run, in log order.
#[derive(Default)]
pub(super) struct Walk {
    /// The run as the records taken so far leave it.
    pub(super) run: RunState,
    /// Each attempt whose adjudicator answered, by its unit and its number from 1.
    answered: BTreeSet<(String, u32)>,
}

impl Walk {
    /// Takes the next record, and answers the unit whose attempt a review rejected by it
    /// ([`is_a_reviews_reject`]), where one did.
    pub(super) fn take(&mut self, event: &Event) -> Result<Option<&Unit>, serde_json::Error> {
        self.run.apply(event)?;
        if event.type_ == TYPE_SPAWN_RESULT {
            let result = SpawnResult::from_event(event)?;
            if result.is_adjudicator() && !result.is_error() {
                let unit = spawn::unit_of(&result.id).unwrap_or_default();
                let attempt = spawn::attempt_of(&result.id) + 1;
                self.answered.insert((unit.to_string(), attempt));
            }
        }
        if event.type_ != TYPE_UNIT_FAILED {
            return Ok(None);
        }
        let failed = graph_node_id(event).and_then(|id| self.run.units.get(&id));
        Ok(failed.filter(|unit| {
            let contradiction = event.meta.get(META_CONTRADICTION);
            let has_answer = self.answered.contains(&(unit.id.clone(), unit.at_attempt));
            is_a_reviews_reject(unit, contradiction, has_answer)
        }))
    }
}

/// Whether the last attempt of `unit` to fail is a review's reject, and not rigger's own refusal of what
/// the attempt made, which is recorded with the same cause: its record holds a decider's verdict line, or
/// the `contradiction` a later review took its landing back for, or its adjudicator `answered`.
fn is_a_reviews_reject(unit: &Unit, contradiction: Option<&String>, answered: bool) -> bool {
    unit.cause == CAUSE_REJECT
        && (has_verdict_line(&unit.review_reason) || contradiction.is_some() || answered)
}
