//! Obligation fixtures (spec 138): the `owed` rows the emit guard judges and the text it answers
//! each, the one table the emit core's own test and the `rigger emit` periphery share, and the
//! well-shaped `owed` the open fold's periphery lands, the payload of a well-shaped obligation the
//! peer reads, `rigger prime` and `rigger owed` are seeded with, the one log the `rigger_peers`
//! reply's own test and the peer surfaces' periphery both read, and the log and the stamped rows the
//! emit core's own test judges the writer rule over, and an open obligation as the fold answers it, which the fold's
//! own test, the watchdog's and the console's owed list's share, with the `owed` the fold's own
//! test states by its owner.

use rigger_domain::prompt_surface::{
    fill, OBLIGATION_REFUSED_CLOSED, OBLIGATION_REFUSED_EMPTY, OBLIGATION_REFUSED_SHAPE,
    OBLIGATION_REFUSED_SPAWN, OBLIGATION_REFUSED_UNSTATED,
};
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

/// The log the peer reads are judged over, as `DecisionMade` payloads: those recorded before
/// the run's boundary (obligation `o-1`, decision `d-old`), then those recorded in the run (a
/// closer of `o-1` carrying no `owed`, obligation `o-2`, a closer of `o-2` carrying `owed`,
/// decision `d-new`). Each closer supersedes an obligation alone, so no decision is superseded.
pub fn peer_log() -> (Vec<Value>, Vec<Value>) {
    let decision = |id: &str| json!({"id": id, "summary": id});
    let mut closer_carrying_owed = obligation("o-2-done", "o-2-done");
    closer_carrying_owed["supersedes"] = json!("o-2");
    (
        vec![obligation("o-1", "o-1"), decision("d-old")],
        vec![
            json!({"id": "o-1-done", "summary": "o-1-done", "supersedes": "o-1"}),
            obligation("o-2", "o-2"),
            closer_carrying_owed,
            decision("d-new"),
        ],
    )
}

/// The record lines a peer read of [`peer_log`] lists, best first: the closer carrying no `owed`
/// and the two decisions, newest first and each LIVE, the one recorded before the run's boundary
/// included, as nothing supersedes it, and no record carrying `owed`.
pub const PEER_LOG_LINES: [&str; 3] = [
    "decision d-new | LIVE | d-new",
    "decision o-1-done | LIVE | o-1-done",
    "decision d-old | LIVE | d-old",
];

/// The agent whose obligations [`writer_log`] holds, and the later attempt of it that emits [`writer_rows`].
const WRITER: &str = "u1/implementer#0";
pub const WRITER_LATER: &str = "u1/implementer#1";

/// The log the writer rule is judged over, as `DecisionMade` payloads, each with the spawn that recorded it or
/// none for the operator. The operator's: obligations `o-1`, `""` and `o-2`, then a closer of `o-2`, so `o-1`
/// and `""` are open and `o-2` is closed. [`WRITER`]'s: `a-1`, open; `a-2`, which it closed; and `a-3`, which
/// the operator restated. And `p-1`, open, another piece's.
pub fn writer_log() -> Vec<(Option<&'static str>, Value)> {
    let closer =
        |id: &str| json!({"id": format!("{id}-done"), "summary": "done", "supersedes": id});
    vec![
        (None, obligation("o-1", "o-1")),
        (None, obligation("", "an obligation whose id is empty")),
        (None, obligation("o-2", "o-2")),
        (None, closer("o-2")),
        (Some(WRITER), obligation("a-1", "a-1")),
        (Some(WRITER), obligation("a-2", "a-2")),
        (Some(WRITER), closer("a-2")),
        (Some(WRITER), obligation("a-3", "a-3")),
        (None, obligation("a-3", "restated")),
        (Some("u2/implementer#0"), obligation("p-1", "p-1")),
    ]
}

