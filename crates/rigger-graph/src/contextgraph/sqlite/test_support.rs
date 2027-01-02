//! What the tests of more than one module of the SQLite graph file share.

use super::catch_up::{PositionSink, Seeding};
use super::rebuild::{stream_past, RebuildLock, REBUILD_STATE};
use super::{be, owed_mark, Projector, PROJECTION_VERSION};
use crate::contextgraph::{Error, REL_GOVERNS, TYPE_DECISION_MADE, TYPE_LESSON_LEARNED};
use crate::eventstore::{Event, EventStore};
use crate::sqlite::open_connection;
use crate::test_support::{apply_json_as, decision_json};
use rusqlite::{params, Connection};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// An event of `type_` at `position` whose payload is `data`.
pub(super) fn event_at(type_: &str, data: &[u8], position: u64) -> Event {
    let mut e = Event::new(type_, data.to_vec());
    e.position = position;
    e
}

/// A lesson at `position` whose payload, an empty array, the judge rejects.
pub(super) fn rejected_lesson_at(position: u64) -> Event {
    event_at(TYPE_LESSON_LEARNED, b"[]", position)
}

/// The rebuild lock of the graph file at `path`, which no other holder has.
pub(super) fn locked(path: &str) -> RebuildLock {
    Projector::lock_rebuild(path).unwrap()
}

/// A connection of its own to the graph file at `path`, through the opener every connection to
/// that file is opened through.
pub(super) fn connection_to(path: &str) -> Connection {
    open_connection(path).unwrap()
}

/// Hand `sink` the positions of `log`, in order, in batches of at most `batch`.
pub(super) fn positions_in(
    log: &[Event],
    batch: usize,
    sink: &mut PositionSink,
) -> Result<(), Error> {
    log.chunks(batch)
        .try_for_each(|b| sink(&crate::test_support::positions_of(b)))
}

/// The causes the file behind `p` records and the seeding's verdict once its cursor is seeded
/// against `log` as `rigger setup` seeds it ([`crate::test_support::owed_once_seeded`]):
/// `log`'s positions streamed in batches of two so a hole in a later batch is met too, each
/// missing position's stamp read from `log`, and `log`'s last position handed as its head.
pub(super) fn owed_once_seeded_against(
    p: &Projector,
    log: &[Event],
) -> (Vec<&'static str>, Seeding) {
    crate::test_support::owed_once_seeded(
        p,
        &mut |sink| positions_in(log, 2, sink),
        &mut |at| crate::test_support::stamp_in(log, at),
        crate::test_support::head_of(log),
    )
}

/// What `rigger setup` does to the `graph.db` at `path` over `log`: seed its cursor and read
/// why it owes its rebuild - a cause the file records, or a lost fold its seeding finds - then
/// pay that, reporting whether it rebuilt.
pub(super) fn rebuild_as_setup_does(path: &str, log: &[Event]) -> bool {
    let owed = crate::test_support::setup_owes(&owed_once_seeded_against(
        &Projector::open(path, "test").unwrap(),
        log,
    ));
    Projector::open(path, "test")
        .unwrap()
        .rebuild(
            &locked(path),
            owed,
            &mut |after, sink| stream_past(log, after, 10, sink),
            &mut |_| {},
        )
        .unwrap()
        .is_some()
}

/// A lost fold owed by the `graph.db` at `path`, then paid: a fresh projector on the file
/// holds no record of the loss, its seeding against `log` - whose `lost` position, missing
/// below an applied one, is older than the catch-up horizon - finds the prefix violated,
/// creating no cursor and naming the lost fold as the cause, a rebuild from `log` folds the
/// lost position and seeds the cursor at `log`'s last position, and the rebuilt file owes
/// nothing and folds again.
pub(super) fn the_ledger_owes_the_lost_fold_and_a_rebuild_pays_it(
    path: &str,
    log: &[Event],
    lost: u64,
) {
    let p = Projector::open(path, "test").unwrap();
    assert_eq!(
        (
            owed_once_seeded_against(&p, log),
            crate::test_support::caught_up_at(Path::new(path)),
        ),
        (crate::test_support::LOST_FOLD_ONCE_SEEDED, None),
        "the file records nothing, and the ledger's old hole is the debt, seeding no cursor"
    );
    drop(p);
    let rebuilt = rebuild_as_setup_does(path, log);
    let p = Projector::open(path, "test").unwrap();
    assert_eq!(
        (
            rebuilt,
            applied(&p, lost),
            crate::test_support::caught_up_at(Path::new(path)),
            owed_once_seeded_against(&p, log),
        ),
        (
            true,
            true,
            crate::test_support::head_of(log),
            crate::test_support::NOTHING_OWED_ONCE_SEEDED
        ),
        "the rebuild folds the lost position, seeds the cursor at the log's last position and \
         pays the debt"
    );
    crate::test_support::folds(&p, &[decision_at("d9", "z.rs", 9)]);
}

