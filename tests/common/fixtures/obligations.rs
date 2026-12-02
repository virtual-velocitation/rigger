//! Obligation fixtures (spec 138): the `owed` rows the emit guard judges and the text it answers
//! each, the one table the emit core's own test and the `rigger emit` periphery share, and the
//! payload of a well-shaped obligation the peer reads and `rigger prime` are seeded with.

use rigger_domain::prompt_surface::{fill, OBLIGATION_REFUSED_EMPTY, OBLIGATION_REFUSED_SHAPE};
use serde_json::{json, Value};

/// The id of the decision every owed row emits.
pub const OBLIGATION_ID: &str = "d-x";

/// The `DecisionMade` payload an owed row emits: [`OBLIGATION_ID`], a summary, and `owed`.
pub fn obligation_payload(owed: &Value) -> Value {
    owing(OBLIGATION_ID, "s", owed)
}

/// A well-shaped obligation's `DecisionMade` payload: `id`, `summary`, and [`an_owed`].
pub fn obligation(id: &str, summary: &str) -> Value {
    owing(id, summary, &an_owed())
}

/// A `DecisionMade` payload of `id` and `summary` carrying `owed`.
fn owing(id: &str, summary: &str, owed: &Value) -> Value {
    json!({"id": id, "summary": summary, "owed": owed})
}

/// A well-shaped `owed`: an owner, a reason and what closes it.
fn an_owed() -> Value {
    json!({"owner": "operator", "reason": "r", "closes": "c"})
}

/// THE OWED ROWS, each (the case, the `owed`, the emit guard's answer): `Ok` for a row that lands,
/// else the guard's refusal of [`obligation_payload`], before a surface prefixes its own name.
pub fn owed_rows() -> Vec<(&'static str, Value, Result<(), String>)> {
    let refused = |text: &str, slot: &str, value: &str| {
        Err(fill(text, &[("id", OBLIGATION_ID), (slot, value)]))
    };
    let shape = |why| refused(OBLIGATION_REFUSED_SHAPE, "why", why);
    let empty = |field| refused(OBLIGATION_REFUSED_EMPTY, "field", field);
    vec![
        ("an owed", an_owed(), Ok(())),
        (
            "an owed with an unknown extra key",
            json!({"owner": "operator", "reason": "r", "closes": "c", "due": "friday"}),
            Ok(()),
        ),
        ("an owed of null", Value::Null, Ok(())),
        (
            "an owed that is not an object",
            json!("operator"),
            shape("invalid type: string \"operator\", expected a map"),
        ),
        (
            "an owed that is an array of three strings",
            json!(["operator", "r", "c"]),
            shape("invalid type: sequence, expected a map"),
        ),
        (
            "an owed missing a field",
            json!({"owner": "operator", "reason": "r"}),
            shape("missing field `closes`"),
        ),
        (
            "an owed with a non-string field",
            json!({"owner": "operator", "reason": 7, "closes": "c"}),
            shape("`reason`: invalid type: integer `7`, expected a string"),
        ),
        (
            "an empty owner",
            json!({"owner": "", "reason": "r", "closes": "c"}),
            empty("owner"),
        ),
        (
            "an empty reason",
            json!({"owner": "operator", "reason": "", "closes": "c"}),
            empty("reason"),
        ),
        (
            "an empty closes",
            json!({"owner": "operator", "reason": "r", "closes": ""}),
            empty("closes"),
        ),
    ]
}