/// THE WRITER ROWS, each (the case, the record type, the payload, the emit guard's answer to
/// [`WRITER_LATER`] emitting it over [`writer_log`]): `Ok` for a row that passes, else the refusal, of
/// another's open obligation naming `id` where both keys name one, before a surface prefixes its own name.
/// Unstamped, every row passes the emit core.
pub fn writer_rows() -> Vec<(&'static str, &'static str, Value, Result<(), String>)> {
    let refused = |typ: &str, id: &str, field: &str| {
        Err(fill(
            OBLIGATION_REFUSED_SPAWN,
            &[("type", typ), ("id", id), ("field", field)],
        ))
    };
    let of_its_own =
        |text: &str, typ: &str, id: &str| Err(fill(text, &[("type", typ), ("id", id)]));
    let closed = |id: &str| of_its_own(OBLIGATION_REFUSED_CLOSED, "DecisionMade", id);
    let unstated = |typ: &str, id: &str| of_its_own(OBLIGATION_REFUSED_UNSTATED, typ, id);
    let owing_over = |id: &str, supersedes: &str| json!({"id": id, "summary": "s", "supersedes": supersedes, "owed": an_owed()});
    let (decision, lesson, finding) = ("DecisionMade", "LessonLearned", "ReviewFinding");
    let record = |id: &str| json!({"id": id, "summary": "s", "about": ["a.rs"]});
    vec![
        (
            "a decision carrying owed under an id no obligation has had",
            decision,
            obligation("d-new", "s"),
            Ok(()),
        ),
        (
            "its own open obligation stated again",
            decision,
            obligation("a-1", "again"),
            Ok(()),
        ),
        (
            "its own stated again in place of itself",
            decision,
            owing_over("a-1", "a-1"),
            Ok(()),
        ),
        (
            "its own closed",
            decision,
            json!({"id": "d-new", "summary": "done", "supersedes": "a-1"}),
            Ok(()),
        ),
        (
            "its own closed by a new one",
            decision,
            owing_over("d-new", "a-1"),
            Ok(()),
        ),
        (
            "a decision without owed under its own open id",
            decision,
            json!({"id": "a-1", "summary": "done"}),
            unstated(decision, "a-1"),
        ),
        (
            "the same that supersedes that id",
            decision,
            json!({"id": "a-1", "summary": "done", "supersedes": "a-1"}),
            unstated(decision, "a-1"),
        ),
        (
            "a lesson under its own open id",
            lesson,
            record("a-1"),
            unstated(lesson, "a-1"),
        ),
        (
            "a finding under its own open id",
            finding,
            record("a-1"),
            unstated(finding, "a-1"),
        ),
        (
            "owed under the id of its own closed one",
            decision,
            obligation("a-2", "back"),
            closed("a-2"),
        ),
        (
            "owed under the id of one the operator closed",
            decision,
            obligation("o-2", "back"),
            closed("o-2"),
        ),
        (
            "owed under the id of its own that the operator restated",
            decision,
            obligation("a-3", "mine"),
            refused(decision, "a-3", "id"),
        ),
        (
            "its own that the operator restated closed",
            decision,
            json!({"id": "d-new", "summary": "done", "supersedes": "a-3"}),
            refused(decision, "d-new", "supersedes"),
        ),
        (
            "owed under the id of another piece's",
            decision,
            obligation("p-1", "mine"),
            refused(decision, "p-1", "id"),
        ),
        (
            "another piece's closed by a new one",
            decision,
            owing_over("d-new", "p-1"),
            refused(decision, "d-new", "supersedes"),
        ),
        (
            "its own stated again in place of another piece's",
            decision,
            owing_over("a-1", "p-1"),
            refused(decision, "a-1", "supersedes"),
        ),
        (
            "a decision restating an open obligation's id without owed",
            decision,
            json!({"id": "o-1", "summary": "done"}),
            refused(decision, "o-1", "id"),
        ),
        (
            "a decision whose supersedes names an open obligation",
            decision,
            json!({"id": "d-new", "summary": "done", "supersedes": "o-1"}),
            refused(decision, "d-new", "supersedes"),
        ),
        (
            "a lesson reusing an open obligation's id",
            lesson,
            record("o-1"),
            refused(lesson, "o-1", "id"),
        ),
        (
            "a finding reusing an open obligation's id",
            finding,
            record("o-1"),
            refused(finding, "o-1", "id"),
        ),
        (
            "a decision carrying owed under an open id it supersedes names id before supersedes",
            decision,
            owing_over("o-1", "o-1"),
            refused(decision, "o-1", "id"),
        ),
        (
            "a decision restating an open id it supersedes names id before supersedes",
            decision,
            json!({"id": "o-1", "summary": "done", "supersedes": "o-1"}),
            refused(decision, "o-1", "id"),
        ),
        (
            "a decision whose supersedes names a closed obligation",
            decision,
            json!({"id": "d-new", "summary": "done", "supersedes": "o-2"}),
            Ok(()),
        ),
        (
            "a decision carrying owed null",
            decision,
            json!({"id": "d-new", "summary": "s", "owed": null}),
            Ok(()),
        ),
        (
            "a decision unrelated to any obligation",
            decision,
            json!({"id": "d-new", "summary": "s"}),
            Ok(()),
        ),
        (
            "a lesson under an id no obligation holds",
            lesson,
            record("l-new"),
            Ok(()),
        ),
        (
            "a finding under an id no obligation holds",
            finding,
            record("f-new"),
            Ok(()),
        ),
        (
            "a lesson carrying owed under an id no obligation holds",
            lesson,
            json!({"id": "l-new", "summary": "s", "about": ["a.rs"], "owed": an_owed()}),
            Ok(()),
        ),
    ]
}

/// A `DecisionMade` payload of `id` and `summary` carrying `owed`.
fn owing(id: &str, summary: &str, owed: &Value) -> Value {
    json!({"id": id, "summary": summary, "owed": owed})
}

/// A well-shaped `owed`: the operator owes it, for reason `r`, and `c` closes it.
pub fn an_owed() -> Value {
    owed_by("operator")
}

/// A well-shaped `owed` that `owner` owes, for reason `r`, and `c` closes.
pub fn owed_by(owner: &str) -> Value {
    json!({"owner": owner, "reason": "r", "closes": "c"})
}

/// An open obligation as [`open`](rigger_domain::obligations::open) folds it: `id` of `summary`,
/// owed by `owner` for reason `r` and closed by `c`, `age` seconds old.
pub fn open_obligation(
    id: &str,
    summary: &str,
    owner: &str,
    age: u64,
) -> rigger_domain::obligations::Obligation {
    rigger_domain::obligations::Obligation {
        id: id.to_string(),
        summary: summary.to_string(),
        owed: rigger_domain::obligations::Owed {
            owner: owner.to_string(),
            reason: "r".to_string(),
            closes: "c".to_string(),
        },
        age: std::time::Duration::from_secs(age),
    }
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