/// A decision at each of `positions`, in order, each governing `a.rs`.
pub(super) fn decisions_at(positions: impl IntoIterator<Item = u64>) -> Vec<Event> {
    positions
        .into_iter()
        .map(|at| decision_at(&format!("d{at}"), "a.rs", at))
        .collect()
}

/// The seeding of `p`'s cursor at `now` against the positions `log` streams with their stamps,
/// `log`'s last position handed as its head, as `rigger setup` seeds it.
pub(super) fn seeded_against(p: &Projector, log: &[Event], now: SystemTime) -> Seeding {
    p.seed_cursor(
        &mut |sink| positions_in(log, 2, sink),
        &mut |at| crate::test_support::stamp_in(log, at),
        crate::test_support::head_of(log),
        now,
    )
    .unwrap()
}

/// Decisions at positions 1 through `last`, each stamped as recorded at [`recorded`]: the log
/// the seeding tests hand, whose holes are as old as the seeding's clock is past that instant.
pub(super) fn decisions_through(last: u64) -> Vec<Event> {
    crate::test_support::restamped(&decisions_at(1..=last), |_| recorded())
}

/// When the events of [`decisions_through`] are recorded.
pub(super) fn recorded() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000)
}

/// The event log a [`catching_up`] graph file folds forward from: the store beside the file,
/// every read of which is counted.
pub(super) type CountedLog = Arc<crate::test_support::ReadCountingStore<'static>>;

/// The path of the `events.db` beside the graph file at `path`: where a store keeps the log
/// that file folds.
pub(super) fn events_beside(path: &str) -> String {
    Path::new(path)
        .with_file_name("events.db")
        .to_str()
        .unwrap()
        .to_string()
}

/// The opener of the log beside the graph file at `path` ([`events_beside`]), unscoped: each
/// call opens a store of its own on it, every project's streams under their full names.
pub(super) fn the_unscoped_log_beside(
    path: &str,
) -> impl Fn() -> Result<Arc<dyn EventStore>, Error> + Send + Sync + 'static {
    let events = events_beside(path);
    move || {
        rigger_persistence::eventstore::sqlite::Store::open(&events)
            .map(|store| Arc::new(store) as Arc<dyn EventStore>)
            .map_err(be)
    }
}

/// `log` scoped to the project `test` ([`Namespaced::owning`]), as the write open scopes the
/// log it hands a projector under that project.
///
/// [`Namespaced::owning`]: rigger_persistence::eventstore::namespace::Namespaced::owning
pub(super) fn scoped_to_test(log: Arc<dyn EventStore>) -> Arc<dyn EventStore> {
    Arc::new(rigger_persistence::eventstore::namespace::Namespaced::owning(log, "test"))
}

/// The opener of the log beside the graph file at `path` ([`the_unscoped_log_beside`]) scoped
/// to the project `test` ([`scoped_to_test`]): each call opens a store of its own on it.
pub(super) fn the_log_beside(
    path: &str,
) -> impl Fn() -> Result<Arc<dyn EventStore>, Error> + Send + Sync + 'static {
    let open = the_unscoped_log_beside(path);
    move || open().map(scoped_to_test)
}

/// A projector on the graph file at `path` under the project `test`, handed no log, whose
/// `caught_up` cursor is seeded at 0 beside an empty log, as `rigger setup` seeds a new file.
pub(super) fn seeded_at(path: &str) -> Projector {
    let p = Projector::open(path, "test").unwrap();
    assert_eq!(
        seeded_against(&p, &[], recorded()),
        Seeding::Ran { lost: false }
    );
    p
}

