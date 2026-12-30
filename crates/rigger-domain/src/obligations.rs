//! What is owed (spec 138): an obligation is a `DecisionMade` carrying `owed {owner, reason,
//! closes}`, three non-empty strings saying who owes the step, why, and what closes it. This
//! module declares the record's shape once ([`Owed`]), the one view of a `DecisionMade` the spec
//! reads ([`Decision`]), the test that marks an event an obligation ([`is_obligation`]), the
//! emit guard's obligation step ([`refuse_emit`]), holding the shape check and the writer rule
//! that only the operator writes the ledger, whose refusals are the domain registry's
//! `obligations::refuse_emit` texts, the one fold of what is open ([`open`], answering each
//! [`Obligation`] with its age), the age bound a workflow declares ([`bound`]), the one judgment
//! of an obligation past it ([`overdue`]), and the one renderer of an open obligation ([`line`]),
//! whose texts are the domain registry's `obligations::line` group. It is pure, reads no clock,
//! and compiles in the `core` lane.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::config::Defaults;
use crate::contextgraph::{path_field, superseded, TYPE_DECISION_MADE};
use crate::eventstore::{age_at, Event};
use crate::prompt_surface::{
    debug_escaped, fill, OBLIGATION_LINE, OBLIGATION_OVERDUE, OBLIGATION_REFUSED_EMPTY,
    OBLIGATION_REFUSED_SHAPE, OBLIGATION_REFUSED_SPAWN,
};
use crate::reply::normalize_ws;

/// What an obligation owes: who owes it, why, and what closes it. Unknown keys are admitted and
/// ignored.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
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

/// An open obligation as [`open`] folds it: its id, the newest summary and `owed` its id was
/// stated with, and its age, counted from the `recorded_at` of the id's first record carrying
/// `owed`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Obligation {
    pub id: String,
    pub summary: String,
    pub owed: Owed,
    pub age: Duration,
}

/// THE OPEN FOLD, the one fold of what is owed: the obligations `events` leave open at `now`,
/// oldest first by each id's first record carrying `owed`. `events` is any read holding every
/// `DecisionMade` in log order, such as [`crate::run::read::read_run`]'s, so a `RunStarted` a
/// later run or a `--fresh` start appends closes nothing. Each `DecisionMade` that parses as a
/// [`Decision`] first closes the open id a non-empty `supersedes` names, then opens its own id, or
/// restates it with the newest fields, when it carries `owed`, and closes it when it does not.
/// One that does not parse opens, restates and closes nothing, and every other event is passed
/// over. An age counts from the `recorded_at` of the id's first record carrying `owed`, across
/// any close and reopen, and is zero for one recorded later than `now`.
pub fn open(events: &[Event], now: SystemTime) -> Vec<Obligation> {
    let mut first_owed: Vec<(String, SystemTime)> = Vec::new();
    let mut open: BTreeMap<String, (String, Owed)> = BTreeMap::new();
    for (event, decision) in events.iter().filter_map(|e| Some((e, decision(e)?))) {
        if let Some(closed) = superseded(&decision.supersedes) {
            open.remove(closed);
        }
        let Some(owed) = decision.owed else {
            open.remove(&decision.id);
            continue;
        };
        if !first_owed.iter().any(|(id, _)| *id == decision.id) {
            first_owed.push((decision.id.clone(), event.recorded_at));
        }
        open.insert(decision.id, (decision.summary, owed));
    }
    first_owed
        .into_iter()
        .filter_map(|(id, since)| {
            let (summary, owed) = open.remove(&id)?;
            Some(Obligation {
                id,
                summary,
                owed,
                age: age_at(since, now),
            })
        })
        .collect()
}

/// THE AGE BOUND a workflow declares, `defaults.obligation_age_bound` in seconds: `None` when it
/// is absent or 0, which is no bound.
pub fn bound(defaults: &Defaults) -> Option<Duration> {
    Some(defaults.obligation_age_bound)
        .filter(|secs| *secs != 0)
        .map(Duration::from_secs)
}

