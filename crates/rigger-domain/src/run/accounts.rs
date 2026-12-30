//! What a run says of itself (spec 218): the account each piece's writer records of its change, in
//! words a person who does not read code can follow. An account is a `DecisionMade` whose `summary`
//! is those words and whose `account` says of what it is and what was asked and not done; no event
//! type is added. This module declares the record's shape, the emit guard's step that refuses a
//! malformed one or another's ([`refuse_emit`]), and the one read of each fact for a run: the
//! account a hand-back carries ([`account_of`]), a piece's newest ([`of_piece`]), every piece's
//! ([`pieces`]), and whether the run is from before this work ([`is_from_before`]), which reads
//! "not recorded" for good. It is pure and compiles in the `core` lane, so the terminal and the
//! console tell the same facts.

use serde::Deserialize;

use crate::contextgraph::object_of;
use crate::eventstore::Event;
use crate::prompt_surface::{
    debug_escaped, fill, ACCOUNT_REFUSED_EMPTY, ACCOUNT_REFUSED_SHAPE, ACCOUNT_REFUSED_WRITER,
};
use crate::questions::{carried, payload, stamp};
use crate::run::{graph_node_id, TYPE_RUN_STARTED};
use crate::spawn::{is_builder, spawn_role, unit_of, META_SPEC_WINNER, ROLE_IMPLEMENTER};

/// The metadata key every run's start carries since a run records its accounts
/// ([`crate::run::RunStarted::to_event`]); its absence is what [`is_from_before`] reads.
pub const META_ACCOUNTS: &str = "accounts";

/// The key a `DecisionMade` that is an account carries it under.
const ACCOUNT_KEY: &str = "account";

/// A piece's account: the piece, what its change does and why, and what was asked and not done,
/// empty where all of it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PieceAccount {
    pub unit: String,
    pub summary: String,
    pub not_done: String,
}

/// What an `account` says it is of.
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Of {
    Piece,
}

/// The `account` a `DecisionMade` carries. Unknown keys are admitted and ignored.
#[derive(Deserialize)]
struct Carried {
    of: Of,
    unit: String,
    not_done: String,
}

/// The one read of `event` as an account: `None` for one that carries no `account`, or a `null`
/// one, and the emit guard's refusal for one that is malformed, whose summary is blank or that its
/// piece's writer did not record.
fn read(event: &Event) -> Result<Option<PieceAccount>, String> {
    let Some(payload) = payload(event) else {
        return Ok(None);
    };
    let Some(account) = carried(&payload, ACCOUNT_KEY) else {
        return Ok(None);
    };
    let id = debug_escaped(&graph_node_id(event).unwrap_or_default());
    let Carried {
        of: Of::Piece,
        unit,
        not_done,
    } = object_of(account.clone())
        .map_err(|why| fill(ACCOUNT_REFUSED_SHAPE, &[("id", &id), ("why", &why)]))?;
    let summary = payload["summary"].as_str().unwrap_or_default();
    if summary.trim().is_empty() {
        return Err(fill(ACCOUNT_REFUSED_EMPTY, &[("id", &id)]));
    }
    if stamp(event).filter(|by| is_writer(by)).and_then(unit_of) != Some(&unit) {
        let slots = [("id", &*id), ("unit", &debug_escaped(&unit))];
        return Err(fill(ACCOUNT_REFUSED_WRITER, &slots));
    }
    Ok(Some(PieceAccount {
        unit,
        summary: summary.to_string(),
        not_done,
    }))
}

/// Whether the spawn `id` writes its piece's change: the implementer, but not the test author,
/// a reviewer or the session that resolves a conflict its landing met.
fn is_writer(id: &str) -> bool {
    spawn_role(id) == ROLE_IMPLEMENTER && is_builder(id)
}

/// The emit guard's account step: it refuses a `DecisionMade` whose `account` is malformed, whose
/// summary is blank or that the writer of its piece did not record ([`read`]).
pub fn refuse_emit(event: &Event) -> Result<(), String> {
    read(event).map(drop)
}

/// The account `event` is, if any.
fn told(event: &Event) -> Option<PieceAccount> {
    read(event).ok().flatten()
}

/// Whether `event` is an account, which rules nothing.
pub fn is_an_account(event: &Event) -> bool {
    told(event).is_some()
}