/// A fresh graph file seeded as `rigger setup` seeds a new file ([`seeded_at`]): the directory
/// that keeps it, its path and the projector on it.
pub(super) fn seeded_graph() -> (tempfile::TempDir, String, Projector) {
    let (dir, path) = crate::test_support::temp_graph_db();
    let p = seeded_at(&path);
    (dir, path, p)
}

/// A [`seeded_graph`] handed the log beside it ([`events_beside`]) to fold forward from,
/// scoped to its project ([`scoped_to_test`]), and the store under that scope, every read of
/// which is counted.
pub(super) fn catching_up() -> (tempfile::TempDir, String, Projector, CountedLog) {
    let (dir, path, p) = seeded_graph();
    let log: CountedLog = Arc::new(crate::test_support::ReadCountingStore::owning(
        rigger_persistence::eventstore::sqlite::Store::open(&events_beside(&path)).unwrap(),
    ));
    let handed = scoped_to_test(Arc::clone(&log) as Arc<dyn EventStore>);
    let p = p.with_log(move || Ok(Arc::clone(&handed)));
    (dir, path, p, log)
}

/// Append `events`, in order, to `stream` of the project `project` in `log`, as that project's
/// writer appends them: through the namespace that scopes its streams.
pub(super) fn appended_to(log: &dyn EventStore, project: &str, stream: &str, events: &[Event]) {
    rigger_persistence::eventstore::namespace::Namespaced::new(log, project)
        .append(stream, crate::eventstore::ExpectedRevision::Any, events)
        .unwrap();
}

/// Append `events`, in order, to the run stream of the project `test` in `log`
/// ([`appended_to`]): the events a graph file under that project folds.
pub(super) fn logged(log: &dyn EventStore, events: &[Event]) {
    appended_to(log, "test", rigger_domain::run::STREAM, events);
}

/// Make `p`'s connection give up on another writer's write lock after a millisecond.
pub(super) fn impatient(p: &Projector) {
    p.conn
        .lock()
        .unwrap()
        .busy_timeout(Duration::from_millis(1))
        .unwrap();
}

/// What a test makes stand in, or beside, the graph file at `path` before the file is asked.
pub(super) type Stand = fn(&str);

/// The graph file at `path` holding the cursor a swapped-in rebuild's tail is owed past.
pub(super) fn a_standing_tail(path: &str) {
    connection_to(path).execute_batch(REBUILD_STATE).unwrap();
}

/// The graph file at `path` recording the fold rule before the current one over a decision it
/// folded: a file at an older rule that folded nothing takes the current one on open, so the
/// decision is folded first.
pub(super) fn folded_under_an_older_rule(path: &str) {
    crate::test_support::folds(
        &Projector::open(path, "test").unwrap(),
        &decisions_through(1),
    );
    crate::test_support::stamp_user_version(Path::new(path), PROJECTION_VERSION - 1)
}

/// The graph file at `path` carrying the owed mark an older binary's lost fold left beside it.
pub(super) fn carrying_an_owed_mark(path: &str) {
    std::fs::write(owed_mark(path).unwrap(), b"").unwrap()
}

/// The graph file at `path` without its `caught_up` cursor.
pub(super) fn without_a_cursor(path: &str) {
    crate::test_support::drop_the_cursor(Path::new(path))
}

/// The graph file at `path` whose `caught_up` cursor was recorded beside a server's log, not
/// the log its projector folds.
pub(super) fn beside_another_log(path: &str) {
    crate::test_support::record_the_cursor_beside(Path::new(path), "shared:5cfaa9387d2839e1")
}

/// Whether `p`'s applied ledger records each position from 1 through `last`, in order
/// ([`applied`]).
pub(super) fn applied_through(p: &Projector, last: u64) -> Vec<bool> {
    (1..=last).map(|at| applied(p, at)).collect()
}

