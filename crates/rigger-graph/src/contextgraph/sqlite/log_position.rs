//! Which positions of the log a graph file has folded or passed over, where its rebuild's and its
//! catch-up's cursors stand, and THE DECIDE STEP, the one step that folds a position once.

use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use super::event_fold::fold_event;
use super::{be, has_table, in_transaction, FrameError, Projector};
use crate::contextgraph::Error;
use crate::eventstore::{to_nanos, Event, Position};
use rigger_domain::retention::DERIVED_TYPES;

/// The name of the one-row cursor table saying how far the file's prefix of the log reaches (spec
/// 124, THE CURSOR AND ITS SEEDING): what its creation ([`create_cursor`]), every read of it
/// ([`cursor_row`]) and every move of it ([`set_cursor`]) name it by.
pub(super) const CAUGHT_UP: &str = "caught_up";

/// The class of the cause a fold pass records for an event whose own payload the judge
/// ([`crate::contextgraph::check_fold_payload`]) rejects (spec 124, PASSED OVER WITH ITS CAUSE).
pub const PAYLOAD_REJECTED: &str = "payload rejected";

/// The cause a fold pass records under `class` for the payload `data` of a `type_` event when the
/// judge ([`crate::contextgraph::check_fold_payload`]) rejects it - the class, then the judge's text, the one
/// spelling [`Projector::passed_over`] reads the class back from, up to its first `:` - or none
/// when the judge accepts it.
pub fn rejection(class: &str, type_: &str, data: &[u8]) -> Option<String> {
    let why = crate::contextgraph::check_fold_payload(type_, data).err()?;
    Some([class, &why].join(": "))
}

/// How many positions a graph file records passed over ([`Projector::passed_over`]), by the class
/// of their cause (spec 124, CATCH-UP LINES).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassedOver {
    /// Events whose own payload the judge rejects (`payload rejected`).
    pub rejected: usize,
}

impl PassedOver {
    /// Every position counted passed over.
    pub fn total(&self) -> usize {
        self.rejected
    }
}

impl Projector {
    /// How many positions this file records passed over, by the class of their cause (spec 124,
    /// CATCH-UP LINES): its `passed_over` rows as they stand, whoever wrote them, each counted by
    /// the class its cause begins with ([`rejection`]) - [`PAYLOAD_REJECTED`], the only class a
    /// fold pass writes ([`decide_step`]). None on
    /// a file without the table, such as one that owes its rebuild, which is opened as it stands.
    /// Reads, and writes nothing.
    pub fn passed_over(&self) -> Result<PassedOver, Error> {
        let conn = self.conn.lock().unwrap();
        let mut counts = PassedOver::default();
        if !has_table(&conn, "passed_over")? {
            return Ok(counts);
        }
        let mut classes = conn
            .prepare(
                "SELECT substr(cause, 1, instr(cause || ':', ':') - 1), count(*)
                 FROM passed_over GROUP BY 1",
            )
            .map_err(be)?;
        let classes = classes
            .query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize))
            })
            .map_err(be)?;
        for class in classes {
            let (class, n) = class.map_err(be)?;
            if class == PAYLOAD_REJECTED {
                counts.rejected += n;
            }
        }
        Ok(counts)
    }
}