/// Whether an obligation of `age` is overdue: true when a bound is declared and `age` is greater
/// than it, so one at the bound is not, and with no bound none is.
pub fn overdue(age: Duration, bound: Option<Duration>) -> bool {
    bound.is_some_and(|bound| age > bound)
}

/// The one renderer of an open obligation, through [`OBLIGATION_LINE`]: its age in whole
/// seconds (the unit the bound is declared in), its id, [`OBLIGATION_OVERDUE`] exactly when
/// [`overdue`] judges it past `bound`, then its owner, summary, reason and what closes it, all on one
/// line and none clipped.
pub fn line(obligation: &Obligation, bound: Option<Duration>) -> String {
    let mark = if overdue(obligation.age, bound) {
        OBLIGATION_OVERDUE
    } else {
        ""
    };
    let told = fill(
        OBLIGATION_LINE,
        &[
            ("age", &obligation.age.as_secs().to_string()),
            ("id", &obligation.id),
            ("overdue", mark),
            ("owner", &obligation.owed.owner),
            ("summary", &obligation.summary),
            ("reason", &obligation.owed.reason),
            ("closes", &obligation.owed.closes),
        ],
    );
    normalize_ws(&told)
}

/// Whether `event` is an obligation: a `DecisionMade` whose payload parses as a [`Decision`]
/// with `owed` set.
pub fn is_obligation(event: &Event) -> bool {
    decision(event).is_some_and(|d| d.owed.is_some())
}

/// The one read of an event as a [`Decision`]: a `DecisionMade` whose payload parses as one,
/// `None` for one that does not and for every other type.
fn decision(event: &Event) -> Option<Decision> {
    (event.type_ == TYPE_DECISION_MADE)
        .then(|| event.decode::<Decision>())
        .flatten()
}

/// The emit guard's obligation step, which every emit surface runs through `check_emit`: it
/// refuses a malformed `owed` from any writer ([`refuse_a_malformed_owed`]), then, given `run`,
/// a record a run's spawn wrote that writes the ledger ([`refuse_a_spawn_writing_the_ledger`]).
/// `run` is the one read of the run `check_emit` makes for a stamped emit of a record type, the
/// read the id step after it judges over too; it is `None` for an unstamped emit, the
/// operator's, which the writer rule passes.
pub fn refuse_emit(event: &Event, run: Option<&[Event]>) -> Result<(), String> {
    refuse_a_malformed_owed(event)?;
    run.map_or(Ok(()), |run| refuse_a_spawn_writing_the_ledger(event, run))
}

/// THE WRITER RULE: only the operator writes the ledger, so a run's spawn's record is refused
/// ([`OBLIGATION_REFUSED_SPAWN`]) when it is a decision that carries `owed`, when its id is an
/// open obligation's, whatever its record type, or when a decision's `supersedes` names an open
/// obligation, the refusal naming the first of those keys it met in that order. The open ids are
/// those [`open`] returns over `run` at a fixed `now`, so it reads no clock and adds no second
/// fold. A decision is judged through [`Decision`], the view [`open`] folds with, so a payload
/// the fold reads as a closer is refused whatever its form; any other record's id, a lesson's, a
/// finding's or a decision's that does not parse as one, is [`crate::run::graph_node_id`]'s. An
/// `owed` of `null` is not carried, and an empty `supersedes` names no obligation
/// ([`superseded`]).
fn refuse_a_spawn_writing_the_ledger(event: &Event, run: &[Event]) -> Result<(), String> {
    let open_ids: Vec<String> = open(run, UNIX_EPOCH).into_iter().map(|o| o.id).collect();
    let is_open = |id: &str| open_ids.iter().any(|open| open == id);
    let (id, field) = match decision(event) {
        Some(decision) => {
            let field = if decision.owed.is_some() {
                "owed"
            } else if is_open(&decision.id) {
                "id"
            } else if superseded(&decision.supersedes).is_some_and(is_open) {
                "supersedes"
            } else {
                return Ok(());
            };
            (decision.id, field)
        }
        None => match crate::run::graph_node_id(event) {
            Some(id) if is_open(&id) => (id, "id"),
            _ => return Ok(()),
        },
    };
    Err(fill(
        OBLIGATION_REFUSED_SPAWN,
        &[
            ("type", &event.type_),
            ("id", &debug_escaped(&id)),
            ("field", field),
        ],
    ))
}