/// The account the session `spawn` recorded for its own hand-back, its newest: another session's,
/// an earlier attempt's or an earlier try's of the same attempt among them, is not it.
pub fn account_of(events: &[Event], spawn: &str) -> Option<PieceAccount> {
    let own = events.iter().filter(|e| stamp(e) == Some(spawn));
    own.rev().find_map(told)
}

/// The newest account of each piece `events` hold, in the order those were told. Where a piece was
/// tried in lanes side by side, the account of the lane that won is the piece's from the first record
/// that names it ([`META_SPEC_WINNER`]), until a later attempt tells its own.
fn newest(events: &[Event]) -> Vec<PieceAccount> {
    let mut newest: Vec<PieceAccount> = Vec::new();
    for event in events {
        let account = if let Some(winner) = event.meta.get(META_SPEC_WINNER) {
            newest.retain(|kept| Some(&*kept.unit) != unit_of(winner));
            account_of(events, winner)
        } else {
            told(event)
        };
        if let Some(account) = account {
            newest.retain(|kept| kept.unit != account.unit);
            newest.push(account);
        }
    }
    newest
}

/// The account of the piece `unit` among a run's `events`: its newest, or the winning lane's.
pub fn of_piece(events: &[Event], unit: &str) -> Option<PieceAccount> {
    newest(events).into_iter().find(|of| of.unit == unit)
}

/// THE ONE TEST OF A RUN FROM BEFORE THIS WORK, over the records of that run: its start says
/// nothing of accounts ([`META_ACCOUNTS`]). It is so for good, whatever a resume records.
pub fn is_from_before(run: &[Event]) -> bool {
    let start = run.iter().find(|e| e.type_ == TYPE_RUN_STARTED);
    start.is_some_and(|start| !start.meta.contains_key(META_ACCOUNTS))
}

