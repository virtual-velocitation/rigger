//! What the agents of a unit were chosen to run at (spec 136): the choice a planner's proposal
//! and an adjudicator's reject state. A workflow stage, an adjudication and the ledger's fold of
//! a unit each carry it, and an agent definition is launched at it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What one agent of a unit was chosen to run at: the `models`, the one to run on first and the
/// rest in the order they replace it, and the `effort`, each empty when the choice leaves it
/// unstated. `why` is the chooser's one-sentence reason and `by` names the chooser.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunAt {
    pub models: Vec<String>,
    pub effort: String,
    pub why: String,
    pub by: String,
}

impl RunAt {
    /// The choices `value` states, a JSON object of agent id to `{models, effort, why}`. Each
    /// field is read on its own: `models` when it is an array of strings, its empty ones
    /// skipped, and `effort` and `why` when each is a string. An entry that states no model and
    /// no effort is dropped, and so is any other shape, without refusing the rest. `by` is the
    /// caller's, never the value's.
    pub fn read_map(value: &serde_json::Value, by: &str) -> RunAtMap {
        use serde_json::Value;
        let text = |field: &Value| field.as_str().unwrap_or_default().to_string();
        let entries = value.as_object().into_iter().flatten();
        let choices = entries.filter_map(|(agent, entry)| {
            let models: Option<Vec<&str>> = entry["models"]
                .as_array()
                .and_then(|models| models.iter().map(Value::as_str).collect());
            let choice = RunAt {
                models: models
                    .into_iter()
                    .flatten()
                    .filter(|model| !model.is_empty())
                    .map(str::to_string)
                    .collect(),
                effort: text(&entry["effort"]),
                why: text(&entry["why"]),
                by: by.to_string(),
            };
            let stated = !choice.models.is_empty() || !choice.effort.is_empty();
            stated.then(|| (agent.clone(), choice))
        });
        RunAtMap(choices.collect())
    }
}

/// The choices in force for a unit, keyed by agent id.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct RunAtMap(pub BTreeMap<String, RunAt>);

impl RunAtMap {
    /// Replace the entry of each id `later` holds, whole, and keep every other id's.
    pub fn lay_over(&mut self, later: RunAtMap) {
        self.0.extend(later.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{run_at, run_at_map};
    use serde_json::json;

    /// `RunAt::read_map` keeps each entry that states a model or an effort, reading each field on
    /// its own, takes `by` from its caller alone, and drops every other shape without refusing
    /// the entries beside it.
    #[test]
    fn a_choice_map_keeps_each_entry_that_states_a_model_or_an_effort() {
        const BY: &str = "plan/implementer#0";
        let effort_alone = || vec![("a", run_at(&[], "high", "", BY))];
        let models_alone = || vec![("a", run_at(&["m1", "m2"], "", "", BY))];
        // (the value read, the choices kept)
        for (value, kept) in [
            (json!(null), vec![]),
            (json!("high"), vec![]),
            (json!([{"models": ["m1"], "effort": "high"}]), vec![]),
            (json!({}), vec![]),
            (
                json!({"a": {"models": ["m1", "m2"], "effort": "high", "why": "w"}}),
                vec![("a", run_at(&["m1", "m2"], "high", "w", BY))],
            ),
            (json!({"a": {"models": ["m1", "m2"]}}), models_alone()),
            (
                json!({"a": {"models": ["", "m1", "", "m2"], "effort": ""}}),
                models_alone(),
            ),
            (
                json!({"a": {"models": ["m1", "m2"], "effort": 7, "why": ["w"]}}),
                models_alone(),
            ),
            (json!({"a": {"effort": "high"}}), effort_alone()),
            (
                json!({"a": {"models": [], "effort": "high"}}),
                effort_alone(),
            ),
            (
                json!({"a": {"models": "m1", "effort": "high"}}),
                effort_alone(),
            ),
            (
                json!({"a": {"models": ["m1", 1], "effort": "high"}}),
                effort_alone(),
            ),
            (
                json!({"a": {"effort": "high", "by": "the operator", "note": "n"}}),
                effort_alone(),
            ),
            (
                json!({"a": {"models": [], "effort": "", "why": "w"}}),
                vec![],
            ),
            (
                json!({"a": {"models": [""], "why": "w", "by": "the operator"}}),
                vec![],
            ),
            (
                json!({
                    "dropped-array": ["m1"],
                    "dropped-null": null,
                    "dropped-string": "m1",
                    "kept-b": {"models": ["m1"]},
                    "kept-a": {"effort": "low"},
                }),
                vec![
                    ("kept-a", run_at(&[], "low", "", BY)),
                    ("kept-b", run_at(&["m1"], "", "", BY)),
                ],
            ),
        ] {
            assert_eq!(RunAt::read_map(&value, BY), run_at_map(kept), "{value}");
        }
    }

    /// `RunAtMap::lay_over` replaces each id the later map holds with its whole entry, adds an id
    /// only the later map holds, and keeps every other id; an empty later map changes nothing.
    #[test]
    fn a_later_choice_map_replaces_its_own_ids_and_keeps_every_other() {
        let earlier_a = || ("a", run_at(&["m1"], "high", "a first", "plan#0"));
        let earlier_b = || ("b", run_at(&["m2"], "low", "b first", "plan#0"));
        let later_a = || ("a", run_at(&[], "low", "", "plan#1"));
        let later_c = || ("c", run_at(&["m3"], "", "c first", "plan#1"));
        for (later, laid) in [
            (vec![], vec![earlier_a(), earlier_b()]),
            (vec![later_a()], vec![later_a(), earlier_b()]),
            (vec![later_c()], vec![earlier_a(), earlier_b(), later_c()]),
            (
                vec![later_a(), later_c()],
                vec![later_a(), earlier_b(), later_c()],
            ),
        ] {
            let mut choices = run_at_map([earlier_a(), earlier_b()]);
            let later = run_at_map(later);
            choices.lay_over(later.clone());
            assert_eq!(choices, run_at_map(laid), "{later:?}");
        }
    }
}