/// THE DECIDE STEP (spec 124): fold the one transaction cut `part`, of a fold pass
/// (`super::rebuild::fold_transactions`) or a catch-up page's run-stream events, none for a catch-up page of
/// other streams' events alone, into the
/// connection `conn` lends, deciding each position in order, in a transaction that `cursor` opens
/// before any position folds and, once they are folded, closes at `through` ([`FoldCursor`]): a
/// rebuild's fold pass (`super::rebuild::fold_source`) advancing its `rebuild_cursor` to the cut's last position
/// ([`RebuildCursor`]), a catch-up ([`Projector::catch_up`]) reading its `caught_up` cursor again
/// under the write lock and advancing it (`super::catch_up::CatchUpCut`); a cursor that declines its open folds
/// nothing, answering its decline. A position already in the `applied` ledger, passed over or
/// folded, is passed by the fold's per-position guard. Each event folds as [`crate::contextgraph::RecordFold::apply`]
/// folds it, from its own bytes, under a savepoint of its own ([`fold_in_savepoint`]); one whose
/// own payload the judge ([`crate::contextgraph::check_fold_payload`] - deterministic, so no fold will ever hold
/// it) rejects is passed over with the class [`PAYLOAD_REJECTED`] (CONTENT). Any other failure
/// (ENVIRONMENT) - a fold's own error over a payload the judge accepts; a statement outside every
/// fold - propagates with the cut's transaction rolled back, and an open meeting another writer's
/// lock past the busy timeout answers [`FrameError::Contended`] (CONTENTION), so nothing is passed
/// over but CONTENT.
pub(super) fn decide_step<L: Lend>(
    conn: &mut L,
    project: &str,
    part: &[Event],
    through: Position,
    cursor: &mut impl FoldCursor,
    gather_rebuild_state: bool,
) -> Result<(), FrameError> {
    conn.lend(|conn| {
        in_transaction(conn, |tx| {
            cursor.open(tx, through)?;
            for e in part {
                fold_in_savepoint(tx, e, gather_rebuild_state, || {
                    fold_new(tx, std::slice::from_ref(e), project).map(drop)
                })?;
            }
            cursor.close(tx, through)
        })
    })
}

/// Fold the event `e` of a fold pass ([`decide_step`]) through `fold`, in `tx`, under a savepoint
/// of its own. One whose `fold` fails while the judge ([`crate::contextgraph::check_fold_payload`]) rejects its
/// own payload rolls the savepoint back and is recorded passed over with that cause
/// ([`PAYLOAD_REJECTED`], [`pass_over`]); any other failure of `fold` propagates. A folded event of
/// the [`rigger_domain::run::RUN_CLOSURE_TYPES`] is kept for the run-closure prune, and the id of a
/// receipt for the migration's comparison, when `gather_rebuild_state` asks it ([`super::rebuild::REBUILD_STATE`]).
fn fold_in_savepoint(
    tx: &Transaction,
    e: &Event,
    gather_rebuild_state: bool,
    fold: impl FnOnce() -> Result<(), Error>,
) -> Result<(), Error> {
    tx.execute_batch("SAVEPOINT fold_event").map_err(be)?;
    if let Err(failed) = fold() {
        let cause = rejection(PAYLOAD_REJECTED, &e.type_, &e.data).ok_or(failed)?;
        tx.execute_batch("ROLLBACK TO fold_event").map_err(be)?;
        pass_over(tx, e.position, &cause)?;
    }
    tx.execute_batch("RELEASE fold_event").map_err(be)?;
    if gather_rebuild_state && rigger_domain::run::RUN_CLOSURE_TYPES.contains(&e.type_.as_str()) {
        tx.execute(
            "INSERT OR IGNORE INTO rebuild_run_closure
             (position, type, data, meta, valid_from) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                e.position as i64,
                e.type_,
                e.data,
                serde_json::to_string(&e.meta).map_err(be)?,
                to_nanos(e.valid_from)
            ],
        )
        .map_err(be)?;
    }
    let receipt = rigger_domain::telling::receipt_of(e).and(rigger_domain::run::graph_node_id(e));
    if let (true, Some(id)) = (gather_rebuild_state, receipt) {
        tx.execute(
            "INSERT OR IGNORE INTO rebuild_receipts (id) VALUES (?1)",
            params![id],
        )
        .map_err(be)?;
    }
    Ok(())
}

/// Record `position` passed over with `cause` in `tx` (spec 124, PASSED OVER WITH ITS CAUSE): its
/// row in the `applied` ledger, so no fold folds it again and no rebuild is owed for it, and its
/// row in `passed_over`, written together in one transaction.
fn pass_over(tx: &Transaction, position: Position, cause: &str) -> Result<(), Error> {
    record_applied(tx, position)?;
    tx.execute(
        "INSERT INTO passed_over (position, cause) VALUES (?1, ?2)",
        params![position as i64, cause],
    )
    .map(drop)
    .map_err(be)
}

/// The cause a file recorded the first of the positions the JSON array `?1` names passed over
/// with ([`pass_over`]), or none: the one read of an own position passed over, which a direct fold
/// ([`passed_over_cause`]) and an appender's success test ([`own_standing`]) share (spec 124).
const FIRST_PASSED_OVER: &str = "SELECT cause FROM passed_over \
     WHERE position IN (SELECT value FROM json_each(?1)) ORDER BY position LIMIT 1";