/// Whether `p`'s applied ledger records `position`.
pub(super) fn applied(p: &Projector, position: u64) -> bool {
    p.conn
        .lock()
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM applied WHERE position = ?1)",
            [position as i64],
            |r| r.get(0),
        )
        .unwrap()
}

/// A `DecisionMade` `id` governing `file` at log position `position`.
pub(super) fn decision_at(id: &str, file: &str, position: u64) -> Event {
    let payload = serde_json::json!({
        "id": id, "summary": "x", "governs": [file], "supersedes": ""
    });
    let mut e = Event::new(TYPE_DECISION_MADE, serde_json::to_vec(&payload).unwrap());
    e.position = position;
    e
}

/// Every LIVE `GOVERNS` edge as `(from, to, source, valid_from)`, read straight from the
/// table (not through the live `subgraph` filter), so a test can COUNT the rows and prove a
/// re-assertion collapsed into the one existing live edge rather than accreting a row per fold.
pub(super) fn live_governs(p: &Projector) -> Vec<(String, String, i64, i64)> {
    let conn = p.conn.lock().unwrap();
    let mut stmt = conn
        .prepare(
            "SELECT from_id, to_id, source, valid_from FROM edges
             WHERE rel = ?1 AND valid_to IS NULL ORDER BY from_id, to_id",
        )
        .unwrap();
    stmt.query_map(params![REL_GOVERNS], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
        ))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// Every row `sql` selects straight off the projector's own connection, mapped by `row`.
pub(super) fn raw_rows<T, C: FromIterator<T>>(
    p: &Projector,
    sql: &str,
    params: impl rusqlite::Params,
    row: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> C {
    let conn = p.conn.lock().unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    stmt.query_map(params, row)
        .unwrap()
        .collect::<Result<C, _>>()
        .unwrap()
}

/// Every row of every table but the ledger's - the `applied` positions and the `caught_up`
/// cursor over them - straight off the projector's own connection, as `<table>: <columns>`,
/// sorted, so two dumps compare whatever order a table hands its rows in.
pub(super) fn projection_but_ledger(p: &Projector) -> Vec<String> {
    let tables: Vec<String> = raw_rows(
        p,
        "SELECT name FROM sqlite_master
          WHERE type = 'table' AND name NOT IN ('applied', 'caught_up')
            AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    );
    let mut rows: Vec<String> = Vec::new();
    for table in tables {
        let found: Vec<String> = raw_rows(p, &format!("SELECT * FROM {table}"), [], |r| {
            let width = r.as_ref().column_count();
            Ok((0..width)
                .map(|i| format!("{:?}", r.get_ref(i).unwrap()))
                .collect::<Vec<_>>()
                .join(" | "))
        });
        rows.extend(found.into_iter().map(|row| format!("{table}: {row}")));
    }
    rows.sort();
    rows
}

/// The project stamped on every node row, as `(id, project)` pairs in `(id, project)`
/// order. Spec 28 criterion 1's write tag lives on the raw `project` column; `subgraph`
/// does not yet filter by it (that read filter is criterion 2), so this reads the column
/// directly to prove the fold stamps it. Reads through the same connection, so on a shared
/// backend it observes every project's committed rows.
pub(super) fn node_projects(p: &Projector) -> Vec<(String, String)> {
    raw_rows(
        p,
        "SELECT id, project FROM nodes ORDER BY id, project",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
    )
}

/// The project stamped on every edge row, in insertion order. Same rationale as
/// [`node_projects`]: the write tag is on the raw column, read directly.
pub(super) fn edge_projects(p: &Projector) -> Vec<String> {
    raw_rows(p, "SELECT project FROM edges ORDER BY id", [], |r| r.get(0))
}

/// Fold a decision `id` (summary `summary`) governing `governs`, DECIDED by `actor`, at
/// global `pos`. Used by the read-isolation test to seed two projects on ONE shared backend
/// with the SAME seed ids but distinct project-scoped neighborhoods.
pub(super) fn apply_decision_by(
    p: &Projector,
    pos: u64,
    id: &str,
    summary: &str,
    governs: &[&str],
    actor: &str,
) {
    let decision = decision_json(id, summary, governs, "");
    apply_json_as(p, pos, TYPE_DECISION_MADE, decision, Some(actor));
}
