//! What is owed (spec 138): an obligation is a `DecisionMade` carrying `owed {owner, reason,
//! closes}`, three non-empty strings saying who owes the step, why, and what closes it. This
//! module declares the record's shape once ([`Owed`]), the one view of a `DecisionMade` the spec
//! reads ([`Decision`]), the test that marks an event an obligation ([`is_obligation`]), the
//! emit guard's obligation step ([`refuse_emit`]), holding the shape check and the writer rule
//! that an agent of a run opens an obligation and states again or closes none but its own (spec 250),
//! whose refusals are the domain registry's
//! `obligations::refuse_emit` texts, the one fold of what is owed ([`Ledger`], which says what
//! closed each obligation, whose it is and which agent's record of it its peers read), what it leaves open ([`open`], answering each [`Obligation`] with its
//! age), the age bound a workflow declares ([`bound`]), the one judgment of an obligation past it
//! ([`overdue`]), and the one renderer of an open obligation ([`line()`]), whose texts are the domain
//! registry's `obligations::line` group. It is pure, reads no clock, and compiles in the `core`
//! lane.

use std::collections::BTreeMap;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::config::Defaults;
use crate::contextgraph::{object_of, superseded, TYPE_DECISION_MADE};
use crate::eventstore::{age_at, Event, Position};
use crate::prompt_surface::{
    debug_escaped, fill, OBLIGATION_LINE, OBLIGATION_OVERDUE, OBLIGATION_REFUSED_ACCOUNT,
    OBLIGATION_REFUSED_CLOSED, OBLIGATION_REFUSED_EMPTY, OBLIGATION_REFUSED_SHAPE,
    OBLIGATION_REFUSED_SPAWN, OBLIGATION_REFUSED_UNSTATED,
};
use crate::reply::normalize_ws;
use crate::run::accounts::is_an_account;
use crate::run::live::said_run;
use crate::run::{current_run_id, graph_node_id};
use crate::spawn::{unit_role_of, META_SPAWN};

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

/// THE LEDGER, the one fold of what is owed: each obligation the decisions read into it ([`Self::read`])
/// opened, and what closed it when. Each `DecisionMade` that parses as a
/// [`Decision`] first closes the open id a non-empty `supersedes` names, then opens its own id, or
/// restates it with the newest fields, when it carries `owed`, and closes it when it does not.
/// One that does not parse opens, restates and closes nothing, and every other event is passed
/// over.
#[derive(Default)]
pub struct Ledger {
    /// Each obligation, in the order of each id's first record carrying `owed`.
    obligations: Vec<Entry>,
    /// Where each id stands among them.
    by_id: BTreeMap<String, usize>,
}

/// One obligation of a [`Ledger`].
struct Entry {
    id: String,
    /// The newest summary and `owed` its id was stated with.
    summary: String,
    owed: Owed,
    /// When its id's first record carrying `owed` was recorded.
    since: SystemTime,
    /// Whose it is: who recorded the newest that states it, `None` for the operator.
    by: Option<Author>,
    /// Where the newest record by which an agent states it stands, whatever the operator stated since.
    agents: Option<Position>,
    /// Each time it was closed, by the record there, or opened again, `None`, in log order.
    turns: Vec<(Position, Option<Closing>)>,
}

/// An agent as whose an obligation is (spec 250): its run, and the role and piece of its spawn, whichever the
/// attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Author {
    run: Option<String>,
    seat: String,
}

impl Author {
    /// The agent of `run` that recorded `event`, `None` for the operator.
    fn of(event: &Event, run: Option<String>) -> Option<Self> {
        let spawn = event.meta.get(META_SPAWN).filter(|id| !id.is_empty())?;
        let seat = unit_role_of(spawn).to_string();
        Some(Author { run, seat })
    }
}

/// The record that closed an obligation: its place on the log and its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closing {
    pub at: Position,
    pub id: String,
}

impl Entry {
    /// What had closed it once what was recorded at `at` was, `None` while it is open.
    fn closing(&self, at: Position) -> Option<&Closing> {
        let last = self.turns.iter().rfind(|(turned, _)| *turned <= at);
        last.and_then(|(_, closing)| closing.as_ref())
    }

    fn is_open(&self) -> bool {
        self.closing(Position::MAX).is_none()
    }
}