/// The cause `conn`'s file recorded the first of `positions` passed over with
/// ([`FIRST_PASSED_OVER`]), or none.
fn passed_over_cause(conn: &Connection, positions: &[Position]) -> Result<Option<String>, Error> {
    let positions = serde_json::to_string(positions).map_err(be)?;
    conn.query_row(FIRST_PASSED_OVER, [positions], |r| r.get(0))
        .optional()
        .map_err(be)
}

/// Where an appender of the positions the JSON array `positions` names stands (spec 124, THE
/// APPENDER's success test): the `caught_up` cursor of the file behind `conn` and the cause the
/// first of them was recorded passed over with ([`FIRST_PASSED_OVER`]), read together in ONE
/// statement outside any transaction ([`cursor_row`]) - a row is written in the transaction that
/// moves the cursor past its position, so a read that sees the cursor past it sees the row - or
/// none on a file without the cursor.
pub(super) fn own_standing(
    conn: &Connection,
    positions: &str,
) -> Result<Option<(Position, Option<String>)>, Error> {
    cursor_row(
        conn,
        CAUGHT_UP,
        &format!(", ({FIRST_PASSED_OVER})"),
        [positions],
        |cursor, r| Ok((cursor, r.get(1)?)),
    )
}

/// A connection THE DECIDE STEP ([`decide_step`]) folds into, lent for one use at a time: a
/// rebuild's fold pass lends the connection it holds for the whole pass ([`Connection`]), and a
/// catch-up its projector's, locking the projector's mutex for that use alone
/// (`&Mutex<Connection>`), so between two uses the call holds no lock of the file (spec 124, ONE
/// PROCEDURE).
pub(super) trait Lend {
    /// Answer what `use_` answers, handed the connection for its length.
    fn lend<T>(&mut self, use_: impl FnOnce(&mut Connection) -> T) -> T;
}

impl Lend for Connection {
    fn lend<T>(&mut self, use_: impl FnOnce(&mut Connection) -> T) -> T {
        use_(self)
    }
}

impl Lend for &Mutex<Connection> {
    fn lend<T>(&mut self, use_: impl FnOnce(&mut Connection) -> T) -> T {
        use_(&mut self.lock().unwrap())
    }
}

/// The cursor one transaction cut of THE DECIDE STEP ([`decide_step`]) answers to, handed the
/// cut's last position: asked in the cut's transaction before any position folds, and again once
/// they are folded.
pub(super) trait FoldCursor {
    /// Before any position of the cut folds: an error declines the cut, which folds nothing.
    fn open(&mut self, tx: &Transaction, through: Position) -> Result<(), FrameError>;
    /// Once the cut's positions are folded: advance the cursor to `through`.
    fn close(&mut self, tx: &Transaction, through: Position) -> Result<(), FrameError>;
}

/// The cursor of a rebuild's fold pass (`super::rebuild::fold_source`): the `rebuild_cursor` of its
/// [`super::rebuild::REBUILD_STATE`], opened with no check and set at the cut's last position ([`set_cursor`]),
/// committed with the transaction that folded it.
pub(super) struct RebuildCursor;

impl FoldCursor for RebuildCursor {
    fn open(&mut self, _: &Transaction, _: Position) -> Result<(), FrameError> {
        Ok(())
    }

    fn close(&mut self, tx: &Transaction, through: Position) -> Result<(), FrameError> {
        Ok(set_cursor(tx, "rebuild_cursor", through)?)
    }
}

/// How many positions the `applied` ledger of the file behind `conn` records past `after`, up to
/// and including `through`.
pub(super) fn applied_between(
    conn: &Connection,
    after: Position,
    through: Position,
) -> Result<usize, Error> {
    conn.query_row(
        "SELECT count(*) FROM applied WHERE position > ?1 AND position <= ?2",
        [after as i64, through as i64],
        |r| r.get::<_, i64>(0),
    )
    .map(|n| n as usize)
    .map_err(be)
}

/// The most events that one transaction of a fold pass (`super::rebuild::fold_source`) folds before it commits
/// (spec 122, ONE BATCHING RULE): a writer meeting the pass waits at most this many events' fold.
/// It is also the most events one
/// [`Projector::catch_up`] call reads of the log for its page ([`crate::eventstore::EventStore::read_all_page`]).
pub const FOLD_BATCH: usize = 256;