/// What each piece of `run`, the records of one run, changed, in the order last told; `None` where
/// the run is from before this work, so it is not recorded.
pub fn pieces(run: &[Event]) -> Option<Vec<PieceAccount>> {
    (!is_from_before(run)).then(|| newest(run))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contextgraph::{TYPE_DECISION_MADE, TYPE_LESSON_LEARNED, TYPE_UNIT_INTEGRATED};
    use crate::ledger::TYPE_UNIT_STATUS;
    use crate::run::RunStarted;
    use crate::spawn::META_SPAWN;
    use crate::test_support::ev_value;
    use serde_json::{json, Value};

    /// The `DecisionMade` `d` of `summary` carrying `account`, recorded by the session `spawn`.
    fn carrying(spawn: &str, summary: &str, account: Value) -> Event {
        let data = json!({"id": "d", "summary": summary, "account": account});
        ev_value(TYPE_DECISION_MADE, data).with_meta(META_SPAWN, spawn)
    }

    /// The account of `unit` saying `summary` and that `not_done` was not done, recorded by `spawn`.
    fn an_account(spawn: &str, unit: &str, summary: &str, not_done: &str) -> Event {
        let account = json!({"of": "piece", "unit": unit, "not_done": not_done});
        carrying(spawn, summary, account)
    }

    /// What [`an_account`] reads as.
    fn said(unit: &str, summary: &str, not_done: &str) -> PieceAccount {
        PieceAccount {
            unit: unit.to_string(),
            summary: summary.to_string(),
            not_done: not_done.to_string(),
        }
    }

    /// The first record of `unit` that names the session `winner`'s lane as the one that won.
    fn won_by(unit: &str, winner: &str) -> Event {
        ev_value(TYPE_UNIT_STATUS, json!({"id": unit, "status": "green"}))
            .with_meta(META_SPEC_WINNER, winner)
    }

    /// The landing of `unit`, which names no lane.
    fn landed(unit: &str) -> Event {
        ev_value(TYPE_UNIT_INTEGRATED, json!({"id": unit}))
    }

    /// An account is an object naming a piece, recorded by that piece's writer with words for a
    /// summary; anything else that carries `account` is refused saying why, and is no account to
    /// any reader. A record that carries none passes, and is none either.
    #[test]
    fn an_account_is_a_well_shaped_record_of_its_pieces_own_writer() {
        let shape = |why: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is not a piece's account, an \
                 object whose of is \"piece\", whose unit is the piece's id and whose not_done \
                 says what was asked and not done, or is empty where all of it was: {why}"
            ))
        };
        let empty = || {
            Err(
                "refusing to emit DecisionMade \"d\": it carries an `account` and its summary is \
                 empty, and the summary is the account: what the change does and why, in plain \
                 words"
                    .to_string(),
            )
        };
        let writer = |unit: &str| {
            Err(format!(
                "refusing to emit DecisionMade \"d\": its `account` is of the piece \"{unit}\", \
                 and a piece's account is recorded by the session that writes that piece alone"
            ))
        };
        let none = |event: Event| (event, Ok(()), false);
        let whole = json!({"of": "piece", "unit": "u", "not_done": ""});
        let missing = |key: &str| {
            let mut account = whole.clone();
            account.as_object_mut().unwrap().remove(key);
            carrying("u/implementer#0", "s", account)
        };
        let of = |of: Value| {
            let mut account = whole.clone();
            account["of"] = of;
            carrying("u/implementer#0", "s", account)
        };
        let by = |spawn: &str| an_account(spawn, "u", "s", "");
        let unstamped = ev_value(
            TYPE_DECISION_MADE,
            json!({"id": "d", "summary": "s", "account": whole}),
        );
        let lesson = ev_value(TYPE_LESSON_LEARNED, json!({"id": "d", "account": 7}));
        // (the case, (the record, what the emit guard says, whether it is an account))
        let cases = [
            ("all of it done", (by("u/implementer#0"), Ok(()), true)),
            (
                "some of it not done, by an uncharged rerun",
                (
                    an_account("u/implementer#2~retry4", "u", "s", "the docs"),
                    Ok(()),
                    true,
                ),
            ),
            (
                "a decision with no account",
                none(ev_value(TYPE_DECISION_MADE, json!({"id": "d"}))),
            ),
            (
                "a null account",
                none(carrying("u/implementer#0", "s", Value::Null)),
            ),
            ("another type of record", none(lesson)),
            (
                "words for an account",
                (
                    carrying("u/implementer#0", "s", json!("done")),
                    shape("invalid type: string \"done\", expected a map"),
                    false,
                ),
            ),
            (
                "an array",
                (
                    carrying("u/implementer#0", "s", json!(["piece", "u", ""])),
                    shape("invalid type: sequence, expected a map"),
                    false,
                ),
            ),
            ("no of", (missing("of"), shape("missing field `of`"), false)),
            (
                "no unit",
                (missing("unit"), shape("missing field `unit`"), false),
            ),
            (
                "no not_done",
                (
                    missing("not_done"),
                    shape("missing field `not_done`"),
                    false,
                ),
            ),
            (
                "of something else",
                (
                    of(json!("stage")),
                    shape("`of`: unknown variant `stage`, expected `piece`"),
                    false,
                ),
            ),
            (
                "a not_done that is no words",
                (
                    carrying(
                        "u/implementer#0",
                        "s",
                        json!({"of": "piece", "unit": "u", "not_done": null}),
                    ),
                    shape("`not_done`: invalid type: null, expected a string"),
                    false,
                ),
            ),
            (
                "a blank summary",
                (
                    an_account("u/implementer#0", "u", " \n", ""),
                    empty(),
                    false,
                ),
            ),
            ("made at a terminal", (unstamped, writer("u"), false)),
            (
                "of another piece",
                (
                    an_account("u/implementer#0", "u-2", "s", ""),
                    writer("u-2"),
                    false,
                ),
            ),
            (
                "by the test author",
                (by("u/sdet-author#0"), writer("u"), false),
            ),
            (
                "by a reviewer",
                (by("u/lens:quality#0"), writer("u"), false),
            ),
            (
                "by the adjudicator",
                (by("u/adjudicator#0"), writer("u"), false),
            ),
            (
                "by a conflict's resolver",
                (by("u/implementer#0~retry1"), writer("u"), false),
            ),
        ];
        for (case, (event, guarded, account)) in cases {
            assert_eq!(refuse_emit(&event), guarded, "{case}");
            assert_eq!(is_an_account(&event), account, "{case}");
        }
    }

    /// A hand-back carries the newest account its own session recorded, and no other session's: not
    /// an earlier attempt's, not an earlier try's of the same attempt, not another piece's.
    #[test]
    fn a_hand_back_carries_the_newest_account_of_its_own_session_alone() {
        let events = [
            an_account("u/implementer#0", "u", "first", ""),
            an_account("u/implementer#0", "u", "again", "the docs"),
            an_account("u/implementer#1~retry4", "u", "a rerun", ""),
            an_account("u-2/implementer#1", "u-2", "another piece", ""),
            carrying("u/implementer#0", "a decision", Value::Null),
        ];
        // (the session, the account it handed back with)
        let cases = [
            ("u/implementer#0", Some(said("u", "again", "the docs"))),
            ("u/implementer#1", None),
            ("u/implementer#1~retry4", Some(said("u", "a rerun", ""))),
            ("u/implementer#1~retry8", None),
        ];
        for (spawn, account) in cases {
            assert_eq!(account_of(&events, spawn), account, "{spawn}");
        }
    }

    /// A piece's account is its newest, whichever session recorded it, and where lanes raced for it
    /// the winner's from the record that names it on, though another's is newer, until a later attempt
    /// tells its own; a winner that recorded none leaves the piece none. A run tells every piece's, in
    /// the order last told.
    #[test]
    fn a_piece_reads_its_newest_account_or_the_lane_that_won() {
        let mine = |spawn: &str, words: &str| an_account(spawn, "u", words, "");
        let other = || an_account("u-2/implementer#0", "u-2", "other", "a part");
        let others = || said("u-2", "other", "a part");
        let of_u = |words: &str| said("u", words, "");
        // (the case, the run's records after its start, every piece's account)
        let cases = [
            ("none yet", vec![], vec![]),
            (
                "one each",
                vec![mine("u/implementer#0", "one"), other()],
                vec![of_u("one"), others()],
            ),
            (
                "a later attempt's",
                vec![
                    mine("u/implementer#0", "one"),
                    other(),
                    mine("u/implementer#1", "two"),
                ],
                vec![others(), of_u("two")],
            ),
            (
                "the lane that won",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    other(),
                    won_by("u", "u/implementer#0"),
                ],
                vec![others(), of_u("lane 0")],
            ),
            (
                "the lane that won, landed by a record that names none",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    won_by("u", "u/implementer#0"),
                    landed("u"),
                ],
                vec![of_u("lane 0")],
            ),
            (
                "a later attempt's, after a lane won",
                vec![
                    mine("u/implementer#0", "lane 0"),
                    mine("u/implementer#1", "lane 1"),
                    won_by("u", "u/implementer#0"),
                    mine("u/implementer#2", "two"),
                    landed("u"),
                ],
                vec![of_u("two")],
            ),
            (
                "a winner that recorded none",
                vec![
                    mine("u/implementer#1", "lane 1"),
                    other(),
                    won_by("u", "u/implementer#0"),
                ],
                vec![others()],
            ),
        ];
        for (case, records, told) in cases {
            for unit in ["u", "u-2", "u-3"] {
                let its = told.iter().find(|of| of.unit == unit).cloned();
                assert_eq!(of_piece(&records, unit), its, "{case}: {unit}");
            }
            let start = RunStarted::default().to_event().unwrap();
            let run: Vec<Event> = [start].into_iter().chain(records).collect();
            assert_eq!(pieces(&run), Some(told), "{case}");
        }
    }

    /// A run whose start says nothing of accounts is from before this work, and stays so whatever a
    /// resume records; one this build starts is not, and neither are records no start opens.
    #[test]
    fn a_run_whose_start_says_nothing_of_accounts_is_from_before() {
        let account = || an_account("u/implementer#0", "u", "s", "");
        let new = RunStarted::default().to_event().unwrap();
        let old = ev_value(TYPE_RUN_STARTED, json!({"run": "r"}));
        // (the case, the run's records, whether it is from before, what its pieces read)
        let cases = [
            ("no records", vec![], false, Some(vec![])),
            (
                "no start",
                vec![account()],
                false,
                Some(vec![said("u", "s", "")]),
            ),
            (
                "a start of this build",
                vec![new, account()],
                false,
                Some(vec![said("u", "s", "")]),
            ),
            (
                "a start from before, resumed since",
                vec![old, account()],
                true,
                None,
            ),
        ];
        for (case, run, before, told) in cases {
            assert_eq!(is_from_before(&run), before, "{case}");
            assert_eq!(pieces(&run), told, "{case}");
        }
    }
}