impl Ledger {
    /// Read `event`, the next of the log.
    pub fn read(&mut self, event: &Event) {
        let Some(decision) = decision(event) else {
            return;
        };
        let at = event.position;
        let Decision { id, owed, .. } = decision;
        let its_own = owed.is_none().then_some(&*id);
        for closed in superseded(&decision.supersedes).into_iter().chain(its_own) {
            if let Some(entry) = self.of(closed).filter(|entry| entry.is_open()) {
                entry.turns.push((at, Some(Closing { at, id: id.clone() })));
            }
        }
        let Some(owed) = owed else {
            return;
        };
        let by = Author::of(event, said_run(event).flatten().map(str::to_string));
        let agents = by.as_ref().map(|_| at);
        if let Some(entry) = self.of(&id) {
            if !entry.is_open() {
                entry.turns.push((at, None));
            }
            (entry.summary, entry.owed, entry.by) = (decision.summary, owed, by);
            entry.agents = agents.or(entry.agents);
            return;
        }
        self.by_id.insert(id.clone(), self.obligations.len());
        self.obligations.push(Entry {
            id,
            summary: decision.summary,
            owed,
            since: event.recorded_at,
            by,
            agents,
            turns: Vec::new(),
        });
    }

    fn of(&mut self, id: &str) -> Option<&mut Entry> {
        let at = self.by_id.get(id)?;
        self.obligations.get_mut(*at)
    }

    /// The first record that closed the obligation `id` since it was last opened, as the log stood once what was
    /// recorded at `at` was; `None` where it was open then, and where no obligation has that id.
    pub fn closing(&self, id: &str, at: Position) -> Option<&Closing> {
        self.obligations[*self.by_id.get(id)?].closing(at)
    }

    /// WHAT THE PEERS READ OF WHAT IS OWED (spec 250): where the newest record by which an agent states it
    /// stands, for each open obligation an agent stated.
    pub fn agents_open(&self) -> impl Iterator<Item = Position> + '_ {
        let open = self.obligations.iter().filter(|entry| entry.is_open());
        open.filter_map(|entry| entry.agents)
    }
}