/// Whether the file behind `conn` was swapped in by a [`Projector::rebuild`] that has not yet
/// folded the tail the log gained while it ran: it still holds the rebuild's cursor.
pub(super) fn rebuild_tail_owed(conn: &Connection) -> Result<bool, Error> {
    has_table(conn, "rebuild_cursor")
}

/// The cursor the [`super::rebuild::REBUILD_STATE`] of a [`Projector::rebuild`] holds in the file behind `conn`
/// ([`cursor_at`]) - the last position the rebuild folded, past which a file it swapped in owes
/// that rebuild's tail - or `None` for a file holding no rebuild state, which owes no tail.
pub(super) fn rebuild_tail_from(conn: &Connection) -> Result<Option<Position>, Error> {
    cursor_at(conn, "rebuild_cursor")
}

/// Where the `caught_up` cursor of the file behind `conn` stands and the identity of the log it
/// was recorded beside ([`create_cursor`]) - none for a cursor whose table predates that identity,
/// read as it stands and never an error - or `None` on a file without the cursor ([`cursor_row`]).
pub(super) fn caught_up_beside(
    conn: &Connection,
) -> Result<Option<(Position, Option<String>)>, Error> {
    cursor_row(conn, CAUGHT_UP, ", *", [], |position, r| {
        match r.get::<_, Option<String>>("store") {
            Err(rusqlite::Error::InvalidColumnName(_)) => Ok((position, None)),
            recorded => Ok((position, recorded?)),
        }
    })
}

/// Whether the log a cursor was recorded beside, `recorded` - none for a cursor whose table
/// predates that identity - is not the log `selected` its projector folds (spec 124, A LOG
/// SWITCHED UNDER A STANDING GRAPH): the event store was switched under the file, so the prefix
/// its cursor claims is of another log, or of a log it cannot name. The one comparison both reads
/// of the cursor apply: setup's seeding ([`Projector::seed_cursor`]) and every catch-up's standing
/// (`super::catch_up::standing_cursor`).
pub(super) fn log_switched(recorded: Option<&str>, selected: &str) -> bool {
    recorded != Some(selected)
}

/// Whether the file behind `conn` carries its `caught_up` cursor ([`cursor_at`]).
pub(super) fn carries_caught_up(conn: &Connection) -> Result<bool, Error> {
    Ok(cursor_at(conn, CAUGHT_UP)?.is_some())
}

/// Where the one-row cursor table `cursor` of the file behind `conn` stands ([`cursor_row`]), or
/// `None` on a file without it.
fn cursor_at(conn: &Connection, cursor: &str) -> Result<Option<Position>, Error> {
    cursor_row(conn, cursor, "", [], |position, _| Ok(position))
}

/// The one read of a cursor table: the one row of the cursor table `cursor` of the file behind
/// `conn`, its position and the further columns `beside` of the same statement, bound to
/// `params`, answered through `row` - or `None` on a file without the table.
fn cursor_row<T>(
    conn: &Connection,
    cursor: &str,
    beside: &str,
    params: impl rusqlite::Params,
    row: impl FnOnce(Position, &rusqlite::Row) -> rusqlite::Result<T>,
) -> Result<Option<T>, Error> {
    if !has_table(conn, cursor)? {
        return Ok(None);
    }
    conn.query_row(
        &format!("SELECT position{beside} FROM {cursor}"),
        params,
        |r| row(r.get::<_, i64>(0)? as Position, r),
    )
    .map(Some)
    .map_err(be)
}

/// The last position the rebuild whose [`super::rebuild::REBUILD_STATE`] the file behind `conn` holds folded
/// ([`rebuild_tail_from`]), or the error saying the file holds no rebuild state.
pub(super) fn rebuild_cursor(conn: &Connection) -> Result<Position, Error> {
    rebuild_tail_from(conn)?
        .ok_or_else(|| Error("the graph file holds no rebuild state".to_string()))
}

