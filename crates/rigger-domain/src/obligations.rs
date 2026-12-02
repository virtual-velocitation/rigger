//! What is owed (spec 138): an obligation is a `DecisionMade` carrying `owed {owner, reason,
//! closes}`, three non-empty strings saying who owes the step, why, and what closes it. This
//! module declares the record's shape once ([`Owed`]), the one view of a `DecisionMade` the spec
//! reads ([`Decision`]), the test that marks an event an obligation ([`is_obligation`]), and the
//! emit guard's obligation step ([`refuse_emit`]), whose refusals are the domain registry's
//! `obligations::refuse_emit` texts. It is pure and compiles in the `core` lane.

use serde::Deserialize;

use crate::contextgraph::TYPE_DECISION_MADE;
use crate::eventstore::Event;
use crate::prompt_surface::{
    debug_escaped, fill, OBLIGATION_REFUSED_EMPTY, OBLIGATION_REFUSED_SHAPE,
};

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
    event.type_ == TYPE_DECISION_MADE
        && serde_json::from_slice::<Decision>(&event.data).is_ok_and(|d| d.owed.is_some())
}

/// The emit guard's obligation step, which every emit surface runs through `check_emit`: it
/// refuses a `DecisionMade` whose `owed` is not an object of three strings
/// ([`OBLIGATION_REFUSED_SHAPE`], the parse naming the field it met when it met one), then one
/// whose owner, reason or closes is empty ([`OBLIGATION_REFUSED_EMPTY`], naming the first in that
/// order), from any writer. An absent `owed` and an `owed` of `null` pass, and so does every event
/// of another type. It reads the decision's `owed` by key, since a malformed one is what it judges
/// and [`Decision`] cannot parse one, and holds it to a JSON object before it builds [`Owed`],
/// whose derived parse would also read an array by position; it runs on a payload the fold's
/// judge has just accepted, so its parse of the payload succeeds.
pub fn refuse_emit(event: &Event) -> Result<(), String> {
    use serde_json::{Map, Value};
    if event.type_ != TYPE_DECISION_MADE {
        return Ok(());
    }
    let payload: Value =
        serde_json::from_slice(&event.data).map_err(|e| format!("refusing to emit: {e}"))?;
    let owed = match payload.get("owed") {
        None | Some(Value::Null) => return Ok(()),
        Some(owed) => owed.clone(),
    };
    let id = debug_escaped(
        payload
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default(),
    );
    let refused = |why: String| fill(OBLIGATION_REFUSED_SHAPE, &[("id", &id), ("why", &why)]);
    let owed: Map<String, Value> =
        serde_json::from_value(owed).map_err(|e| refused(e.to_string()))?;
    let owed: Owed = serde_path_to_error::deserialize(Value::Object(owed)).map_err(|e| {
        refused(match e.path().to_string().as_str() {
            "." => e.inner().to_string(),
            field => format!("`{field}`: {}", e.inner()),
        })
    })?;
    let fields = [
        ("owner", &owed.owner),
        ("reason", &owed.reason),
        ("closes", &owed.closes),
    ];
    match fields.iter().find(|(_, value)| value.is_empty()) {
        Some((field, _)) => Err(fill(
            OBLIGATION_REFUSED_EMPTY,
            &[("id", &id), ("field", field)],
        )),
        None => Ok(()),
    }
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

    /// With more than one field empty, the refusal names the first in owner, reason, closes
    /// order.
    #[test]
    fn the_empty_refusal_names_the_first_empty_field() {
        let decision = event(
            TYPE_DECISION_MADE,
            json!({"id": "d", "owed": {"owner": "operator", "reason": "", "closes": ""}}),
        );
        assert_eq!(
            refuse_emit(&decision),
            Err(fill(
                OBLIGATION_REFUSED_EMPTY,
                &[("id", "d"), ("field", "reason")]
            ))
        );
    }
}