/// What is open: the obligations `events` leave open at `now` as the [`Ledger`] folds them,
/// oldest first by each id's first record carrying `owed`. `events` is any read holding every
/// `DecisionMade` in log order, such as [`crate::run::read::read_run`]'s, so a `RunStarted` a
/// later run or a `--fresh` start appends closes nothing. An age counts from the `recorded_at` of the
/// id's first record carrying `owed`, across any close and reopen, and is zero for one recorded later than
/// `now`.
pub fn open(events: &[Event], now: SystemTime) -> Vec<Obligation> {
    let mut ledger = Ledger::default();
    events.iter().for_each(|event| ledger.read(event));
    let open = ledger.obligations.into_iter().filter(Entry::is_open);
    open.map(|entry| Obligation {
        id: entry.id,
        summary: entry.summary,
        owed: entry.owed,
        age: age_at(entry.since, now),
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
/// a record by which a run's spawn writes more of the ledger than is its own
/// ([`refuse_a_spawn_writing_the_ledger`]).
/// `run` is the one read of the run `check_emit` makes for a stamped emit of a record type, the
/// read the id step after it judges over too; it is `None` for an unstamped emit, the
/// operator's, which the writer rule passes.
pub fn refuse_emit(event: &Event, run: Option<&[Event]>) -> Result<(), String> {
    refuse_a_malformed_owed(event)?;
    run.map_or(Ok(()), |run| refuse_a_spawn_writing_the_ledger(event, run))
}

/// THE WRITER RULE (specs 138 and 250): a run's spawn opens an obligation by a decision that carries `owed`
/// under an id no obligation has had, and states again or closes only one that is open and its own: the newest
/// record that states it is of the same role of the same piece in the same run ([`Author`]), the emitter's run
/// being the one whose start `run` holds, since the store stamps `event` only as it appends it. So its record
/// is refused, in this order:
///
/// - an account that carries `owed`, which each hand-back records again ([`OBLIGATION_REFUSED_ACCOUNT`]);
/// - a decision that carries `owed` under a closed obligation's id, its own included
///   ([`OBLIGATION_REFUSED_CLOSED`]);
/// - a record of any type under the id of an open one that is not its own ([`OBLIGATION_REFUSED_SPAWN`]), or of
///   its own without `owed`, which neither states nor closes it ([`OBLIGATION_REFUSED_UNSTATED`]);
/// - a decision whose `supersedes` names an open one that is not its own ([`OBLIGATION_REFUSED_SPAWN`]).
///
/// What is open and whose it is are the [`Ledger`]'s to say over `run`. A decision is judged through
/// [`Decision`], the view that folds with, so a payload the fold reads as a closer is refused whatever its
/// form; any other record's id, a lesson's, a finding's or a decision's that does not parse as one, is
/// [`graph_node_id`]'s. An `owed` of `null` is not carried, and an empty `supersedes` names no obligation
/// ([`superseded`]).
fn refuse_a_spawn_writing_the_ledger(event: &Event, run: &[Event]) -> Result<(), String> {
    let mut ledger = Ledger::default();
    run.iter().for_each(|event| ledger.read(event));
    let by = Author::of(event, current_run_id(run));
    let (id, owes, supersedes) = match decision(event) {
        Some(decision) => (decision.id, decision.owed.is_some(), decision.supersedes),
        None => match graph_node_id(event) {
            Some(id) => (id, false, String::new()),
            None => return Ok(()),
        },
    };
    let refused = |text, field| {
        let slots = [
            ("type", &*event.type_),
            ("id", &debug_escaped(&id)),
            ("field", field),
        ];
        Err(fill(text, &slots))
    };
    if owes && is_an_account(event) {
        return refused(OBLIGATION_REFUSED_ACCOUNT, "owed");
    }
    match ledger.of(&id) {
        Some(held) if !held.is_open() && owes => {
            return refused(OBLIGATION_REFUSED_CLOSED, "owed");
        }
        Some(held) if held.is_open() && held.by != by => {
            return refused(OBLIGATION_REFUSED_SPAWN, "id");
        }
        Some(held) if held.is_open() && !owes => {
            return refused(OBLIGATION_REFUSED_UNSTATED, "id");
        }
        _ => {}
    }
    let closes = superseded(&supersedes).and_then(|closes| ledger.of(closes));
    match closes {
        Some(held) if held.is_open() && held.by != by => {
            refused(OBLIGATION_REFUSED_SPAWN, "supersedes")
        }
        _ => Ok(()),
    }
}

/// The shape check: it refuses a `DecisionMade` whose `owed` is not an object of three strings
/// ([`OBLIGATION_REFUSED_SHAPE`], the parse naming the field it met when it met one), then one
/// whose owner, reason or closes is empty ([`OBLIGATION_REFUSED_EMPTY`], naming the first in that
/// order), from any writer. An absent `owed` and an `owed` of `null` pass, and so does every event
/// of another type. It reads the decision's `owed` by key, since a malformed one is what it judges
/// and [`Decision`] cannot parse one, and builds [`Owed`] through [`object_of`]; it runs on a
/// payload the fold's judge has just accepted, so its parse of the payload succeeds.
fn refuse_a_malformed_owed(event: &Event) -> Result<(), String> {
    use serde_json::Value;
    if event.type_ != TYPE_DECISION_MADE {
        return Ok(());
    }
    let payload: Value =
        serde_json::from_slice(&event.data).map_err(|e| format!("refusing to emit: {e}"))?;
    let owed = match payload.get("owed") {
        None | Some(Value::Null) => return Ok(()),
        Some(owed) => owed.clone(),
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let refused = |why: String| fill(OBLIGATION_REFUSED_SHAPE, &[("id", &id), ("why", &why)]);
    let owed: Owed = object_of(owed).map_err(refused)?;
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

    /// WHAT CLOSED EACH, AND WHEN: the first record that closes an open obligation is the one named, by its
    /// place and its id, until the obligation is opened again; a later one changes nothing. Asked of any
    /// place, the ledger of the whole log says what one of the log up to that place says, and names a closer
    /// of exactly those obligations [`open`] no longer holds.
    #[test]
    fn the_ledger_names_the_first_record_that_closed_an_obligation_as_of_any_place() {
        let mut log = vec![
            opened("o1", "s", "operator", 100),
            opened("o2", "s", "operator", 100),
            closer("c1", "o1", 200),
            closer("c2", "o1", 200),
            decision(json!({"id": "o2", "summary": "done"}), 200),
            closer("c3", "o2", 200),
            opened("o1", "again", "operator", 300),
            opened("o1", "and again", "operator", 300),
            closer("c4", "o1", 400),
            decision(
                json!({"id": "o1", "supersedes": "o1", "owed": owed_by("lead")}),
                500,
            ),
        ];
        for (place, event) in (1..).zip(&mut log) {
            event.position = place;
        }
        let mut ledger = Ledger::default();
        log.iter().for_each(|event| ledger.read(event));
        let o1 = ["", "", "3 c1", "3 c1", "3 c1", "3 c1", "", "", "9 c4", ""];
        let o2 = [
            "", "", "", "", "5 o2", "5 o2", "5 o2", "5 o2", "5 o2", "5 o2",
        ];
        for (place, closed) in (1..).zip(o1.into_iter().zip(o2)) {
            let by_then = &log[..place];
            let named = ["o1", "o2"].map(|id| {
                let closing = ledger.closing(id, place as Position);
                closing.map_or(String::new(), |c| format!("{} {}", c.at, c.id))
            });
            assert_eq!(named, [closed.0, closed.1], "at {place}");
            let held = open(by_then, at(NOW)).into_iter().map(|o| o.id);
            let unclosed = ["o1", "o2"].into_iter().zip(&named);
            let unclosed = unclosed.filter(|(_, closing)| closing.is_empty());
            let unclosed: Vec<&str> = unclosed.map(|(id, _)| id).take(place).collect();
            assert_eq!(
                held.collect::<Vec<_>>(),
                unclosed,
                "as `open` holds them at {place}"
            );
        }
        assert_eq!(ledger.closing("o9", Position::MAX), None, "no obligation");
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