/// Create the `caught_up` cursor in `tx` where its file carries none, seeded at `at` beside the
/// identity `store` of the log it folds (spec 124, THE CURSOR AND ITS SEEDING, A LOG SWITCHED
/// UNDER A STANDING GRAPH): how far the file's prefix of that log reaches, every live position at
/// or below it applied or passed over. One row, its id pinned to 0, written by `INSERT OR IGNORE`,
/// so a file already carrying the cursor keeps where it stands and the identity it records. What
/// the seeding ([`Projector::seed_cursor`]) and a rebuild's shadow open and drop
/// ([`Projector::rebuild`]) create it through.
pub(super) fn create_cursor(tx: &Transaction, at: Position, store: &str) -> Result<(), Error> {
    tx.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {CAUGHT_UP} (
            id INTEGER PRIMARY KEY CHECK (id = 0),
            position INTEGER NOT NULL,
            store TEXT
        )"
    ))
    .map_err(be)?;
    tx.execute(
        &format!("INSERT OR IGNORE INTO {CAUGHT_UP} (id, position, store) VALUES (0, ?1, ?2)"),
        rusqlite::params![at as i64, store],
    )
    .map(drop)
    .map_err(be)
}

/// Set the one-row cursor table `cursor` of the file in `tx` at `at` where it stands below `at`:
/// the one statement that moves where a cursor stands, never backward - a cursor at or above `at`
/// keeps where it stands (spec 124, ONE PROCEDURE). The rebuild state's `rebuild_cursor`
/// ([`super::rebuild::REBUILD_STATE`]) is set at the last position a fold pass (`super::rebuild::fold_source`) folded, committed
/// with the transaction that folded it ([`RebuildCursor`]); the `caught_up` cursor, on a file
/// carrying it ([`create_cursor`]), is set by a rebuild's drop ([`Projector::rebuild`]) at the last
/// position the rebuild folded (spec 124, THE CURSOR AND ITS SEEDING), and by a catch-up's cut at
/// the last position it read up to (`super::catch_up::CatchUpCut`).
pub(super) fn set_cursor(tx: &Transaction, cursor: &str, at: Position) -> Result<(), Error> {
    tx.execute(
        &format!("UPDATE {cursor} SET position = max(position, ?1)"),
        [at as i64],
    )
    .map(drop)
    .map_err(be)
}

/// Fold every event of `events` whose position has not folded yet, in order - the one
/// per-position idempotency guard (`applied`) every fold path shares - and answer the cause of the
/// first of them already recorded passed over ([`passed_over_cause`], spec 124), which a direct
/// fold answers for its own position and a fold pass, for which every position is foreign,
/// passes. A derived event ([`DERIVED_TYPES`]), which only a log an older binary wrote holds, is
/// recorded applied and folds nothing: the code view derives from the tree, never from the log.
pub(super) fn fold_new(
    tx: &Transaction,
    events: &[Event],
    project: &str,
) -> Result<Option<String>, Error> {
    let mut passed_over = None;
    for e in events {
        if DERIVED_TYPES.contains(&e.type_.as_str()) {
            record_applied(tx, e.position)?;
            continue;
        }
        if record_applied(tx, e.position)? {
            fold_event(tx, e, project)?;
        } else if passed_over.is_none() {
            passed_over = passed_over_cause(tx, std::slice::from_ref(&e.position))?;
        }
    }
    Ok(passed_over)
}

/// Whether the file behind `conn` has folded `position`: its `applied` ledger holds it.
pub(super) fn has_applied(conn: &Connection, position: Position) -> Result<bool, Error> {
    conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM applied WHERE position = ?1)")
        .map_err(be)?
        .query_row([position as i64], |r| r.get(0))
        .map_err(be)
}

/// The highest position the `applied` ledger of the file behind `conn` records, or none for an
/// empty ledger.
pub(super) fn highest_applied(conn: &Connection) -> Result<Option<Position>, Error> {
    conn.query_row("SELECT max(position) FROM applied", [], |r| {
        r.get::<_, Option<i64>>(0)
    })
    .map(|highest| highest.map(|position| position as Position))
    .map_err(be)
}

/// Record `position` in the `applied` ledger, answering whether it was not there yet.
pub(super) fn record_applied(tx: &Transaction, position: Position) -> Result<bool, Error> {
    tx.execute(
        "INSERT OR IGNORE INTO applied (position) VALUES (?1)",
        [position as i64],
    )
    .map(|inserted| inserted > 0)
    .map_err(be)
}