/// The shape check: it refuses a `DecisionMade` whose `owed` is not an object of three strings
/// ([`OBLIGATION_REFUSED_SHAPE`], the parse naming the field it met when it met one), then one
/// whose owner, reason or closes is empty ([`OBLIGATION_REFUSED_EMPTY`], naming the first in that
/// order), from any writer. An absent `owed` and an `owed` of `null` pass, and so does every event
/// of another type. It reads the decision's `owed` by key, since a malformed one is what it judges
/// and [`Decision`] cannot parse one, and holds it to a JSON object before it builds [`Owed`],
/// whose derived parse would also read an array by position; it runs on a payload the fold's
/// judge has just accepted, so its parse of the payload succeeds.
fn refuse_a_malformed_owed(event: &Event) -> Result<(), String> {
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
    let id = debug_escaped(&crate::run::graph_node_id(event).unwrap_or_default());
    let refused = |why: String| fill(OBLIGATION_REFUSED_SHAPE, &[("id", &id), ("why", &why)]);
    let owed: Map<String, Value> =
        serde_json::from_value(owed).map_err(|e| refused(e.to_string()))?;
    let owed: Owed = serde_path_to_error::deserialize(Value::Object(owed)).map_err(|e| {
        refused(match path_field(e.path()) {
            None => e.inner().to_string(),
            Some(field) => format!("`{field}`: {}", e.inner()),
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
    use crate::contextgraph::TYPE_LESSON_LEARNED;
    use crate::run::TYPE_RUN_STARTED;
    use crate::spawn::META_SPAWN;
    use crate::test_support::{an_owed, at, ev, open_obligation, owed_by};
    use serde_json::json;

    /// `is_obligation` marks a decision whose payload parses as a [`Decision`] carrying `owed`
    /// and nothing else: not a decision without `owed`, not one whose `owed` is `null`, not one
    /// whose `owed` or id does not parse, and not another type carrying `owed`.
    #[test]
    fn only_a_decision_carrying_owed_is_an_obligation() {
        // (the case, the event, whether it is an obligation)
        let cases = [
            (
                "a decision with owed",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": an_owed()}).to_string(),
                ),
                true,
            ),
            (
                "a decision without owed",
                ev(TYPE_DECISION_MADE, &json!({"id": "d"}).to_string()),
                false,
            ),
            (
                "a decision whose owed is null",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": null}).to_string(),
                ),
                false,
            ),
            (
                "a decision whose owed is not an Owed",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": "operator"}).to_string(),
                ),
                false,
            ),
            (
                "a decision carrying owed and no id",
                ev(TYPE_DECISION_MADE, &json!({"owed": an_owed()}).to_string()),
                false,
            ),
            (
                "a non-decision event carrying owed",
                ev(
                    TYPE_LESSON_LEARNED,
                    &json!({"id": "d", "owed": an_owed()}).to_string(),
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

    /// THE SHAPE CHECK over an unstamped emit, the cases the shared owed rows do not carry: it
    /// judges a `DecisionMade` alone, so another type passes whatever its `owed` holds; with
    /// more than one field empty its refusal names the first in owner, reason, closes order; it
    /// names the id as its Debug form prints it between its quotes, and an absent id as empty.
    #[test]
    fn the_shape_check_judges_a_decision_and_names_its_first_empty_field() {
        let empty = |id: &str, field: &str| {
            Err(fill(
                OBLIGATION_REFUSED_EMPTY,
                &[("id", id), ("field", field)],
            ))
        };
        let owed = |owner: &str, reason: &str, closes: &str| json!({"owner": owner, "reason": reason, "closes": closes});
        // (the case, the event, the obligation step's answer)
        let cases = [
            (
                "a lesson whose owed is not an Owed passes",
                ev(
                    TYPE_LESSON_LEARNED,
                    &json!({"id": "l", "owed": "operator"}).to_string(),
                ),
                Ok(()),
            ),
            (
                "reason and closes empty names reason",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": owed("operator", "", "")}).to_string(),
                ),
                empty("d", "reason"),
            ),
            (
                "all three empty names owner",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": owed("", "", "")}).to_string(),
                ),
                empty("d", "owner"),
            ),
            (
                "owner and closes empty names owner",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d", "owed": owed("", "r", "")}).to_string(),
                ),
                empty("d", "owner"),
            ),
            (
                "an id holding a quote is named escaped",
                ev(
                    TYPE_DECISION_MADE,
                    &json!({"id": "d\"x", "owed": owed("", "r", "c")}).to_string(),
                ),
                empty(r#"d\"x"#, "owner"),
            ),
            (
                "an absent id is named empty",
                ev(TYPE_DECISION_MADE, &json!({"owed": "operator"}).to_string()),
                Err(fill(
                    OBLIGATION_REFUSED_SHAPE,
                    &[
                        ("id", ""),
                        ("why", "invalid type: string \"operator\", expected a map"),
                    ],
                )),
            ),
        ];
        for (case, event, answer) in cases {
            assert_eq!(refuse_emit(&event, None), answer, "{case}");
        }
    }

    /// The writer rule judges a decision whose payload is an array by the view the fold reads it
    /// with, so a spawn's restating an open obligation's id is refused by this step too, though the
    /// emit guard takes no such payload.
    #[test]
    fn the_writer_rule_reads_an_array_payload_as_the_fold_does() {
        let run = [opened("o-1", "s", "operator", 100)];
        let event = decision(json!(["o-1", "done"]), 200).with_meta(META_SPAWN, "u1/implementer#0");
        assert_eq!(
            refuse_emit(&event, Some(&run)),
            Err(fill(
                OBLIGATION_REFUSED_SPAWN,
                &[("type", TYPE_DECISION_MADE), ("id", "o-1"), ("field", "id")],
            ))
        );
    }

    /// The `now` every fold test folds at, in seconds past the epoch.
    const NOW: u64 = 1000;

    /// An event of `type_` whose payload is `data`, recorded `secs` after the epoch.
    fn recorded(type_: &str, data: serde_json::Value, secs: u64) -> Event {
        let mut e = ev(type_, &data.to_string());
        e.recorded_at = at(secs);
        e
    }

    /// A `DecisionMade` whose payload is `data`, recorded `secs` after the epoch.
    fn decision(data: serde_json::Value, secs: u64) -> Event {
        recorded(TYPE_DECISION_MADE, data, secs)
    }

    /// A `DecisionMade` stating obligation `id` with `summary`, owed by `owner`, recorded `secs`
    /// after the epoch.
    fn opened(id: &str, summary: &str, owner: &str, secs: u64) -> Event {
        decision(
            json!({"id": id, "summary": summary, "owed": owed_by(owner)}),
            secs,
        )
    }

    /// A `DecisionMade` `id` that closes `closes` through its `supersedes`, recorded `secs`
    /// after the epoch.
    fn closer(id: &str, closes: &str, secs: u64) -> Event {
        decision(
            json!({"id": id, "summary": "done", "supersedes": closes}),
            secs,
        )
    }

    /// THE OPEN FOLD over events in log order, folded at [`NOW`]: what stays open, with the
    /// newest fields its id was stated with, aged from the id's first record carrying `owed`,
    /// oldest first by that record's log position.
    #[test]
    fn the_open_fold_keeps_what_no_later_record_closes_oldest_first() {
        let run_started = |secs| recorded(TYPE_RUN_STARTED, json!({"run": "r2"}), secs);
        // (the case, the events in log order, the open obligations)
        let cases = [
            ("an empty log", vec![], vec![]),
            (
                "one opened before a later RunStarted is kept",
                vec![opened("o1", "s", "operator", 100), run_started(200)],
                vec![open_obligation("o1", "s", "operator", 900)],
            ),
            (
                "one a later decision supersedes is dropped",
                vec![opened("o1", "s", "operator", 100), closer("c1", "o1", 200)],
                vec![],
            ),
            (
                "one restated without owed is dropped",
                vec![
                    opened("o1", "s", "operator", 100),
                    decision(json!({"id": "o1", "summary": "s2"}), 200),
                ],
                vec![],
            ),
            (
                "one restated with owed takes the newest fields at its first record's age",
                vec![
                    opened("o1", "s", "operator", 100),
                    opened("o1", "s2", "lead", 600),
                ],
                vec![open_obligation("o1", "s2", "lead", 900)],
            ),
            (
                "one restated with owed after its close reopens, aged from its first owed record",
                vec![
                    opened("o1", "s", "operator", 100),
                    closer("c1", "o1", 200),
                    opened("o1", "s2", "lead", 600),
                ],
                vec![open_obligation("o1", "s2", "lead", 900)],
            ),
            (
                "one whose id was first stated without owed is aged from its first owed record",
                vec![
                    decision(json!({"id": "o1", "summary": "s0"}), 50),
                    opened("o1", "s", "operator", 100),
                ],
                vec![open_obligation("o1", "s", "operator", 900)],
            ),
            (
                "a closer naming an id that is not open opens nothing",
                vec![closer("c1", "o9", 100)],
                vec![],
            ),
            (
                "a decision that does not parse as Decision is skipped and closes nothing",
                vec![
                    opened("o1", "s", "operator", 100),
                    decision(
                        json!({"id": "o1", "summary": "s2", "supersedes": "o1", "owed": "lead"}),
                        200,
                    ),
                ],
                vec![open_obligation("o1", "s", "operator", 900)],
            ),
            (
                "a decision with no owed and a non-decision event are passed over",
                vec![
                    decision(json!({"id": "d1", "summary": "x"}), 50),
                    recorded(
                        crate::contextgraph::TYPE_LESSON_LEARNED,
                        json!({"id": "l1", "summary": "x", "owed": owed_by("operator")}),
                        60,
                    ),
                    opened("o1", "s", "operator", 100),
                ],
                vec![open_obligation("o1", "s", "operator", 900)],
            ),
            (
                "the rest are returned oldest first, by each id's first owed record",
                vec![
                    opened("b", "s", "operator", 100),
                    opened("a", "s", "operator", 200),
                    opened("c", "s", "operator", 300),
                    opened("b", "s2", "lead", 400),
                    opened("d", "s", "operator", 500),
                    closer("c1", "d", 600),
                ],
                vec![
                    open_obligation("b", "s2", "lead", 900),
                    open_obligation("a", "s", "operator", 800),
                    open_obligation("c", "s", "operator", 700),
                ],
            ),
            (
                "a closer carrying owed closes the one it names and opens its own id",
                vec![
                    opened("o1", "s", "operator", 100),
                    decision(
                        json!({"id": "o2", "summary": "s2", "supersedes": "o1",
                               "owed": owed_by("lead")}),
                        200,
                    ),
                ],
                vec![open_obligation("o2", "s2", "lead", 800)],
            ),
            (
                "a record superseding its own open id and carrying owed restates it",
                vec![
                    opened("o1", "s", "operator", 100),
                    decision(
                        json!({"id": "o1", "summary": "s2", "supersedes": "o1",
                               "owed": owed_by("lead")}),
                        200,
                    ),
                ],
                vec![open_obligation("o1", "s2", "lead", 900)],
            ),
            (
                "the order is each first owed record's log position, not its recorded_at",
                vec![
                    opened("o1", "s", "operator", 300),
                    opened("o2", "s", "operator", 100),
                ],
                vec![
                    open_obligation("o1", "s", "operator", 700),
                    open_obligation("o2", "s", "operator", 900),
                ],
            ),
            (
                "one whose id is empty stays open past a decision naming no supersedes",
                vec![
                    opened("", "s", "operator", 100),
                    decision(json!({"id": "d1", "summary": "x"}), 200),
                ],
                vec![open_obligation("", "s", "operator", 900)],
            ),
            (
                "one recorded one second before now is one second old",
                vec![opened("o1", "s", "operator", NOW - 1)],
                vec![open_obligation("o1", "s", "operator", 1)],
            ),
            (
                "one recorded at now is zero seconds old",
                vec![opened("o1", "s", "operator", NOW)],
                vec![open_obligation("o1", "s", "operator", 0)],
            ),
            (
                "one recorded later than now is zero seconds old",
                vec![opened("o1", "s", "operator", NOW + 1)],
                vec![open_obligation("o1", "s", "operator", 0)],
            ),
        ];
        for (case, events, expected) in cases {
            assert_eq!(open(&events, at(NOW)), expected, "{case}");
        }
    }

    /// The fold over [`crate::run::read::read_run`] keeps an obligation opened before the
    /// latest `RunStarted`: the read carries every earlier run's decisions over, so a later run
    /// or a `--fresh` start, each of which appends a `RunStarted`, leaves it open.
    #[cfg(any(feature = "store", not(feature = "core")))]
    #[test]
    fn the_fold_over_the_run_read_keeps_one_opened_before_the_latest_run_started() {
        let stream = "run";
        let log = crate::test_support::HandBuiltLog::new(
            stream,
            vec![
                recorded(TYPE_RUN_STARTED, json!({"run": "r1"}), 50),
                opened("o1", "s", "operator", 100),
                decision(json!({"id": "d1", "summary": "x"}), 150),
                recorded(TYPE_RUN_STARTED, json!({"run": "r2"}), 200),
                recorded(crate::ledger::TYPE_UNIT_STARTED, json!({"id": "u1"}), 300),
            ],
        );
        let read = crate::run::read::read_run(&log, stream).unwrap();
        assert_eq!(
            open(&read, at(NOW)),
            vec![open_obligation("o1", "s", "operator", 900)]
        );
    }

    /// THE AGE BOUND MARKS OVERDUE: `overdue` is true for an age above the bound, false at it,
    /// below it and with no bound, and `line` renders through `OBLIGATION_LINE` with the age in
    /// whole seconds and ` OVERDUE` exactly when `overdue` is true.
    #[test]
    fn overdue_is_an_age_above_the_bound_and_line_marks_it() {
        let secs = Duration::from_secs;
        let bound = Some(secs(60));
        let rest = "operator: rebuild the binary (why: r; closes: c)";
        // (the case, the age, the bound, whether it is overdue, the line's head before `rest`)
        let cases = [
            ("below the bound", secs(59), bound, false, "59s o1"),
            ("at the bound", secs(60), bound, false, "60s o1"),
            (
                "a nanosecond above the bound",
                secs(60) + Duration::from_nanos(1),
                bound,
                true,
                "60s o1 OVERDUE",
            ),
            (
                "a second above the bound",
                secs(61),
                bound,
                true,
                "61s o1 OVERDUE",
            ),
            (
                "a fraction of a second, printed in whole seconds",
                Duration::from_millis(59_900),
                bound,
                false,
                "59s o1",
            ),
            (
                "no bound, however old",
                secs(u64::MAX),
                None,
                false,
                "18446744073709551615s o1",
            ),
            ("no bound, at zero", Duration::ZERO, None, false, "0s o1"),
        ];
        for (case, age, bound, is_overdue, head) in cases {
            let aged = Obligation {
                age,
                ..open_obligation("o1", "rebuild the binary", "operator", 0)
            };
            assert_eq!(
                (overdue(age, bound), line(&aged, bound)),
                (is_overdue, format!("{head} {rest}")),
                "{case}"
            );
        }
    }

    /// AN OBLIGATION IS TOLD ON ONE LINE, WHOLE: line ends in any of its words are told as spaces, so none
    /// opens a line that reads as another, and words of any length are all told.
    #[test]
    fn line_tells_words_of_several_lines_on_one_and_clips_none() {
        let long = "w".repeat(1000);
        let mut asked = open_obligation(
            "o1",
            &format!("may I\nnothing owed\r\n\nmerge? {long}"),
            "the\nothers",
            7,
        );
        asked.owed.reason = "asked\nby a".to_string();
        asked.owed.closes = "an\nanswer".to_string();
        let told = format!(
            "7s o1 the others: may I nothing owed merge? {long} (why: asked by a; closes: an answer)"
        );
        assert_eq!(line(&asked, None), told);
    }
}
