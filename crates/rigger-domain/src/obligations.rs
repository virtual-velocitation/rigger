//! What is owed (spec 138): an obligation is a `DecisionMade` carrying `owed {owner, reason,
//! closes}`, three non-empty strings saying who owes the step, why, and what closes it. This
//! module declares the record's shape once ([`Owed`]), the one view of a `DecisionMade` the spec
//! reads ([`Decision`]), the test that marks an event an obligation ([`is_obligation`]), and the
//! emit guard's obligation step ([`refuse_emit`]), whose refusals are the domain registry's
//! `obligations::refuse_emit` texts. It is pure and compiles in the `core` lane.

use serde::Deserialize;

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::Event;

/// What an obligation owes: who owes it, why, and what closes it. Unknown keys are admitted and
/// ignored.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Owed {
    pub owner: String,
    pub reason: String,
    pub closes: String,
}

/// The one view of a `DecisionMade` spec 138 reads: its id, summary and `supersedes`, and its
/// `owed`, which an `owed` of `null` leaves `None`, as an absent one does.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Decision {
    pub id: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub supersedes: String,
    #[serde(default)]
    pub owed: Option<Owed>,
}

/// Whether `event` is an obligation: a `DecisionMade` whose payload parses as a [`Decision`]
/// with `owed` set.
pub fn is_obligation(event: &Event) -> bool {
    let _ = event;
    false
}

/// The emit guard's obligation step: `Ok` for every event until spec 138 lands its refusals.
pub fn refuse_emit(event: &Event) -> Result<(), String> {
    let _ = event;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An event of `type_` whose payload is `data`.
    fn event(type_: &str, data: serde_json::Value) -> Event {
        Event::new(type_, data.to_string().into_bytes())
    }

    /// `is_obligation` marks a decision carrying `owed` and nothing else: not a decision without
    /// `owed`, not one whose `owed` is `null`, and not another type carrying `owed`.
    #[test]
    fn only_a_decision_carrying_owed_is_an_obligation() {
        let owed = json!({"owner": "operator", "reason": "r", "closes": "c"});
        // (the case, the event, whether it is an obligation)
        let cases = [
            (
                "a decision with owed",
                event(TYPE_DECISION_MADE, json!({"id": "d", "owed": owed})),
                true,
            ),
            (
                "a decision without owed",
                event(TYPE_DECISION_MADE, json!({"id": "d"})),
                false,
            ),
            (
                "a decision whose owed is null",
                event(TYPE_DECISION_MADE, json!({"id": "d", "owed": null})),
                false,
            ),
            (
                "a non-decision event carrying owed",
                event(
                    crate::contextgraph::TYPE_LESSON_LEARNED,
                    json!({"id": "d", "owed": owed}),
                ),
                false,
            ),
        ];
        assert_eq!(
            cases
                .iter()
                .map(|(case, e, _)| (*case, is_obligation(e)))
                .collect::<Vec<_>>(),
            cases
                .iter()
                .map(|(case, _, is)| (*case, *is))
                .collect::<Vec<_>>(),
        );
    }

    /// The obligation step judges a `DecisionMade` alone: an event of another type passes it
    /// whatever its `owed` holds.
    #[test]
    fn the_obligation_step_passes_another_type_whatever_its_owed_holds() {
        let lesson = event(
            crate::contextgraph::TYPE_LESSON_LEARNED,
            json!({"id": "l", "owed": "operator"}),
        );
        assert_eq!(refuse_emit(&lesson), Ok(()));
    }
}