#[cfg(test)]
mod tests {
    use super::super::rebuild::REBUILD_STATE;
    use super::*;
    use crate::contextgraph::{REL_ABOUT, REL_GOVERNS, TYPE_REVIEW_FINDING};
    use crate::test_support::{apply_decision, RecordsRead};

    #[test]
    fn apply_is_idempotent_per_position() {
        let p = Projector::open(":memory:", "test").unwrap();
        apply_decision(&p, 1, "d1", "x", &["mod.rs"], "");
        apply_decision(&p, 1, "d1", "x", &["mod.rs"], ""); // same position, replayed
        let g = p.subgraph(&["mod.rs".to_string()], 2).unwrap();
        let governs = g.edges.iter().filter(|e| e.rel == REL_GOVERNS).count();
        assert_eq!(governs, 1, "a replayed event must not double the edge");
    }

    /// Spec 124, ONE PROCEDURE: the one setter of a cursor never moves it backward - a position
    /// below where it stands leaves it standing, its own position keeps it, and one above moves it.
    #[test]
    fn set_cursor_moves_a_cursor_forward_only() {
        let mut conn = Connection::open_in_memory().unwrap();
        let tx = conn.transaction().unwrap();
        create_cursor(&tx, 5, "").unwrap();
        let stands = [3, 5, 7].map(|at| {
            set_cursor(&tx, "caught_up", at).unwrap();
            cursor_at(&tx, "caught_up").unwrap().unwrap()
        });
        assert_eq!(stands, [5, 5, 7]);
    }

    /// Spec 124, THE CURSOR AND ITS SEEDING: a rebuild's cursor is read as every one-row cursor
    /// table is ([`cursor_at`]): where the rebuild state of the file holds it, and, on a file
    /// holding no rebuild state, the error saying so.
    #[test]
    fn a_rebuild_cursor_is_read_from_the_rebuild_state_and_its_absence_is_named() {
        let conn = Connection::open_in_memory().unwrap();
        let absent = rebuild_cursor(&conn).map_err(|e| e.0);
        conn.execute_batch(REBUILD_STATE).unwrap();
        conn.execute("UPDATE rebuild_cursor SET position = 7", [])
            .unwrap();
        assert_eq!(
            (absent, rebuild_cursor(&conn).map_err(|e| e.0)),
            (
                Err("the graph file holds no rebuild state".to_string()),
                Ok(7)
            )
        );
    }

    /// Spec 124, A LOG SWITCHED UNDER A STANDING GRAPH: a cursor recorded beside the log the
    /// projector folds is kept, and one recorded beside another log - the embedded one at another
    /// path, or a server's - or beside none is switched under its file.
    #[test]
    fn a_cursor_recorded_beside_another_log_or_none_is_switched_and_beside_the_selected_one_kept() {
        const SELECTED: &str = "local:/p/.rigger/events.db";
        let cases = [
            (Some(SELECTED), false),
            (Some("local:/q/.rigger/events.db"), true),
            (Some("shared:5cfaa9387d2839e1"), true),
            (None, true),
        ];
        for (recorded, switched) in cases {
            assert_eq!(
                log_switched(recorded, SELECTED),
                switched,
                "a cursor recorded beside {recorded:?}"
            );
        }
    }

    #[test]
    fn review_finding_fold_is_idempotent_per_position() {
        // A replayed ReviewFinding (same position) must not double the ABOUT edge.
        let p = Projector::open(":memory:", "test").unwrap();
        let payload = serde_json::json!({
            "id": "f1", "by": "lens", "summary": "x", "about": ["a.rs"],
        });
        for _ in 0..2 {
            let mut e = Event::new(TYPE_REVIEW_FINDING, serde_json::to_vec(&payload).unwrap());
            e.position = 1; // same position, replayed
            crate::test_support::folds(&p, std::slice::from_ref(&e));
        }
        let g = p.subgraph(&["a.rs".to_string()], 2).unwrap();
        let about = g
            .edges
            .iter()
            .filter(|x| x.rel == REL_ABOUT && x.from == "f1")
            .count();
        assert_eq!(
            about, 1,
            "a replayed finding must not double the ABOUT edge"
        );
    }
}
